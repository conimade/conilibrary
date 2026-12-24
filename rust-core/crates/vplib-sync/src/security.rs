//! Device identity, pairing code authentication and TLS certificate pinning.
//!
//! VPLib peers do not rely on a public CA. On first launch every node creates
//! an ECDSA P-256 self-signed certificate with `rcgen`, stores the certificate
//! and private key atomically with [`crate::atomic_fs`] in the app-private key
//! directory, and publishes the BLAKE3 certificate fingerprint as `cert_fp`.
//!
//! Trust is explicit: only fingerprints recorded after a successful 6-digit
//! pairing-code handshake are accepted by the rustls verifiers. Unknown or
//! forged certificates are rejected inside the TLS handshake.

use std::collections::HashMap;
use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, Instant};

use rand::Rng;
use rcgen::{
    CertificateParams, DnType, IsCa, KeyPair, KeyUsagePurpose, PKCS_ECDSA_P256_SHA256,
};
use rustls::client::danger::{
    HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier,
};
use rustls::pki_types::{
    CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer, ServerName, UnixTime,
};
use rustls::server::danger::{ClientCertVerified, ClientCertVerifier};
use rustls::{CertificateError, DistinguishedName, DigitallySignedStruct, SignatureScheme};
use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::atomic_fs::{self, AtomicFsError};

/// File name of the persisted device identity inside the private key directory.
pub const IDENTITY_FILE_NAME: &str = "device_identity.json";

const IDENTITY_FORMAT_VERSION: u32 = 1;

/// Number of digits in a dynamic pairing verification code.
pub const PAIRING_CODE_DIGITS: usize = 6;

/// Default lifetime of a pending pairing session.
pub const DEFAULT_PAIRING_TTL: Duration = Duration::from_secs(120);

/// Default maximum number of incorrect pairing-code attempts per session.
pub const DEFAULT_MAX_PAIRING_ATTEMPTS: u8 = 5;

