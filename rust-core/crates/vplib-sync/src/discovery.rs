//! mDNS / DNS-SD LAN service announcement and discovery.
//!
//! Every VPLib node publishes `_vplib._tcp.local.` with TXT properties
//! `deviceId`, `deviceName`, `deviceType`, `port` and `certFp`, and browses
//! the same service type to maintain the list of online peers.
//!
//! The daemon returned by `mdns-sd` runs on its own background thread, so all
//! methods here are non-blocking except the explicit `recv_*` / `discover_for`
//! helpers used by sync callers and tests.

use std::collections::HashMap;
use std::net::{IpAddr, Ipv4Addr};
use std::time::{Duration, Instant};

use mdns_sd::{Receiver, ServiceDaemon, ServiceEvent, ServiceInfo};
use thiserror::Error;

/// DNS-SD service type used by the virtual library sync engine.
pub const SERVICE_TYPE: &str = "_vplib._tcp.local.";

/// TXT key holding the stable local device identifier.
pub const TXT_KEY_DEVICE_ID: &str = "deviceId";
/// TXT key holding the human-readable device name.
pub const TXT_KEY_DEVICE_NAME: &str = "deviceName";
/// TXT key holding the platform/device type label.
pub const TXT_KEY_DEVICE_TYPE: &str = "deviceType";
/// TXT key holding the QUIC control port.
pub const TXT_KEY_PORT: &str = "port";
/// TXT key holding the self-signed certificate fingerprint.
pub const TXT_KEY_CERT_FP: &str = "certFp";

/// Errors returned by service announcement/discovery.
#[derive(Debug, Error)]
pub enum DiscoveryError {
    /// Underlying `mdns-sd` daemon error.
    #[error("mDNS error: {0}")]
    Mdns(#[from] mdns_sd::Error),

    /// The discovery event channel has been closed.
    #[error("mDNS event channel closed")]
    ChannelClosed,

    /// An announcement field is missing or invalid.
    #[error("invalid device announcement: {0}")]
    InvalidAnnouncement(String),

    /// A resolved service is missing a required TXT record.
    #[error("invalid discovered service {fullname}: {reason}")]
    InvalidService {
        /// Service fullname that failed validation.
        fullname: String,
        /// Human-readable reason.
        reason: String,
    },
}

/// Local service announcement published via mDNS.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeviceAnnouncement {
    /// Stable device identifier.
    pub device_id: String,
    /// User-facing device name.
    pub device_name: String,
    /// Device platform/type label (e.g. `android`).
    pub device_type: String,
    /// QUIC control port advertised to peers.
    pub port: u16,
    /// Self-signed certificate SHA-256 fingerprint (hex).
    pub cert_fp: String,
}

impl DeviceAnnouncement {
    /// Creates an announcement after validating all required fields.
    pub fn new(
        device_id: impl Into<String>,
        device_name: impl Into<String>,
        device_type: impl Into<String>,
        port: u16,
        cert_fp: impl Into<String>,
    ) -> Result<Self, DiscoveryError> {
        let announcement = Self {
            device_id: device_id.into(),
            device_name: device_name.into(),
            device_type: device_type.into(),
            port,
            cert_fp: cert_fp.into(),
        };
        announcement.validate()?;
        Ok(announcement)
    }

    /// Validates required fields before publishing.
    pub fn validate(&self) -> Result<(), DiscoveryError> {
        if self.device_id.trim().is_empty() {
            return Err(DiscoveryError::InvalidAnnouncement(
                "device_id must not be empty".to_string(),
            ));
        }
        if self.device_name.trim().is_empty() {
            return Err(DiscoveryError::InvalidAnnouncement(
                "device_name must not be empty".to_string(),
            ));
        }
        if self.device_type.trim().is_empty() {
            return Err(DiscoveryError::InvalidAnnouncement(
                "device_type must not be empty".to_string(),
            ));
        }
        if self.port == 0 {
            return Err(DiscoveryError::InvalidAnnouncement(
                "port must be non-zero".to_string(),
            ));
        }
        if self.cert_fp.trim().is_empty() {
            return Err(DiscoveryError::InvalidAnnouncement(
                "cert_fp must not be empty".to_string(),
            ));
        }
        Ok(())
    }

