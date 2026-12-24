//! UDP broadcast fallback discovery and QR pairing payload parsing.
//!
//! Some routers or guest Wi-Fi networks drop mDNS multicast traffic. Each VPLib
//! node therefore also sends a lightweight MessagePack heartbeat datagram to
//! UDP port [`UDP_DISCOVERY_PORT`] (47890). Receivers answer with a unicast
//! reply so two nodes can establish peer info within two seconds even when
//! mDNS is completely unavailable.
//!
//! Pairing QR codes carry `IP:Port + certFp + pairCode` and can be parsed
//! without any external QR dependency once the scanned text is supplied.

use std::collections::HashMap;
use std::io::ErrorKind;
use std::net::{IpAddr, SocketAddr, UdpSocket};
use std::str::FromStr;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::discovery::DeviceAnnouncement;

/// Fixed UDP port used for LAN broadcast heartbeat probes.
pub const UDP_DISCOVERY_PORT: u16 = 47890;

/// Default interval between repeated broadcast probes while discovering.
pub const DEFAULT_PROBE_INTERVAL: Duration = Duration::from_millis(400);

const HEARTBEAT_MAGIC: &str = "VPLIB-UDP";
const HEARTBEAT_VERSION: u8 = 1;
const MAX_DATAGRAM_SIZE: usize = 2048;

/// Errors returned by UDP fallback discovery or QR pairing parsing.
#[derive(Debug, Error)]
pub enum UdpFallbackError {
    /// Underlying socket I/O error.
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),

    /// A datagram could not be encoded or decoded as a heartbeat.
    #[error("invalid UDP heartbeat packet: {0}")]
    InvalidPacket(String),

    /// A QR pairing payload is malformed.
    #[error("invalid pairing QR payload: {0}")]
    InvalidQr(String),

    /// The local device announcement is invalid.
    #[error("invalid device announcement: {0}")]
    InvalidAnnouncement(String),
}

/// Configuration for [`UdpFallbackDiscovery`].
#[derive(Debug, Clone)]
pub struct UdpFallbackConfig {
    /// Local socket bind address. Defaults to `0.0.0.0:47890`.
    pub bind_addr: SocketAddr,
    /// Destinations receiving discovery heartbeats. Defaults to the limited
    /// broadcast address `255.255.255.255:47890`.
    pub broadcast_targets: Vec<SocketAddr>,
    /// Interval between probes while [`UdpFallbackDiscovery::discover`] or
    /// [`UdpFallbackDiscovery::discover_once`] is running.
    pub probe_interval: Duration,
    /// Whether incoming request heartbeats are answered with a unicast reply.
    pub reply_to_requests: bool,
}

impl Default for UdpFallbackConfig {
    fn default() -> Self {
        let port = UDP_DISCOVERY_PORT;
        Self {
            bind_addr: SocketAddr::from(([0, 0, 0, 0], port)),
            broadcast_targets: vec![SocketAddr::from(([255, 255, 255, 255], port))],
            probe_interval: DEFAULT_PROBE_INTERVAL,
            reply_to_requests: true,
        }
    }
}

/// Peer node discovered through the UDP fallback channel.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UdpPeerInfo {
    /// Stable device identifier.
    pub device_id: String,
    /// User-facing device name.
    pub device_name: String,
    /// Platform/device type label.
    pub device_type: String,
    /// IP address from which the heartbeat originated.
    pub ip_address: String,
    /// QUIC control port advertised by the peer.
    pub port: u16,
    /// Self-signed certificate fingerprint.
    pub cert_fp: String,
}

impl UdpPeerInfo {
    /// Returns a `SocketAddr` for the peer's QUIC control port.
    pub fn socket_addr(&self) -> Option<SocketAddr> {
        let ip = IpAddr::from_str(&self.ip_address).ok()?;
        Some(SocketAddr::new(ip, self.port))
    }
}

/// Parsed QR pairing payload: `IP:Port + certFp + pairCode`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PairingQrPayload {
    /// Peer IP address (IPv4 or IPv6 string form).
    pub ip_address: String,
    /// Peer QUIC control port.
    pub port: u16,
    /// Certificate SHA-256 fingerprint used for TLS pinning.
    pub cert_fp: String,
    /// Short one-time pairing code shown on the other device.
    pub pair_code: String,
}