/// Errors returned by identity persistence, pairing and TLS pinning helpers.
#[derive(Debug, Error)]
pub enum SecurityError {
    /// File-system I/O error.
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),

    /// Atomic file persistence error.
    #[error("atomic write error: {0}")]
    AtomicFs(#[from] AtomicFsError),

    /// JSON serialization error.
    #[error("identity serialization error: {0}")]
    Json(#[from] serde_json::Error),

    /// Certificate generation or key parsing error.
    #[error("certificate generation error: {0}")]
    Rcgen(#[from] rcgen::Error),

    /// rustls configuration or handshake error.
    #[error("TLS error: {0}")]
    Tls(#[from] rustls::Error),

    /// The persisted identity does not exist yet.
    #[error("device identity does not exist: {0}")]
    IdentityNotFound(PathBuf),

    /// The persisted identity file is malformed or tampered with.
    #[error("device identity is corrupted: {0}")]
    IdentityCorrupted(String),

    /// The pairing session id is unknown or has already been consumed.
    #[error("unknown pairing session: {0}")]
    UnknownPairingSession(String),

    /// The pairing session code was wrong; the session remains usable until
    /// the attempt counter reaches zero.
    #[error("wrong pairing code ({attempts_remaining} attempts remaining)")]
    PairingCodeMismatch { attempts_remaining: u8 },

    /// The pairing session expired before the code was verified.
    #[error("pairing session expired")]
    PairingExpired,

    /// Too many incorrect attempts were made; the session is locked.
    #[error("pairing session locked after too many wrong codes")]
    PairingLockedOut,

    /// The presented peer certificate does not match the expected fingerprint.
    #[error("pairing peer certificate fingerprint mismatch")]
    PairingCertificateMismatch,

    /// A pairing peer record or pairing code failed validation.
    #[error("invalid pairing data: {0}")]
    InvalidPairingData(String),
}

/// Long-lived ECDSA P-256 self-signed identity for this device.
#[derive(Clone, PartialEq, Eq)]
pub struct DeviceIdentity {
    cert_der: Vec<u8>,
    key_der: Vec<u8>,
    cert_fp: String,
}

impl fmt::Debug for DeviceIdentity {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // Never print private key bytes.
        f.debug_struct("DeviceIdentity")
            .field("cert_fp", &self.cert_fp)
            .field("cert_der_len", &self.cert_der.len())
            .field("key_der_len", &self.key_der.len())
            .finish()
    }
}

#[derive(Debug, Serialize, Deserialize)]
struct PersistedIdentity {
    version: u32,
    cert_der_hex: String,
    key_der_hex: String,
    cert_fp: String,
}

/// Computes the canonical `cert_fp`: lowercase hex BLAKE3 of the DER cert.
pub fn certificate_fingerprint(cert_der: &[u8]) -> String {
    blake3::hash(cert_der).to_hex().to_string()
}

/// Returns the identity file path inside `key_dir`.
pub fn identity_path(key_dir: &Path) -> PathBuf {
    key_dir.join(IDENTITY_FILE_NAME)
}

impl DeviceIdentity {
    /// Generates a fresh ECDSA P-256 key pair and self-signed certificate.
    pub fn generate() -> Result<Self, SecurityError> {
        let key_pair = KeyPair::generate_for(&PKCS_ECDSA_P256_SHA256)?;
        let mut params = CertificateParams::new(vec!["vplib.local".to_string()])?;
        params.is_ca = IsCa::NoCa;
        params.distinguished_name = rcgen::DistinguishedName::new();
        params
            .distinguished_name
            .push(DnType::CommonName, "VPLib Device");
        params
            .distinguished_name
            .push(DnType::OrganizationName, "Virtual Personal Library");
        params.key_usages = vec![
            KeyUsagePurpose::DigitalSignature,
            KeyUsagePurpose::KeyAgreement,
        ];
        let certificate = params.self_signed(&key_pair)?;
        let cert_der = certificate.der().to_vec();
        let key_der = key_pair.serialize_der();
        let cert_fp = certificate_fingerprint(&cert_der);
        Ok(Self {
            cert_der,
            key_der,
            cert_fp,
        })
    }

    /// Loads the identity persisted in `key_dir`.
    ///
    /// Returns [`SecurityError::IdentityNotFound`] if no identity exists yet.
    /// Corrupted files are reported as errors and are never silently replaced.
    pub fn load(key_dir: &Path) -> Result<Self, SecurityError> {
        let path = identity_path(key_dir);
        if !path.exists() {
            return Err(SecurityError::IdentityNotFound(path));
        }
        let bytes = std::fs::read(&path)?;
        let persisted: PersistedIdentity = serde_json::from_slice(&bytes)?;
        Self::from_persisted(persisted)
    }

    /// Loads an existing identity or generates and atomically persists a new one.
    pub fn load_or_create(key_dir: &Path) -> Result<Self, SecurityError> {
        let path = identity_path(key_dir);
        if path.exists() {
            return Self::load(key_dir);
        }
        let identity = Self::generate()?;
        identity.save(key_dir)?;
        Ok(identity)
    }

    /// Persists the identity atomically with `atomic_fs` (temp -> fsync ->
    /// backup -> rename). On Unix the final file gets `0600` permissions.
    pub fn save(&self, key_dir: &Path) -> Result<(), SecurityError> {
        let persisted = PersistedIdentity {
            version: IDENTITY_FORMAT_VERSION,
            cert_der_hex: hex::encode(&self.cert_der),
            key_der_hex: hex::encode(&self.key_der),
            cert_fp: self.cert_fp.clone(),
        };
        let bytes = serde_json::to_vec_pretty(&persisted)?;
        let path = identity_path(key_dir);
        atomic_fs::atomic_write(&path, &bytes)?;
        restrict_private_file(&path);
        Ok(())
    }

    /// DER-encoded self-signed certificate.
    pub fn cert_der(&self) -> &[u8] {
        &self.cert_der
    }

    /// DER-encoded PKCS#8 private key.
    pub fn key_der(&self) -> &[u8] {
        &self.key_der
    }

    /// BLAKE3 certificate fingerprint published in discovery TXT records.
    pub fn cert_fp(&self) -> &str {
        &self.cert_fp
    }

    /// Certificate chain suitable for rustls.
    pub fn certificate_chain(&self) -> Vec<CertificateDer<'static>> {
        vec![CertificateDer::from(self.cert_der.clone())]
    }

    /// Private key suitable for rustls.
    pub fn private_key_der(&self) -> PrivateKeyDer<'static> {
        PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(self.key_der.clone()))
    }

    fn from_persisted(persisted: PersistedIdentity) -> Result<Self, SecurityError> {
        if persisted.version != IDENTITY_FORMAT_VERSION {
            return Err(SecurityError::IdentityCorrupted(format!(
                "unsupported identity format version {}",
                persisted.version
            )));
        }
        let cert_der = hex::decode(persisted.cert_der_hex)
            .map_err(|err| SecurityError::IdentityCorrupted(format!("bad cert hex: {err}")))?;
        let key_der = hex::decode(persisted.key_der_hex)
            .map_err(|err| SecurityError::IdentityCorrupted(format!("bad key hex: {err}")))?;
        if cert_der.is_empty() || key_der.is_empty() {
            return Err(SecurityError::IdentityCorrupted(
                "certificate and key must not be empty".to_string(),
            ));
        }
        let cert_fp = certificate_fingerprint(&cert_der);
        if !cert_fp.eq_ignore_ascii_case(&persisted.cert_fp) {
            return Err(SecurityError::IdentityCorrupted(
                "stored certificate fingerprint does not match certificate".to_string(),
            ));
        }
        // Ensure the persisted private key still parses as ECDSA P-256.
        let key = PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(key_der.clone()));
        KeyPair::from_der_and_sign_algo(&key, &PKCS_ECDSA_P256_SHA256).map_err(|err| {
            SecurityError::IdentityCorrupted(format!("invalid private key: {err}"))
        })?;
        Ok(Self {
            cert_der,
            key_der,
            cert_fp,
        })
    }
}

#[cfg(unix)]
fn restrict_private_file(path: &Path) {
    use std::os::unix::fs::PermissionsExt;
    if let Ok(metadata) = std::fs::metadata(path) {
        let mut permissions = metadata.permissions();
        permissions.set_mode(0o600);
        let _ = std::fs::set_permissions(path, permissions);
    }
}

#[cfg(not(unix))]
fn restrict_private_file(_path: &Path) {}

