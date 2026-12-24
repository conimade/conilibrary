//! T29: QUIC multiplexed connection and MessagePack incremental-log transport.
//!
//! The control protocol runs on QUIC bidirectional stream **0** using the
//! mutually-authenticated, certificate-pinned TLS configs from
//! [`crate::security`]. Frames are length-prefixed MessagePack messages:
//!
//! ```text
//! client -> server : Hello    { protocol_version, device_id, version_vector }
//! server -> client : HelloAck { protocol_version, device_id, version_vector }
//! client -> server : Delta*   { entries } ... DeltaDone { version_vector }
//! server -> client : DeltaAck { accepted, version_vector }
//! server -> client : Delta*   { entries } ... DeltaDone { version_vector }
//! client -> server : DeltaAck { accepted, version_vector }
//! ```
//!
//! Both sides only send journal entries the peer has not seen according to its
//! version vector (`device_id -> highest origin log_id`), so every sync is an
//! incremental, idempotent pull/push. The entity snapshot inside
//! [`SyncLogEntry::payload`] uses the same MessagePack envelope as the Android
//! `SyncPayloadCodec` (books/metadata, reading progress `chapter_index` /
//! `char_offset`, notes and tombstones).

use std::collections::BTreeMap;
use std::net::{Ipv4Addr, Ipv6Addr, SocketAddr};
use std::sync::Arc;

use quinn::crypto::rustls::{QuicClientConfig, QuicServerConfig};
use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::security::{
    build_client_tls_config, build_server_tls_config, DeviceIdentity, SecurityError,
    TrustedDeviceStore,
};

/// ALPN protocol identifier negotiated during the QUIC/TLS handshake.
pub const SYNC_ALPN: &[u8] = b"vplib-sync/1";

/// Protocol version exchanged in the control handshake.
pub const CONTROL_PROTOCOL_VERSION: u32 = 1;

/// QUIC stream id reserved for the bidirectional control channel.
pub const CONTROL_STREAM_ID: u64 = 0;

/// Server name presented during the TLS handshake (matches the self-signed cert SAN).
pub const SERVER_NAME: &str = "vplib.local";

/// Maximum accepted length-prefixed MessagePack frame size (8 MiB).
const MAX_FRAME_BYTES: usize = 8 * 1024 * 1024;

/// Maximum number of log entries packed into a single `Delta` frame.
const DELTA_CHUNK_ENTRIES: usize = 128;

/// Version vector mapping origin `device_id` to the highest journal `log_id`
/// already known for that device.
pub type VersionVector = BTreeMap<String, u64>;