    /// Returns the TXT properties advertised for this device.
    pub fn txt_properties(&self) -> HashMap<String, String> {
        let mut props = HashMap::new();
        props.insert(TXT_KEY_DEVICE_ID.to_string(), self.device_id.clone());
        props.insert(TXT_KEY_DEVICE_NAME.to_string(), self.device_name.clone());
        props.insert(TXT_KEY_DEVICE_TYPE.to_string(), self.device_type.clone());
        props.insert(TXT_KEY_PORT.to_string(), self.port.to_string());
        props.insert(TXT_KEY_CERT_FP.to_string(), self.cert_fp.clone());
        props
    }

    /// Builds the mDNS `ServiceInfo` for this announcement.
    ///
    /// `host_name` must be a fully qualified DNS name ending in `.local.`.
    /// Automatic address tracking is enabled so interface changes are
    /// re-announced by the daemon.
    pub fn to_service_info(
        &self,
        instance_name: &str,
        host_name: &str,
    ) -> Result<ServiceInfo, DiscoveryError> {
        self.validate()?;
        let instance = instance_name.trim();
        if instance.is_empty() {
            return Err(DiscoveryError::InvalidAnnouncement(
                "instance_name must not be empty".to_string(),
            ));
        }
        let info = ServiceInfo::new(
            SERVICE_TYPE,
            instance,
            host_name,
            "",
            self.port,
            self.txt_properties(),
        )?
        .enable_addr_auto();
        Ok(info)
    }

    /// Parses an announcement back from a resolved `ServiceInfo` TXT record.
    pub fn from_service_info(info: &ServiceInfo) -> Result<Self, DiscoveryError> {
        let fullname = info.get_fullname().to_string();
        let missing = |key: &str| DiscoveryError::InvalidService {
            fullname: fullname.clone(),
            reason: format!("missing TXT property {key}"),
        };

        let device_id = info
            .get_property_val_str(TXT_KEY_DEVICE_ID)
            .ok_or_else(|| missing(TXT_KEY_DEVICE_ID))?
            .to_string();
        let device_name = info
            .get_property_val_str(TXT_KEY_DEVICE_NAME)
            .ok_or_else(|| missing(TXT_KEY_DEVICE_NAME))?
            .to_string();
        let device_type = info
            .get_property_val_str(TXT_KEY_DEVICE_TYPE)
            .ok_or_else(|| missing(TXT_KEY_DEVICE_TYPE))?
            .to_string();
        let port_raw = info
            .get_property_val_str(TXT_KEY_PORT)
            .ok_or_else(|| missing(TXT_KEY_PORT))?;
        let port = port_raw
            .parse::<u16>()
            .map_err(|_| DiscoveryError::InvalidService {
                fullname: fullname.clone(),
                reason: format!("invalid TXT port {port_raw}"),
            })?;
        let cert_fp = info
            .get_property_val_str(TXT_KEY_CERT_FP)
            .ok_or_else(|| missing(TXT_KEY_CERT_FP))?
            .to_string();

        // If the TXT port is 0, fall back to the SRV port instead.
        let effective_port = if port == 0 { info.get_port() } else { port };
        let announcement = Self {
            device_id,
            device_name,
            device_type,
            port: effective_port,
            cert_fp,
        };
        announcement.validate().map_err(|err| match err {
            DiscoveryError::InvalidAnnouncement(reason) => DiscoveryError::InvalidService {
                fullname,
                reason,
            },
            other => other,
        })?;
        Ok(announcement)
    }
}

/// A peer resolved on the local network.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiscoveredDevice {
    /// Stable device identifier.
    pub device_id: String,
    /// User-facing device name.
    pub device_name: String,
    /// Platform/device type label.
    pub device_type: String,
    /// Preferred reachable IP address (IPv4 first).
    pub ip_address: String,
    /// QUIC control port.
    pub port: u16,
    /// Self-signed certificate fingerprint.
    pub cert_fp: String,
    /// mDNS full service instance name (used as registry key).
    pub fullname: String,
}

impl DiscoveredDevice {
    /// Converts a resolved service into a discovered peer.
    pub fn from_service_info(info: &ServiceInfo) -> Result<Self, DiscoveryError> {
        let announcement = DeviceAnnouncement::from_service_info(info)?;
        let ip_address = select_ip_address(info);
        Ok(Self {
            device_id: announcement.device_id,
            device_name: announcement.device_name,
            device_type: announcement.device_type,
            ip_address,
            port: announcement.port,
            cert_fp: announcement.cert_fp,
            fullname: info.get_fullname().to_string(),
        })
    }
}