/// Peer information submitted when redeeming a pairing code.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PairingPeer {
    /// Stable peer device identifier.
    pub device_id: String,
    /// User-facing device name.
    pub device_name: String,
    /// Device type label, e.g. `ANDROID` / `DESKTOP`.
    pub device_type: String,
    /// Peer LAN IP address.
    pub ip_address: String,
    /// Peer QUIC control port.
    pub port: u16,
    /// Peer self-signed certificate fingerprint.
    pub cert_fp: String,
}

impl PairingPeer {
    /// Validates identifiers and fingerprint before trusting a peer.
    pub fn validate(&self) -> Result<(), SecurityError> {
        if self.device_id.trim().is_empty() {
            return Err(SecurityError::InvalidPairingData(
                "deviceId must not be empty".to_string(),
            ));
        }
        if self.device_name.trim().is_empty() {
            return Err(SecurityError::InvalidPairingData(
                "deviceName must not be empty".to_string(),
            ));
        }
        if self.cert_fp.trim().is_empty() {
            return Err(SecurityError::InvalidPairingData(
                "certFp must not be empty".to_string(),
            ));
        }
        Ok(())
    }
}

/// Trusted device row mirroring the Android Room `devices` entity.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TrustedDeviceRecord {
    /// Primary key (`devices.device_id`).
    pub device_id: String,
    /// `devices.device_name`.
    pub device_name: String,
    /// `devices.device_type`.
    pub device_type: String,
    /// `devices.ip_address`.
    pub ip_address: String,
    /// `devices.port`.
    pub port: u16,
    /// `devices.cert_fp` pinned during pairing.
    pub cert_fp: String,
    /// `devices.trusted`: always `true` for records produced by pairing.
    pub trusted: bool,
    /// `devices.last_seen_at` in Unix seconds.
    pub last_seen_at: u64,
    /// `devices.updated_at` in Unix seconds.
    pub updated_at: u64,
}

impl TrustedDeviceRecord {
    /// Builds a trusted record (`trusted = true`) from a verified pairing peer.
    pub fn from_verified_peer(peer: &PairingPeer, now_unix: u64) -> Self {
        Self {
            device_id: peer.device_id.trim().to_string(),
            device_name: peer.device_name.trim().to_string(),
            device_type: peer.device_type.trim().to_string(),
            ip_address: peer.ip_address.trim().to_string(),
            port: peer.port,
            cert_fp: peer.cert_fp.trim().to_ascii_lowercase(),
            trusted: true,
            last_seen_at: now_unix,
            updated_at: now_unix,
        }
    }
}

/// Persistence boundary for trusted devices.
///
/// The Android host implements this trait on top of the Room `devices` table
/// (`DeviceDao.insert` / `DeviceDao.update` with `trusted = true`); tests and
/// standalone Rust nodes use [`MemoryTrustedDeviceStore`].
pub trait TrustedDeviceStore: Send + Sync {
    /// Returns true only when `cert_fp` belongs to a trusted device.
    fn is_cert_trusted(&self, cert_fp: &str) -> bool;

    /// Writes or updates a trusted device row.
    fn record_trusted(&self, record: TrustedDeviceRecord) -> Result<(), SecurityError>;

    /// Looks up a non-revoked trusted device by id.
    fn get_trusted(&self, device_id: &str) -> Option<TrustedDeviceRecord>;

    /// Lists trusted devices sorted by name and id.
    fn trusted_devices(&self) -> Vec<TrustedDeviceRecord>;
}

/// Thread-safe in-memory implementation of [`TrustedDeviceStore`].
#[derive(Debug, Default)]
pub struct MemoryTrustedDeviceStore {
    records: RwLock<HashMap<String, TrustedDeviceRecord>>,
}

impl MemoryTrustedDeviceStore {
    /// Creates an empty store.
    pub fn new() -> Self {
        Self::default()
    }

    /// Number of trusted records currently stored.
    pub fn len(&self) -> usize {
        self.records
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .values()
            .filter(|record| record.trusted)
            .count()
    }

    /// Returns true when no trusted device is stored.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

impl TrustedDeviceStore for MemoryTrustedDeviceStore {
    fn is_cert_trusted(&self, cert_fp: &str) -> bool {
        let needle = cert_fp.trim();
        if needle.is_empty() {
            return false;
        }
        self.records
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .values()
            .any(|record| {
                record.trusted && record.cert_fp.eq_ignore_ascii_case(needle)
            })
    }

    fn record_trusted(&self, mut record: TrustedDeviceRecord) -> Result<(), SecurityError> {
        if record.device_id.trim().is_empty() || record.cert_fp.trim().is_empty() {
            return Err(SecurityError::InvalidPairingData(
                "trusted device requires deviceId and certFp".to_string(),
            ));
        }
        record.trusted = true;
        record.cert_fp = record.cert_fp.trim().to_ascii_lowercase();
        self.records
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .insert(record.device_id.clone(), record);
        Ok(())
    }

    fn get_trusted(&self, device_id: &str) -> Option<TrustedDeviceRecord> {
        self.records
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .get(device_id)
            .filter(|record| record.trusted)
            .cloned()
    }