/// Errors produced by the QUIC control channel.
#[derive(Debug, Error)]
pub enum QuicError {
    /// TLS identity or pinned-verifier configuration failed.
    #[error("security error: {0}")]
    Security(#[from] SecurityError),
    /// QUIC crypto/provider configuration failed.
    #[error("quic configuration error: {0}")]
    QuicConfig(String),
    /// Socket bind or setup failed.
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
    /// Outgoing connection attempt failed.
    #[error("connect error: {0}")]
    Connect(#[from] quinn::ConnectError),
    /// Established connection failed or was rejected (e.g. untrusted TLS cert).
    #[error("connection error: {0}")]
    Connection(#[from] quinn::ConnectionError),
    /// Stream write failed.
    #[error("write error: {0}")]
    Write(#[from] quinn::WriteError),
    /// Stream read failed.
    #[error("read error: {0}")]
    Read(#[from] quinn::ReadExactError),
    /// Reading the peer's end-of-stream marker failed.
    #[error("stream read error: {0}")]
    StreamRead(#[from] quinn::ReadError),
    /// Stream finish failed.
    #[error("finish stream error: {0}")]
    Finish(#[from] quinn::ClosedStream),
    /// MessagePack encoding failed.
    #[error("encode error: {0}")]
    Encode(#[from] rmp_serde::encode::Error),
    /// MessagePack decoding failed.
    #[error("decode error: {0}")]
    Decode(#[from] rmp_serde::decode::Error),
    /// The peer sent an unexpected, malformed or unsupported message.
    #[error("protocol error: {0}")]
    Protocol(String),
}

fn protocol_error(message: impl Into<String>) -> QuicError {
    QuicError::Protocol(message.into())
}

/// Operation carried by a sync journal entry, mirroring `SyncPayloadCodec`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "UPPERCASE")]
pub enum SyncOperation {
    /// Insert or update the entity snapshot.
    Upsert,
    /// Soft-delete marker; the snapshot stays on disk for merge safety.
    Tombstone,
}

/// One incremental `sync_log` row transmitted over Stream 0.
///
/// `log_id` is the origin device's journal sequence; together with `device_id`
/// it uniquely identifies an entry for idempotent merging and version-vector
/// diffing.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SyncLogEntry {
    /// Origin journal sequence number (1-based, monotonic per `device_id`).
    pub log_id: u64,
    /// Entity kind: `book`, `bookmark`, `note`, `device`.
    pub entity_type: String,
    /// Entity primary key.
    pub entity_id: String,
    /// Upsert or tombstone.
    pub operation: SyncOperation,
    /// MessagePack-encoded entity envelope (`SyncPayloadCodec` compatible).
    pub payload: Vec<u8>,
    /// Origin device id.
    pub device_id: String,
    /// Origin log timestamp in Unix milliseconds.
    pub created_at: u64,
}

/// In-memory view of the `sync_log` table plus its version vector.
///
/// Entries from every origin device are retained so a node acts as a relay
/// and can answer incremental pulls from multiple peers.
#[derive(Debug, Clone)]
pub struct SyncJournal {
    local_device_id: String,
    entries: BTreeMap<(String, u64), SyncLogEntry>,
    version_vector: VersionVector,
}

impl SyncJournal {
    /// Creates an empty journal owned by `local_device_id`.
    pub fn new(local_device_id: impl Into<String>) -> Self {
        Self {
            local_device_id: local_device_id.into(),
            entries: BTreeMap::new(),
            version_vector: VersionVector::new(),
        }
    }

    /// Local origin device id.
    pub fn local_device_id(&self) -> &str {
        &self.local_device_id
    }

    /// Total number of entries known locally (all origins).
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Returns true when the journal has no entries.
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Current version vector (`device_id -> highest log_id`).
    pub fn version_vector(&self) -> VersionVector {
        self.version_vector.clone()
    }

    /// Appends a local-origin entry, assigning the next local `log_id`.
    pub fn append(
        &mut self,
        entity_type: impl Into<String>,
        entity_id: impl Into<String>,
        operation: SyncOperation,
        payload: Vec<u8>,
        created_at: u64,
    ) -> u64 {
        let device_id = self.local_device_id.clone();
        let log_id = self
            .version_vector
            .get(&device_id)
            .copied()
            .unwrap_or(0)
            + 1;
        let entry = SyncLogEntry {
            log_id,
            entity_type: entity_type.into(),
            entity_id: entity_id.into(),
            operation,
            payload,
            device_id: device_id.clone(),
            created_at,
        };
        self.entries.insert((device_id.clone(), log_id), entry);
        self.version_vector.insert(device_id, log_id);
        log_id
    }

    /// Looks up an entry by origin `(device_id, log_id)`.
    pub fn get(&self, device_id: &str, log_id: u64) -> Option<&SyncLogEntry> {
        self.entries.get(&(device_id.to_string(), log_id))
    }

    /// All entries ordered by `(device_id, log_id)`.
    pub fn entries(&self) -> impl Iterator<Item = &SyncLogEntry> {
        self.entries.values()
    }

    /// Entries the peer is missing according to its version vector.
    pub fn entries_missing_from(&self, remote: &VersionVector) -> Vec<SyncLogEntry> {
        self.entries
            .values()
            .filter(|entry| {
                entry.log_id > remote.get(&entry.device_id).copied().unwrap_or(0)
            })
            .cloned()
            .collect()
    }

    /// Merges entries received from a peer; already-known entries are skipped.
    ///
    /// Returns the number of newly accepted entries. Entries with an empty
    /// `device_id` or zero `log_id` are rejected as a protocol violation.
    pub fn merge_remote(&mut self, incoming: &[SyncLogEntry]) -> Result<u64, QuicError> {
        for entry in incoming {
            if entry.device_id.trim().is_empty() {
                return Err(protocol_error("sync log entry has an empty device_id"));
            }
            if entry.log_id == 0 {
                return Err(protocol_error("sync log entry has log_id 0"));
            }
        }
        let mut accepted = 0u64;
        for entry in incoming {
            let known = self
                .version_vector
                .get(&entry.device_id)
                .copied()
                .unwrap_or(0);
            if entry.log_id <= known {
                continue;
            }
            self.entries.insert(
                (entry.device_id.clone(), entry.log_id),
                entry.clone(),
            );
            self.version_vector
                .insert(entry.device_id.clone(), entry.log_id);
            accepted += 1;
        }
        Ok(accepted)
    }
}

/// Result of one bidirectional sync session.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SyncOutcome {
    /// Device id announced by the peer during the handshake.
    pub peer_device_id: String,
    /// Number of local entries sent to the peer.
    pub entries_sent: u64,
    /// Number of new entries accepted from the peer.
    pub entries_received: u64,
    /// Local version vector after the session.
    pub version_vector: VersionVector,
}

/// Wire frames of the Stream 0 control protocol (MessagePack encoded).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
enum ControlFrame {
    Hello {
        protocol_version: u32,
        device_id: String,
        version_vector: VersionVector,
    },
    HelloAck {
        protocol_version: u32,
        device_id: String,
        version_vector: VersionVector,
    },
    Delta {
        entries: Vec<SyncLogEntry>,
    },
    DeltaDone {
        version_vector: VersionVector,
    },
    DeltaAck {
        accepted: u64,
        version_vector: VersionVector,
    },
    Bye,
}

async fn write_frame(
    send: &mut quinn::SendStream,
    frame: &ControlFrame,
) -> Result<(), QuicError> {
    let payload = rmp_serde::to_vec(frame)?;
    let len = u32::try_from(payload.len())
        .map_err(|_| protocol_error("control frame exceeds 4 GiB length prefix"))?;
    send.write_all(&len.to_be_bytes()).await?;
    send.write_all(&payload).await?;
    Ok(())
}

async fn read_frame(recv: &mut quinn::RecvStream) -> Result<ControlFrame, QuicError> {
    let mut len_buf = [0u8; 4];
    recv.read_exact(&mut len_buf).await?;
    let len = u32::from_be_bytes(len_buf) as usize;
    if len == 0 || len > MAX_FRAME_BYTES {
        return Err(protocol_error(format!(
            "invalid control frame length {len}"
        )));
    }
    let mut payload = vec![0u8; len];
    recv.read_exact(&mut payload).await?;
    Ok(rmp_serde::from_slice(&payload)?)
}

async fn write_delta(
    send: &mut quinn::SendStream,
    entries: Vec<SyncLogEntry>,
    version_vector: VersionVector,
) -> Result<u64, QuicError> {
    let count = entries.len() as u64;
    for chunk in entries.chunks(DELTA_CHUNK_ENTRIES) {
        write_frame(
            send,
            &ControlFrame::Delta {
                entries: chunk.to_vec(),
            },
        )
        .await?;
    }
    write_frame(send, &ControlFrame::DeltaDone { version_vector }).await?;
    Ok(count)
}

fn server_quic_config(
    identity: &DeviceIdentity,
    trusted: Arc<dyn TrustedDeviceStore>,
) -> Result<quinn::ServerConfig, QuicError> {
    let mut tls = Arc::try_unwrap(build_server_tls_config(identity, trusted)?)
        .map_err(|_| protocol_error("server TLS config unexpectedly shared"))?;
    tls.alpn_protocols = vec![SYNC_ALPN.to_vec()];
    let crypto = QuicServerConfig::try_from(tls)
        .map_err(|err| QuicError::QuicConfig(err.to_string()))?;
    Ok(quinn::ServerConfig::with_crypto(Arc::new(crypto)))
}

fn client_quic_config(
    identity: &DeviceIdentity,
    trusted: Arc<dyn TrustedDeviceStore>,
) -> Result<quinn::ClientConfig, QuicError> {
    let mut tls = Arc::try_unwrap(build_client_tls_config(identity, trusted)?)
        .map_err(|_| protocol_error("client TLS config unexpectedly shared"))?;
    tls.alpn_protocols = vec![SYNC_ALPN.to_vec()];
    let crypto = QuicClientConfig::try_from(tls)
        .map_err(|err| QuicError::QuicConfig(err.to_string()))?;
    Ok(quinn::ClientConfig::new(Arc::new(crypto)))
}

/// QUIC listener that accepts mutually-authenticated peers on Stream 0.
pub struct QuicControlServer {
    endpoint: quinn::Endpoint,
}

impl QuicControlServer {
    /// Binds a QUIC endpoint using the pinned TLS config built from `identity`.
    pub fn bind(
        identity: &DeviceIdentity,
        trusted: Arc<dyn TrustedDeviceStore>,
        bind_addr: SocketAddr,
    ) -> Result<Self, QuicError> {
        let server_config = server_quic_config(identity, trusted)?;
        let endpoint = quinn::Endpoint::server(server_config, bind_addr)?;
        Ok(Self { endpoint })
    }

    /// Actual bound local address (useful when binding to port 0).
    pub fn local_addr(&self) -> Result<SocketAddr, QuicError> {
        Ok(self.endpoint.local_addr()?)
    }

    /// Accepts the next QUIC connection from a mutually-authenticated peer
    /// without running a sync session yet. Callers that need to build a fresh
    /// journal snapshot after the peer has connected can then invoke
    /// [`AcceptedSyncConnection::sync`].
    pub async fn accept(&self) -> Result<AcceptedSyncConnection, QuicError> {
        let incoming = self
            .endpoint
            .accept()
            .await
            .ok_or_else(|| protocol_error("QUIC endpoint closed"))?;
        let connection = incoming.await?;
        Ok(AcceptedSyncConnection { connection })
    }

    /// Accepts the next trusted peer and runs one control sync session.
    pub async fn accept_and_sync(
        &self,
        journal: &mut SyncJournal,
    ) -> Result<SyncOutcome, QuicError> {
        let incoming = self.accept().await?;
        incoming.sync(journal).await
    }
}

/// A mutually-authenticated incoming control connection awaiting its journal
/// snapshot. Produced by [`QuicControlServer::accept`].
pub struct AcceptedSyncConnection {
    connection: quinn::Connection,
}

impl AcceptedSyncConnection {
    /// Network address of the authenticated peer connection.
    pub fn remote_address(&self) -> SocketAddr {
        self.connection.remote_address()
    }

    /// Runs the server-side incremental journal exchange on this connection.
    pub async fn sync(self, journal: &mut SyncJournal) -> Result<SyncOutcome, QuicError> {
        handle_server_connection(self.connection, journal).await
    }
}

async fn handle_server_connection(
    connection: quinn::Connection,
    journal: &mut SyncJournal,
) -> Result<SyncOutcome, QuicError> {
    let (mut send, mut recv) = connection.accept_bi().await?;

    let (protocol_version, peer_device_id, client_vv) = match read_frame(&mut recv).await? {
        ControlFrame::Hello {
            protocol_version,
            device_id,
            version_vector,
        } => (protocol_version, device_id, version_vector),
        other => {
            return Err(protocol_error(format!(
                "expected Hello on stream 0, got {other:?}"
            )))
        }
    };
    if protocol_version != CONTROL_PROTOCOL_VERSION {
        return Err(protocol_error(format!(
            "unsupported sync protocol version {protocol_version}"
        )));
    }
    if peer_device_id.trim().is_empty() {
        return Err(protocol_error("Hello has an empty device_id"));
    }

    write_frame(
        &mut send,
        &ControlFrame::HelloAck {
            protocol_version: CONTROL_PROTOCOL_VERSION,
            device_id: journal.local_device_id().to_string(),
            version_vector: journal.version_vector(),
        },
    )
    .await?;

    let mut received = 0u64;
    loop {
        match read_frame(&mut recv).await? {
            ControlFrame::Delta { entries } => {
                received += journal.merge_remote(&entries)?;
            }
            ControlFrame::DeltaDone { .. } => break,
            other => {
                return Err(protocol_error(format!(
                    "expected Delta/DeltaDone, got {other:?}"
                )))
            }
        }
    }

    write_frame(
        &mut send,
        &ControlFrame::DeltaAck {
            accepted: received,
            version_vector: journal.version_vector(),
        },
    )
    .await?;

    let outgoing = journal.entries_missing_from(&client_vv);
    let sent = write_delta(&mut send, outgoing, journal.version_vector()).await?;

    match read_frame(&mut recv).await? {
        ControlFrame::DeltaAck { .. } => {}
        other => {
            return Err(protocol_error(format!(
                "expected final DeltaAck, got {other:?}"
            )))
        }
    }

    write_frame(&mut send, &ControlFrame::Bye).await?;
    send.finish()?;
    // Stay alive until the client has read the final frame and closed the
    // connection; dropping the last Connection handle tears down the QUIC
    // connection and could otherwise race with the final stream frames.
    let _ = connection.closed().await;
    Ok(SyncOutcome {
        peer_device_id,
        entries_sent: sent,
        entries_received: received,
        version_vector: journal.version_vector(),
    })
}

/// Connects to a trusted peer, runs the Stream 0 control session and returns
/// the sync outcome. The caller's journal is updated in place.
pub async fn connect_and_sync(
    identity: &DeviceIdentity,
    trusted: Arc<dyn TrustedDeviceStore>,
    peer_addr: SocketAddr,
    journal: &mut SyncJournal,
) -> Result<SyncOutcome, QuicError> {
    let bind_addr: SocketAddr = if peer_addr.is_ipv4() {
        SocketAddr::from((Ipv4Addr::UNSPECIFIED, 0))
    } else {
        SocketAddr::from((Ipv6Addr::UNSPECIFIED, 0))
    };
    let mut endpoint = quinn::Endpoint::client(bind_addr)?;
    endpoint.set_default_client_config(client_quic_config(identity, trusted)?);

    let connection = endpoint.connect(peer_addr, SERVER_NAME)?.await?;
    let outcome = handle_client_connection(connection.clone(), journal).await?;
    connection.close(0u32.into(), b"sync complete");
    Ok(outcome)
}

async fn handle_client_connection(
    connection: quinn::Connection,
    journal: &mut SyncJournal,
) -> Result<SyncOutcome, QuicError> {
    let (mut send, mut recv) = connection.open_bi().await?;

    write_frame(
        &mut send,
        &ControlFrame::Hello {
            protocol_version: CONTROL_PROTOCOL_VERSION,
            device_id: journal.local_device_id().to_string(),
            version_vector: journal.version_vector(),
        },
    )
    .await?;

    let (server_device_id, server_vv) = match read_frame(&mut recv).await? {
        ControlFrame::HelloAck {
            protocol_version,
            device_id,
            version_vector,
        } => {
            if protocol_version != CONTROL_PROTOCOL_VERSION {
                return Err(protocol_error(format!(
                    "peer speaks unsupported sync protocol version {protocol_version}"
                )));
            }
            (device_id, version_vector)
        }
        other => {
            return Err(protocol_error(format!(
                "expected HelloAck, got {other:?}"
            )))
        }
    };

    let outgoing = journal.entries_missing_from(&server_vv);
    let sent = write_delta(&mut send, outgoing, journal.version_vector()).await?;

    match read_frame(&mut recv).await? {
        ControlFrame::DeltaAck { .. } => {}
        other => {
            return Err(protocol_error(format!(
                "expected DeltaAck, got {other:?}"
            )))
        }
    }

    let mut received = 0u64;
    loop {
        match read_frame(&mut recv).await? {
            ControlFrame::Delta { entries } => {
                received += journal.merge_remote(&entries)?;
            }
            ControlFrame::DeltaDone { .. } => break,
            other => {
                return Err(protocol_error(format!(
                    "expected Delta/DeltaDone, got {other:?}"
                )))
            }
        }
    }

    write_frame(
        &mut send,
        &ControlFrame::DeltaAck {
            accepted: received,
            version_vector: journal.version_vector(),
        },
    )
    .await?;
    send.finish()?;

    // The server sends Bye after consuming the final DeltaAck so the ack is
    // guaranteed to be flushed before either side tears down the connection.
    match read_frame(&mut recv).await? {
        ControlFrame::Bye => {}
        other => {
            return Err(protocol_error(format!(
                "expected Bye, got {other:?}"
            )))
        }
    }

    Ok(SyncOutcome {
        peer_device_id: server_device_id,
        entries_sent: sent,
        entries_received: received,
        version_vector: journal.version_vector(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::security::{TrustedDeviceRecord, MemoryTrustedDeviceStore};
    use std::time::Instant;
    use tokio::time::{timeout, Duration};

    #[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
    struct BookProgressPayload {
        book_id: u64,
        title: String,
        progress: f64,
        chapter_index: u32,
        char_offset: u32,
        status: String,
    }

    #[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
    struct NotePayload {
        note_id: String,
        book_id: u64,
        chapter_index: u32,
        start_char_offset: u32,
        end_char_offset: u32,
        style_type: String,
        selected_text: String,
    }

    fn trusted_record(device_id: &str, name: &str, cert_fp: &str) -> TrustedDeviceRecord {
        TrustedDeviceRecord {
            device_id: device_id.to_string(),
            device_name: name.to_string(),
            device_type: "ANDROID".to_string(),
            ip_address: "127.0.0.1".to_string(),
            port: 47890,
            cert_fp: cert_fp.to_string(),
            trusted: true,
            last_seen_at: 1_700_000_000,
            updated_at: 1_700_000_000,
        }
    }

    fn store_trusting(records: &[TrustedDeviceRecord]) -> Arc<dyn TrustedDeviceStore> {
        let store = Arc::new(MemoryTrustedDeviceStore::new());
        for record in records {
            store.record_trusted(record.clone()).expect("record trusted");
        }
        store as Arc<dyn TrustedDeviceStore>
    }

    fn progress_payload(index: u64, _device: &str) -> Vec<u8> {
        rmp_serde::to_vec_named(&BookProgressPayload {
            book_id: index,
            title: format!("测试书籍 {index}"),
            progress: (index as f64 % 100.0) / 100.0,
            chapter_index: (index % 32) as u32,
            char_offset: (index * 17 % 4000) as u32,
            status: if index % 2 == 0 { "READING" } else { "FINISHED" }.to_string(),
        })
        .expect("encode progress")
    }

    fn note_payload(index: u64) -> Vec<u8> {
        rmp_serde::to_vec_named(&NotePayload {
            note_id: format!("note-{index}"),
            book_id: index,
            chapter_index: (index % 32) as u32,
            start_char_offset: (index * 11 % 3000) as u32,
            end_char_offset: (index * 11 % 3000) as u32 + 12,
            style_type: if index % 2 == 0 { "HIGHLIGHT" } else { "WAVY" }.to_string(),
            selected_text: format!("划线文本 {index}"),
        })
        .expect("encode note")
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn stream_zero_syncs_500_incremental_logs_bidirectionally_within_one_second() {
        let server_identity = DeviceIdentity::generate().expect("server identity");
        let client_identity = DeviceIdentity::generate().expect("client identity");

        // Mutual trust after pairing: each side pins the other's cert_fp.
        let server_store = store_trusting(&[trusted_record(
            "client-node",
            "客户端",
            client_identity.cert_fp(),
        )]);
        let client_store = store_trusting(&[trusted_record(
            "server-node",
            "服务端",
            server_identity.cert_fp(),
        )]);

        let mut server_journal = SyncJournal::new("server-node");
        let mut client_journal = SyncJournal::new("client-node");
        for i in 1..=500u64 {
            if i % 2 == 0 {
                server_journal.append(
                    "book",
                    i.to_string(),
                    SyncOperation::Upsert,
                    progress_payload(i, "server-node"),
                    1_700_000_000_000 + i,
                );
            } else {
                server_journal.append(
                    "note",
                    format!("note-{i}"),
                    SyncOperation::Upsert,
                    note_payload(i),
                    1_700_000_000_000 + i,
                );
            }
            if i % 10 == 0 {
                server_journal.append(
                    "bookmark",
                    format!("bm-{i}"),
                    SyncOperation::Tombstone,
                    rmp_serde::to_vec_named(&format!("tombstone-{i}")).expect("encode tombstone"),
                    1_700_000_000_000 + i,
                );
            }
            client_journal.append(
                "book",
                (10_000 + i).to_string(),
                SyncOperation::Upsert,
                progress_payload(10_000 + i, "client-node"),
                1_700_000_100_000 + i,
            );
        }
        assert_eq!(server_journal.len(), 550);
        assert_eq!(client_journal.len(), 500);

        let server = QuicControlServer::bind(
            &server_identity,
            Arc::clone(&server_store),
            SocketAddr::from((Ipv4Addr::LOCALHOST, 0)),
        )
        .expect("bind server");
        let addr = server.local_addr().expect("local addr");
        assert_ne!(addr.port(), 0);
        assert_eq!(CONTROL_STREAM_ID, 0);

        let sync_started = Instant::now();
        let server_task = tokio::spawn(async move {
            let outcome = server
                .accept_and_sync(&mut server_journal)
                .await
                .expect("server sync");
            (outcome, server_journal, server)
        });
        let identity_ref = &client_identity;
        let store_ref = Arc::clone(&client_store);
        let journal_ref = &mut client_journal;
        let (client_outcome, server_outcome, server_journal) =
            timeout(Duration::from_secs(1), async move {
                let client_outcome = connect_and_sync(
                    identity_ref,
                    store_ref,
                    addr,
                    journal_ref,
                )
                .await
                .expect("client sync");
                let (server_outcome, server_journal, _server) =
                    server_task.await.expect("server task");
                (client_outcome, server_outcome, server_journal)
            })
            .await
            .expect("500-entry bidirectional sync must finish within 1s");
        let elapsed = sync_started.elapsed();
        assert!(
            elapsed < Duration::from_secs(1),
            "sync took {elapsed:?}, expected < 1s"
        );

        // Both nodes now hold the union of all entries.
        assert_eq!(server_outcome.entries_sent, 550);
        assert_eq!(server_outcome.entries_received, 500);
        assert_eq!(client_outcome.entries_sent, 500);
        assert_eq!(client_outcome.entries_received, 550);
        assert_eq!(server_outcome.peer_device_id, "client-node");
        assert_eq!(client_outcome.peer_device_id, "server-node");
        assert_eq!(server_journal.len(), 1050);
        assert_eq!(client_journal.len(), 1050);
        assert_eq!(server_outcome.version_vector, client_outcome.version_vector);
        assert_eq!(server_outcome.version_vector.get("server-node"), Some(&550));
        assert_eq!(server_outcome.version_vector.get("client-node"), Some(&500));

        // Spot-check MessagePack payloads survived intact (progress + notes + tombstone).
        let progress = &server_journal
            .get("client-node", 1)
            .expect("client progress entry")
            .payload;
        let decoded: BookProgressPayload = rmp_serde::from_slice(progress).expect("decode progress");
        assert_eq!(decoded.char_offset, 2017);
        assert_eq!(decoded.chapter_index, 17);
        let note = client_journal
            .get("server-node", 1)
            .expect("server note entry");
        let decoded_note: NotePayload = rmp_serde::from_slice(&note.payload).expect("decode note");
        assert_eq!(decoded_note.start_char_offset, 11);
        assert_eq!(
            server_journal
                .get("server-node", 11)
                .expect("tombstone entry")
                .operation,
            SyncOperation::Tombstone
        );

        // A second session is a no-op because version vectors are converged.
        let server_store2 = Arc::clone(&server_store);
        let server = QuicControlServer::bind(
            &server_identity,
            server_store2,
            SocketAddr::from((Ipv4Addr::LOCALHOST, 0)),
        )
        .expect("rebind server");
        let addr2 = server.local_addr().expect("addr2");
        let mut server_journal = server_journal;
        let follow_up = tokio::spawn(async move {
            let outcome = server
                .accept_and_sync(&mut server_journal)
                .await
                .expect("follow-up sync");
            (outcome, server_journal, server)
        });
        let second = connect_and_sync(
            &client_identity,
            Arc::clone(&client_store),
            addr2,
            &mut client_journal,
        )
        .await
        .expect("second sync");
        let (second_server, _, _server) = follow_up.await.expect("follow-up task");
        assert_eq!(second.entries_sent, 0);
        assert_eq!(second.entries_received, 0);
        assert_eq!(second_server.entries_sent, 0);
        assert_eq!(second_server.entries_received, 0);
        assert_eq!(client_journal.len(), 1050);
    }
}