/// High-level discovery events emitted by [`DiscoveryService`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DiscoveryEvent {
    /// Browsing for the service type has started.
    SearchStarted {
        /// Service type being browsed.
        service_type: String,
    },
    /// A service instance was found and resolution is in progress.
    ServiceFound {
        /// Service type.
        service_type: String,
        /// Instance fullname.
        fullname: String,
    },
    /// A service instance resolved with valid VPLib TXT records.
    DeviceResolved(DiscoveredDevice),
    /// A service instance disappeared from the network.
    DeviceRemoved {
        /// Service type.
        service_type: String,
        /// Instance fullname.
        fullname: String,
    },
    /// Browsing for the service type stopped.
    SearchStopped {
        /// Service type that was being browsed.
        service_type: String,
    },
}

impl DiscoveryEvent {
    /// Converts a raw `mdns-sd` event into a typed discovery event.
    pub fn from_service_event(event: &ServiceEvent) -> Result<Self, DiscoveryError> {
        match event {
            ServiceEvent::SearchStarted(service_type) => Ok(Self::SearchStarted {
                service_type: service_type.clone(),
            }),
            ServiceEvent::ServiceFound(service_type, fullname) => Ok(Self::ServiceFound {
                service_type: service_type.clone(),
                fullname: fullname.clone(),
            }),
            ServiceEvent::ServiceResolved(info) => {
                Ok(Self::DeviceResolved(DiscoveredDevice::from_service_info(info)?))
            }
            ServiceEvent::ServiceRemoved(service_type, fullname) => Ok(Self::DeviceRemoved {
                service_type: service_type.clone(),
                fullname: fullname.clone(),
            }),
            ServiceEvent::SearchStopped(service_type) => Ok(Self::SearchStopped {
                service_type: service_type.clone(),
            }),
            // mdns-sd emits only the variants above; keep a defensive arm for
            // any future non-exhaustive additions.
            #[allow(unreachable_patterns)]
            _ => Ok(Self::SearchStopped {
                service_type: SERVICE_TYPE.to_string(),
            }),
        }
    }
}

/// Tracks online peers from a stream of [`DiscoveryEvent`]s.
///
/// Devices are keyed by mDNS fullname and re-resolved updates replace earlier
/// entries; removal events delete the peer. The local device is ignored.
#[derive(Debug, Clone)]
pub struct OnlineDevices {
    local_device_id: Option<String>,
    by_fullname: HashMap<String, DiscoveredDevice>,
}

impl Default for OnlineDevices {
    fn default() -> Self {
        Self::new(None::<String>)
    }
}

impl OnlineDevices {
    /// Creates a registry optionally filtering out the local device id.
    pub fn new(local_device_id: Option<impl Into<String>>) -> Self {
        Self {
            local_device_id: local_device_id.map(Into::into),
            by_fullname: HashMap::new(),
        }
    }

    /// Applies one discovery event. Returns `true` when the online list changed.
    pub fn apply(&mut self, event: &DiscoveryEvent) -> bool {
        match event {
            DiscoveryEvent::DeviceResolved(device) => {
                if self.local_device_id.as_deref() == Some(device.device_id.as_str()) {
                    return false;
                }
                let changed = match self.by_fullname.get(&device.fullname) {
                    Some(existing) => existing != device,
                    None => true,
                };
                self.by_fullname
                    .insert(device.fullname.clone(), device.clone());
                changed
            }
            DiscoveryEvent::DeviceRemoved { fullname, .. } => {
                self.by_fullname.remove(fullname).is_some()
            }
            _ => false,
        }
    }

    /// Applies a raw `mdns-sd` service event.
    pub fn apply_service_event(&mut self, event: &ServiceEvent) -> Result<bool, DiscoveryError> {
        let event = DiscoveryEvent::from_service_event(event)?;
        Ok(self.apply(&event))
    }

    /// Returns the current online peers sorted by device name and id.
    pub fn devices(&self) -> Vec<DiscoveredDevice> {
        let mut devices: Vec<_> = self.by_fullname.values().cloned().collect();
        devices.sort_by(|a, b| {
            a.device_name
                .cmp(&b.device_name)
                .then_with(|| a.device_id.cmp(&b.device_id))
        });
        devices
    }