    fn trusted_devices(&self) -> Vec<TrustedDeviceRecord> {
        let mut devices: Vec<TrustedDeviceRecord> = self
            .records
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .values()
            .filter(|record| record.trusted)
            .cloned()
            .collect();
        devices.sort_by(|a, b| {
            a.device_name
                .cmp(&b.device_name)
                .then_with(|| a.device_id.cmp(&b.device_id))
        });
        devices
    }
}

/// Public metadata of a freshly created pairing session.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PairingSessionInfo {
    /// Opaque session identifier sent with the pairing claim.
    pub session_id: String,
    /// Six-digit dynamic code shown to the user on the responder device.
    pub code: String,
    /// Remaining lifetime of the session.
    pub expires_in: Duration,
}

#[derive(Debug, Clone)]
struct PendingPairingSession {
    code: String,
    expected_cert_fp: Option<String>,
    created_at: Instant,
    ttl: Duration,
    attempts_remaining: u8,
    locked: bool,
}

/// Generates and validates 6-digit dynamic pairing codes.
pub fn generate_pairing_code() -> String {
    let value = rand::thread_rng().gen_range(0..1_000_000u32);
    format!("{value:06}")
}

/// Parses a six-digit pairing code (ASCII digits only).
pub fn parse_pairing_code(raw: &str) -> Result<String, SecurityError> {
    let trimmed = raw.trim();
    if trimmed.len() != PAIRING_CODE_DIGITS || !trimmed.bytes().all(|b| b.is_ascii_digit()) {
        return Err(SecurityError::InvalidPairingData(
            "pairing code must be exactly 6 digits".to_string(),
        ));
    }
    Ok(trimmed.to_string())
}

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    let mut diff = a.len() ^ b.len();
    let max_len = a.len().max(b.len());
    for index in 0..max_len {
        let left = *a.get(index).unwrap_or(&0);
        let right = *b.get(index).unwrap_or(&0);
        diff |= (left ^ right) as usize;
    }
    diff == 0
}

fn random_session_id() -> String {
    let mut bytes = [0u8; 16];
    rand::thread_rng().fill(&mut bytes[..]);
    hex::encode(bytes)
}

/// State machine for first-time 6-digit pairing-code authorization.
pub struct PairingManager {
    store: Arc<dyn TrustedDeviceStore>,
    pending: Mutex<HashMap<String, PendingPairingSession>>,
    ttl: Duration,
    max_attempts: u8,
}

impl PairingManager {
    /// Creates a manager using default TTL and attempt limits.
    pub fn new(store: Arc<dyn TrustedDeviceStore>) -> Self {
        Self::with_config(
            store,
            DEFAULT_PAIRING_TTL,
            DEFAULT_MAX_PAIRING_ATTEMPTS,
        )
    }

    /// Creates a manager with custom session lifetime and attempt limit.
    pub fn with_config(
        store: Arc<dyn TrustedDeviceStore>,
        ttl: Duration,
        max_attempts: u8,
    ) -> Self {
        Self {
            store,
            pending: Mutex::new(HashMap::new()),
            ttl,
            max_attempts: max_attempts.max(1),
        }
    }

    /// Creates a new pending pairing session with a random 6-digit code.
    pub fn create_session(&self) -> PairingSessionInfo {
        self.insert_session(generate_pairing_code(), None)
    }

    /// Creates a session whose code must also be bound to an expected peer
    /// certificate fingerprint (for example from discovery TXT `certFp`).
    pub fn create_session_for_cert(
        &self,
        expected_cert_fp: Option<&str>,
    ) -> PairingSessionInfo {
        let expected = expected_cert_fp
            .map(str::trim)
            .filter(|fp| !fp.is_empty())
            .map(str::to_ascii_lowercase);
        self.insert_session(generate_pairing_code(), expected)
    }

    /// Creates a pending session with a caller-supplied 6-digit code.
    pub fn create_session_with_code(
        &self,
        code: &str,
    ) -> Result<PairingSessionInfo, SecurityError> {
        let code = parse_pairing_code(code)?;
        Ok(self.insert_session(code, None))
    }

    fn insert_session(
        &self,
        code: String,
        expected_cert_fp: Option<String>,
    ) -> PairingSessionInfo {
        let session_id = random_session_id();
        let ttl = self.ttl;
        let session = PendingPairingSession {
            code: code.clone(),
            expected_cert_fp,
            created_at: Instant::now(),
            ttl,
            attempts_remaining: self.max_attempts,
            locked: false,
        };
        self.pending
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .insert(session_id.clone(), session);
        PairingSessionInfo {
            session_id,
            code,
            expires_in: ttl,
        }
    }

    /// Number of pending (not yet expired/pruned) sessions; mainly diagnostic.
    pub fn pending_count(&self) -> usize {
        self.pending
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .len()
    }

