//! SQLite-backed [`TrustedDeviceStore`] using the shared `devices` table.
//!
//! The security layer uses Unix **seconds** (`TrustedDeviceRecord`), while the
//! Room-isomorphic desktop schema stores Unix **milliseconds** in
//! `last_seen_at` / `updated_at` and an `i32` port. Conversions are lossless
//! for all realistic timestamps/ports and are covered by unit tests.

use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

use vplib_sync::security::{SecurityError, TrustedDeviceRecord, TrustedDeviceStore};

use crate::db::schema::DeviceEntity;
use crate::db::{Database, DbError};

/// Database-backed trusted device store. Opens its own SQLite connection so
/// the network worker threads can verify pinned certificates independently of
/// the UI thread's connection.
pub struct DbTrustedDeviceStore {
    db: Mutex<Database>,
    local_device_id: String,
}

impl std::fmt::Debug for DbTrustedDeviceStore {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DbTrustedDeviceStore")
            .field("local_device_id", &self.local_device_id)
            .finish_non_exhaustive()
    }
}

impl DbTrustedDeviceStore {
    /// Opens a dedicated connection to the library database at `db_path`.
    pub fn open(db_path: &std::path::Path, local_device_id: impl Into<String>) -> Result<Self, DbError> {
        let db = Database::open(db_path)?;
        Ok(Self::from_database(db, local_device_id))
    }

    /// Wraps an already opened database handle.
    pub fn from_database(db: Database, local_device_id: impl Into<String>) -> Self {
        Self {
            db: Mutex::new(db),
            local_device_id: local_device_id.into(),
        }
    }

    fn lock_db(&self) -> std::sync::MutexGuard<'_, Database> {
        self.db
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// Lists every non-deleted device row (trusted or not).
    pub fn all_devices(&self) -> Vec<TrustedDeviceRecord> {
        let db = self.lock_db();
        let Ok(mut stmt) = db
            .connection()
            .prepare("SELECT * FROM devices WHERE is_deleted = 0 ORDER BY device_name ASC, device_id ASC")
        else {
            return Vec::new();
        };
        let Ok(rows) = stmt.query_map([], DeviceEntity::from_row) else {
            return Vec::new();
        };
        let mut records: Vec<TrustedDeviceRecord> =
            rows.flatten().map(|row| device_to_record(&row)).collect();
        sort_records(&mut records);
        records
    }
}

fn sort_records(records: &mut [TrustedDeviceRecord]) {
    records.sort_by(|a, b| {
        a.device_name
            .cmp(&b.device_name)
            .then_with(|| a.device_id.cmp(&b.device_id))
    });
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|value| i64::try_from(value.as_millis()).unwrap_or(i64::MAX))
        .unwrap_or(0)
}

fn secs_to_ms(seconds: u64) -> i64 {
    i64::try_from(seconds.saturating_mul(1000)).unwrap_or(i64::MAX)
}

fn ms_to_secs(milliseconds: i64) -> u64 {
    u64::try_from(milliseconds.max(0) / 1000).unwrap_or(0)
}

fn device_to_record(device: &DeviceEntity) -> TrustedDeviceRecord {
    TrustedDeviceRecord {
        device_id: device.device_id.clone(),
        device_name: device.device_name.clone(),
        device_type: device.device_type.clone(),
        ip_address: device.ip_address.clone(),
        port: u16::try_from(device.port).unwrap_or(0),
        cert_fp: device.cert_fp.clone(),
        trusted: device.trusted && !device.is_deleted,
        last_seen_at: ms_to_secs(device.last_seen_at),
        updated_at: ms_to_secs(device.updated_at),
    }
}

fn record_to_device(record: &TrustedDeviceRecord) -> DeviceEntity {
    DeviceEntity {
        device_id: record.device_id.clone(),
        device_name: record.device_name.clone(),
        device_type: record.device_type.clone(),
        ip_address: record.ip_address.clone(),
        port: i32::from(record.port),
        cert_fp: record.cert_fp.trim().to_ascii_lowercase(),
        trusted: record.trusted,
        last_seen_at: secs_to_ms(record.last_seen_at),
        updated_at: secs_to_ms(record.updated_at),
        is_deleted: false,
        deleted_at: None,
    }
}

impl TrustedDeviceStore for DbTrustedDeviceStore {
    fn is_cert_trusted(&self, cert_fp: &str) -> bool {
        let needle = cert_fp.trim();
        if needle.is_empty() {
            return false;
        }
        self.trusted_devices()
            .iter()
            .any(|record| record.cert_fp.eq_ignore_ascii_case(needle))
    }