impl PairingQrPayload {
    /// Creates and validates a pairing payload.
    pub fn new(
        ip_address: impl Into<String>,
        port: u16,
        cert_fp: impl Into<String>,
        pair_code: impl Into<String>,
    ) -> Result<Self, UdpFallbackError> {
        let payload = Self {
            ip_address: ip_address.into(),
            port,
            cert_fp: cert_fp.into(),
            pair_code: pair_code.into(),
        };
        payload.validate()?;
        Ok(payload)
    }

    /// Validates IP, port, fingerprint and pairing code.
    pub fn validate(&self) -> Result<(), UdpFallbackError> {
        let ip = self.ip_address.trim();
        if IpAddr::from_str(ip).is_err() {
            return Err(UdpFallbackError::InvalidQr(format!(
                "invalid IP address: {}",
                self.ip_address
            )));
        }
        if self.port == 0 {
            return Err(UdpFallbackError::InvalidQr(
                "port must be non-zero".to_string(),
            ));
        }
        if self.cert_fp.trim().is_empty() {
            return Err(UdpFallbackError::InvalidQr(
                "certFp must not be empty".to_string(),
            ));
        }
        if self.pair_code.trim().is_empty() {
            return Err(UdpFallbackError::InvalidQr(
                "pairCode must not be empty".to_string(),
            ));
        }
        Ok(())
    }

    /// Returns the peer QUIC control endpoint.
    pub fn socket_addr(&self) -> Result<SocketAddr, UdpFallbackError> {
        self.validate()?;
        let ip = IpAddr::from_str(self.ip_address.trim()).map_err(|_| {
            UdpFallbackError::InvalidQr(format!("invalid IP address: {}", self.ip_address))
        })?;
        Ok(SocketAddr::new(ip, self.port))
    }

    /// Serializes to the canonical QR payload URI:
    /// `vplib://pair?ip=<ip>&port=<port>&certFp=<fp>&pairCode=<code>`.
    pub fn to_qr_string(&self) -> String {
        format!(
            "vplib://pair?ip={}&port={}&certFp={}&pairCode={}",
            self.ip_address.trim(),
            self.port,
            self.cert_fp.trim(),
            self.pair_code.trim()
        )
    }
}

/// Parses a scanned QR pairing string.
///
/// Accepted formats:
/// - `vplib://pair?ip=192.168.1.20&port=47890&certFp=abc&pairCode=123456`
/// - `vplib://192.168.1.20:47890?certFp=abc&pairCode=123456`
/// - `192.168.1.20:47890|certFp|pairCode` (also `;` or whitespace separated)
///
/// Query keys are matched case-insensitively; `certFp`/`cert_fp`/`fp` and
/// `pairCode`/`pair_code`/`code` are accepted aliases.
pub fn parse_pairing_qr(input: &str) -> Result<PairingQrPayload, UdpFallbackError> {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return Err(UdpFallbackError::InvalidQr(
            "payload must not be empty".to_string(),
        ));
    }

    if let Some(rest) = trimmed
        .strip_prefix("vplib://")
        .or_else(|| trimmed.strip_prefix("VPLIB://"))
    {
        let (authority, query) = match rest.split_once('?') {
            Some((authority, query)) => (authority, Some(query)),
            None => (rest, None),
        };
        let authority = authority.trim().trim_end_matches('/');
        let query = query.ok_or_else(|| {
            UdpFallbackError::InvalidQr("missing query parameters".to_string())
        })?;
        let mut params = parse_query(query)?;
        let authority_is_pair = authority.eq_ignore_ascii_case("pair")
            || authority.eq_ignore_ascii_case("pair/");
        if !authority_is_pair && !authority.is_empty() {
            // Format: vplib://IP:Port?certFp=...&pairCode=...
            let (ip, port) = parse_host_port(authority)?;
            params.entry("ip".to_string()).or_insert(ip);
            params.entry("port".to_string()).or_insert(port.to_string());
        }
        let ip = take_param(&mut params, &["ip", "host", "address"])
            .ok_or_else(|| UdpFallbackError::InvalidQr("missing ip".to_string()))?;
        let port_raw = take_param(&mut params, &["port"])
            .ok_or_else(|| UdpFallbackError::InvalidQr("missing port".to_string()))?;
        let port = parse_port(&port_raw)?;
        let cert_fp = take_param(&mut params, &["certfp", "cert_fp", "fp"])
            .ok_or_else(|| UdpFallbackError::InvalidQr("missing certFp".to_string()))?;
        let pair_code = take_param(&mut params, &["paircode", "pair_code", "code"])
            .ok_or_else(|| UdpFallbackError::InvalidQr("missing pairCode".to_string()))?;
        return PairingQrPayload::new(ip, port, cert_fp, pair_code);
    }

    // Plain delimited payload: IP:Port + certFp + pairCode.
    let tokens: Vec<&str> = trimmed
        .split(|ch: char| matches!(ch, '|' | ';' | ',' | '\n' | '\r' | '\t' | ' '))
        .map(str::trim)
        .filter(|token| !token.is_empty())
        .collect();
    if tokens.len() < 3 {
        return Err(UdpFallbackError::InvalidQr(
            "expected IP:Port, certFp and pairCode".to_string(),
        ));
    }
    let (ip, port) = parse_host_port(tokens[0])?;
    PairingQrPayload::new(ip, port, tokens[1], tokens[2])
}

