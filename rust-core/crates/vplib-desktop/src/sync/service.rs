//! Background sync worker for the desktop host.
//!
//! The worker owns a dedicated Tokio runtime and SQLite connection so all
//! LAN discovery, QUIC handshakes, journal exchange, conflict merging and
//! resumable file downloads happen off the winit/egui UI thread. The UI talks
//! to it with [`SyncService::submit`] and drains [`SyncService::poll`].
//!
//! Transfer convention used across desktop / Android peers:
//! * control QUIC endpoint: advertised in mDNS / UDP TXT `port` records;
//! * file QUIC endpoint: `control_port + 1` (the catalog key is the book's
//!   BLAKE3 `content_hash`, and the sender rebuilds the catalog from the live
//!   `books` table + managed `books/` files before each connection).

use std::collections::HashMap;
use std::fs::{self, File};
use std::io::Read;
use std::net::{SocketAddr, UdpSocket};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc as std_mpsc, Arc};
use std::thread::JoinHandle;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use thiserror::Error;
use tokio::sync::{mpsc as tokio_mpsc, Mutex as AsyncMutex};
use vplib_sync::discovery::{
    DeviceAnnouncement, DiscoveredDevice, DiscoveryEvent, DiscoveryService,
};
use vplib_sync::file_transfer::{
    download_file, DownloadOptions, DownloadRequest, FileTransferServer,
};
use vplib_sync::merge_engine::{MergeConflict, ProgressPolicy};
use vplib_sync::quic_control::{connect_and_sync, QuicControlServer, SyncOutcome};
use vplib_sync::security::{
    DeviceIdentity, PairingManager, PairingPeer, SecurityError, TrustedDeviceRecord,
    TrustedDeviceStore,
};
use vplib_sync::udp_fallback::{
    parse_pairing_qr, UdpFallbackConfig, UdpFallbackDiscovery, UdpPeerInfo,
};

use crate::db::{Database, DbError};
use crate::importer::{managed_book_path, EbookFormat, ImportConfig};
use crate::sync::bridge::{
    build_sync_journal, load_all_books, mark_local_log_synced, remote_entries_to_library,
    sync_with_remote_library, ApplyReport,
};
use crate::sync::trusted_store::DbTrustedDeviceStore;
use crate::sync::types::{
    PairingOfferInfo, SyncCommand, SyncDeviceInfo, SyncEvent, SyncReport,
};

/// Default QUIC control port advertised on the LAN.
pub const DEFAULT_CONTROL_PORT: u16 = 47891;
/// Default UDP broadcast fallback discovery port (matches `vplib-sync`).
pub const DEFAULT_UDP_DISCOVERY_PORT: u16 = 47890;
pub const FILE_PORT_OFFSET: u16 = 1;

/// Callback used to wake the winit event loop when sync events arrive.
pub type SyncWake = Box<dyn Fn() + Send + Sync + 'static>;
type SharedWake = Arc<dyn Fn() + Send + Sync + 'static>;