    fn record_trusted(&self, record: TrustedDeviceRecord) -> Result<(), SecurityError> {
        if record.device_id.trim().is_empty() || record.cert_fp.trim().is_empty() {
            return Err(SecurityError::InvalidPairingData(
                "trusted device requires device_id and cert_fp".to_string(),
            ));
        }
        let mut entity = record_to_device(&record);
        entity.trusted = true;
        let mut db = self.lock_db();
        let existing = db
            .load_device(&entity.device_id)
            .map_err(|err| SecurityError::InvalidPairingData(err.to_string()))?;
        if let Some(existing) = existing {
            entity.last_seen_at = entity.last_seen_at.max(existing.last_seen_at);
            entity.updated_at = entity.updated_at.max(existing.updated_at);
        }
        let logged_at = now_ms().max(entity.updated_at);
        db.upsert_device(&entity, &self.local_device_id, logged_at)
            .map_err(|err| SecurityError::InvalidPairingData(err.to_string()))
    }

    fn get_trusted(&self, device_id: &str) -> Option<TrustedDeviceRecord> {
        let db = self.lock_db();
        let device = db.load_device(device_id).ok()??;
        if device.is_deleted || !device.trusted {
            return None;
        }
        Some(device_to_record(&device))
    }

    fn trusted_devices(&self) -> Vec<TrustedDeviceRecord> {
        let db = self.lock_db();
        let Ok(mut stmt) = db
            .connection()
            .prepare("SELECT * FROM devices WHERE trusted = 1 AND is_deleted = 0 ORDER BY device_name ASC, device_id ASC")
        else {
            return Vec::new();
        };
        let Ok(rows) = stmt.query_map([], DeviceEntity::from_row) else {
            return Vec::new();
        };
        let mut records: Vec<TrustedDeviceRecord> =
            rows.flatten().map(|row| device_to_record(&row)).collect();
        sort_records(&mut records);
        records
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    fn temp_store() -> (tempfile::TempDir, DbTrustedDeviceStore) {
        let dir = tempfile::tempdir().unwrap();
        let db_path = dir.path().join("ConiLibrary").join("library.db");
        let store = DbTrustedDeviceStore::open(&db_path, "windows-desktop").unwrap();
        (dir, store)
    }

    #[test]
    fn trusted_devices_roundtrip_through_sqlite_with_millisecond_timestamps() {
        let (_dir, store) = temp_store();
        let record = TrustedDeviceRecord {
            device_id: "android-pixel-9".to_owned(),
            device_name: "Pixel 9 Pro".to_owned(),
            device_type: "ANDROID".to_owned(),
            ip_address: "192.168.1.42".to_owned(),
            port: 47891,
            cert_fp: "AB".repeat(32),
            trusted: true,
            last_seen_at: 1_700_000_090,
            updated_at: 1_700_000_090,
        };
        store.record_trusted(record.clone()).unwrap();
        assert!(store.is_cert_trusted(&record.cert_fp.to_ascii_lowercase()));
        assert!(!store.is_cert_trusted("ff".repeat(32).as_str()));
        let fetched = store.get_trusted("android-pixel-9").unwrap();
        assert_eq!(fetched.device_id, record.device_id);
        assert_eq!(fetched.cert_fp, record.cert_fp.to_ascii_lowercase());
        assert_eq!(fetched.last_seen_at, record.last_seen_at);
        assert_eq!(fetched.port, record.port);
        assert!(fetched.trusted);
        assert_eq!(store.trusted_devices().len(), 1);

        // Verify the on-disk row uses Unix milliseconds like Android Room.
        let db = store.lock_db();
        let row = db.load_device("android-pixel-9").unwrap().unwrap();
        assert_eq!(row.last_seen_at, 1_700_000_090_000);
        assert_eq!(row.updated_at, 1_700_000_090_000);
        assert_eq!(row.port, 47891);
        drop(db);

        // Tombstoned devices are no longer considered trusted.
        let mut db = store.lock_db();
        assert!(db
            .soft_delete_device("android-pixel-9", "windows-desktop", 1_700_000_200_000)
            .unwrap());
        drop(db);
        assert!(!store.is_cert_trusted(&record.cert_fp));
        assert!(store.get_trusted("android-pixel-9").is_none());
        assert!(store.trusted_devices().is_empty());
    }

    #[test]
    fn pairing_manager_records_verified_peer_into_database_store() {
        use vplib_sync::security::{PairingManager, PairingPeer};

        let (_dir, store) = temp_store();
        let store = Arc::new(store);
        let manager = PairingManager::new(store.clone());
        let session = manager.create_session();
        assert_eq!(session.code.len(), 6);
        let peer = PairingPeer {
            device_id: "android-tablet".to_owned(),
            device_name: "小米平板".to_owned(),
            device_type: "ANDROID".to_owned(),
            ip_address: "192.168.1.55".to_owned(),
            port: 47891,
            cert_fp: "cd".repeat(32),
        };
        let record = manager
            .verify_pairing(&session.session_id, &session.code, peer, 1_700_001_000)
            .unwrap();
        assert!(record.trusted);
        assert_eq!(store.get_trusted("android-tablet").unwrap().port, 47891);
        assert!(store.is_cert_trusted(&"cd".repeat(32)));
    }
}