    /// Verifies the 6-digit code for `session_id` and, on success, records the
    /// peer certificate fingerprint as a trusted device (`trusted = true`).
    pub fn verify_pairing(
        &self,
        session_id: &str,
        code: &str,
        peer: PairingPeer,
        now_unix: u64,
    ) -> Result<TrustedDeviceRecord, SecurityError> {
        peer.validate()?;
        let code = code.trim();
        let outcome = {
            let mut pending = self
                .pending
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            let session = match pending.get_mut(session_id) {
                Some(session) => session,
                None => {
                    return Err(SecurityError::UnknownPairingSession(
                        session_id.to_string(),
                    ))
                }
            };
            if session.created_at.elapsed() >= session.ttl {
                pending.remove(session_id);
                return Err(SecurityError::PairingExpired);
            }
            if session.locked {
                return Err(SecurityError::PairingLockedOut);
            }
            if let Some(expected) = &session.expected_cert_fp {
                if !expected.eq_ignore_ascii_case(peer.cert_fp.trim()) {
                    session.attempts_remaining = session.attempts_remaining.saturating_sub(1);
                    if session.attempts_remaining == 0 {
                        session.locked = true;
                        return Err(SecurityError::PairingLockedOut);
                    }
                    return Err(SecurityError::PairingCertificateMismatch);
                }
            }
            if !constant_time_eq(code.as_bytes(), session.code.as_bytes()) {
                session.attempts_remaining = session.attempts_remaining.saturating_sub(1);
                if session.attempts_remaining == 0 {
                    session.locked = true;
                    return Err(SecurityError::PairingLockedOut);
                }
                return Err(SecurityError::PairingCodeMismatch {
                    attempts_remaining: session.attempts_remaining,
                });
            }
            pending.remove(session_id);
            true
        };
        debug_assert!(outcome);
        let record = TrustedDeviceRecord::from_verified_peer(&peer, now_unix);
        self.store.record_trusted(record.clone())?;
        Ok(record)
    }

    /// Returns the backing trusted-device store.
    pub fn store(&self) -> Arc<dyn TrustedDeviceStore> {
        Arc::clone(&self.store)
    }
}

#[allow(deprecated)]
fn default_crypto_provider() -> Arc<rustls::crypto::CryptoProvider> {
    Arc::new(rustls::crypto::ring::default_provider())
}

/// rustls server-certificate verifier pinned to trusted device fingerprints.
#[derive(Clone)]
pub struct PinnedServerCertVerifier {
    store: Arc<dyn TrustedDeviceStore>,
    provider: Arc<rustls::crypto::CryptoProvider>,
}

impl fmt::Debug for PinnedServerCertVerifier {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PinnedServerCertVerifier")
            .field("store", &"<trusted device store>")
            .finish()
    }
}

impl PinnedServerCertVerifier {
    /// Creates a verifier using the ring crypto provider.
    pub fn new(store: Arc<dyn TrustedDeviceStore>) -> Self {
        Self::with_provider(store, default_crypto_provider())
    }

    /// Creates a verifier with an explicit crypto provider.
    pub fn with_provider(
        store: Arc<dyn TrustedDeviceStore>,
        provider: Arc<rustls::crypto::CryptoProvider>,
    ) -> Self {
        Self { store, provider }
    }
}

impl ServerCertVerifier for PinnedServerCertVerifier {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _server_name: &ServerName<'_>,
        _ocsp_response: &[u8],
        _now: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        let fp = certificate_fingerprint(end_entity.as_ref());
        if self.store.is_cert_trusted(&fp) {
            Ok(ServerCertVerified::assertion())
        } else {
            Err(rustls::Error::InvalidCertificate(
                CertificateError::UnknownIssuer,
            ))
        }
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls12_signature(
            message,
            cert,
            dss,
            &self.provider.signature_verification_algorithms,
        )
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls13_signature(
            message,
            cert,
            dss,
            &self.provider.signature_verification_algorithms,
        )
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.provider
            .signature_verification_algorithms
            .supported_schemes()
    }
}

/// rustls client-certificate verifier pinned to trusted device fingerprints.
#[derive(Clone)]
pub struct PinnedClientCertVerifier {
    store: Arc<dyn TrustedDeviceStore>,
    provider: Arc<rustls::crypto::CryptoProvider>,
    root_hint_subjects: Vec<DistinguishedName>,
}

impl fmt::Debug for PinnedClientCertVerifier {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PinnedClientCertVerifier")
            .field("store", &"<trusted device store>")
            .finish()
    }
}

impl PinnedClientCertVerifier {
    /// Creates a verifier using the ring crypto provider.
    pub fn new(store: Arc<dyn TrustedDeviceStore>) -> Self {
        Self::with_provider(store, default_crypto_provider())
    }

    /// Creates a verifier with an explicit crypto provider.
    pub fn with_provider(
        store: Arc<dyn TrustedDeviceStore>,
        provider: Arc<rustls::crypto::CryptoProvider>,
    ) -> Self {
        Self {
            store,
            provider,
            root_hint_subjects: Vec::new(),
        }
    }
}

impl ClientCertVerifier for PinnedClientCertVerifier {
    fn offer_client_auth(&self) -> bool {
        true
    }

    fn client_auth_mandatory(&self) -> bool {
        true
    }

    fn root_hint_subjects(&self) -> &[DistinguishedName] {
        &self.root_hint_subjects
    }

    fn verify_client_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _now: UnixTime,
    ) -> Result<ClientCertVerified, rustls::Error> {
        let fp = certificate_fingerprint(end_entity.as_ref());
        if self.store.is_cert_trusted(&fp) {
            Ok(ClientCertVerified::assertion())
        } else {
            Err(rustls::Error::InvalidCertificate(
                CertificateError::UnknownIssuer,
            ))
        }
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls12_signature(
            message,
            cert,
            dss,
            &self.provider.signature_verification_algorithms,
        )
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls13_signature(
            message,
            cert,
            dss,
            &self.provider.signature_verification_algorithms,
        )
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.provider
            .signature_verification_algorithms
            .supported_schemes()
    }
}