fn parse_query(query: &str) -> Result<HashMap<String, String>, UdpFallbackError> {
    let mut params = HashMap::new();
    for pair in query.split('&') {
        let pair = pair.trim();
        if pair.is_empty() {
            continue;
        }
        let (key, value) = pair.split_once('=').ok_or_else(|| {
            UdpFallbackError::InvalidQr(format!("malformed query parameter: {pair}"))
        })?;
        let key = key.trim().to_ascii_lowercase();
        let value = value.trim();
        if value.is_empty() {
            return Err(UdpFallbackError::InvalidQr(format!(
                "empty value for query parameter {key}"
            )));
        }
        params.insert(key, value.to_string());
    }
    Ok(params)
}

fn take_param(params: &mut HashMap<String, String>, aliases: &[&str]) -> Option<String> {
    for alias in aliases {
        if let Some(value) = params.remove(*alias) {
            return Some(value);
        }
    }
    None
}

fn parse_port(raw: &str) -> Result<u16, UdpFallbackError> {
    let port = raw
        .trim()
        .parse::<u16>()
        .map_err(|_| UdpFallbackError::InvalidQr(format!("invalid port: {raw}")))?;
    if port == 0 {
        return Err(UdpFallbackError::InvalidQr("port must be non-zero".to_string()));
    }
    Ok(port)
}