    /// Number of currently tracked online peers.
    pub fn len(&self) -> usize {
        self.by_fullname.len()
    }

    /// Whether no peers are currently tracked.
    pub fn is_empty(&self) -> bool {
        self.by_fullname.is_empty()
    }

    /// Clears all tracked peers.
    pub fn clear(&mut self) {
        self.by_fullname.clear();
    }
}

/// Running mDNS announcement + browser for one local device.
pub struct DiscoveryService {
    daemon: ServiceDaemon,
    announced_fullname: Option<String>,
    receiver: Option<Receiver<ServiceEvent>>,
}

impl DiscoveryService {
    /// Registers the local device announcement and begins browsing for peers.
    pub fn start(announcement: DeviceAnnouncement) -> Result<Self, DiscoveryError> {
        Self::start_with_names(announcement, None, None)
    }

    /// Like [`Self::start`] with optional explicit mDNS instance/host labels.
    pub fn start_with_names(
        announcement: DeviceAnnouncement,
        instance_name: Option<&str>,
        host_label: Option<&str>,
    ) -> Result<Self, DiscoveryError> {
        announcement.validate()?;
        let default_instance = default_instance_name(&announcement.device_id);
        let instance = instance_name.unwrap_or(&default_instance).to_string();
        let default_host = format!(
            "{}.local.",
            sanitize_label(&announcement.device_id, "vplib-device")
        );
        let host_name = match host_label {
            Some(label) => {
                let trimmed = label.trim();
                if trimmed.ends_with(".local.") {
                    trimmed.to_string()
                } else {
                    format!("{}.local.", trimmed.trim_end_matches('.'))
                }
            }
            None => default_host,
        };
        let info = announcement.to_service_info(&instance, &host_name)?;
        let fullname = info.get_fullname().to_string();

        let daemon = ServiceDaemon::new()?;
        if let Err(err) = daemon.register(info) {
            let _ = daemon.shutdown();
            return Err(err.into());
        }
        let receiver = match daemon.browse(SERVICE_TYPE) {
            Ok(receiver) => receiver,
            Err(err) => {
                if let Ok(rx) = daemon.unregister(&fullname) {
                    let _ = rx.recv_timeout(Duration::from_millis(500));
                }
                let _ = daemon.shutdown();
                return Err(err.into());
            }
        };

        Ok(Self {
            daemon,
            announced_fullname: Some(fullname),
            receiver: Some(receiver),
        })
    }

    /// Full mDNS name of the local announcement.
    pub fn announced_fullname(&self) -> Option<&str> {
        self.announced_fullname.as_deref()
    }

    /// Blocks until the next discovery event arrives.
    pub fn recv_event(&self) -> Result<DiscoveryEvent, DiscoveryError> {
        let receiver = self.receiver.as_ref().ok_or(DiscoveryError::ChannelClosed)?;
        let raw = receiver.recv().map_err(|_| DiscoveryError::ChannelClosed)?;
        DiscoveryEvent::from_service_event(&raw)
    }

    /// Waits up to `timeout` for the next discovery event; `Ok(None)` on timeout.
    pub fn recv_timeout(&self, timeout: Duration) -> Result<Option<DiscoveryEvent>, DiscoveryError> {
        let receiver = self.receiver.as_ref().ok_or(DiscoveryError::ChannelClosed)?;
        match receiver.recv_timeout(timeout) {
            Ok(raw) => DiscoveryEvent::from_service_event(&raw).map(Some),
            Err(_) if receiver.is_disconnected() => Err(DiscoveryError::ChannelClosed),
            Err(_) => Ok(None),
        }
    }

