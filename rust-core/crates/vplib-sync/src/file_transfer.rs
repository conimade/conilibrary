//! T30: Ebook file chunk transfer over low-priority QUIC streams with
//! BLAKE3 verification and resumable downloads.
//!
//! Protocol layout:
//! * The first bidirectional stream carries the control handshake
//!   (`FileRequest` -> `FileOffer`) and negotiates the resume offset.
//! * Additional concurrent bidirectional streams (`max_streams`, default 4,
//!   i.e. Stream 1..N) each carry a pipeline of `ChunkRequest` ->
//!   `ChunkPayload` messages. Every chunk is 2 MiB and includes its chunk
//!   index, byte offset and BLAKE3 checksum.
//! * The receiver writes chunks into `<dest>.part.tmp` (random-access, so
//!   out-of-order chunks are fine) and records the highest **contiguous**
//!   confirmed offset in `<dest>.part.meta` using the crash-safe
//!   [`crate::atomic_fs::atomic_write`] helper. On reconnect the receiver
//!   asks the sender to continue from that offset when the source file hash
//!   still matches.
//! * After every chunk is present, the receiver BLAKE3-hashes the complete
//!   partial file, compares it with the sender's advertised file hash and only
//!   then atomically renames it into the library destination (keeping a
//!   `.bak` copy of any previous file).

use std::collections::{BTreeSet, HashMap};
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::net::{Ipv4Addr, Ipv6Addr, SocketAddr};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use quinn::crypto::rustls::{QuicClientConfig, QuicServerConfig};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use thiserror::Error;
use tokio::sync::Mutex;
use tokio::task::JoinSet;

use crate::atomic_fs::{self, AtomicFsError};
use crate::security::{
    build_client_tls_config, build_server_tls_config, DeviceIdentity, SecurityError,
    TrustedDeviceStore,
};

/// Fixed chunk size for ebook file transfers: 2 MiB.
pub const FILE_CHUNK_SIZE: u64 = 2 * 1024 * 1024;

/// Default number of concurrent data streams (Stream 1..N).
pub const DEFAULT_MAX_STREAMS: usize = 4;

/// Maximum number of concurrent data streams accepted by the client.
const MAX_STREAMS_LIMIT: usize = 16;

/// ALPN protocol identifier negotiated during the QUIC/TLS handshake.
pub const FILE_TRANSFER_ALPN: &[u8] = b"vplib-sync-file/1";

/// Server name presented during the TLS handshake.
pub const FILE_TRANSFER_SERVER_NAME: &str = "vplib.local";

/// Maximum accepted length-prefixed MessagePack control-frame size.
const MAX_FRAME_BYTES: usize = 256 * 1024;

const PARTIAL_TMP_SUFFIX: &str = ".part.tmp";
const PARTIAL_META_SUFFIX: &str = ".part.meta";
const BACKUP_SUFFIX: &str = ".bak";
const META_FORMAT_VERSION: u32 = 1;