/// Parses `IP:Port` or `[IPv6]:Port`.
fn parse_host_port(raw: &str) -> Result<(String, u16), UdpFallbackError> {
    let raw = raw.trim();
    if let Some(rest) = raw.strip_prefix('[') {
        let (ip, after) = rest
            .split_once(']')
            .ok_or_else(|| UdpFallbackError::InvalidQr(format!("invalid IPv6 endpoint: {raw}")))?;
        let port_raw = after.strip_prefix(':').ok_or_else(|| {
            UdpFallbackError::InvalidQr(format!("missing port in endpoint: {raw}"))
        })?;
        let ip = IpAddr::from_str(ip)
            .map_err(|_| UdpFallbackError::InvalidQr(format!("invalid IP address: {ip}")))?;
        let port = parse_port(port_raw)?;
        return Ok((ip.to_string(), port));
    }
    let (ip_raw, port_raw) = raw.rsplit_once(':').ok_or_else(|| {
        UdpFallbackError::InvalidQr(format!("endpoint must be IP:Port: {raw}"))
    })?;
    if ip_raw.contains(':') {
        // Unbracketed IPv6 is ambiguous; require brackets for QR payloads.
        return Err(UdpFallbackError::InvalidQr(format!(
            "IPv6 endpoint must use [IP]:Port: {raw}"
        )));
    }
    let ip = IpAddr::from_str(ip_raw)
        .map_err(|_| UdpFallbackError::InvalidQr(format!("invalid IP address: {ip_raw}")))?;
    let port = parse_port(port_raw)?;
    Ok((ip.to_string(), port))
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct HeartbeatPacket {
    magic: String,
    version: u8,
    device_id: String,
    device_name: String,
    device_type: String,
    port: u16,
    cert_fp: String,
    #[serde(default)]
    is_reply: bool,
}

impl HeartbeatPacket {
    fn from_announcement(announcement: &DeviceAnnouncement, is_reply: bool) -> Self {
        Self {
            magic: HEARTBEAT_MAGIC.to_string(),
            version: HEARTBEAT_VERSION,
            device_id: announcement.device_id.clone(),
            device_name: announcement.device_name.clone(),
            device_type: announcement.device_type.clone(),
            port: announcement.port,
            cert_fp: announcement.cert_fp.clone(),
            is_reply,
        }
    }

    fn validate(&self) -> Result<DeviceAnnouncement, UdpFallbackError> {
        if self.magic != HEARTBEAT_MAGIC {
            return Err(UdpFallbackError::InvalidPacket(format!(
                "unexpected magic {}",
                self.magic
            )));
        }
        if self.version != HEARTBEAT_VERSION {
            return Err(UdpFallbackError::InvalidPacket(format!(
                "unsupported version {}",
                self.version
            )));
        }
        DeviceAnnouncement::new(
            self.device_id.clone(),
            self.device_name.clone(),
            self.device_type.clone(),
            self.port,
            self.cert_fp.clone(),
        )
        .map_err(|err| UdpFallbackError::InvalidPacket(err.to_string()))
    }

    fn encode(&self) -> Result<Vec<u8>, UdpFallbackError> {
        rmp_serde::to_vec(self)
            .map_err(|err| UdpFallbackError::InvalidPacket(err.to_string()))
    }

    fn decode(bytes: &[u8]) -> Result<Self, UdpFallbackError> {
        rmp_serde::from_slice(bytes)
            .map_err(|err| UdpFallbackError::InvalidPacket(err.to_string()))
    }
}

/// UDP broadcast fallback discovery endpoint for one local device.
pub struct UdpFallbackDiscovery {
    socket: UdpSocket,
    local: DeviceAnnouncement,
    config: UdpFallbackConfig,
}

impl UdpFallbackDiscovery {
    /// Binds the local UDP socket and enables broadcast probes.
    pub fn bind(
        local: DeviceAnnouncement,
        config: UdpFallbackConfig,
    ) -> Result<Self, UdpFallbackError> {
        local
            .validate()
            .map_err(|err| UdpFallbackError::InvalidAnnouncement(err.to_string()))?;
        let socket = UdpSocket::bind(config.bind_addr)?;
        socket.set_broadcast(true)?;
        Ok(Self {
            socket,
            local,
            config,
        })
    }

    /// Local announcement advertised in heartbeats.
    pub fn local_announcement(&self) -> &DeviceAnnouncement {
        &self.local
    }

    /// Actual bound local socket address (useful when binding port 0 in tests).
    pub fn local_addr(&self) -> Result<SocketAddr, UdpFallbackError> {
        Ok(self.socket.local_addr()?)
    }

    /// Sends a request heartbeat to every configured broadcast target.
    /// Returns the number of datagrams sent.
    pub fn send_broadcast_probe(&self) -> Result<usize, UdpFallbackError> {
        let payload = HeartbeatPacket::from_announcement(&self.local, false).encode()?;
        let mut sent = 0;
        for target in &self.config.broadcast_targets {
            match self.socket.send_to(&payload, target) {
                Ok(_) => sent += 1,
                Err(err)
                    if matches!(
                        err.kind(),
                        ErrorKind::NetworkUnreachable | ErrorKind::AddrNotAvailable
                    ) =>
                {
                    // A broadcast interface may be temporarily unavailable;
                    // keep trying the remaining targets.
                }
                Err(err) => return Err(err.into()),
            }
        }
        Ok(sent)
    }

    /// Sends a unicast request heartbeat to a specific peer endpoint.
    pub fn send_probe_to(&self, target: SocketAddr) -> Result<usize, UdpFallbackError> {
        let payload = HeartbeatPacket::from_announcement(&self.local, false).encode()?;
        let sent = self.socket.send_to(&payload, target)?;
        Ok(sent)
    }

    /// Waits up to `timeout` for one heartbeat. Incoming request heartbeats are
    /// answered with a unicast reply when [`UdpFallbackConfig::reply_to_requests`]
    /// is enabled. Malformed datagrams and self heartbeats are ignored.
    pub fn process_next_datagram(
        &self,
        timeout: Duration,
    ) -> Result<Option<UdpPeerInfo>, UdpFallbackError> {
        let wait = if timeout.is_zero() {
            Duration::from_millis(1)
        } else {
            timeout
        };
        self.socket.set_read_timeout(Some(wait))?;
        let mut buffer = [0u8; MAX_DATAGRAM_SIZE];
        match self.socket.recv_from(&mut buffer) {
            Ok((len, src)) => Ok(self.handle_datagram(&buffer[..len], src)),
            Err(err) if matches!(err.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => {
                Ok(None)
            }
            Err(err) => Err(err.into()),
        }
    }

    /// Probes repeatedly until the first peer answers or `timeout` elapses.
    pub fn discover_once(
        &self,
        timeout: Duration,
    ) -> Result<Option<UdpPeerInfo>, UdpFallbackError> {
        let start = Instant::now();
        let deadline = start + timeout;
        let interval = self.config.probe_interval.max(Duration::from_millis(50));
        let _ = self.send_broadcast_probe();
        let mut next_probe = start + interval;
        loop {
            let now = Instant::now();
            if now >= deadline {
                return Ok(None);
            }
            if now >= next_probe {
                let _ = self.send_broadcast_probe();
                next_probe = now + interval;
            }
            let wait_until = deadline.min(next_probe);
            let wait = wait_until.saturating_duration_since(now);
            if wait.is_zero() {
                continue;
            }
            if let Some(peer) = self.process_next_datagram(wait)? {
                return Ok(Some(peer));
            }
        }
    }

    /// Collects all peers answering during `timeout`, deduplicated by device id
    /// and sorted by device name and id.
    pub fn discover(&self, timeout: Duration) -> Result<Vec<UdpPeerInfo>, UdpFallbackError> {
        let mut peers: HashMap<String, UdpPeerInfo> = HashMap::new();
        let start = Instant::now();
        let deadline = start + timeout;
        let interval = self.config.probe_interval.max(Duration::from_millis(50));
        let _ = self.send_broadcast_probe();
        let mut next_probe = start + interval;
        loop {
            let now = Instant::now();
            if now >= deadline {
                break;
            }
            if now >= next_probe {
                let _ = self.send_broadcast_probe();
                next_probe = now + interval;
            }
            let wait_until = deadline.min(next_probe);
            let wait = wait_until.saturating_duration_since(now);
            if wait.is_zero() {
                continue;
            }
            if let Some(peer) = self.process_next_datagram(wait)? {
                peers.insert(peer.device_id.clone(), peer);
            }
        }
        let mut list: Vec<UdpPeerInfo> = peers.into_values().collect();
        list.sort_by(|a, b| {
            a.device_name
                .cmp(&b.device_name)
                .then_with(|| a.device_id.cmp(&b.device_id))
        });
        Ok(list)
    }

    fn handle_datagram(&self, bytes: &[u8], src: SocketAddr) -> Option<UdpPeerInfo> {
        let packet = HeartbeatPacket::decode(bytes).ok()?;
        let announcement = packet.validate().ok()?;
        if announcement.device_id == self.local.device_id {
            return None;
        }
        if !packet.is_reply && self.config.reply_to_requests {
            if let Ok(reply) = HeartbeatPacket::from_announcement(&self.local, true).encode() {
                let _ = self.socket.send_to(&reply, src);
            }
        }
        Some(UdpPeerInfo {
            device_id: announcement.device_id,
            device_name: announcement.device_name,
            device_type: announcement.device_type,
            ip_address: src.ip().to_string(),
            port: announcement.port,
            cert_fp: announcement.cert_fp,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Arc;
    use std::thread;

    fn announcement(device_id: &str, name: &str, port: u16, fp: &str) -> DeviceAnnouncement {
        DeviceAnnouncement::new(device_id, name, "android", port, fp).expect("valid announcement")
    }

    fn loopback_config(targets: Vec<SocketAddr>) -> UdpFallbackConfig {
        UdpFallbackConfig {
            bind_addr: SocketAddr::from(([127, 0, 0, 1], 0)),
            broadcast_targets: targets,
            probe_interval: Duration::from_millis(80),
            reply_to_requests: true,
        }
    }

    #[test]
    fn heartbeat_roundtrip_between_two_nodes_within_two_seconds() {
        let node_b = UdpFallbackDiscovery::bind(
            announcement("udp-node-b", "客厅电脑", 47891, "bbbb2222"),
            loopback_config(Vec::new()),
        )
        .expect("bind B");
        let addr_b = node_b.local_addr().expect("addr B");
        let node_a = UdpFallbackDiscovery::bind(
            announcement("udp-node-a", "书房平板", 47890, "aaaa1111"),
            loopback_config(vec![addr_b]),
        )
        .expect("bind A");

        // B answers A's request on a background thread, recording the peer it
        // observed from A's request heartbeat.
        let stop = Arc::new(AtomicBool::new(false));
        let stop_b = Arc::clone(&stop);
        let responder = thread::spawn(move || {
            let mut observed_a = None;
            while !stop_b.load(Ordering::Relaxed) {
                if let Ok(Some(peer)) = node_b.process_next_datagram(Duration::from_millis(60)) {
                    observed_a = Some(peer);
                    break;
                }
            }
            observed_a
        });

        thread::sleep(Duration::from_millis(50));
        let started = Instant::now();
        let peer_b = node_a
            .discover_once(Duration::from_secs(2))
            .expect("discover once")
            .expect("node A should discover node B");
        let elapsed = started.elapsed();
        assert!(
            elapsed < Duration::from_secs(2),
            "UDP fallback discovery took {elapsed:?}"
        );
        assert_eq!(peer_b.device_id, "udp-node-b");
        assert_eq!(peer_b.device_name, "客厅电脑");
        assert_eq!(peer_b.device_type, "android");
        assert_eq!(peer_b.ip_address, "127.0.0.1");
        assert_eq!(peer_b.port, 47891);
        assert_eq!(peer_b.cert_fp, "bbbb2222");
        assert_eq!(
            peer_b.socket_addr(),
            Some(SocketAddr::from(([127, 0, 0, 1], 47891)))
        );

        stop.store(true, Ordering::Relaxed);
        let observed_a = responder
            .join()
            .expect("join responder")
            .expect("node B should observe node A");
        // B saw A's incoming request heartbeat and replied with its own info.
        assert_eq!(observed_a.device_id, "udp-node-a");
        assert_eq!(observed_a.device_name, "书房平板");
        assert_eq!(observed_a.port, 47890);
        assert_eq!(observed_a.cert_fp, "aaaa1111");
        assert_eq!(observed_a.ip_address, "127.0.0.1");
    }

    #[test]
    fn discover_collects_multiple_peers_deduplicated_during_window() {
        let node_b = UdpFallbackDiscovery::bind(
            announcement("peer-one", "A 平板", 47891, "dddd4444"),
            loopback_config(Vec::new()),
        )
        .expect("bind B");
        let node_c = UdpFallbackDiscovery::bind(
            announcement("peer-two", "B 电脑", 47892, "eeee5555"),
            loopback_config(Vec::new()),
        )
        .expect("bind C");
        let addr_b = node_b.local_addr().expect("addr B");
        let addr_c = node_c.local_addr().expect("addr C");

        let collector = UdpFallbackDiscovery::bind(
            announcement("collector", "收集端", 47890, "cccc3333"),
            loopback_config(vec![addr_b, addr_c]),
        )
        .expect("bind collector");

        let stop = Arc::new(AtomicBool::new(false));
        let spawn_responder = |node: UdpFallbackDiscovery, stop_flag: Arc<AtomicBool>| {
            thread::spawn(move || {
                while !stop_flag.load(Ordering::Relaxed) {
                    let _ = node.process_next_datagram(Duration::from_millis(40));
                }
            })
        };
        let stop_b = Arc::clone(&stop);
        let stop_c = Arc::clone(&stop);
        let handle_b = spawn_responder(node_b, stop_b);
        let handle_c = spawn_responder(node_c, stop_c);

        let peers = collector
            .discover(Duration::from_millis(400))
            .expect("discover window");
        stop.store(true, Ordering::Relaxed);
        let _ = handle_b.join();
        let _ = handle_c.join();

        assert_eq!(peers.len(), 2);
        assert_eq!(peers[0].device_id, "peer-one");
        assert_eq!(peers[0].device_name, "A 平板");
        assert_eq!(peers[1].device_id, "peer-two");
        assert_eq!(peers[1].device_name, "B 电脑");
        assert_eq!(peers[1].port, 47892);
    }

    #[test]
    fn malformed_and_self_heartbeats_are_ignored() {
        let node = UdpFallbackDiscovery::bind(
            announcement("self-node", "本机", 47890, "self-fp"),
            loopback_config(Vec::new()),
        )
        .expect("bind self");
        let addr = node.local_addr().expect("addr");
        let sender = UdpSocket::bind(SocketAddr::from(([127, 0, 0, 1], 0))).expect("sender");
        sender.send_to(b"not-msgpack", addr).expect("send garbage");
        let result = node
            .process_next_datagram(Duration::from_millis(200))
            .expect("recv");
        assert!(result.is_none());

        // A remote node reusing the local device id must also be ignored.
        let impostor = UdpFallbackDiscovery::bind(
            announcement("self-node", "冒牌本机", 47890, "self-fp"),
            loopback_config(Vec::new()),
        )
        .expect("bind impostor");
        impostor.send_probe_to(addr).expect("probe self");
        let result = node
            .process_next_datagram(Duration::from_millis(300))
            .expect("recv");
        assert!(result.is_none());
    }

    #[test]
    fn pairing_qr_roundtrips_and_parses_all_supported_formats() {
        let payload = PairingQrPayload::new(
            "192.168.1.20",
            47890,
            "a1b2c3d4e5f60718293a4b5c6d7e8f90",
            "123456",
        )
        .expect("valid payload");
        let uri = payload.to_qr_string();
        assert_eq!(
            uri,
            "vplib://pair?ip=192.168.1.20&port=47890&certFp=a1b2c3d4e5f60718293a4b5c6d7e8f90&pairCode=123456"
        );
        assert_eq!(parse_pairing_qr(&uri).expect("parse uri"), payload);
        assert_eq!(
            parse_pairing_qr(&format!("  {uri}\n")).expect("trimmed uri"),
            payload
        );

        let authority_uri =
            "vplib://192.168.1.20:47890?certFp=a1b2c3d4e5f60718293a4b5c6d7e8f90&pairCode=123456";
        assert_eq!(parse_pairing_qr(authority_uri).expect("authority uri"), payload);

        let plain = "192.168.1.20:47890|a1b2c3d4e5f60718293a4b5c6d7e8f90|123456";
        assert_eq!(parse_pairing_qr(plain).expect("plain pipe"), payload);
        let semicolon = "192.168.1.20:47890;a1b2c3d4e5f60718293a4b5c6d7e8f90;123456";
        assert_eq!(parse_pairing_qr(semicolon).expect("plain semicolon"), payload);

        // IPv6 endpoints work both in query form and bracketed authority form.
        let v6 = PairingQrPayload::new("2001:db8::1", 47892, "fp-v6", "654321").expect("v6");
        assert_eq!(parse_pairing_qr(&v6.to_qr_string()).expect("v6 uri"), v6);
        assert_eq!(
            parse_pairing_qr("vplib://[2001:db8::1]:47892?certFp=fp-v6&pairCode=654321")
                .expect("v6 authority"),
            v6
        );
        assert_eq!(
            v6.socket_addr().expect("v6 socket"),
            "[2001:db8::1]:47892".parse::<SocketAddr>().expect("addr")
        );
    }

    #[test]
    fn pairing_qr_rejects_malformed_payloads() {
        assert!(parse_pairing_qr("").is_err());
        assert!(parse_pairing_qr("just-one-token").is_err());
        assert!(parse_pairing_qr("bad-ip:47890|fp|123456").is_err());
        assert!(parse_pairing_qr("192.168.1.20:0|fp|123456").is_err());
        assert!(parse_pairing_qr("192.168.1.20:70000|fp|123456").is_err());
        assert!(parse_pairing_qr("192.168.1.20:47890|fp").is_err());
        assert!(parse_pairing_qr("192.168.1.20:47890||123456").is_err());
        assert!(parse_pairing_qr("vplib://pair?ip=192.168.1.20&port=47890").is_err());
        assert!(
            parse_pairing_qr("vplib://pair?ip=192.168.1.20&port=47890&certFp=fp&pairCode=")
                .is_err()
        );
        assert!(PairingQrPayload::new("::1", 47890, "", "123456").is_err());
        assert!(PairingQrPayload::new("::1", 47890, "fp", " ").is_err());
    }
}