/// Builds a mutual-TLS server config that only accepts trusted client certs.
pub fn build_server_tls_config(
    identity: &DeviceIdentity,
    store: Arc<dyn TrustedDeviceStore>,
) -> Result<Arc<rustls::ServerConfig>, SecurityError> {
    let provider = default_crypto_provider();
    let verifier = Arc::new(PinnedClientCertVerifier::with_provider(
        store,
        Arc::clone(&provider),
    ));
    let config = rustls::ServerConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()?
        .with_client_cert_verifier(verifier)
        .with_single_cert(identity.certificate_chain(), identity.private_key_der())?;
    Ok(Arc::new(config))
}

/// Builds a mutual-TLS client config that only accepts trusted server certs.
pub fn build_client_tls_config(
    identity: &DeviceIdentity,
    store: Arc<dyn TrustedDeviceStore>,
) -> Result<Arc<rustls::ClientConfig>, SecurityError> {
    let provider = default_crypto_provider();
    let verifier = Arc::new(PinnedServerCertVerifier::with_provider(
        store,
        Arc::clone(&provider),
    ));
    let config = rustls::ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()?
        .dangerous()
        .with_custom_certificate_verifier(verifier)
        .with_client_auth_cert(identity.certificate_chain(), identity.private_key_der())?;
    Ok(Arc::new(config))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;
    use std::thread;

    fn peer(device_id: &str, name: &str, cert_fp: &str) -> PairingPeer {
        PairingPeer {
            device_id: device_id.to_string(),
            device_name: name.to_string(),
            device_type: "ANDROID".to_string(),
            ip_address: "192.168.1.20".to_string(),
            port: 47890,
            cert_fp: cert_fp.to_string(),
        }
    }

    fn drive_handshake(
        client_config: Arc<rustls::ClientConfig>,
        server_config: Arc<rustls::ServerConfig>,
    ) -> Result<(), Box<dyn std::error::Error>> {
        let server_name = ServerName::try_from("vplib.local")?;
        let mut client = rustls::ClientConnection::new(client_config, server_name)?;
        let mut server = rustls::ServerConnection::new(server_config)?;
        let mut client_buf = Vec::new();
        let mut server_buf = Vec::new();

        for _ in 0..64 {
            while client.wants_write() {
                client.write_tls(&mut client_buf)?;
            }
            while server.wants_write() {
                server.write_tls(&mut server_buf)?;
            }

            let mut progressed = false;
            if !client_buf.is_empty() {
                let mut cursor = Cursor::new(client_buf.as_slice());
                while (cursor.position() as usize) < client_buf.len() {
                    let read = server.read_tls(&mut cursor)?;
                    if read == 0 {
                        break;
                    }
                    server.process_new_packets()?;
                }
                client_buf.clear();
                progressed = true;
            }
            if !server_buf.is_empty() {
                let mut cursor = Cursor::new(server_buf.as_slice());
                while (cursor.position() as usize) < server_buf.len() {
                    let read = client.read_tls(&mut cursor)?;
                    if read == 0 {
                        break;
                    }
                    client.process_new_packets()?;
                }
                server_buf.clear();
                progressed = true;
            }

            if !client.is_handshaking() && !server.is_handshaking() {
                return Ok(());
            }
            if !progressed && !client.wants_write() && !server.wants_write() {
                break;
            }
        }
        if !client.is_handshaking() && !server.is_handshaking() {
            Ok(())
        } else {
            Err("handshake did not complete".into())
        }
    }

    #[test]
    fn generates_persists_and_reloads_ecdsa_p256_identity() {
        let dir = tempfile::tempdir().expect("tempdir");
        let first = DeviceIdentity::load_or_create(dir.path()).expect("create identity");
        assert_eq!(first.cert_fp().len(), 64);
        assert_eq!(
            certificate_fingerprint(first.cert_der()),
            first.cert_fp()
        );
        assert!(!first.cert_der().is_empty());
        assert!(!first.key_der().is_empty());

        let identity_file = identity_path(dir.path());
        assert!(identity_file.exists());
        assert!(!dir.path().join("device_identity.json.tmp").exists());

        let reloaded = DeviceIdentity::load_or_create(dir.path()).expect("reload");
        assert_eq!(first, reloaded);
        let loaded = DeviceIdentity::load(dir.path()).expect("load");
        assert_eq!(first, loaded);

        let other_dir = tempfile::tempdir().expect("tempdir 2");
        let other = DeviceIdentity::load_or_create(other_dir.path()).expect("other");
        assert_ne!(first.cert_fp(), other.cert_fp());
    }

    #[test]
    fn corrupted_identity_is_rejected_without_overwriting() {
        let dir = tempfile::tempdir().expect("tempdir");
        let identity_file = identity_path(dir.path());
        std::fs::write(&identity_file, b"not-valid-json").expect("write garbage");

        let err = DeviceIdentity::load_or_create(dir.path()).expect_err("must fail");
        assert!(matches!(err, SecurityError::Json(_)));
        assert_eq!(
            std::fs::read(&identity_file).expect("read"),
            b"not-valid-json"
        );

        // Tampered fingerprint inside an otherwise valid identity file is rejected.
        let valid = DeviceIdentity::generate().expect("generate");
        valid.save(dir.path()).expect("save");
        let text = std::fs::read_to_string(&identity_file).expect("read identity");
        let mut json: serde_json::Value = serde_json::from_str(&text).expect("json");
        json["cert_fp"] = serde_json::Value::String("0".repeat(64));
        std::fs::write(&identity_file, serde_json::to_vec(&json).expect("encode"))
            .expect("write tampered");
        let err = DeviceIdentity::load(dir.path()).expect_err("tampered fp must fail");
        assert!(matches!(err, SecurityError::IdentityCorrupted(_)));

        let missing_dir = tempfile::tempdir().expect("tempdir missing");
        let err = DeviceIdentity::load(missing_dir.path()).expect_err("missing");
        assert!(matches!(err, SecurityError::IdentityNotFound(_)));
    }

    #[test]
    fn generated_pairing_codes_are_six_digits() {
        for _ in 0..64 {
            let code = generate_pairing_code();
            assert_eq!(code.len(), PAIRING_CODE_DIGITS);
            assert!(code.bytes().all(|b| b.is_ascii_digit()));
            assert_eq!(parse_pairing_code(&code).expect("parse"), code);
        }
        assert!(parse_pairing_code("12345").is_err());
        assert!(parse_pairing_code("1234567").is_err());
        assert!(parse_pairing_code("12a456").is_err());
        assert!(parse_pairing_code("").is_err());
    }

    #[test]
    fn pairing_accepts_only_correct_code_and_records_trusted_device() {
        let store = Arc::new(MemoryTrustedDeviceStore::new());
        let manager = PairingManager::new(store.clone() as Arc<dyn TrustedDeviceStore>);
        let session = manager
            .create_session_with_code("042917")
            .expect("session");
        let candidate = peer("peer-tablet", "书房平板", "AbCd1234");

        let err = manager
            .verify_pairing(&session.session_id, "042918", candidate.clone(), 1_700_000_000)
            .expect_err("wrong code must fail");
        assert!(matches!(
            err,
            SecurityError::PairingCodeMismatch {
                attempts_remaining: 4
            }
        ));
        assert!(store.is_empty());
        assert!(!store.is_cert_trusted("abcd1234"));

        let record = manager
            .verify_pairing(&session.session_id, "042917", candidate.clone(), 1_700_000_000)
            .expect("correct code");
        assert!(record.trusted);
        assert_eq!(record.device_id, "peer-tablet");
        assert_eq!(record.device_name, "书房平板");
        assert_eq!(record.cert_fp, "abcd1234");
        assert_eq!(record.updated_at, 1_700_000_000);
        assert!(store.is_cert_trusted("abcd1234"));
        assert!(store.is_cert_trusted("ABCD1234"));
        assert_eq!(store.len(), 1);
        let stored = store.get_trusted("peer-tablet").expect("stored");
        assert_eq!(stored, record);
        assert_eq!(store.trusted_devices(), vec![record]);

        // A redeemed session cannot be replayed.
        let replay = manager
            .verify_pairing(&session.session_id, "042917", candidate, 1_700_000_001)
            .expect_err("replay must fail");
        assert!(matches!(replay, SecurityError::UnknownPairingSession(_)));
    }

    #[test]
    fn pairing_locks_out_after_wrong_codes_and_expires() {
        let store = Arc::new(MemoryTrustedDeviceStore::new());
        let manager = PairingManager::with_config(
            store.clone() as Arc<dyn TrustedDeviceStore>,
            Duration::from_secs(30),
            2,
        );
        let session = manager.create_session_with_code("111111").expect("session");
        let candidate = peer("peer-a", "A", "fp-a");

        let first = manager
            .verify_pairing(&session.session_id, "222222", candidate.clone(), 10)
            .expect_err("first wrong");
        assert!(matches!(
            first,
            SecurityError::PairingCodeMismatch {
                attempts_remaining: 1
            }
        ));
        let second = manager
            .verify_pairing(&session.session_id, "222222", candidate.clone(), 10)
            .expect_err("second wrong");
        assert!(matches!(second, SecurityError::PairingLockedOut));
        let locked = manager
            .verify_pairing(&session.session_id, "111111", candidate.clone(), 10)
            .expect_err("locked even with correct code");
        assert!(matches!(locked, SecurityError::PairingLockedOut));
        assert!(store.is_empty());

        let expiring = PairingManager::with_config(
            store.clone() as Arc<dyn TrustedDeviceStore>,
            Duration::from_millis(5),
            3,
        );
        let short = expiring.create_session_with_code("333333").expect("short");
        thread::sleep(Duration::from_millis(20));
        let expired = expiring
            .verify_pairing(&short.session_id, "333333", candidate, 10)
            .expect_err("expired");
        assert!(matches!(expired, SecurityError::PairingExpired));
        assert!(store.is_empty());
    }

    #[test]
    fn pairing_rejects_mismatched_expected_cert_fp() {
        let store = Arc::new(MemoryTrustedDeviceStore::new());
        let manager = PairingManager::new(store.clone() as Arc<dyn TrustedDeviceStore>);
        let session = manager.create_session_for_cert(Some("expected-fp"));
        assert!(session.code.len() == 6);

        let err = manager
            .verify_pairing(
                &session.session_id,
                &session.code,
                peer("peer-x", "X", "forged-fp"),
                42,
            )
            .expect_err("fingerprint mismatch");
        assert!(matches!(err, SecurityError::PairingCertificateMismatch));
        assert!(store.is_empty());

        let record = manager
            .verify_pairing(
                &session.session_id,
                &session.code,
                peer("peer-x", "X", "EXPECTED-FP"),
                42,
            )
            .expect("matching fp");
        assert_eq!(record.cert_fp, "expected-fp");
        assert!(store.is_cert_trusted("expected-fp"));
    }

    #[test]
    fn tls_handshake_accepts_trusted_pair_and_rejects_forged_certificates() {
        let server = DeviceIdentity::generate().expect("server identity");
        let client = DeviceIdentity::generate().expect("client identity");
        let forged = DeviceIdentity::generate().expect("forged identity");

        let server_store = Arc::new(MemoryTrustedDeviceStore::new());
        let client_store = Arc::new(MemoryTrustedDeviceStore::new());
        let server_trust: Arc<dyn TrustedDeviceStore> = server_store.clone();
        let client_trust: Arc<dyn TrustedDeviceStore> = client_store.clone();
        server_store
            .record_trusted(TrustedDeviceRecord::from_verified_peer(
                &peer("client", "客厅电脑", client.cert_fp()),
                1,
            ))
            .expect("trust client");
        client_store
            .record_trusted(TrustedDeviceRecord::from_verified_peer(
                &peer("server", "书房平板", server.cert_fp()),
                1,
            ))
            .expect("trust server");

        let server_cfg = build_server_tls_config(&server, Arc::clone(&server_trust))
            .expect("server config");
        let client_cfg = build_client_tls_config(&client, Arc::clone(&client_trust))
            .expect("client config");
        drive_handshake(client_cfg, server_cfg).expect("trusted handshake succeeds");

        // Client presents an unknown/forged certificate: server TLS layer rejects.
        let forged_client_cfg = build_client_tls_config(&forged, Arc::clone(&client_trust))
            .expect("forged client config");
        let server_cfg = build_server_tls_config(&server, Arc::clone(&server_trust))
            .expect("server config again");
        let result = drive_handshake(forged_client_cfg, server_cfg);
        assert!(result.is_err(), "forged client certificate must be rejected");

        // Server presents an unknown/forged certificate: client TLS layer rejects.
        let forged_server_cfg = build_server_tls_config(&forged, Arc::clone(&server_trust))
            .expect("forged server config");
        let client_cfg = build_client_tls_config(&client, Arc::clone(&client_trust))
            .expect("client config again");
        let result = drive_handshake(client_cfg, forged_server_cfg);
        assert!(result.is_err(), "forged server certificate must be rejected");
    }

    #[test]
    fn wrong_pairing_code_leaves_connection_rejected_at_tls_handshake() {
        let server = DeviceIdentity::generate().expect("server identity");
        let client = DeviceIdentity::generate().expect("client identity");
        let server_store = Arc::new(MemoryTrustedDeviceStore::new());
        let client_store = Arc::new(MemoryTrustedDeviceStore::new());
        let server_trust: Arc<dyn TrustedDeviceStore> = server_store.clone();
        let client_trust: Arc<dyn TrustedDeviceStore> = client_store.clone();
        client_store
            .record_trusted(TrustedDeviceRecord::from_verified_peer(
                &peer("server", "书房平板", server.cert_fp()),
                1,
            ))
            .expect("trust server");

        let manager = PairingManager::new(server_store.clone() as Arc<dyn TrustedDeviceStore>);
        let session = manager.create_session_with_code("654321").expect("session");
        let candidate = peer("client-tablet", "客厅平板", client.cert_fp());
        let rejected = manager
            .verify_pairing(&session.session_id, "111111", candidate.clone(), 100)
            .expect_err("wrong pairing code");
        assert!(matches!(
            rejected,
            SecurityError::PairingCodeMismatch { .. }
        ));
        assert!(!server_store.is_cert_trusted(client.cert_fp()));

        // Because pairing failed the client cert is untrusted, so the rustls
        // server rejects the connection during the handshake.
        let server_cfg = build_server_tls_config(&server, Arc::clone(&server_trust))
            .expect("server config");
        let client_cfg = build_client_tls_config(&client, Arc::clone(&client_trust))
            .expect("client config");
        assert!(
            drive_handshake(client_cfg, server_cfg).is_err(),
            "unpaired client must fail TLS handshake"
        );

        let fresh = manager.create_session_with_code("777777").expect("fresh session");
        manager
            .verify_pairing(&fresh.session_id, "777777", candidate, 100)
            .expect("correct code pairs peer");
        assert!(server_store.is_cert_trusted(client.cert_fp()));
        let server_cfg = build_server_tls_config(&server, Arc::clone(&server_trust))
            .expect("server config after pairing");
        let client_cfg = build_client_tls_config(&client, Arc::clone(&client_trust))
            .expect("client config after pairing");
        drive_handshake(client_cfg, server_cfg)
            .expect("paired client completes TLS handshake");
    }
}