/// Errors produced while transferring or receiving ebook files.
#[derive(Debug, Error)]
pub enum TransferError {
    /// TLS identity or pinned-verifier configuration failed.
    #[error("security error: {0}")]
    Security(#[from] SecurityError),
    /// QUIC crypto/provider configuration failed.
    #[error("quic configuration error: {0}")]
    QuicConfig(String),
    /// Socket bind or setup failed.
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
    /// Atomic metadata/partial file helper failed.
    #[error("atomic file error: {0}")]
    AtomicFs(#[from] AtomicFsError),
    /// JSON metadata encoding/decoding failed.
    #[error("metadata serialization error: {0}")]
    Json(#[from] serde_json::Error),
    /// Outgoing connection attempt failed.
    #[error("connect error: {0}")]
    Connect(#[from] quinn::ConnectError),
    /// Established connection failed or was rejected.
    #[error("connection error: {0}")]
    Connection(#[from] quinn::ConnectionError),
    /// Stream write failed.
    #[error("write error: {0}")]
    Write(#[from] quinn::WriteError),
    /// Stream read failed.
    #[error("read error: {0}")]
    Read(#[from] quinn::ReadExactError),
    /// Stream finish failed.
    #[error("finish stream error: {0}")]
    Finish(#[from] quinn::ClosedStream),
    /// MessagePack encoding failed.
    #[error("encode error: {0}")]
    Encode(#[from] rmp_serde::encode::Error),
    /// MessagePack decoding failed.
    #[error("decode error: {0}")]
    Decode(#[from] rmp_serde::decode::Error),
    /// The requested transfer id is not in the server catalog.
    #[error("file not found in catalog: {0}")]
    FileNotFound(String),
    /// A peer sent an invalid or unexpected protocol message.
    #[error("protocol error: {0}")]
    Protocol(String),
    /// The progress observer asked to pause/interrupt; partial files are kept
    /// and the next download resumes from `confirmed_offset`.
    #[error("transfer interrupted at {confirmed_offset}/{total_size} bytes")]
    Interrupted {
        /// Highest contiguous confirmed offset when interrupted.
        confirmed_offset: u64,
        /// Total file size advertised by the sender.
        total_size: u64,
    },
    /// A chunk or the complete file failed BLAKE3 verification.
    #[error("checksum mismatch (chunk {chunk_index:?}): expected {expected}, got {actual}")]
    ChecksumMismatch {
        /// Chunk index, or `None` when the whole file failed verification.
        chunk_index: Option<u64>,
        /// Expected hex BLAKE3 digest.
        expected: String,
        /// Actual hex BLAKE3 digest.
        actual: String,
    },
    /// A spawned transfer worker panicked or was cancelled unexpectedly.
    #[error("transfer worker error: {0}")]
    Worker(String),
}

fn protocol_error(message: impl Into<String>) -> TransferError {
    TransferError::Protocol(message.into())
}

/// Progress callback: receives `(confirmed_offset, total_size)` and returns
/// `true` to continue or `false` to pause/interrupt keeping partial state.
pub type TransferObserver = Arc<dyn Fn(u64, u64) -> bool + Send + Sync>;

/// Options for one file download session.
#[derive(Clone, Default)]
pub struct DownloadOptions {
    /// Number of concurrent data streams (clamped to `1..=16`).
    pub max_streams: Option<usize>,
    /// Optional progress / pause hook.
    pub observer: Option<TransferObserver>,
}

/// Caller-supplied description of the file to download.
#[derive(Debug, Clone)]
pub struct DownloadRequest {
    /// Catalog key announced by the sender.
    pub transfer_id: String,
    /// Final library destination path.
    pub dest_path: PathBuf,
    /// Optional pinned BLAKE3 digest from book metadata; mismatches abort
    /// before any chunk is downloaded.
    pub expected_hash: Option<String>,
}

/// Result of a completed download.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DownloadOutcome {
    /// Catalog key of the downloaded file.
    pub transfer_id: String,
    /// Final destination path written atomically.
    pub dest_path: PathBuf,
    /// Total file size in bytes.
    pub total_size: u64,
    /// Resume offset negotiated from `<dest>.part.meta` (0 for fresh files).
    pub resumed_from: u64,
    /// Chunks received during this session only.
    pub chunks_received_this_session: u64,
    /// Bytes written during this session only.
    pub bytes_received_this_session: u64,
    /// Verified full-file BLAKE3 digest.
    pub file_hash: String,
}

/// Summary returned by the sender after a receiver disconnects or finishes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServeOutcome {
    /// Catalog key that was requested.
    pub transfer_id: String,
    /// Total file size of the source file.
    pub total_size: u64,
    /// Resume offset accepted for this session.
    pub resume_offset: u64,
    /// Number of chunk responses sent during this session.
    pub requests_served: u64,
    /// Bytes of chunk payload sent during this session.
    pub bytes_sent: u64,
    /// True when the session (resume offset + bytes sent) covered the file.
    pub completed: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct FileRequest {
    transfer_id: String,
    resume_offset: u64,
    candidate_hash: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct FileOffer {
    transfer_id: String,
    total_size: u64,
    chunk_size: u64,
    file_hash: String,
    resume_offset: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct ChunkRequest {
    transfer_id: String,
    chunk_index: u64,
}

/// MessagePack header sent before each raw chunk payload on a data stream.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct ChunkPayload {
    transfer_id: String,
    chunk_index: u64,
    offset: u64,
    checksum: String,
    data_len: u32,
}

/// Verified chunk bytes assembled by the receiver before writing to disk.
struct ChunkData {
    chunk_index: u64,
    offset: u64,
    checksum: String,
    data: Vec<u8>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct PartialMeta {
    version: u32,
    file_hash: String,
    confirmed_offset: u64,
}

async fn write_msg<T: Serialize>(send: &mut quinn::SendStream, value: &T) -> Result<(), TransferError> {
    let payload = rmp_serde::to_vec(value)?;
    let len = u32::try_from(payload.len())
        .map_err(|_| protocol_error("file transfer frame exceeds u32 length prefix"))?;
    send.write_all(&len.to_be_bytes()).await?;
    send.write_all(&payload).await?;
    Ok(())
}

async fn read_msg<T: DeserializeOwned>(recv: &mut quinn::RecvStream) -> Result<Option<T>, TransferError> {
    let mut len_buf = [0u8; 4];
    match recv.read_exact(&mut len_buf).await {
        Ok(()) => {}
        Err(quinn::ReadExactError::FinishedEarly(0)) => return Ok(None),
        Err(err) => return Err(TransferError::Read(err)),
    }
    let len = u32::from_be_bytes(len_buf) as usize;
    if len == 0 || len > MAX_FRAME_BYTES {
        return Err(protocol_error(format!(
            "invalid file transfer frame length {len}"
        )));
    }
    let mut payload = vec![0u8; len];
    recv.read_exact(&mut payload).await?;
    Ok(Some(rmp_serde::from_slice(&payload)?))
}

fn server_quic_config(
    identity: &DeviceIdentity,
    trusted: Arc<dyn TrustedDeviceStore>,
) -> Result<quinn::ServerConfig, TransferError> {
    let mut tls = Arc::try_unwrap(build_server_tls_config(identity, trusted)?)
        .map_err(|_| protocol_error("server TLS config unexpectedly shared"))?;
    tls.alpn_protocols = vec![FILE_TRANSFER_ALPN.to_vec()];
    let crypto = QuicServerConfig::try_from(tls)
        .map_err(|err| TransferError::QuicConfig(err.to_string()))?;
    Ok(quinn::ServerConfig::with_crypto(Arc::new(crypto)))
}

fn client_quic_config(
    identity: &DeviceIdentity,
    trusted: Arc<dyn TrustedDeviceStore>,
) -> Result<quinn::ClientConfig, TransferError> {
    let mut tls = Arc::try_unwrap(build_client_tls_config(identity, trusted)?)
        .map_err(|_| protocol_error("client TLS config unexpectedly shared"))?;
    tls.alpn_protocols = vec![FILE_TRANSFER_ALPN.to_vec()];
    let crypto = QuicClientConfig::try_from(tls)
        .map_err(|err| TransferError::QuicConfig(err.to_string()))?;
    Ok(quinn::ClientConfig::new(Arc::new(crypto)))
}

/// QUIC sender that serves files from a catalog over Stream 1..N workers.
pub struct FileTransferServer {
    endpoint: quinn::Endpoint,
    catalog: Arc<HashMap<String, PathBuf>>,
}

impl FileTransferServer {
    /// Binds a pinned-TLS QUIC endpoint serving `transfer_id -> source path`.
    pub fn bind(
        identity: &DeviceIdentity,
        trusted: Arc<dyn TrustedDeviceStore>,
        bind_addr: SocketAddr,
        catalog: HashMap<String, PathBuf>,
    ) -> Result<Self, TransferError> {
        let server_config = server_quic_config(identity, trusted)?;
        let endpoint = quinn::Endpoint::server(server_config, bind_addr)?;
        Ok(Self {
            endpoint,
            catalog: Arc::new(catalog),
        })
    }

    /// Actual bound local address.
    pub fn local_addr(&self) -> Result<SocketAddr, TransferError> {
        Ok(self.endpoint.local_addr()?)
    }

    /// Accepts the next trusted receiver connection. The caller can rebuild the
    /// file catalog after the peer connects and then invoke
    /// [`AcceptedTransfer::serve_with_catalog`].
    pub async fn accept(&self) -> Result<AcceptedTransfer, TransferError> {
        let incoming = self
            .endpoint
            .accept()
            .await
            .ok_or_else(|| protocol_error("QUIC endpoint closed"))?;
        let connection = incoming.await?;
        Ok(AcceptedTransfer { connection })
    }

    /// Accepts the next trusted receiver and serves chunk requests until it
    /// disconnects (gracefully or because of a simulated network drop).
    pub async fn serve_one(&self) -> Result<ServeOutcome, TransferError> {
        let accepted = self.accept().await?;
        accepted
            .serve_with_catalog_arc(Arc::clone(&self.catalog))
            .await
    }
}

/// A mutually-authenticated receiver connection awaiting a catalog snapshot.
pub struct AcceptedTransfer {
    connection: quinn::Connection,
}

impl AcceptedTransfer {
    /// Serves the accepted receiver using a freshly built file catalog.
    pub async fn serve_with_catalog(
        self,
        catalog: HashMap<String, PathBuf>,
    ) -> Result<ServeOutcome, TransferError> {
        self.serve_with_catalog_arc(Arc::new(catalog)).await
    }

    async fn serve_with_catalog_arc(
        self,
        catalog: Arc<HashMap<String, PathBuf>>,
    ) -> Result<ServeOutcome, TransferError> {
        serve_connection(self.connection, catalog).await
    }
}

struct ServeStats {
    requests_served: u64,
    bytes_sent: u64,
}

async fn serve_connection(
    connection: quinn::Connection,
    catalog: Arc<HashMap<String, PathBuf>>,
) -> Result<ServeOutcome, TransferError> {
    let (mut control_send, mut control_recv) = connection.accept_bi().await?;
    let request: FileRequest = read_msg(&mut control_recv)
        .await?
        .ok_or_else(|| protocol_error("missing FileRequest on control stream"))?;

    let source_path = catalog
        .get(&request.transfer_id)
        .cloned()
        .ok_or_else(|| TransferError::FileNotFound(request.transfer_id.clone()))?;
    let metadata = fs::metadata(&source_path)?;
    if !metadata.is_file() {
        return Err(protocol_error(format!(
            "catalog entry is not a regular file: {}",
            source_path.display()
        )));
    }
    let total_size = metadata.len();
    let file_hash = hash_file(&source_path)?;

    let candidate_matches = request.candidate_hash.as_deref() == Some(file_hash.as_str());
    let resume_aligned = request.resume_offset % FILE_CHUNK_SIZE == 0;
    let resume_offset = if candidate_matches && resume_aligned && request.resume_offset <= total_size {
        request.resume_offset
    } else {
        0
    };

    let offer = FileOffer {
        transfer_id: request.transfer_id.clone(),
        total_size,
        chunk_size: FILE_CHUNK_SIZE,
        file_hash,
        resume_offset,
    };
    write_msg(&mut control_send, &offer).await?;
    let _ = control_send.finish();

    let stats = Arc::new(Mutex::new(ServeStats {
        requests_served: 0,
        bytes_sent: 0,
    }));
    let mut tasks: JoinSet<Result<(), TransferError>> = JoinSet::new();

    loop {
        match connection.accept_bi().await {
            Ok((send, recv)) => {
                let source_path = source_path.clone();
                let transfer_id = request.transfer_id.clone();
                let stats = Arc::clone(&stats);
                tasks.spawn(async move {
                    serve_chunk_stream(send, recv, source_path, transfer_id, total_size, stats).await
                });
            }
            Err(_) => break,
        }
    }

    let mut first_error: Option<TransferError> = None;
    while let Some(result) = tasks.join_next().await {
        match result {
            Ok(Ok(())) => {}
            Ok(Err(err)) => {
                if first_error.is_none() {
                    first_error = Some(err);
                }
            }
            Err(join_err) if join_err.is_cancelled() => {}
            Err(join_err) => {
                if first_error.is_none() {
                    first_error = Some(TransferError::Worker(join_err.to_string()));
                }
            }
        }
    }
    if let Some(err) = first_error {
        return Err(err);
    }

    let stats = stats.lock().await;
    Ok(ServeOutcome {
        transfer_id: request.transfer_id,
        total_size,
        resume_offset,
        requests_served: stats.requests_served,
        bytes_sent: stats.bytes_sent,
        completed: resume_offset + stats.bytes_sent >= total_size,
    })
}

async fn serve_chunk_stream(
    mut send: quinn::SendStream,
    mut recv: quinn::RecvStream,
    source_path: PathBuf,
    transfer_id: String,
    total_size: u64,
    stats: Arc<Mutex<ServeStats>>,
) -> Result<(), TransferError> {
    let mut file = File::open(&source_path)?;
    loop {
        let request: ChunkRequest = match read_msg(&mut recv).await {
            Ok(Some(request)) => request,
            // Clean EOF or peer disconnected mid-transfer: normal end of stream.
            Ok(None) | Err(_) => break,
        };
        if request.transfer_id != transfer_id {
            return Err(protocol_error("chunk request transfer_id mismatch"));
        }
        let offset = request
            .chunk_index
            .checked_mul(FILE_CHUNK_SIZE)
            .ok_or_else(|| protocol_error("chunk index overflow"))?;
        if offset >= total_size {
            return Err(protocol_error(format!(
                "chunk index {} out of range",
                request.chunk_index
            )));
        }
        let len = (total_size - offset).min(FILE_CHUNK_SIZE) as usize;
        file.seek(SeekFrom::Start(offset))?;
        let mut data = vec![0u8; len];
        file.read_exact(&mut data)?;
        let checksum = blake3::hash(&data).to_hex().to_string();
        let header = ChunkPayload {
            transfer_id: transfer_id.clone(),
            chunk_index: request.chunk_index,
            offset,
            checksum,
            data_len: u32::try_from(data.len())
                .map_err(|_| protocol_error("chunk length exceeds u32"))?,
        };
        if write_msg(&mut send, &header).await.is_err() {
            // Receiver went away (e.g. interrupted at 50%); stop quietly.
            break;
        }
        if send.write_all(&data).await.is_err() {
            break;
        }
        let mut guard = stats.lock().await;
        guard.requests_served += 1;
        guard.bytes_sent += len as u64;
    }
    let _ = send.finish();
    Ok(())
}

fn hash_file(path: &Path) -> Result<String, TransferError> {
    let mut file = File::open(path)?;
    let mut hasher = blake3::Hasher::new();
    let mut buffer = vec![0u8; 256 * 1024];
    loop {
        let read = file.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
    }
    Ok(hasher.finalize().to_hex().to_string())
}

fn sibling_with_suffix(path: &Path, suffix: &str) -> PathBuf {
    let mut os = path.as_os_str().to_os_string();
    os.push(suffix);
    PathBuf::from(os)
}

fn load_partial_meta(meta_path: &Path, part_path: &Path) -> Option<PartialMeta> {
    let bytes = fs::read(meta_path).ok()?;
    let meta: PartialMeta = serde_json::from_slice(&bytes).ok()?;
    if meta.version != META_FORMAT_VERSION {
        return None;
    }
    let len = fs::metadata(part_path).ok()?.len();
    if len < meta.confirmed_offset {
        return None;
    }
    Some(meta)
}

struct DownloadState {
    file: File,
    meta_path: PathBuf,
    file_hash: String,
    total_size: u64,
    chunk_count: u64,
    confirmed_offset: u64,
    next_contiguous_chunk: u64,
    received: BTreeSet<u64>,
    next_chunk_index: u64,
    session_chunks: u64,
    session_bytes: u64,
    cancelled: bool,
    observer: Option<TransferObserver>,
}

impl DownloadState {
    fn persist_meta(&self) -> Result<(), TransferError> {
        let meta = PartialMeta {
            version: META_FORMAT_VERSION,
            file_hash: self.file_hash.clone(),
            confirmed_offset: self.confirmed_offset,
        };
        atomic_fs::atomic_write(&self.meta_path, &serde_json::to_vec(&meta)?)?;
        Ok(())
    }

    /// Writes a verified chunk and advances the contiguous confirmed offset.
    /// Returns `Ok(false)` when the session was already cancelled.
    fn apply_chunk(&mut self, payload: ChunkData) -> Result<bool, TransferError> {
        if self.cancelled {
            return Ok(false);
        }
        let index = payload.chunk_index;
        if index >= self.chunk_count {
            return Err(protocol_error(format!("chunk index {index} out of range")));
        }
        let expected_offset = index * FILE_CHUNK_SIZE;
        if payload.offset != expected_offset {
            return Err(protocol_error(format!(
                "chunk {index} offset {} does not match expected {expected_offset}",
                payload.offset
            )));
        }
        let expected_len =
            (self.total_size - expected_offset).min(FILE_CHUNK_SIZE) as usize;
        if payload.data.len() != expected_len {
            return Err(protocol_error(format!(
                "chunk {index} has {} bytes, expected {expected_len}",
                payload.data.len()
            )));
        }
        let actual_checksum = blake3::hash(&payload.data).to_hex().to_string();
        if actual_checksum != payload.checksum {
            return Err(TransferError::ChecksumMismatch {
                chunk_index: Some(index),
                expected: payload.checksum,
                actual: actual_checksum,
            });
        }
        if self.received.contains(&index) {
            return Ok(true);
        }

        self.file.seek(SeekFrom::Start(expected_offset))?;
        self.file.write_all(&payload.data)?;
        self.received.insert(index);
        self.session_chunks += 1;
        self.session_bytes += payload.data.len() as u64;

        while self.received.remove(&self.next_contiguous_chunk) {
            let start = self.next_contiguous_chunk * FILE_CHUNK_SIZE;
            self.confirmed_offset = (start + FILE_CHUNK_SIZE).min(self.total_size);
            self.next_contiguous_chunk += 1;
            // Persist confirmed bytes before recording the new offset so a
            // crash can only cause re-transfer, never trust unwritten data.
            // Observer runs after every contiguous chunk boundary so pause
            // points are deterministic even with out-of-order parallel chunks.
            self.file.sync_data()?;
            self.persist_meta()?;
            if let Some(observer) = &self.observer {
                if !observer(self.confirmed_offset, self.total_size) {
                    self.cancelled = true;
                    return Err(TransferError::Interrupted {
                        confirmed_offset: self.confirmed_offset,
                        total_size: self.total_size,
                    });
                }
            }
        }
        Ok(true)
    }
}

async fn run_download_worker(
    connection: quinn::Connection,
    transfer_id: String,
    state: Arc<Mutex<DownloadState>>,
) -> Result<(), TransferError> {
    let (mut send, mut recv) = connection.open_bi().await?;
    loop {
        let next_index = {
            let mut guard = state.lock().await;
            if guard.cancelled || guard.next_chunk_index >= guard.chunk_count {
                None
            } else {
                let index = guard.next_chunk_index;
                guard.next_chunk_index += 1;
                Some(index)
            }
        };
        let Some(chunk_index) = next_index else {
            break;
        };
        write_msg(
            &mut send,
            &ChunkRequest {
                transfer_id: transfer_id.clone(),
                chunk_index,
            },
        )
        .await?;
        let header: ChunkPayload = read_msg(&mut recv)
            .await?
            .ok_or_else(|| protocol_error("sender closed chunk stream before replying"))?;
        if header.transfer_id != transfer_id
            || header.chunk_index != chunk_index
            || header.offset != chunk_index * FILE_CHUNK_SIZE
        {
            return Err(protocol_error(format!(
                "unexpected chunk response for index {chunk_index}"
            )));
        }
        if header.data_len as u64 > FILE_CHUNK_SIZE {
            return Err(protocol_error(format!(
                "chunk header declares oversized payload {}",
                header.data_len
            )));
        }
        let mut data = vec![0u8; header.data_len as usize];
        recv.read_exact(&mut data).await?;
        let actual_checksum = blake3::hash(&data).to_hex().to_string();
        if actual_checksum != header.checksum {
            return Err(TransferError::ChecksumMismatch {
                chunk_index: Some(chunk_index),
                expected: header.checksum,
                actual: actual_checksum,
            });
        }
        let payload = ChunkData {
            chunk_index,
            offset: header.offset,
            checksum: header.checksum,
            data,
        };
        let mut guard = state.lock().await;
        if !guard.apply_chunk(payload)? {
            break;
        }
    }
    let _ = send.finish();
    Ok(())
}

fn finalize_partial(part_path: &Path, dest_path: &Path, meta_path: &Path) -> Result<(), TransferError> {
    if let Some(parent) = dest_path.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent)?;
        }
    }
    let bak_path = sibling_with_suffix(dest_path, BACKUP_SUFFIX);
    if dest_path.exists() {
        if bak_path.exists() {
            fs::remove_file(&bak_path)?;
        }
        fs::rename(dest_path, &bak_path)?;
        if let Err(err) = fs::rename(part_path, dest_path) {
            // Restore the previous library file if the final rename failed.
            let _ = fs::rename(&bak_path, dest_path);
            return Err(err.into());
        }
    } else {
        fs::rename(part_path, dest_path)?;
    }
    let _ = fs::remove_file(meta_path);
    let _ = fs::remove_file(sibling_with_suffix(meta_path, BACKUP_SUFFIX));
    Ok(())
}

/// Downloads `request.transfer_id` from a trusted peer into `request.dest_path`,
/// resuming from `<dest>.part.meta` when possible.
pub async fn download_file(
    identity: &DeviceIdentity,
    trusted: Arc<dyn TrustedDeviceStore>,
    peer_addr: SocketAddr,
    request: DownloadRequest,
    options: DownloadOptions,
) -> Result<DownloadOutcome, TransferError> {
    if request.transfer_id.trim().is_empty() {
        return Err(protocol_error("transfer_id must not be empty"));
    }
    let dest_path = request.dest_path;
    if let Some(parent) = dest_path.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent)?;
        }
    }
    let part_path = sibling_with_suffix(&dest_path, PARTIAL_TMP_SUFFIX);
    let meta_path = sibling_with_suffix(&dest_path, PARTIAL_META_SUFFIX);

    let partial = load_partial_meta(&meta_path, &part_path);
    let (candidate_offset, candidate_hash) = match &partial {
        Some(meta) => (meta.confirmed_offset, Some(meta.file_hash.clone())),
        None => (0, None),
    };

    let bind_addr: SocketAddr = if peer_addr.is_ipv4() {
        SocketAddr::from((Ipv4Addr::UNSPECIFIED, 0))
    } else {
        SocketAddr::from((Ipv6Addr::UNSPECIFIED, 0))
    };
    let mut endpoint = quinn::Endpoint::client(bind_addr)?;
    endpoint.set_default_client_config(client_quic_config(identity, trusted)?);
    let connection = endpoint.connect(peer_addr, FILE_TRANSFER_SERVER_NAME)?.await?;

    let result = run_download(&connection, &request.transfer_id, &dest_path, &part_path, &meta_path, candidate_offset, candidate_hash, request.expected_hash.as_deref(), options).await;
    connection.close(0u32.into(), b"download finished");
    result
}

#[allow(clippy::too_many_arguments)]
async fn run_download(
    connection: &quinn::Connection,
    transfer_id: &str,
    dest_path: &Path,
    part_path: &Path,
    meta_path: &Path,
    candidate_offset: u64,
    candidate_hash: Option<String>,
    expected_hash: Option<&str>,
    options: DownloadOptions,
) -> Result<DownloadOutcome, TransferError> {
    let (mut control_send, mut control_recv) = connection.open_bi().await?;
    write_msg(
        &mut control_send,
        &FileRequest {
            transfer_id: transfer_id.to_string(),
            resume_offset: candidate_offset,
            candidate_hash,
        },
    )
    .await?;
    let _ = control_send.finish();
    let offer: FileOffer = read_msg(&mut control_recv)
        .await?
        .ok_or_else(|| protocol_error("sender closed control stream without an offer"))?;
    if offer.transfer_id != transfer_id {
        return Err(protocol_error("offer transfer_id mismatch"));
    }
    if offer.chunk_size != FILE_CHUNK_SIZE {
        return Err(protocol_error(format!(
            "unexpected chunk size {}",
            offer.chunk_size
        )));
    }
    if let Some(expected) = expected_hash {
        if !expected.eq_ignore_ascii_case(&offer.file_hash) {
            return Err(TransferError::ChecksumMismatch {
                chunk_index: None,
                expected: expected.to_string(),
                actual: offer.file_hash,
            });
        }
    }
    let resume_offset = offer.resume_offset;
    if resume_offset > offer.total_size || resume_offset % FILE_CHUNK_SIZE != 0 {
        return Err(protocol_error(format!(
            "sender offered invalid resume offset {resume_offset} for size {}",
            offer.total_size
        )));
    }

    let file = OpenOptions::new()
        .create(true)
        .read(true)
        .write(true)
        .open(part_path)?;
    file.set_len(resume_offset)?;

    let chunk_count = if offer.total_size == 0 {
        0
    } else {
        (offer.total_size + FILE_CHUNK_SIZE - 1) / FILE_CHUNK_SIZE
    };
    let start_index = resume_offset / FILE_CHUNK_SIZE;
    let meta = PartialMeta {
        version: META_FORMAT_VERSION,
        file_hash: offer.file_hash.clone(),
        confirmed_offset: resume_offset,
    };
    atomic_fs::atomic_write(meta_path, &serde_json::to_vec(&meta)?)?;

    let state = Arc::new(Mutex::new(DownloadState {
        file,
        meta_path: meta_path.to_path_buf(),
        file_hash: offer.file_hash.clone(),
        total_size: offer.total_size,
        chunk_count,
        confirmed_offset: resume_offset,
        next_contiguous_chunk: start_index,
        received: BTreeSet::new(),
        next_chunk_index: start_index,
        session_chunks: 0,
        session_bytes: 0,
        cancelled: false,
        observer: options.observer,
    }));

    let remaining_chunks = chunk_count.saturating_sub(start_index);
    let requested_streams = options.max_streams.unwrap_or(DEFAULT_MAX_STREAMS);
    let worker_count = requested_streams
        .clamp(1, MAX_STREAMS_LIMIT)
        .min(remaining_chunks.max(1) as usize);

    let mut tasks: JoinSet<Result<(), TransferError>> = JoinSet::new();
    for _ in 0..worker_count {
        tasks.spawn(run_download_worker(
            connection.clone(),
            transfer_id.to_string(),
            Arc::clone(&state),
        ));
    }

    let mut first_error: Option<TransferError> = None;
    while let Some(result) = tasks.join_next().await {
        match result {
            Ok(Ok(())) => {}
            Ok(Err(err)) => {
                if first_error.is_none() {
                    first_error = Some(err);
                }
                state.lock().await.cancelled = true;
                tasks.abort_all();
            }
            Err(join_err) if join_err.is_cancelled() => {}
            Err(join_err) => {
                if first_error.is_none() {
                    first_error = Some(TransferError::Worker(join_err.to_string()));
                }
                state.lock().await.cancelled = true;
                tasks.abort_all();
            }
        }
    }
    if let Some(err) = first_error {
        return Err(err);
    }

    let guard = state.lock().await;
    if guard.confirmed_offset != offer.total_size {
        return Err(protocol_error(format!(
            "download ended at {}/{} bytes",
            guard.confirmed_offset, offer.total_size
        )));
    }
    guard.file.sync_all()?;
    let outcome = DownloadOutcome {
        transfer_id: transfer_id.to_string(),
        dest_path: dest_path.to_path_buf(),
        total_size: offer.total_size,
        resumed_from: resume_offset,
        chunks_received_this_session: guard.session_chunks,
        bytes_received_this_session: guard.session_bytes,
        file_hash: offer.file_hash.clone(),
    };
    drop(guard);

    let verified_hash = hash_file(part_path)?;
    if verified_hash != offer.file_hash {
        return Err(TransferError::ChecksumMismatch {
            chunk_index: None,
            expected: offer.file_hash,
            actual: verified_hash,
        });
    }
    finalize_partial(part_path, dest_path, meta_path)?;
    Ok(outcome)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::security::{MemoryTrustedDeviceStore, TrustedDeviceRecord};
    use std::time::Duration;
    use tokio::time::timeout;

    const MB: u64 = 1024 * 1024;
    const FILE_SIZE: u64 = 60 * MB;
    const HALF_SIZE: u64 = FILE_SIZE / 2;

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

    fn write_test_pdf(path: &Path, size: u64) {
        let mut file = File::create(path).expect("create source file");
        let chunk_len = FILE_CHUNK_SIZE as usize;
        let mut chunk = vec![0u8; chunk_len];
        let mut written = 0u64;
        let mut index = 0u64;
        while written < size {
            let len = ((size - written) as usize).min(chunk_len);
            for (i, byte) in chunk[..len].iter_mut().enumerate() {
                // Distinct per-chunk content so resume/order corruption is detectable.
                *byte = ((i as u64).wrapping_mul(31) ^ (index.wrapping_mul(131)) ^ 0x5A) as u8;
            }
            file.write_all(&chunk[..len]).expect("write chunk");
            written += len as u64;
            index += 1;
        }
        file.sync_all().expect("sync source");
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn resumes_60mb_pdf_from_50_percent_after_network_drop_and_matches_hash() {
        let temp = tempfile::tempdir().expect("tempdir");
        let source_path = temp.path().join("source").join("big-book.pdf");
        fs::create_dir_all(source_path.parent().unwrap()).expect("source dir");
        write_test_pdf(&source_path, FILE_SIZE);
        let source_hash = hash_file(&source_path).expect("source hash");
        assert_eq!(fs::metadata(&source_path).unwrap().len(), FILE_SIZE);

        let server_identity = DeviceIdentity::generate().expect("server identity");
        let client_identity = DeviceIdentity::generate().expect("client identity");
        let server_store = store_trusting(&[trusted_record(
            "receiver-node",
            "接收端",
            client_identity.cert_fp(),
        )]);
        let client_store = store_trusting(&[trusted_record(
            "sender-node",
            "发送端",
            server_identity.cert_fp(),
        )]);

        let mut catalog = HashMap::new();
        catalog.insert("book-42".to_string(), source_path.clone());
        let server = Arc::new(
            FileTransferServer::bind(
                &server_identity,
                server_store,
                SocketAddr::from((Ipv4Addr::LOCALHOST, 0)),
                catalog,
            )
            .expect("bind file server"),
        );
        let addr = server.local_addr().expect("local addr");

        let dest_path = temp.path().join("library").join("big-book.pdf");
        let part_path = sibling_with_suffix(&dest_path, PARTIAL_TMP_SUFFIX);
        let meta_path = sibling_with_suffix(&dest_path, PARTIAL_META_SUFFIX);

        // ---- Attempt 1: abort abruptly when confirmed progress reaches 50%. ----
        let observe_half: TransferObserver = Arc::new(move |confirmed, total| {
            assert_eq!(total, FILE_SIZE);
            confirmed < HALF_SIZE
        });
        let server_task1 = {
            let server = Arc::clone(&server);
            tokio::spawn(async move { server.serve_one().await })
        };
        let first = timeout(
            Duration::from_secs(30),
            download_file(
                &client_identity,
                Arc::clone(&client_store),
                addr,
                DownloadRequest {
                    transfer_id: "book-42".to_string(),
                    dest_path: dest_path.clone(),
                    expected_hash: Some(source_hash.clone()),
                },
                DownloadOptions {
                    max_streams: Some(4),
                    observer: Some(observe_half),
                },
            ),
        )
        .await
        .expect("first attempt timed out")
        .expect_err("first attempt must be interrupted at 50%");
        match first {
            TransferError::Interrupted {
                confirmed_offset,
                total_size,
            } => {
                assert_eq!(confirmed_offset, HALF_SIZE);
                assert_eq!(total_size, FILE_SIZE);
            }
            other => panic!("expected Interrupted, got {other:?}"),
        }
        let first_serve = timeout(Duration::from_secs(10), server_task1)
            .await
            .expect("server task1 timed out")
            .expect("server task1 join")
            .expect("server serve 1");
        assert!(!first_serve.completed);
        assert!(first_serve.resume_offset == 0);
        assert!(first_serve.bytes_sent >= HALF_SIZE);

        // Partial files survive the connection drop and record 50% confirmed.
        assert!(!dest_path.exists(), "dest must not exist before verification");
        assert!(part_path.exists(), "partial temp file must be preserved");
        assert!(meta_path.exists(), "partial metadata must be preserved");
        let saved_meta = load_partial_meta(&meta_path, &part_path).expect("partial meta");
        assert_eq!(saved_meta.confirmed_offset, HALF_SIZE);
        assert_eq!(saved_meta.file_hash, source_hash);

        // ---- Attempt 2: resume from the recorded 50% offset. ----
        let server_task2 = {
            let server = Arc::clone(&server);
            tokio::spawn(async move { server.serve_one().await })
        };
        let second = timeout(
            Duration::from_secs(30),
            download_file(
                &client_identity,
                Arc::clone(&client_store),
                addr,
                DownloadRequest {
                    transfer_id: "book-42".to_string(),
                    dest_path: dest_path.clone(),
                    expected_hash: Some(source_hash.clone()),
                },
                DownloadOptions {
                    max_streams: Some(4),
                    observer: None,
                },
            ),
        )
        .await
        .expect("second attempt timed out")
        .expect("resume download succeeds");
        let second_serve = timeout(Duration::from_secs(10), server_task2)
            .await
            .expect("server task2 timed out")
            .expect("server task2 join")
            .expect("server serve 2");

        assert_eq!(second.resumed_from, HALF_SIZE);
        assert_eq!(second_serve.resume_offset, HALF_SIZE);
        assert_eq!(second.bytes_received_this_session, HALF_SIZE);
        assert_eq!(second.chunks_received_this_session, 15);
        assert_eq!(second_serve.bytes_sent, HALF_SIZE);
        assert_eq!(second_serve.requests_served, 15);
        assert!(second_serve.completed);

        // Final library file is atomically in place, hash-identical, no leftovers.
        assert!(dest_path.exists());
        assert!(!part_path.exists());
        assert!(!meta_path.exists());
        let final_hash = hash_file(&dest_path).expect("final hash");
        assert_eq!(final_hash, source_hash);
        assert_eq!(second.file_hash, source_hash);
        assert_eq!(fs::metadata(&dest_path).unwrap().len(), FILE_SIZE);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn concurrent_streams_transfer_whole_file_and_keep_previous_backup() {
        let temp = tempfile::tempdir().expect("tempdir");
        let source_path = temp.path().join("source.pdf");
        let small_size = FILE_CHUNK_SIZE * 5 + 12_345;
        write_test_pdf(&source_path, small_size);
        let source_hash = hash_file(&source_path).expect("source hash");

        let server_identity = DeviceIdentity::generate().expect("server identity");
        let client_identity = DeviceIdentity::generate().expect("client identity");
        let server_store = store_trusting(&[trusted_record(
            "receiver",
            "接收端",
            client_identity.cert_fp(),
        )]);
        let client_store = store_trusting(&[trusted_record(
            "sender",
            "发送端",
            server_identity.cert_fp(),
        )]);
        let mut catalog = HashMap::new();
        catalog.insert("small-book".to_string(), source_path);
        let server = Arc::new(
            FileTransferServer::bind(
                &server_identity,
                server_store,
                SocketAddr::from((Ipv4Addr::LOCALHOST, 0)),
                catalog,
            )
            .expect("bind"),
        );
        let addr = server.local_addr().expect("addr");

        let dest_path = temp.path().join("lib").join("small.pdf");
        fs::create_dir_all(dest_path.parent().unwrap()).unwrap();
        fs::write(&dest_path, b"old-version").unwrap();

        let server_task = {
            let server = Arc::clone(&server);
            tokio::spawn(async move { server.serve_one().await })
        };
        let outcome = timeout(
            Duration::from_secs(30),
            download_file(
                &client_identity,
                client_store,
                addr,
                DownloadRequest {
                    transfer_id: "small-book".to_string(),
                    dest_path: dest_path.clone(),
                    expected_hash: None,
                },
                DownloadOptions {
                    max_streams: Some(8),
                    observer: None,
                },
            ),
        )
        .await
        .expect("timed out")
        .expect("download ok");
        let serve = timeout(Duration::from_secs(10), server_task)
            .await
            .expect("server timeout")
            .expect("join")
            .expect("serve");
        assert!(serve.completed);
        assert_eq!(serve.bytes_sent, small_size);
        assert_eq!(outcome.resumed_from, 0);
        assert_eq!(outcome.bytes_received_this_session, small_size);
        assert_eq!(outcome.chunks_received_this_session, 6);
        assert_eq!(hash_file(&dest_path).unwrap(), source_hash);
        let backup = sibling_with_suffix(&dest_path, BACKUP_SUFFIX);
        assert_eq!(fs::read(backup).unwrap(), b"old-version");
    }
}
