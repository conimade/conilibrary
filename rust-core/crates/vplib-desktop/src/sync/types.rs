//! Plain data types exchanged between the sync background worker and the UI
//! thread. All UI overlay state stays `Clone + PartialEq + Eq`.

use std::net::SocketAddr;

use vplib_sync::merge_engine::{MergeConflict, ProgressPolicy};

/// One LAN peer or paired device shown in the sync dialog.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SyncDeviceInfo {
    pub device_id: String,
    pub device_name: String,
    pub device_type: String,
    pub ip_address: String,
    pub port: u16,
    pub cert_fp: String,
    pub trusted: bool,
    pub online: bool,
}

impl SyncDeviceInfo {
    /// True for Android phones/tablets discovered over LAN or paired before.
    pub fn is_android(&self) -> bool {
        let kind = self.device_type.to_ascii_lowercase();
        kind.contains("android") || kind.contains("phone") || kind.contains("tablet")
    }

    /// True for other desktop nodes such as a Windows or macOS PC.
    pub fn is_desktop(&self) -> bool {
        let kind = self.device_type.to_ascii_lowercase();
        kind.contains("windows") || kind.contains("desktop") || kind.contains("mac")
    }

    /// Human-readable device kind label.
    pub fn kind_label(&self) -> &'static str {
        if self.is_android() {
            "Android 设备"
        } else if self.is_desktop() {
            "电脑节点"
        } else {
            "局域网设备"
        }
    }

    /// Parse the QUIC control endpoint, if the IP is valid.
    pub fn socket_addr(&self) -> Option<SocketAddr> {
        let ip = self.ip_address.trim().parse().ok()?;
        Some(SocketAddr::new(ip, self.port))
    }
}

/// One locally generated pairing session (6-digit code + QR payload).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PairingOfferInfo {
    pub session_id: String,
    pub code: String,
    pub qr_payload: String,
    pub lan_ip: String,
    pub port: u16,
    pub cert_fp: String,
    pub expires_in_secs: u64,
}

/// Outcome of one synchronization session, consumed by the UI thread to
/// refresh only the affected shelves.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SyncReport {
    pub peer_device_id: String,
    pub peer_device_name: String,
    pub entries_sent: u64,
    pub entries_received: u64,
    pub books_changed: usize,
    pub notes_changed: usize,
    pub bookmarks_changed: usize,
    pub files_downloaded: usize,
    pub affected_book_ids: Vec<i64>,
    pub affected_category_ids: Vec<i32>,
    pub conflicts: Vec<MergeConflict>,
    pub summary: String,
    pub succeeded: bool,
}

/// Events emitted asynchronously by [`crate::sync::SyncService`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SyncEvent {
    DevicesUpdated {
        devices: Vec<SyncDeviceInfo>,
    },
    PairingOfferReady(PairingOfferInfo),
    PairingCompleted {
        device_id: String,
        device_name: String,
    },
    SyncFinished(SyncReport),
    OperationFailed {
        context: String,
        message: String,
    },
}

/// Internal commands sent from the UI thread to the sync worker.
#[derive(Debug, Clone)]
pub enum SyncCommand {
    RefreshDevices,
    CreatePairingOffer,
    PairPeer {
        input: String,
        target_device_id: Option<String>,
    },
    StartSync {
        peer_device_id: String,
        policy: ProgressPolicy,
    },
}