/// Errors returned by the desktop sync worker / service.
#[derive(Debug, Error)]
pub enum SyncError {
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error("database error: {0}")]
    Database(#[from] DbError),
    #[error("security error: {0}")]
    Security(#[from] SecurityError),
    #[error("mDNS discovery error: {0}")]
    Discovery(#[from] vplib_sync::discovery::DiscoveryError),
    #[error("UDP discovery error: {0}")]
    Udp(#[from] vplib_sync::udp_fallback::UdpFallbackError),
    #[error("QUIC sync error: {0}")]
    Quic(#[from] vplib_sync::quic_control::QuicError),
    #[error("file transfer error: {0}")]
    Transfer(#[from] vplib_sync::file_transfer::TransferError),
    #[error("invalid sync request: {0}")]
    InvalidInput(String),
    #[error("sync worker could not start: {0}")]
    WorkerStart(String),
    #[error("sync worker is no longer available")]
    WorkerClosed,
}

/// Paths, identity and LAN endpoint configuration for one desktop sync node.
#[derive(Debug, Clone)]
pub struct SyncConfig {
    pub db_path: PathBuf,
    pub books_dir: PathBuf,
    pub cert_dir: PathBuf,
    pub local_device_id: String,
    pub device_name: String,
    pub device_type: String,
    /// Control QUIC bind address. Port `0` lets the OS choose a port.
    pub control_bind_addr: SocketAddr,
    /// Optional LAN IP shown in pairing QR codes (auto-detected when `None`).
    pub lan_ip_override: Option<String>,
    /// UDP fallback discovery bind address.
    pub udp_bind_addr: SocketAddr,
    pub udp_broadcast_targets: Vec<SocketAddr>,
    /// Enables mDNS + UDP LAN discovery threads (disabled in unit tests).
    pub enable_discovery: bool,
    pub discovery_interval: Duration,
}

impl Default for SyncConfig {
    fn default() -> Self {
        Self::for_default_library()
    }
}

impl SyncConfig {
    /// Builds the production configuration pointing at `%LOCALAPPDATA%\ConiLibrary`.
    pub fn for_default_library() -> Self {
        let import = ImportConfig::default();
        let cert_dir = import
            .db_path
            .parent()
            .map(|parent| parent.join("certs"))
            .unwrap_or_else(|| PathBuf::from("certs"));
        let device_name = std::env::var("COMPUTERNAME")
            .ok()
            .filter(|name| !name.trim().is_empty())
            .map(|name| format!("Windows · {name}"))
            .unwrap_or_else(|| "Windows 桌面端".to_owned());
        Self {
            db_path: import.db_path,
            books_dir: import.books_dir,
            cert_dir,
            local_device_id: import.device_id,
            device_name,
            device_type: "windows".to_owned(),
            control_bind_addr: SocketAddr::from(([0, 0, 0, 0], DEFAULT_CONTROL_PORT)),
            lan_ip_override: None,
            udp_bind_addr: SocketAddr::from(([0, 0, 0, 0], DEFAULT_UDP_DISCOVERY_PORT)),
            udp_broadcast_targets: vec![SocketAddr::from(([255, 255, 255, 255], DEFAULT_UDP_DISCOVERY_PORT))],
            enable_discovery: true,
            discovery_interval: Duration::from_secs(2),
        }
    }

    /// Builds a configuration for an explicit database/books directory.
    pub fn for_paths(
        db_path: impl Into<PathBuf>,
        books_dir: impl Into<PathBuf>,
        local_device_id: impl Into<String>,
    ) -> Self {
        let db_path = db_path.into();
        let cert_dir = db_path
            .parent()
            .map(|parent| parent.join("certs"))
            .unwrap_or_else(|| PathBuf::from("certs"));
        Self {
            db_path,
            books_dir: books_dir.into(),
            cert_dir,
            local_device_id: local_device_id.into(),
            device_name: "Windows 桌面端".to_owned(),
            device_type: "windows".to_owned(),
            control_bind_addr: SocketAddr::from(([0, 0, 0, 0], DEFAULT_CONTROL_PORT)),
            lan_ip_override: None,
            udp_bind_addr: SocketAddr::from(([0, 0, 0, 0], DEFAULT_UDP_DISCOVERY_PORT)),
            udp_broadcast_targets: vec![SocketAddr::from(([255, 255, 255, 255], DEFAULT_UDP_DISCOVERY_PORT))],
            enable_discovery: false,
            discovery_interval: Duration::from_secs(2),
        }
    }
}

/// Owns one background sync worker and exposes a non-blocking command/event API.
pub struct SyncService {
    command_tx: Option<tokio_mpsc::UnboundedSender<WorkerCommand>>,
    event_rx: std_mpsc::Receiver<SyncEvent>,
    worker: Option<JoinHandle<()>>,
    shutdown: Arc<AtomicBool>,
    control_addr: SocketAddr,
}

impl SyncService {
    /// Starts the worker with default config and no wake callback.
    pub fn new(config: SyncConfig) -> Result<Self, SyncError> {
        Self::with_config_and_wake(config, None)
    }

    /// Starts the worker, waiting until identity, database and QUIC listener
    /// are ready. `wake` is invoked after every queued [`SyncEvent`].
    pub fn with_config_and_wake(
        config: SyncConfig,
        wake: Option<SyncWake>,
    ) -> Result<Self, SyncError> {
        let (command_tx, command_rx) = tokio_mpsc::unbounded_channel::<WorkerCommand>();
        let (event_tx, event_rx) = std_mpsc::channel::<SyncEvent>();
        let (startup_tx, startup_rx) = std_mpsc::sync_channel::<Result<SocketAddr, String>>(1);
        let shutdown = Arc::new(AtomicBool::new(false));
        let shutdown_for_thread = shutdown.clone();
        let shared_wake: Option<SharedWake> = wake.map(|wake| Arc::from(wake));
        let worker = std::thread::Builder::new()
            .name("conilibrary-sync".to_owned())
            .spawn(move || {
                let runtime = match tokio::runtime::Builder::new_multi_thread()
                    .worker_threads(2)
                    .enable_all()
                    .build()
                {
                    Ok(runtime) => runtime,
                    Err(err) => {
                        let _ = startup_tx.send(Err(format!("Tokio runtime: {err}")));
                        return;
                    }
                };
                let result = runtime.block_on(async move {
                    let init = initialize(&config);
                    let init = match init {
                        Ok(init) => init,
                        Err(err) => {
                            let _ = startup_tx.send(Err(err.to_string()));
                            return;
                        }
                    };
                    let control_addr = init.control_addr;
                    let _ = startup_tx.send(Ok(control_addr));
                    run_worker(init, command_rx, event_tx, shared_wake, shutdown_for_thread)
                        .await;
                });
                drop(runtime);
                let _ = result;
            })
            .map_err(|err| SyncError::WorkerStart(err.to_string()))?;
        let control_addr = match startup_rx.recv() {
            Ok(Ok(addr)) => addr,
            Ok(Err(message)) => return Err(SyncError::WorkerStart(message)),
            Err(_) => return Err(SyncError::WorkerStart("worker exited during startup".to_owned())),
        };
        Ok(Self {
            command_tx: Some(command_tx),
            event_rx,
            worker: Some(worker),
            shutdown,
            control_addr,
        })
    }

    /// Actual bound QUIC control address (useful when port `0` was requested).
    pub fn control_addr(&self) -> SocketAddr {
        self.control_addr
    }

    /// Queues a sync command for the background worker.
    pub fn submit(&self, command: SyncCommand) -> Result<(), SyncError> {
        let Some(tx) = self.command_tx.as_ref() else {
            return Err(SyncError::WorkerClosed);
        };
        tx.send(WorkerCommand::User(command))
            .map_err(|_| SyncError::WorkerClosed)
    }

    /// Non-blocking drain of all queued worker events.
    pub fn poll(&self) -> Vec<SyncEvent> {
        let mut events = Vec::new();
        while let Ok(event) = self.event_rx.try_recv() {
            events.push(event);
        }
        events
    }

    /// Blocking variant useful in headless tests / integration harnesses.
    pub fn poll_next_timeout(&self, timeout: Duration) -> Option<SyncEvent> {
        self.event_rx.recv_timeout(timeout).ok()
    }
}

impl Drop for SyncService {
    fn drop(&mut self) {
        self.shutdown.store(true, Ordering::SeqCst);
        if let Some(tx) = self.command_tx.take() {
            let _ = tx.send(WorkerCommand::Shutdown);
        }
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

#[derive(Debug)]
enum WorkerCommand {
    User(SyncCommand),
    Shutdown,
}

#[derive(Debug)]
enum InternalEvent {
    MdnsResolved(DiscoveredDevice),
    MdnsRemoved { fullname: String },
    UdpPeer(UdpPeerInfo),
    Notice { context: String, message: String },
}

struct SyncInit {
    config: SyncConfig,
    db: Database,
    identity: DeviceIdentity,
    trusted_store: Arc<DbTrustedDeviceStore>,
    trusted: Arc<dyn TrustedDeviceStore>,
    pairing: PairingManager,
    first_server: Option<QuicControlServer>,
    control_addr: SocketAddr,
    file_addr: SocketAddr,
    local_ip: String,
}

fn initialize(config: &SyncConfig) -> Result<SyncInit, SyncError> {
    fs::create_dir_all(&config.books_dir)?;
    fs::create_dir_all(&config.cert_dir)?;
    let db = Database::open(&config.db_path)?;
    let identity = DeviceIdentity::load_or_create(&config.cert_dir)?;
    let trusted_store = Arc::new(DbTrustedDeviceStore::open(
        &config.db_path,
        config.local_device_id.clone(),
    )?);
    let trusted: Arc<dyn TrustedDeviceStore> = trusted_store.clone();
    let pairing = PairingManager::new(trusted.clone());
    let first_server = QuicControlServer::bind(
        &identity,
        trusted.clone(),
        config.control_bind_addr,
    )?;
    let control_addr = first_server.local_addr()?;
    let file_port = file_port_for(control_addr.port())?;
    let file_addr = SocketAddr::new(config.control_bind_addr.ip(), file_port);
    let local_ip = config
        .lan_ip_override
        .clone()
        .filter(|ip| !ip.trim().is_empty())
        .unwrap_or_else(|| detect_local_ip(control_addr));
    Ok(SyncInit {
        config: config.clone(),
        db,
        identity,
        trusted_store,
        trusted,
        pairing,
        first_server: Some(first_server),
        control_addr,
        file_addr,
        local_ip,
    })
}

fn file_port_for(control_port: u16) -> Result<u16, SyncError> {
    control_port
        .checked_add(FILE_PORT_OFFSET)
        .filter(|port| *port != 0)
        .ok_or_else(|| SyncError::InvalidInput(format!("无法为控制端口 {control_port} 分配文件传输端口")))
}

fn detect_local_ip(control_addr: SocketAddr) -> String {
    if control_addr.ip().is_loopback() {
        return "127.0.0.1".to_owned();
    }
    if let Ok(socket) = UdpSocket::bind("0.0.0.0:0") {
        if socket.connect("192.0.2.1:9").is_ok() {
            if let Ok(addr) = socket.local_addr() {
                if !addr.ip().is_loopback() && !addr.ip().is_unspecified() {
                    return addr.ip().to_string();
                }
            }
        }
    }
    if let Ok(socket) = UdpSocket::bind("0.0.0.0:0") {
        if let Ok(addr) = socket.local_addr() {
            if !addr.ip().is_loopback() && !addr.ip().is_unspecified() {
                return addr.ip().to_string();
            }
        }
    }
    "127.0.0.1".to_owned()
}

fn emit_event(
    event_tx: &std_mpsc::Sender<SyncEvent>,
    wake: &Option<SharedWake>,
    event: SyncEvent,
) {
    if event_tx.send(event).is_ok() {
        if let Some(wake) = wake {
            wake();
        }
    }
}

fn unix_time_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|value| i64::try_from(value.as_millis()).unwrap_or(i64::MAX))
        .unwrap_or(0)
}

fn unix_time_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|value| value.as_secs())
        .unwrap_or(0)
}

struct SyncCore {
    config: SyncConfig,
    db: Database,
    identity: DeviceIdentity,
    trusted_store: Arc<DbTrustedDeviceStore>,
    pairing: PairingManager,
    devices: HashMap<String, SyncDeviceInfo>,
    mdns_fullnames: HashMap<String, String>,
    pending_offer: Option<PairingOfferInfo>,
    control_port: u16,
    local_ip: String,
}

impl SyncCore {
    fn new(init: SyncInit) -> Self {
        let mut core = Self {
            config: init.config,
            db: init.db,
            identity: init.identity,
            trusted_store: init.trusted_store,
            pairing: init.pairing,
            devices: HashMap::new(),
            mdns_fullnames: HashMap::new(),
            pending_offer: None,
            control_port: init.control_addr.port(),
            local_ip: init.local_ip,
        };
        core.refresh_trusted();
        core
    }

    fn refresh_trusted(&mut self) {
        for record in self.trusted_store.trusted_devices() {
            let entry = self
                .devices
                .entry(record.device_id.clone())
                .or_insert_with(|| SyncDeviceInfo {
                    device_id: record.device_id.clone(),
                    device_name: record.device_name.clone(),
                    device_type: record.device_type.clone(),
                    ip_address: record.ip_address.clone(),
                    port: record.port,
                    cert_fp: record.cert_fp.clone(),
                    trusted: true,
                    online: false,
                });
            entry.trusted = true;
            if entry.device_name.trim().is_empty() {
                entry.device_name = record.device_name;
            }
            if entry.device_type.trim().is_empty() {
                entry.device_type = record.device_type;
            }
            if entry.cert_fp.trim().is_empty() {
                entry.cert_fp = record.cert_fp;
            }
            if entry.ip_address.trim().is_empty() {
                entry.ip_address = record.ip_address;
            }
            if entry.port == 0 {
                entry.port = record.port;
            }
        }
    }

    fn device_list(&self) -> Vec<SyncDeviceInfo> {
        let mut devices: Vec<SyncDeviceInfo> = self.devices.values().cloned().collect();
        devices.sort_by(|a, b| {
            b.online
                .cmp(&a.online)
                .then_with(|| b.trusted.cmp(&a.trusted))
                .then_with(|| b.is_android().cmp(&a.is_android()))
                .then_with(|| a.device_name.cmp(&b.device_name))
                .then_with(|| a.device_id.cmp(&b.device_id))
        });
        devices
    }

    fn apply_mdns_resolved(&mut self, device: DiscoveredDevice) -> bool {
        if device.device_id == self.config.local_device_id {
            return false;
        }
        self.mdns_fullnames
            .insert(device.fullname.clone(), device.device_id.clone());
        let trusted = self.trusted_store.is_cert_trusted(&device.cert_fp);
        let mut info = SyncDeviceInfo {
            device_id: device.device_id,
            device_name: device.device_name,
            device_type: device.device_type,
            ip_address: device.ip_address,
            port: device.port,
            cert_fp: device.cert_fp,
            trusted,
            online: true,
        };
        info.device_name = info.device_name.trim().to_owned();
        info.ip_address = info.ip_address.trim().to_owned();
        info.cert_fp = info.cert_fp.trim().to_ascii_lowercase();
        self.devices.insert(info.device_id.clone(), info);
        true
    }

    fn apply_mdns_removed(&mut self, fullname: &str) -> bool {
        let Some(device_id) = self.mdns_fullnames.remove(fullname) else {
            return false;
        };
        if let Some(device) = self.devices.get_mut(&device_id) {
            device.online = false;
            if !device.trusted {
                self.devices.remove(&device_id);
            }
            true
        } else {
            false
        }
    }

    fn apply_udp_peer(&mut self, peer: UdpPeerInfo) -> bool {
        if peer.device_id == self.config.local_device_id {
            return false;
        }
        let trusted = self.trusted_store.is_cert_trusted(&peer.cert_fp);
        let mut info = SyncDeviceInfo {
            device_id: peer.device_id,
            device_name: if peer.device_name.trim().is_empty() {
                "局域网设备".to_owned()
            } else {
                peer.device_name
            },
            device_type: peer.device_type,
            ip_address: peer.ip_address,
            port: peer.port,
            cert_fp: peer.cert_fp,
            trusted,
            online: true,
        };
        info.device_name = info.device_name.trim().to_owned();
        info.ip_address = info.ip_address.trim().to_owned();
        info.cert_fp = info.cert_fp.trim().to_ascii_lowercase();
        self.devices.insert(info.device_id.clone(), info);
        true
    }

    fn create_pairing_offer(&mut self) -> Result<PairingOfferInfo, SyncError> {
        let session = self.pairing.create_session();
        let qr_payload = vplib_sync::udp_fallback::PairingQrPayload::new(
            self.local_ip.clone(),
            self.control_port,
            self.identity.cert_fp().to_owned(),
            session.code.clone(),
        )?
        .to_qr_string();
        let offer = PairingOfferInfo {
            session_id: session.session_id,
            code: session.code,
            qr_payload,
            lan_ip: self.local_ip.clone(),
            port: self.control_port,
            cert_fp: self.identity.cert_fp().to_owned(),
            expires_in_secs: session.expires_in.as_secs(),
        };
        self.pending_offer = Some(offer.clone());
        Ok(offer)
    }

    fn pair_peer(
        &mut self,
        input: &str,
        target_device_id: Option<&str>,
    ) -> Result<(String, String), SyncError> {
        let trimmed = input.trim();
        if trimmed.is_empty() {
            return Err(SyncError::InvalidInput(
                "请输入 6 位配对码或粘贴配对二维码内容".to_owned(),
            ));
        }
        let peer = if let Ok(payload) = parse_pairing_qr(trimmed) {
            let _code = vplib_sync::security::parse_pairing_code(&payload.pair_code)?;
            match self.discovered_match(&payload.cert_fp, &payload.ip_address, payload.port) {
                Some(device) => PairingPeer {
                    device_id: device.device_id.clone(),
                    device_name: device.device_name.clone(),
                    device_type: device.device_type.clone(),
                    ip_address: payload.ip_address.trim().to_owned(),
                    port: payload.port,
                    cert_fp: payload.cert_fp.trim().to_ascii_lowercase(),
                },
                None => {
                    let fp = payload.cert_fp.trim().to_ascii_lowercase();
                    let short: String = fp.chars().take(12).collect();
                    PairingPeer {
                        device_id: format!("peer-{short}"),
                        device_name: format!("配对设备 {}", payload.ip_address.trim()),
                        device_type: "lan".to_owned(),
                        ip_address: payload.ip_address.trim().to_owned(),
                        port: payload.port,
                        cert_fp: fp,
                    }
                }
            }
        } else {
            let _code = vplib_sync::security::parse_pairing_code(trimmed)?;
            let Some(target) = target_device_id else {
                return Err(SyncError::InvalidInput(
                    "输入 6 位配对码时请先选择左侧已发现的设备".to_owned(),
                ));
            };
            let device = self.devices.get(target).cloned().ok_or_else(|| {
                SyncError::InvalidInput("所选设备已不在附近设备列表中".to_owned())
            })?;
            if device.cert_fp.trim().is_empty() || device.socket_addr().is_none() {
                return Err(SyncError::InvalidInput(
                    "所选设备缺少证书指纹或地址信息，请重新扫描附近设备".to_owned(),
                ));
            }
            PairingPeer {
                device_id: device.device_id,
                device_name: device.device_name,
                device_type: device.device_type,
                ip_address: device.ip_address,
                port: device.port,
                cert_fp: device.cert_fp,
            }
        };
        peer.validate()?;
        let now = unix_time_secs();
        let record = TrustedDeviceRecord::from_verified_peer(&peer, now);
        self.trusted_store.record_trusted(record)?;
        self.refresh_trusted();
        let entry = self
            .devices
            .entry(peer.device_id.clone())
            .or_insert_with(|| SyncDeviceInfo {
                device_id: peer.device_id.clone(),
                device_name: peer.device_name.clone(),
                device_type: peer.device_type.clone(),
                ip_address: peer.ip_address.clone(),
                port: peer.port,
                cert_fp: peer.cert_fp.clone(),
                trusted: true,
                online: true,
            });
        entry.trusted = true;
        entry.online = true;
        entry.ip_address = peer.ip_address.clone();
        entry.port = peer.port;
        entry.cert_fp = peer.cert_fp.to_ascii_lowercase();
        if entry.device_name.trim().is_empty() {
            entry.device_name = peer.device_name.clone();
        }
        if entry.device_type.trim().is_empty() {
            entry.device_type = peer.device_type.clone();
        }
        self.pending_offer = None;
        Ok((peer.device_id, peer.device_name))
    }

    fn discovered_match(
        &self,
        cert_fp: &str,
        ip_address: &str,
        port: u16,
    ) -> Option<&SyncDeviceInfo> {
        let fp = cert_fp.trim().to_ascii_lowercase();
        let ip = ip_address.trim();
        self.devices.values().find(|device| {
            (!fp.is_empty() && device.cert_fp.eq_ignore_ascii_case(&fp))
                || (device.ip_address == ip && device.port == port)
        })
    }
}

async fn run_worker(
    mut init: SyncInit,
    mut command_rx: tokio_mpsc::UnboundedReceiver<WorkerCommand>,
    event_tx: std_mpsc::Sender<SyncEvent>,
    wake: Option<SharedWake>,
    shutdown: Arc<AtomicBool>,
) {
    let config = init.config.clone();
    let identity = init.identity.clone();
    let trusted = init.trusted.clone();
    let first_server = init
        .first_server
        .take()
        .expect("initial QUIC control server is bound during initialization");
    let control_addr = init.control_addr;
    let file_addr = init.file_addr;
    let local_device_id = config.local_device_id.clone();
    let core = Arc::new(AsyncMutex::new(SyncCore::new(init)));

    let (internal_tx, mut internal_rx) = tokio_mpsc::unbounded_channel::<InternalEvent>();

    let initial_devices = core.lock().await.device_list();
    emit_event(
        &event_tx,
        &wake,
        SyncEvent::DevicesUpdated {
            devices: initial_devices.clone(),
        },
    );

    // Control QUIC server: accepts one mutually-authenticated peer at a time,
    // then snapshots the current journal so even changes made moments before
    // the handshake are delivered to the peer.
    let control_task = tokio::spawn(run_control_server(
        first_server,
        core.clone(),
        config.clone(),
        identity.clone(),
        trusted.clone(),
        event_tx.clone(),
        wake.clone(),
    ));

    // File transfer QUIC server: rebinds on the advertised control_port + 1
    // with a catalog rebuilt from the live books table before each session.
    let file_task = tokio::spawn(run_file_server(
        config.db_path.clone(),
        config.books_dir.clone(),
        identity.clone(),
        trusted.clone(),
        file_addr,
        event_tx.clone(),
        wake.clone(),
        shutdown.clone(),
    ));

    // LAN discovery background threads (mDNS + UDP broadcast fallback).
    let mut discovery_handles: Vec<JoinHandle<()>> = Vec::new();
    if config.enable_discovery {
        if let Ok(announcement) = DeviceAnnouncement::new(
            config.local_device_id.clone(),
            config.device_name.clone(),
            config.device_type.clone(),
            control_addr.port(),
            identity.cert_fp().to_owned(),
        ) {
            let tx = internal_tx.clone();
            let flag = shutdown.clone();
            let event_tx_mdns = event_tx.clone();
            let wake_mdns = wake.clone();
            if let Ok(handle) = std::thread::Builder::new()
                .name("conilibrary-mdns".to_owned())
                .spawn(move || run_mdns_discovery(announcement, tx, flag, event_tx_mdns, wake_mdns))
            {
                discovery_handles.push(handle);
            }

            let udp_announcement = DeviceAnnouncement::new(
                config.local_device_id.clone(),
                config.device_name.clone(),
                config.device_type.clone(),
                control_addr.port(),
                identity.cert_fp().to_owned(),
            )
            .ok();
            if let Some(announcement) = udp_announcement {
                let udp_config = UdpFallbackConfig {
                    bind_addr: config.udp_bind_addr,
                    broadcast_targets: config.udp_broadcast_targets.clone(),
                    ..UdpFallbackConfig::default()
                };
                let interval = config.discovery_interval.max(Duration::from_millis(200));
                let tx = internal_tx.clone();
                let flag = shutdown.clone();
                if let Ok(handle) = std::thread::Builder::new()
                    .name("conilibrary-udp-discovery".to_owned())
                    .spawn(move || run_udp_discovery(announcement, udp_config, interval, tx, flag))
                {
                    discovery_handles.push(handle);
                }
            }
        }
    }

    let mut last_devices = initial_devices;
    let mut pending_outbound: Vec<tokio::task::JoinHandle<()>> = Vec::new();

    loop {
        tokio::select! {
            biased;
            command = command_rx.recv() => {
                match command {
                    Some(WorkerCommand::Shutdown) | None => break,
                    Some(WorkerCommand::User(command)) => {
                        handle_command(
                            command,
                            &core,
                            &config,
                            &identity,
                            &trusted,
                            &event_tx,
                            &wake,
                        ).await;
                    }
                }
            }
            internal = internal_rx.recv() => {
                let Some(internal) = internal else { continue; };
                match internal {
                    InternalEvent::MdnsResolved(device) => {
                        if core.lock().await.apply_mdns_resolved(device) {
                            last_devices = publish_devices(&core, &event_tx, &wake, last_devices).await;
                        }
                    }
                    InternalEvent::MdnsRemoved { fullname } => {
                        if core.lock().await.apply_mdns_removed(&fullname) {
                            last_devices = publish_devices(&core, &event_tx, &wake, last_devices).await;
                        }
                    }
                    InternalEvent::UdpPeer(peer) => {
                        if core.lock().await.apply_udp_peer(peer) {
                            last_devices = publish_devices(&core, &event_tx, &wake, last_devices).await;
                        }
                    }
                    InternalEvent::Notice { context, message } => {
                        emit_event(&event_tx, &wake, SyncEvent::OperationFailed { context, message });
                    }
                }
            }
        }
        // Keep outbound task handles from accumulating unboundedly.
        pending_outbound.retain(|handle| !handle.is_finished());
    }

    shutdown.store(true, Ordering::SeqCst);
    control_task.abort();
    file_task.abort();
    for handle in pending_outbound {
        handle.abort();
    }
    // Give discovery threads a moment to observe the shutdown flag, then join.
    for handle in discovery_handles {
        let _ = handle.join();
    }
    drop(local_device_id);
}

async fn publish_devices(
    core: &Arc<AsyncMutex<SyncCore>>,
    event_tx: &std_mpsc::Sender<SyncEvent>,
    wake: &Option<SharedWake>,
    last: Vec<SyncDeviceInfo>,
) -> Vec<SyncDeviceInfo> {
    let devices = core.lock().await.device_list();
    if devices != last {
        emit_event(
            event_tx,
            wake,
            SyncEvent::DevicesUpdated {
                devices: devices.clone(),
            },
        );
        devices
    } else {
        last
    }
}

async fn handle_command(
    command: SyncCommand,
    core: &Arc<AsyncMutex<SyncCore>>,
    config: &SyncConfig,
    identity: &DeviceIdentity,
    trusted: &Arc<dyn TrustedDeviceStore>,
    event_tx: &std_mpsc::Sender<SyncEvent>,
    wake: &Option<SharedWake>,
) {
    match command {
        SyncCommand::RefreshDevices => {
            let devices = {
                let mut guard = core.lock().await;
                guard.refresh_trusted();
                guard.device_list()
            };
            emit_event(event_tx, wake, SyncEvent::DevicesUpdated { devices });
        }
        SyncCommand::CreatePairingOffer => {
            let result = core.lock().await.create_pairing_offer();
            match result {
                Ok(offer) => {
                    emit_event(event_tx, wake, SyncEvent::PairingOfferReady(offer));
                }
                Err(err) => emit_event(
                    event_tx,
                    wake,
                    SyncEvent::OperationFailed {
                        context: "生成配对码".to_owned(),
                        message: err.to_string(),
                    },
                ),
            }
        }
        SyncCommand::PairPeer {
            input,
            target_device_id,
        } => {
            let result = {
                let mut guard = core.lock().await;
                guard.pair_peer(&input, target_device_id.as_deref())
            };
            match result {
                Ok((device_id, device_name)) => {
                    let devices = core.lock().await.device_list();
                    emit_event(
                        event_tx,
                        wake,
                        SyncEvent::DevicesUpdated { devices },
                    );
                    emit_event(
                        event_tx,
                        wake,
                        SyncEvent::PairingCompleted {
                            device_id,
                            device_name,
                        },
                    );
                }
                Err(err) => emit_event(
                    event_tx,
                    wake,
                    SyncEvent::OperationFailed {
                        context: "配对".to_owned(),
                        message: err.to_string(),
                    },
                ),
            }
        }
        SyncCommand::StartSync {
            peer_device_id,
            policy,
        } => {
            let core = core.clone();
            let config = config.clone();
            let identity = identity.clone();
            let trusted = trusted.clone();
            let event_tx = event_tx.clone();
            let wake = wake.clone();
            tokio::spawn(async move {
                match run_outbound_sync(
                    core,
                    config,
                    identity,
                    trusted,
                    peer_device_id,
                    policy,
                    event_tx.clone(),
                    wake.clone(),
                )
                .await
                {
                    Ok(()) => {}
                    Err(err) => emit_event(
                        &event_tx,
                        &wake,
                        SyncEvent::OperationFailed {
                            context: "同步".to_owned(),
                            message: err.to_string(),
                        },
                    ),
                }
            });
        }
    }
}

#[allow(clippy::too_many_arguments)]
async fn run_control_server(
    server: QuicControlServer,
    core: Arc<AsyncMutex<SyncCore>>,
    config: SyncConfig,
    identity: DeviceIdentity,
    trusted: Arc<dyn TrustedDeviceStore>,
    event_tx: std_mpsc::Sender<SyncEvent>,
    wake: Option<SharedWake>,
) {
    loop {
        let accepted = match server.accept().await {
            Ok(accepted) => accepted,
            Err(_err) => {
                // Unknown/unpaired peers fail the pinned TLS handshake; keep
                // listening quietly instead of spamming the UI.
                tokio::time::sleep(Duration::from_millis(120)).await;
                continue;
            }
        };
        let peer_addr = accepted.remote_address();
        let mut journal = {
            let guard = core.lock().await;
            match build_sync_journal(&guard.db, &guard.config.local_device_id) {
                Ok((journal, _)) => journal,
                Err(err) => {
                    emit_event(
                        &event_tx,
                        &wake,
                        SyncEvent::OperationFailed {
                            context: "同步日志".to_owned(),
                            message: err.to_string(),
                        },
                    );
                    continue;
                }
            }
        };
        match accepted.sync(&mut journal).await {
            Ok(outcome) => {
                let remote_entries: Vec<_> = journal
                    .entries()
                    .filter(|entry| entry.device_id == outcome.peer_device_id)
                    .cloned()
                    .collect();
                if let Err(err) = process_inbound(
                    &core,
                    &outcome,
                    &remote_entries,
                    &config,
                    &identity,
                    trusted.clone(),
                    peer_addr,
                    &event_tx,
                    &wake,
                )
                .await
                {
                    emit_event(
                        &event_tx,
                        &wake,
                        SyncEvent::OperationFailed {
                            context: "接收同步".to_owned(),
                            message: err.to_string(),
                        },
                    );
                }
            }
            Err(err) => {
                emit_event(
                    &event_tx,
                    &wake,
                    SyncEvent::OperationFailed {
                        context: "接收同步".to_owned(),
                        message: err.to_string(),
                    },
                );
            }
        }
    }
}

async fn run_file_server(
    db_path: PathBuf,
    books_dir: PathBuf,
    identity: DeviceIdentity,
    trusted: Arc<dyn TrustedDeviceStore>,
    file_addr: SocketAddr,
    event_tx: std_mpsc::Sender<SyncEvent>,
    wake: Option<SharedWake>,
    shutdown: Arc<AtomicBool>,
) {
    let server = match FileTransferServer::bind(
        &identity,
        trusted,
        file_addr,
        HashMap::new(),
    ) {
        Ok(server) => server,
        Err(err) => {
            emit_event(
                &event_tx,
                &wake,
                SyncEvent::OperationFailed {
                    context: "电子书文件共享".to_owned(),
                    message: err.to_string(),
                },
            );
            return;
        }
    };
    let mut last_accept_error_logged = false;
    while !shutdown.load(Ordering::Relaxed) {
        let accepted = match tokio::time::timeout(
            Duration::from_millis(400),
            server.accept(),
        )
        .await
        {
            Err(_) => continue,
            Ok(Ok(accepted)) => {
                last_accept_error_logged = false;
                accepted
            }
            Ok(Err(err)) => {
                if !last_accept_error_logged {
                    last_accept_error_logged = true;
                    emit_event(
                        &event_tx,
                        &wake,
                        SyncEvent::OperationFailed {
                            context: "电子书文件共享".to_owned(),
                            message: err.to_string(),
                        },
                    );
                }
                tokio::time::sleep(Duration::from_millis(120)).await;
                continue;
            }
        };
        // Snapshot the catalog after the peer connects so newly imported or
        // previously synced books are always available to this transfer.
        let catalog = build_transfer_catalog(&db_path, &books_dir);
        let _ = accepted.serve_with_catalog(catalog).await;
    }
}

fn build_transfer_catalog(db_path: &Path, books_dir: &Path) -> HashMap<String, PathBuf> {
    let mut catalog = HashMap::new();
    let Ok(db) = Database::open(db_path) else {
        return catalog;
    };
    let Ok(books) = db.load_books() else {
        return catalog;
    };
    for book in books {
        if book.is_deleted || book.content_hash.trim().is_empty() {
            continue;
        }
        if catalog.contains_key(&book.content_hash) {
            continue;
        }
        if let Some(path) = find_managed_file(books_dir, &book.content_hash) {
            catalog.insert(book.content_hash.clone(), path);
        }
    }
    catalog
}

fn find_managed_file(books_dir: &Path, content_hash: &str) -> Option<PathBuf> {
    if content_hash.trim().is_empty() {
        return None;
    }
    for format in [EbookFormat::Txt, EbookFormat::Epub, EbookFormat::Pdf] {
        let path = managed_book_path(books_dir, content_hash, format);
        if path.is_file() {
            return Some(path);
        }
    }
    None
}

fn run_mdns_discovery(
    announcement: DeviceAnnouncement,
    internal_tx: tokio_mpsc::UnboundedSender<InternalEvent>,
    shutdown: Arc<AtomicBool>,
    event_tx: std_mpsc::Sender<SyncEvent>,
    wake: Option<SharedWake>,
) {
    let mut service = match DiscoveryService::start(announcement) {
        Ok(service) => service,
        Err(err) => {
            emit_event(
                &event_tx,
                &wake,
                SyncEvent::OperationFailed {
                    context: "mDNS 设备发现".to_owned(),
                    message: err.to_string(),
                },
            );
            return;
        }
    };
    while !shutdown.load(Ordering::Relaxed) {
        match service.recv_timeout(Duration::from_millis(250)) {
            Ok(Some(DiscoveryEvent::DeviceResolved(device))) => {
                if internal_tx.send(InternalEvent::MdnsResolved(device)).is_err() {
                    break;
                }
            }
            Ok(Some(DiscoveryEvent::DeviceRemoved { fullname, .. })) => {
                if internal_tx.send(InternalEvent::MdnsRemoved { fullname }).is_err() {
                    break;
                }
            }
            Ok(_) => {}
            Err(vplib_sync::discovery::DiscoveryError::InvalidService { .. }) => {}
            Err(err) => {
                emit_event(
                    &event_tx,
                    &wake,
                    SyncEvent::OperationFailed {
                        context: "mDNS 设备发现".to_owned(),
                        message: err.to_string(),
                    },
                );
                break;
            }
        }
    }
    service.shutdown();
}

fn run_udp_discovery(
    announcement: DeviceAnnouncement,
    config: UdpFallbackConfig,
    interval: Duration,
    internal_tx: tokio_mpsc::UnboundedSender<InternalEvent>,
    shutdown: Arc<AtomicBool>,
) {
    let discovery = match UdpFallbackDiscovery::bind(announcement, config) {
        Ok(discovery) => discovery,
        Err(err) => {
            let _ = internal_tx.send(InternalEvent::Notice {
                context: "UDP 设备发现".to_owned(),
                message: err.to_string(),
            });
            return;
        }
    };
    let step = Duration::from_millis(200);
    while !shutdown.load(Ordering::Relaxed) {
        let _ = discovery.send_broadcast_probe();
        let deadline = std::time::Instant::now() + interval;
        while std::time::Instant::now() < deadline && !shutdown.load(Ordering::Relaxed) {
            match discovery.process_next_datagram(step) {
                Ok(Some(peer)) => {
                    if internal_tx.send(InternalEvent::UdpPeer(peer)).is_err() {
                        return;
                    }
                }
                Ok(None) => {}
                Err(_) => break,
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
async fn process_inbound(
    core: &Arc<AsyncMutex<SyncCore>>,
    outcome: &SyncOutcome,
    remote_entries: &[vplib_sync::quic_control::SyncLogEntry],
    config: &SyncConfig,
    identity: &DeviceIdentity,
    trusted: Arc<dyn TrustedDeviceStore>,
    peer_addr: SocketAddr,
    event_tx: &std_mpsc::Sender<SyncEvent>,
    wake: &Option<SharedWake>,
) -> Result<(), SyncError> {
    let remote_library = remote_entries_to_library(remote_entries, &outcome.peer_device_id)?;
    let now_ms = unix_time_ms();
    let (applied, peer_name, missing_books, peer_control_addr) = {
        let mut guard = core.lock().await;
        let local_id = guard.config.local_device_id.clone();
        let applied = sync_with_remote_library(
            &mut guard.db,
            &local_id,
            ProgressPolicy::MaxProgress,
            remote_library,
            now_ms,
        )?;
        let _ = mark_local_log_synced(&mut guard.db, &local_id);
        let peer_ip = peer_addr.ip().to_string();
        let peer_entry = guard
            .devices
            .get(&outcome.peer_device_id)
            .or_else(|| {
                guard
                    .devices
                    .values()
                    .find(|device| device.trusted && device.ip_address.trim() == peer_ip)
            })
            .or_else(|| {
                guard
                    .devices
                    .values()
                    .find(|device| device.ip_address.trim() == peer_ip)
            });
        let peer_name = peer_entry
            .map(|device| device.device_name.clone())
            .unwrap_or_else(|| outcome.peer_device_id.clone());
        let peer_control_addr = peer_entry
            .and_then(|device| device.socket_addr())
            .unwrap_or_else(|| SocketAddr::new(peer_addr.ip(), DEFAULT_CONTROL_PORT));
        let books = load_all_books(&guard.db)?;
        let missing: Vec<(String, String)> = books
            .into_iter()
            .filter(|book| {
                !book.is_deleted
                    && !book.content_hash.trim().is_empty()
                    && find_managed_file(&guard.config.books_dir, &book.content_hash).is_none()
            })
            .map(|book| (book.content_hash, book.title))
            .collect();
        (applied, peer_name, missing, peer_control_addr)
    };

    let mut files_downloaded = 0usize;
    let mut warnings = Vec::new();
    if !missing_books.is_empty() {
        if let Some(peer_file_port) = peer_control_addr
            .port()
            .checked_add(FILE_PORT_OFFSET)
            .filter(|port| *port != 0)
        {
            let file_addr = SocketAddr::new(peer_control_addr.ip(), peer_file_port);
            for (hash, title) in missing_books {
                match fetch_book_file(
                    &config.books_dir,
                    identity,
                    trusted.clone(),
                    file_addr,
                    &hash,
                )
                .await
                {
                    Ok(true) => files_downloaded += 1,
                    Ok(false) => {}
                    Err(err) => warnings.push(format!("《{title}》文件未传输：{err}")),
                }
            }
        } else {
            warnings.push(format!(
                "对端控制端口 {} 无法推导文件端口",
                peer_control_addr.port()
            ));
        }
    }

    let report = build_report(
        outcome.peer_device_id.clone(),
        peer_name,
        outcome.entries_sent,
        outcome.entries_received,
        applied.report,
        applied.merge.conflicts,
        files_downloaded,
        warnings,
    );
    emit_event(event_tx, wake, SyncEvent::SyncFinished(report));
    Ok(())
}

#[allow(clippy::too_many_arguments)]
async fn run_outbound_sync(
    core: Arc<AsyncMutex<SyncCore>>,
    config: SyncConfig,
    identity: DeviceIdentity,
    trusted: Arc<dyn TrustedDeviceStore>,
    peer_device_id: String,
    policy: ProgressPolicy,
    event_tx: std_mpsc::Sender<SyncEvent>,
    wake: Option<SharedWake>,
) -> Result<(), SyncError> {
    let peer = {
        let guard = core.lock().await;
        guard.devices.get(&peer_device_id).cloned()
    }
    .ok_or_else(|| SyncError::InvalidInput("未找到所选设备，请重新发现设备".to_owned()))?;
    if !peer.trusted {
        return Err(SyncError::InvalidInput(
            "该设备尚未配对，请先输入配对码或扫描二维码完成配对".to_owned(),
        ));
    }
    let peer_addr = peer
        .socket_addr()
        .ok_or_else(|| SyncError::InvalidInput(format!("设备 {} 的地址无效", peer.device_name)))?;
    let file_port = peer_addr.port().checked_add(FILE_PORT_OFFSET).ok_or_else(|| {
        SyncError::InvalidInput(format!("设备 {} 的文件传输端口无效", peer.device_name))
    })?;
    let file_addr = SocketAddr::new(peer_addr.ip(), file_port);

    let mut last_error: Option<String> = None;
    for attempt in 0..4 {
        let mut journal = {
            let guard = core.lock().await;
            let (journal, _) = build_sync_journal(&guard.db, &guard.config.local_device_id)?;
            journal
        };
        match connect_and_sync(&identity, trusted.clone(), peer_addr, &mut journal).await {
            Ok(outcome) => {
                let remote_entries: Vec<_> = journal
                    .entries()
                    .filter(|entry| entry.device_id == outcome.peer_device_id)
                    .cloned()
                    .collect();
                let remote_library =
                    remote_entries_to_library(&remote_entries, &outcome.peer_device_id)?;
                let now_ms = unix_time_ms();
                let (apply_report, conflicts, missing_books) = {
                    let mut guard = core.lock().await;
                    let local_id = guard.config.local_device_id.clone();
                    let applied = sync_with_remote_library(
                        &mut guard.db,
                        &local_id,
                        policy,
                        remote_library,
                        now_ms,
                    )?;
                    let _ = mark_local_log_synced(&mut guard.db, &local_id);
                    let books = load_all_books(&guard.db)?;
                    let missing: Vec<(String, String)> = books
                        .into_iter()
                        .filter(|book| {
                            !book.is_deleted
                                && !book.content_hash.trim().is_empty()
                                && find_managed_file(&guard.config.books_dir, &book.content_hash)
                                    .is_none()
                        })
                        .map(|book| (book.content_hash, book.title))
                        .collect();
                    (applied.report, applied.merge.conflicts, missing)
                };

                let mut files_downloaded = 0usize;
                let mut warnings = Vec::new();
                for (hash, title) in missing_books {
                    match fetch_book_file(
                        &config.books_dir,
                        &identity,
                        trusted.clone(),
                        file_addr,
                        &hash,
                    )
                    .await
                    {
                        Ok(true) => files_downloaded += 1,
                        Ok(false) => {}
                        Err(err) => warnings.push(format!("《{title}》文件未传输：{err}")),
                    }
                }
                let peer_name = peer.device_name.clone();
                let report = build_report(
                    outcome.peer_device_id,
                    peer_name,
                    outcome.entries_sent,
                    outcome.entries_received,
                    apply_report,
                    conflicts,
                    files_downloaded,
                    warnings,
                );
                emit_event(&event_tx, &wake, SyncEvent::SyncFinished(report));
                return Ok(());
            }
            Err(err) => {
                last_error = Some(err.to_string());
                if attempt < 3 {
                    tokio::time::sleep(Duration::from_millis(250)).await;
                }
            }
        }
    }
    Err(SyncError::Quic(vplib_sync::quic_control::QuicError::Protocol(
        last_error.unwrap_or_else(|| "连接对端失败".to_owned()),
    )))
}

async fn fetch_book_file(
    books_dir: &Path,
    identity: &DeviceIdentity,
    trusted: Arc<dyn TrustedDeviceStore>,
    peer_file_addr: SocketAddr,
    content_hash: &str,
) -> Result<bool, SyncError> {
    if find_managed_file(books_dir, content_hash).is_some() {
        return Ok(false);
    }
    fs::create_dir_all(books_dir)?;
    let temp_path = books_dir.join(format!(".sync-download-{content_hash}.tmp"));
    if temp_path.exists() {
        let _ = fs::remove_file(&temp_path);
    }
    let request = DownloadRequest {
        transfer_id: content_hash.to_owned(),
        dest_path: temp_path.clone(),
        expected_hash: Some(content_hash.to_owned()),
    };
    let outcome = download_file(identity, trusted, peer_file_addr, request, DownloadOptions::default())
        .await?;
    let format = sniff_ebook_format(&outcome.dest_path);
    let final_path = managed_book_path(books_dir, content_hash, format);
    if final_path.exists() {
        let _ = fs::remove_file(&outcome.dest_path);
        return Ok(false);
    }
    if let Some(parent) = final_path.parent() {
        fs::create_dir_all(parent)?;
    }
    if let Err(err) = fs::rename(&outcome.dest_path, &final_path) {
        let _ = fs::remove_file(&outcome.dest_path);
        return Err(err.into());
    }
    Ok(true)
}

fn sniff_ebook_format(path: &Path) -> EbookFormat {
    let mut header = [0u8; 16];
    if let Ok(mut file) = File::open(path) {
        if let Ok(read) = file.read(&mut header) {
            let bytes = &header[..read];
            if bytes.starts_with(b"%PDF-") {
                return EbookFormat::Pdf;
            }
            if bytes.starts_with(b"PK\x03\x04") {
                return EbookFormat::Epub;
            }
        }
    }
    EbookFormat::Txt
}

fn build_report(
    peer_device_id: String,
    peer_device_name: String,
    entries_sent: u64,
    entries_received: u64,
    apply: ApplyReport,
    conflicts: Vec<MergeConflict>,
    files_downloaded: usize,
    warnings: Vec<String>,
) -> SyncReport {
    let mut summary = format!(
        "与 {} 同步完成：书目 {} 项、划线笔记 {} 项、书签 {} 项、传输文件 {} 个（发送 {} / 接收 {} 条增量）",
        peer_device_name,
        apply.books_changed,
        apply.notes_changed,
        apply.bookmarks_changed,
        files_downloaded,
        entries_sent,
        entries_received,
    );
    if !conflicts.is_empty() {
        summary.push_str(&format!("，{} 项阅读进度冲突待裁决", conflicts.len()));
    }
    if !warnings.is_empty() {
        summary.push_str(&format!("；{}", warnings.join("；")));
    }
    SyncReport {
        peer_device_id,
        peer_device_name,
        entries_sent,
        entries_received,
        books_changed: apply.books_changed,
        notes_changed: apply.notes_changed,
        bookmarks_changed: apply.bookmarks_changed,
        files_downloaded,
        affected_book_ids: apply.affected_book_ids,
        affected_category_ids: apply.affected_category_ids,
        conflicts,
        summary,
        succeeded: true,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::schema::{BookEntity, NoteEntity};
    use crate::db::sync_dao::book_to_sync_record;
    use vplib_sync::merge_engine::LibraryData;

    fn sample_book(book_id: i64, title: &str, content_hash: &str) -> BookEntity {
        BookEntity {
            book_id,
            title: title.to_owned(),
            author: "测试作者".to_owned(),
            category_id: 13,
            zone: "D".to_owned(),
            category_color_hex: "#7C3AED".to_owned(),
            spine_width_mm: 32,
            spine_height_mm: 210,
            progress: 0.25,
            chapter_index: 1,
            char_offset: 120,
            status: "READING".to_owned(),
            is_pinned: false,
            content_hash: content_hash.to_owned(),
            source_device: "device-b".to_owned(),
            cover_path: None,
            imported_at: 1_700_000_000_000,
            updated_at: 1_700_000_100_000,
            is_deleted: false,
            deleted_at: None,
            sync_version: 1,
            shelf_slot: None,
        }
    }

    fn sample_note(note_id: &str, book_id: i64) -> NoteEntity {
        NoteEntity {
            note_id: note_id.to_owned(),
            book_id,
            chapter_index: 1,
            start_char_offset: 100,
            end_char_offset: 140,
            style_type: "HIGHLIGHT".to_owned(),
            selected_text: "测试划线".to_owned(),
            note_text: "同步笔记".to_owned(),
            created_at: 1_700_000_050_000,
            updated_at: 1_700_000_060_000,
            is_deleted: false,
            deleted_at: None,
            sync_version: 1,
        }
    }

    fn temp_config(name: &str) -> (tempfile::TempDir, SyncConfig) {
        let dir = tempfile::tempdir().unwrap();
        let db_path = dir.path().join("ConiLibrary").join("library.db");
        let books_dir = dir.path().join("ConiLibrary").join("books");
        let mut config = SyncConfig::for_paths(db_path, books_dir, name);
        config.device_name = format!("测试节点 {name}");
        config.control_bind_addr = SocketAddr::from(([127, 0, 0, 1], 0));
        config.lan_ip_override = Some("127.0.0.1".to_owned());
        config.enable_discovery = false;
        (dir, config)
    }

    fn wait_event<F>(service: &SyncService, timeout: Duration, mut predicate: F) -> Option<SyncEvent>
    where
        F: FnMut(&SyncEvent) -> bool,
    {
        let deadline = std::time::Instant::now() + timeout;
        while std::time::Instant::now() < deadline {
            let remaining = deadline.saturating_duration_since(std::time::Instant::now());
            if let Some(event) = service.poll_next_timeout(remaining.min(Duration::from_millis(200))) {
                if predicate(&event) {
                    return Some(event);
                }
            }
        }
        None
    }

    #[test]
    fn transfer_port_is_control_port_plus_one_and_validates_overflow() {
        assert_eq!(file_port_for(47891).unwrap(), 47892);
        assert!(file_port_for(u16::MAX).is_err());
    }

    #[test]
    fn localhost_desktop_pairing_and_bidirectional_sync_transfers_book_progress_note_and_file() {
        let (_dir_a, config_a) = temp_config("device-a");
        let (_dir_b, config_b) = temp_config("device-b");
        let books_dir_b = config_b.books_dir.clone();
        let db_path_b = config_b.db_path.clone();
        let service_a = SyncService::new(config_a.clone()).unwrap();
        let service_b = SyncService::new(config_b.clone()).unwrap();

        // Pair A -> B via B's pairing QR payload, then B -> A via A's payload.
        service_b.submit(SyncCommand::CreatePairingOffer).unwrap();
        let offer_b = match wait_event(&service_b, Duration::from_secs(3), |event| {
            matches!(event, SyncEvent::PairingOfferReady(_))
        }) {
            Some(SyncEvent::PairingOfferReady(offer)) => offer,
            other => panic!("expected pairing offer from B, got {other:?}"),
        };
        assert_eq!(offer_b.code.len(), 6);
        assert!(offer_b.qr_payload.starts_with("vplib://pair?"));
        assert_eq!(offer_b.port, service_b.control_addr().port());

        service_a
            .submit(SyncCommand::PairPeer {
                input: offer_b.qr_payload.clone(),
                target_device_id: None,
            })
            .unwrap();
        let devices_a = match wait_event(&service_a, Duration::from_secs(3), |event| {
            matches!(
                event,
                SyncEvent::DevicesUpdated { devices }
                    if devices
                        .iter()
                        .any(|device| device.trusted && device.cert_fp == offer_b.cert_fp)
            )
        }) {
            Some(SyncEvent::DevicesUpdated { devices }) => devices,
            other => panic!("expected devices update on A, got {other:?}"),
        };
        let peer_b = devices_a
            .iter()
            .find(|device| device.cert_fp == offer_b.cert_fp)
            .expect("B is present after pairing")
            .clone();
        assert!(peer_b.trusted);
        assert_eq!(peer_b.ip_address, "127.0.0.1");

        service_a.submit(SyncCommand::CreatePairingOffer).unwrap();
        let offer_a = match wait_event(&service_a, Duration::from_secs(3), |event| {
            matches!(event, SyncEvent::PairingOfferReady(_))
        }) {
            Some(SyncEvent::PairingOfferReady(offer)) => offer,
            other => panic!("expected pairing offer from A, got {other:?}"),
        };
        service_b
            .submit(SyncCommand::PairPeer {
                input: offer_a.qr_payload.clone(),
                target_device_id: None,
            })
            .unwrap();
        let _ = wait_event(&service_b, Duration::from_secs(3), |event| {
            matches!(event, SyncEvent::PairingCompleted { .. })
        })
        .expect("B completes pairing with A");

        // Seed B's library with a real book file, a highlight note and progress.
        let content = "第一章 跨端同步测试内容".as_bytes();
        let hash = blake3::hash(content).to_hex().to_string();
        let book = sample_book(9101, "跨端同步测试书", &hash);
        let note = sample_note("note-sync-1", 9101);
        {
            let mut db = Database::open(&db_path_b).unwrap();
            db.upsert_book(&book, "device-b", 1_700_000_100_000).unwrap();
            db.upsert_note(&note, "device-b", 1_700_000_060_000).unwrap();
        }
        fs::create_dir_all(&books_dir_b).unwrap();
        let book_path = managed_book_path(&books_dir_b, &hash, EbookFormat::Txt);
        fs::write(&book_path, content).unwrap();

        // A pulls from B with AskUser policy (no divergence yet => no conflict).
        service_a
            .submit(SyncCommand::StartSync {
                peer_device_id: peer_b.device_id.clone(),
                policy: ProgressPolicy::MaxProgress,
            })
            .unwrap();
        let report = match wait_event(&service_a, Duration::from_secs(15), |event| {
            matches!(event, SyncEvent::SyncFinished(_))
        }) {
            Some(SyncEvent::SyncFinished(report)) => report,
            other => panic!("expected SyncFinished on A, got {other:?}"),
        };
        assert!(report.succeeded);
        assert!(report.conflicts.is_empty());
        assert!(report.books_changed >= 1);
        assert!(report.notes_changed >= 1);
        assert_eq!(report.files_downloaded, 1, "report={report:?}");
        assert!(report.affected_book_ids.contains(&9101));
        assert!(report.affected_category_ids.contains(&13));

        let db_a = Database::open(&config_a.db_path).unwrap();
        let synced_book = db_a.load_book(9101).unwrap().expect("book synced to A");
        assert_eq!(synced_book.title, "跨端同步测试书");
        assert!(db_a.load_note("note-sync-1").unwrap().is_some());
        assert!(
            find_managed_file(&config_a.books_dir, &hash).is_some(),
            "ebook file was downloaded into A's managed library"
        );

        // Make a progress/note change on A and sync the other direction.
        let mut book_a = synced_book.clone();
        book_a.progress = 0.75;
        book_a.chapter_index = 4;
        book_a.char_offset = 880;
        book_a.updated_at = 1_700_000_300_000;
        book_a.sync_version = 2;
        {
            let mut db = Database::open(&config_a.db_path).unwrap();
            db.upsert_book(&book_a, "device-a", 1_700_000_300_000).unwrap();
            let mut note_a = sample_note("note-from-a", 9101);
            note_a.selected_text = "A 端新增划线".to_owned();
            db.upsert_note(&note_a, "device-a", 1_700_000_310_000).unwrap();
        }

        // B syncs to A's device id learned from A's pairing offer payload.
        service_b
            .submit(SyncCommand::StartSync {
                peer_device_id: format!("peer-{}", offer_a.cert_fp.chars().take(12).collect::<String>()),
                policy: ProgressPolicy::MaxProgress,
            })
            .unwrap();
        // B already received the inbound SyncFinished event from A's first
        // push; wait for B's own outbound report carrying A's new note.
        let report_b = match wait_event(&service_b, Duration::from_secs(15), |event| {
            matches!(event, SyncEvent::SyncFinished(report) if report.notes_changed >= 1)
        }) {
            Some(SyncEvent::SyncFinished(report)) => report,
            other => panic!("expected SyncFinished on B, got {other:?}"),
        };
        assert!(report_b.books_changed >= 1, "report_b={report_b:?}");
        let db_b = Database::open(&db_path_b).unwrap();
        assert!(db_b.load_note("note-from-a").unwrap().is_some());
        let merged_book_b = db_b.load_book(9101).unwrap().unwrap();
        assert!((merged_book_b.progress - 0.75).abs() < 1e-9);
        assert_eq!(merged_book_b.chapter_index, 4);

        // A newly added book on B pushed while B initiates the sync: A receives
        // the metadata as inbound server and must still pull the managed file.
        let inbound_content = "第一章 回传文件内容".as_bytes();
        let inbound_hash = blake3::hash(inbound_content).to_hex().to_string();
        let inbound_book = sample_book(9102, "回传电子书", &inbound_hash);
        {
            let mut db = Database::open(&db_path_b).unwrap();
            db.upsert_book(&inbound_book, "device-b", 1_700_000_500_000)
                .unwrap();
        }
        fs::write(
            managed_book_path(&books_dir_b, &inbound_hash, EbookFormat::Txt),
            inbound_content,
        )
        .unwrap();
        service_b
            .submit(SyncCommand::StartSync {
                peer_device_id: format!(
                    "peer-{}",
                    offer_a.cert_fp.chars().take(12).collect::<String>()
                ),
                policy: ProgressPolicy::MaxProgress,
            })
            .unwrap();
        let inbound_report = match wait_event(&service_a, Duration::from_secs(15), |event| {
            matches!(
                event,
                SyncEvent::SyncFinished(report)
                    if report.files_downloaded == 1 && report.affected_book_ids.contains(&9102)
            )
        }) {
            Some(SyncEvent::SyncFinished(report)) => report,
            other => panic!("expected inbound sync report on A, got {other:?}"),
        };
        assert!(inbound_report.succeeded);
        let db_a = Database::open(&config_a.db_path).unwrap();
        assert!(db_a.load_book(9102).unwrap().is_some());
        assert!(
            find_managed_file(&config_a.books_dir, &inbound_hash).is_some(),
            "inbound server pulled the ebook file from the initiating peer"
        );
    }

    #[test]
    fn core_pairing_rejects_bad_code_and_requires_selected_device_for_code_only() {
        let (_dir, config) = temp_config("solo");
        let service = SyncService::new(config).unwrap();
        service
            .submit(SyncCommand::PairPeer {
                input: "12345".to_owned(),
                target_device_id: None,
            })
            .unwrap();
        let event = wait_event(&service, Duration::from_secs(2), |event| {
            matches!(event, SyncEvent::OperationFailed { .. })
        })
        .expect("bad pairing code fails");
        match event {
            SyncEvent::OperationFailed { context, .. } => assert_eq!(context, "配对"),
            _ => unreachable!(),
        }
        service
            .submit(SyncCommand::PairPeer {
                input: "123456".to_owned(),
                target_device_id: None,
            })
            .unwrap();
        let event = wait_event(&service, Duration::from_secs(2), |event| {
            matches!(event, SyncEvent::OperationFailed { .. })
        })
        .expect("code-only pairing needs a selected device");
        match event {
            SyncEvent::OperationFailed { message, .. } => assert!(message.contains("选择")),
            _ => unreachable!(),
        }
    }

    #[test]
    fn report_and_merge_helpers_keep_conflicts_for_ui_adjudication() {
        let mut db = Database::open(temp_config("conflict").1.db_path).unwrap();
        let book = sample_book(9201, "冲突测试书", &"cd".repeat(32));
        db.upsert_book(&book, "device-a", 1_700_000_100_000).unwrap();
        let mut remote = book_to_sync_record(&book).unwrap();
        remote.progress = 90.0;
        remote.chapter_index = 9;
        remote.char_offset = 999;
        remote.updated_at = 1_700_000_200_000;
        remote.last_read_time = 1_700_000_200_000;
        let library = LibraryData {
            device_id: "device-b".to_owned(),
            books: vec![remote],
            notes: Vec::new(),
            bookmarks: Vec::new(),
        };
        let outcome = sync_with_remote_library(
            &mut db,
            "device-a",
            ProgressPolicy::AskUser,
            library,
            1_700_000_300_000,
        )
        .unwrap();
        let conflict = outcome.merge.conflicts[0].clone();
        let report = build_report(
            "device-b".to_owned(),
            "测试节点 B".to_owned(),
            1,
            2,
            outcome.report,
            vec![conflict.clone()],
            0,
            Vec::new(),
        );
        assert!(report.summary.contains("冲突"));
        let local_pos = crate::sync::bridge::parse_conflict_position(&conflict.local_value).unwrap();
        let category = crate::sync::bridge::apply_reading_position(&mut db, "device-a", 9201, &local_pos, 1_700_000_400_000).unwrap();
        assert_eq!(category, Some(13));
        let restored = db.load_book(9201).unwrap().unwrap();
        assert!((restored.progress - 0.25).abs() < 1e-9);
    }
}