    /// Collects online peers for up to `timeout`, excluding the local device
    /// when `local_device_id` is provided. Malformed service records from
    /// unrelated/misbehaving hosts are skipped without aborting discovery.
    pub fn discover_for(
        &self,
        timeout: Duration,
        local_device_id: Option<&str>,
    ) -> Result<Vec<DiscoveredDevice>, DiscoveryError> {
        let mut online = OnlineDevices::new(local_device_id.map(str::to_string));
        let deadline = Instant::now() + timeout;
        loop {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                break;
            }
            let batch_timeout = remaining.min(Duration::from_millis(200));
            match self.recv_timeout(batch_timeout) {
                Ok(Some(DiscoveryEvent::DeviceResolved(device))) => {
                    online.apply(&DiscoveryEvent::DeviceResolved(device));
                }
                Ok(Some(DiscoveryEvent::DeviceRemoved {
                    service_type,
                    fullname,
                })) => {
                    online.apply(&DiscoveryEvent::DeviceRemoved {
                        service_type,
                        fullname,
                    });
                }
                Ok(Some(_)) | Ok(None) => {}
                Err(DiscoveryError::InvalidService { .. }) => {
                    // Ignore malformed/different-service TXT records.
                }
                Err(err) => return Err(err),
            }
            if Instant::now() >= deadline {
                break;
            }
        }
        Ok(online.devices())
    }

    /// Gracefully unregisters the service and stops the daemon.
    pub fn shutdown(&mut self) {
        if let Some(fullname) = self.announced_fullname.take() {
            if let Ok(rx) = self.daemon.unregister(&fullname) {
                let _ = rx.recv_timeout(Duration::from_millis(500));
            }
        }
        let _ = self.daemon.stop_browse(SERVICE_TYPE);
        self.receiver.take();
        let _ = self.daemon.shutdown();
    }
}

impl Drop for DiscoveryService {
    fn drop(&mut self) {
        self.shutdown();
    }
}

/// Chooses a stable reachable IP address for a resolved service: IPv4 first,
/// then any address, each sorted so repeated resolutions are deterministic.
fn select_ip_address(info: &ServiceInfo) -> String {
    let v4: Vec<&Ipv4Addr> = {
        let mut addrs: Vec<&Ipv4Addr> = info.get_addresses_v4().into_iter().collect();
        addrs.sort();
        addrs
    };
    if let Some(addr) = v4.first() {
        return IpAddr::V4(**addr).to_string();
    }
    let mut addrs: Vec<&IpAddr> = info.get_addresses().iter().collect();
    addrs.sort();
    addrs
        .first()
        .map(|addr| addr.to_string())
        .unwrap_or_default()
}

fn default_instance_name(device_id: &str) -> String {
    format!("vplib-{}", sanitize_label(device_id, "device"))
}

/// Sanitizes an arbitrary identifier into a DNS label / mDNS instance label.
fn sanitize_label(raw: &str, fallback: &str) -> String {
    let mut label = String::with_capacity(raw.len());
    for ch in raw.chars() {
        if ch.is_ascii_alphanumeric() || ch == '-' || ch == '_' {
            label.push(ch);
        } else {
            label.push('-');
        }
    }
    let trimmed = label.trim_matches('-');
    if trimmed.is_empty() {
        fallback.to_string()
    } else {
        trimmed.chars().take(48).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mdns_sd::ServiceInfo;
    use std::thread;

    fn sample_announcement(device_id: &str) -> DeviceAnnouncement {
        DeviceAnnouncement::new(
            device_id,
            "书房的小米平板",
            "android",
            47890,
            "a1b2c3d4e5f60718293a4b5c6d7e8f90",
        )
        .expect("valid announcement")
    }

    fn sample_service_info() -> ServiceInfo {
        sample_announcement("device-alpha")
            .to_service_info("vplib-device-alpha", "vplib-device-alpha.local.")
            .expect("service info")
    }

    #[test]
    fn announcement_roundtrips_through_service_info_txt_records() {
        let info = sample_service_info();
        for key in [
            TXT_KEY_DEVICE_ID,
            TXT_KEY_DEVICE_NAME,
            TXT_KEY_DEVICE_TYPE,
            TXT_KEY_PORT,
            TXT_KEY_CERT_FP,
        ] {
            assert!(
                info.get_property_val_str(key).is_some(),
                "missing TXT key {key}"
            );
        }
        assert_eq!(info.get_property_val_str("deviceId"), Some("device-alpha"));
        assert_eq!(info.get_property_val_str("port"), Some("47890"));
        assert_eq!(info.get_type(), SERVICE_TYPE);
        assert_eq!(info.get_port(), 47890);

        let parsed = DeviceAnnouncement::from_service_info(&info).expect("parse announcement");
        assert_eq!(parsed, sample_announcement("device-alpha"));

        let peer = DiscoveredDevice::from_service_info(&info).expect("parse discovered device");
        assert_eq!(peer.device_id, "device-alpha");
        assert_eq!(peer.device_name, "书房的小米平板");
        assert_eq!(peer.device_type, "android");
        assert_eq!(peer.port, 47890);
        assert_eq!(peer.cert_fp, "a1b2c3d4e5f60718293a4b5c6d7e8f90");
        assert_eq!(peer.fullname, info.get_fullname());

        // Explicit address records are exposed as the preferred IPv4 peer.
        let explicit = ServiceInfo::new(
            SERVICE_TYPE,
            "explicit-ip",
            "explicit-ip.local.",
            "127.0.0.1",
            47890,
            sample_announcement("device-alpha").txt_properties(),
        )
        .expect("explicit info");
        let explicit_peer =
            DiscoveredDevice::from_service_info(&explicit).expect("parse explicit peer");
        assert_eq!(explicit_peer.ip_address, "127.0.0.1");
    }

    #[test]
    fn announcement_validation_rejects_missing_required_fields() {
        assert!(DeviceAnnouncement::new("", "n", "android", 47890, "fp").is_err());
        assert!(DeviceAnnouncement::new("id", " ", "android", 47890, "fp").is_err());
        assert!(DeviceAnnouncement::new("id", "n", "", 47890, "fp").is_err());
        assert!(DeviceAnnouncement::new("id", "n", "android", 0, "fp").is_err());
        assert!(DeviceAnnouncement::new("id", "n", "android", 47890, "  ").is_err());
    }

    #[test]
    fn from_service_info_reports_missing_and_malformed_txt() {
        let mut props = HashMap::new();
        props.insert(TXT_KEY_DEVICE_ID.to_string(), "broken".to_string());
        props.insert(TXT_KEY_DEVICE_NAME.to_string(), "Broken".to_string());
        props.insert(TXT_KEY_DEVICE_TYPE.to_string(), "android".to_string());
        props.insert(TXT_KEY_PORT.to_string(), "not-a-port".to_string());
        props.insert(TXT_KEY_CERT_FP.to_string(), "fp".to_string());
        let info = ServiceInfo::new(
            SERVICE_TYPE,
            "broken",
            "broken.local.",
            "127.0.0.1",
            47890,
            props,
        )
        .expect("broken info");
        let err = DiscoveredDevice::from_service_info(&info).expect_err("must fail");
        assert!(err.to_string().contains("invalid TXT port"), "{err}");

        let mut missing = HashMap::new();
        missing.insert(TXT_KEY_DEVICE_ID.to_string(), "missing-fp".to_string());
        missing.insert(TXT_KEY_DEVICE_NAME.to_string(), "Missing FP".to_string());
        missing.insert(TXT_KEY_DEVICE_TYPE.to_string(), "android".to_string());
        missing.insert(TXT_KEY_PORT.to_string(), "47890".to_string());
        let info = ServiceInfo::new(
            SERVICE_TYPE,
            "missing-fp",
            "missing-fp.local.",
            "127.0.0.1",
            47890,
            missing,
        )
        .expect("missing info");
        let err = DiscoveredDevice::from_service_info(&info).expect_err("must fail");
        assert!(
            err.to_string().contains("missing TXT property certFp"),
            "{err}"
        );
    }

    #[test]
    fn online_devices_deduplicate_updates_remove_and_ignore_local_device() {
        let local = DiscoveredDevice {
            device_id: "local".to_string(),
            device_name: "本机".to_string(),
            device_type: "android".to_string(),
            ip_address: "192.168.1.10".to_string(),
            port: 47890,
            cert_fp: "local-fp".to_string(),
            fullname: "vplib-local._vplib._tcp.local.".to_string(),
        };
        let peer_b = DiscoveredDevice {
            device_id: "peer-b".to_string(),
            device_name: "客厅平板".to_string(),
            device_type: "android".to_string(),
            ip_address: "192.168.1.20".to_string(),
            port: 47890,
            cert_fp: "fp-b".to_string(),
            fullname: "vplib-peer-b._vplib._tcp.local.".to_string(),
        };
        let peer_a = DiscoveredDevice {
            device_id: "peer-a".to_string(),
            device_name: "书房电脑".to_string(),
            device_type: "desktop".to_string(),
            ip_address: "192.168.1.30".to_string(),
            port: 47891,
            cert_fp: "fp-a".to_string(),
            fullname: "vplib-peer-a._vplib._tcp.local.".to_string(),
        };

        let mut online = OnlineDevices::new(Some("local"));
        assert!(!online.apply(&DiscoveryEvent::DeviceResolved(local)));
        assert!(online.apply(&DiscoveryEvent::DeviceResolved(peer_b.clone())));
        assert!(online.apply(&DiscoveryEvent::DeviceResolved(peer_a)));
        assert_eq!(online.len(), 2);

        // Re-resolving the same fullname updates in place without duplicating.
        let updated_b = DiscoveredDevice {
            ip_address: "192.168.1.21".to_string(),
            device_name: "客厅平板 Pro".to_string(),
            ..peer_b.clone()
        };
        assert!(online.apply(&DiscoveryEvent::DeviceResolved(updated_b)));
        assert_eq!(online.len(), 2);
        let devices = online.devices();
        assert_eq!(devices.len(), 2);
        // Sorted by device_name (UTF-8 code point order): 书房电脑 < 客厅平板 Pro.
        assert_eq!(devices[0].device_id, "peer-a");
        assert_eq!(devices[1].device_id, "peer-b");
        assert_eq!(devices[1].ip_address, "192.168.1.21");
        assert_eq!(devices[1].device_name, "客厅平板 Pro");

        assert!(online.apply(&DiscoveryEvent::DeviceRemoved {
            service_type: SERVICE_TYPE.to_string(),
            fullname: peer_b.fullname.clone(),
        }));
        assert!(!online.apply(&DiscoveryEvent::DeviceRemoved {
            service_type: SERVICE_TYPE.to_string(),
            fullname: peer_b.fullname,
        }));
        assert_eq!(online.len(), 1);
        assert_eq!(online.devices()[0].device_id, "peer-a");
        assert!(!online.apply(&DiscoveryEvent::SearchStarted {
            service_type: SERVICE_TYPE.to_string(),
        }));
        online.clear();
        assert!(online.is_empty());
    }

    #[test]
    fn two_nodes_discover_each_other_within_three_seconds() {
        let node_a = sample_announcement("t26-node-a");
        let node_b = DeviceAnnouncement::new(
            "t26-node-b",
            "卧室阅读器",
            "android",
            47892,
            "ffeeddccbbaa99887766554433221100",
        )
        .expect("valid announcement");

        let mut service_a =
            DiscoveryService::start_with_names(node_a, Some("vplib-t26-a"), Some("vplib-t26-a"))
                .expect("start node A");
        let mut service_b =
            DiscoveryService::start_with_names(node_b, Some("vplib-t26-b"), Some("vplib-t26-b"))
                .expect("start node B");

        // Wait for registration announcements to reach the multicast group,
        // then have both nodes collect peers concurrently for <= 3 seconds.
        thread::sleep(Duration::from_millis(250));
        let discovery_window = Duration::from_secs(3);
        let handle_a = {
            let discovered = service_a.discover_for(discovery_window, Some("t26-node-a"));
            thread::spawn(move || discovered)
        };
        let peers_b = service_b
            .discover_for(discovery_window, Some("t26-node-b"))
            .expect("discover on B");
        let peers_a = handle_a
            .join()
            .expect("join discovery thread")
            .expect("discover on A");

        let peer_from_a = peers_a
            .iter()
            .find(|peer| peer.device_id == "t26-node-b")
            .expect("node A should discover node B");
        assert_eq!(peer_from_a.device_name, "卧室阅读器");
        assert_eq!(peer_from_a.device_type, "android");
        assert_eq!(peer_from_a.port, 47892);
        assert_eq!(peer_from_a.cert_fp, "ffeeddccbbaa99887766554433221100");

        let peer_from_b = peers_b
            .iter()
            .find(|peer| peer.device_id == "t26-node-a")
            .expect("node B should discover node A");
        assert_eq!(peer_from_b.device_name, "书房的小米平板");
        assert_eq!(peer_from_b.port, 47890);
        assert_eq!(peer_from_b.cert_fp, "a1b2c3d4e5f60718293a4b5c6d7e8f90");

        service_a.shutdown();
        service_b.shutdown();
    }
}
