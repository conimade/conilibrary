//! V2.2 appearance sync payload and Last-Write-Wins merge.
//!
//! `SyncPayload::Preferences` carries the serialized [`ReaderAppearanceConfig`]
//! with its `updated_at_ms` timestamp. Two devices merge with LWW: the config
//! with the newer timestamp wins; equal timestamps fall back to a deterministic
//! canonical comparison so both nodes always converge to the same result.

use serde::{Deserialize, Serialize};
use thiserror::Error;
use vplib_common::config::ReaderAppearanceConfig;

/// Version tag of the preference sync envelope.
pub const SYNC_PAYLOAD_VERSION: u16 = 2;

/// Errors produced while encoding or decoding sync payloads.
#[derive(Debug, Error)]
pub enum SyncPayloadError {
    /// MessagePack encoding failed.
    #[error("encode error: {0}")]
    Encode(#[from] rmp_serde::encode::Error),
    /// MessagePack decoding failed.
    #[error("decode error: {0}")]
    Decode(#[from] rmp_serde::decode::Error),
}

/// Device preference state carried inside the LAN sync envelope.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SyncPreferencesPayload {
    /// Payload schema version.
    #[serde(default = "default_version")]
    pub version: u16,
    /// Device that produced this state.
    #[serde(default)]
    pub device_id: String,
    /// Decoupled reader appearance with its `updated_at_ms` timestamp.
    #[serde(default)]
    pub appearance: ReaderAppearanceConfig,
}

fn default_version() -> u16 {
    SYNC_PAYLOAD_VERSION
}

/// Sync state payload exchanged between devices.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SyncPayload {
    /// Reader appearance preferences (paper color, text color, paper texture).
    Preferences(SyncPreferencesPayload),
}

impl SyncPayload {
    /// Build a preferences payload for `device_id`.
    pub fn preferences(device_id: impl Into<String>, appearance: ReaderAppearanceConfig) -> Self {
        Self::Preferences(SyncPreferencesPayload {
            version: SYNC_PAYLOAD_VERSION,
            device_id: device_id.into(),
            appearance,
        })
    }

    /// Encode to MessagePack for the QUIC control stream.
    pub fn encode_msgpack(&self) -> Result<Vec<u8>, SyncPayloadError> {
        Ok(rmp_serde::to_vec_named(self)?)
    }

    /// Decode from a MessagePack frame.
    pub fn decode_msgpack(bytes: &[u8]) -> Result<Self, SyncPayloadError> {
        Ok(rmp_serde::from_slice(bytes)?)
    }

    /// Appearance carried by this payload, when it is a preferences payload.
    pub fn appearance(&self) -> Option<&ReaderAppearanceConfig> {
        match self {
            Self::Preferences(prefs) => Some(&prefs.appearance),
        }
    }
}

/// Result of a Last-Write-Wins appearance merge.
#[derive(Debug, Clone, PartialEq)]
pub struct AppearanceMerge {
    /// Winning configuration, normalized.
    pub config: ReaderAppearanceConfig,
    /// True when the remote configuration replaced the local one.
    pub applied_remote: bool,
}

/// Merge local and remote appearance configs with Last-Write-Wins by
/// `updated_at_ms`. Equal timestamps use a deterministic canonical tie-break.
pub fn merge_appearance_lww(
    local: &ReaderAppearanceConfig,
    remote: &ReaderAppearanceConfig,
) -> AppearanceMerge {
    let mut local_norm = local.clone();
    local_norm.normalize();
    let mut remote_norm = remote.clone();
    remote_norm.normalize();

    let applied_remote = if remote_norm.updated_at_ms > local_norm.updated_at_ms {
        true
    } else if remote_norm.updated_at_ms < local_norm.updated_at_ms {
        false
    } else {
        canonical_key(&remote_norm) > canonical_key(&local_norm)
    };

    let mut winner = if applied_remote {
        remote_norm
    } else {
        local_norm
    };
    winner.normalize();
    AppearanceMerge {
        config: winner,
        applied_remote,
    }
}

fn canonical_key(config: &ReaderAppearanceConfig) -> String {
    serde_json::to_string(config).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::env;
    use std::fs;
    use std::path::PathBuf;
    use vplib_common::config::PaperTextureId;
    use vplib_common::db::settings::{load_reader_appearance, save_reader_appearance};
    use vplib_common::db::Database;

    fn node(name: &str) -> (PathBuf, Database) {
        let dir = env::temp_dir().join(format!(
            "conilib_sync_payload_{}_{}",
            name,
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let db = Database::open(dir.join("library_v2.db")).unwrap();
        (dir, db)
    }

    #[test]
    fn two_nodes_merge_appearance_with_lww_and_persist() {
        let (dir_a, db_a) = node("a");
        let (dir_b, db_b) = node("b");

        // Node A: old timestamp changes paper and texture.
        let mut a = load_reader_appearance(db_a.connection()).unwrap();
        a.set_paper_color("#F3E9D2");
        a.set_paper_texture(PaperTextureId::Xuan, 0.55, 1.25);
        a.updated_at_ms = 1_000;
        save_reader_appearance(db_a.connection(), &a).unwrap();

        // Node B: newer timestamp changes text color and paper color.
        let mut b = load_reader_appearance(db_b.connection()).unwrap();
        b.set_text_color("#C8CCD0");
        b.set_paper_color("#1E2022");
        b.updated_at_ms = 2_000;
        save_reader_appearance(db_b.connection(), &b).unwrap();

        // Sync A -> B: B has the newer timestamp, so B keeps its config.
        let payload = SyncPayload::preferences("node-a", a.clone());
        let frame = payload.encode_msgpack().unwrap();
        let decoded = SyncPayload::decode_msgpack(&frame).unwrap();
        let remote = decoded.appearance().unwrap();
        let merge = merge_appearance_lww(&b, remote);
        assert!(!merge.applied_remote);
        assert_eq!(merge.config.updated_at_ms, 2_000);
        assert_eq!(merge.config.text_color_hex, "#C8CCD0");
        assert_eq!(merge.config.paper_color_hex, "#1E2022");

        // Sync B -> A: remote (B) is newer, so A is overwritten and persisted.
        let payload_b = SyncPayload::preferences("node-b", b.clone());
        let frame_b = payload_b.encode_msgpack().unwrap();
        let remote_b = SyncPayload::decode_msgpack(&frame_b).unwrap();
        let merge_a = merge_appearance_lww(&a, remote_b.appearance().unwrap());
        assert!(merge_a.applied_remote);
        let persisted_a = save_reader_appearance(db_a.connection(), &merge_a.config).unwrap();
        assert_eq!(persisted_a, b);
        assert_eq!(load_reader_appearance(db_a.connection()).unwrap(), b);

        // A later edit on A (newer timestamp) wins when pushed back to B.
        let mut a2 = persisted_a;
        a2.set_paper_color("#E4EFE7");
        a2.set_text_color("#2C2C2C");
        a2.set_paper_texture(PaperTextureId::Kraft, 0.9, 1.5);
        a2.updated_at_ms = 3_000;
        save_reader_appearance(db_a.connection(), &a2).unwrap();
        let frame2 = SyncPayload::preferences("node-a", a2.clone())
            .encode_msgpack()
            .unwrap();
        let remote2 = SyncPayload::decode_msgpack(&frame2).unwrap();
        let merge_b = merge_appearance_lww(&b, remote2.appearance().unwrap());
        assert!(merge_b.applied_remote);
        let persisted_b = save_reader_appearance(db_b.connection(), &merge_b.config).unwrap();
        assert_eq!(persisted_b.paper_color_hex, "#E4EFE7");
        assert_eq!(persisted_b.text_color_hex, "#2C2C2C");
        assert_eq!(persisted_b.paper_texture_id, PaperTextureId::Kraft);
        assert_eq!(persisted_b.updated_at_ms, 3_000);

        let _ = fs::remove_dir_all(dir_a);
        let _ = fs::remove_dir_all(dir_b);
    }

    #[test]
    fn equal_timestamps_converge_deterministically_on_both_nodes() {
        let mut x = ReaderAppearanceConfig::default();
        x.set_paper_color("#FFFFFF");
        x.updated_at_ms = 5_000;
        let mut y = ReaderAppearanceConfig::default();
        y.set_text_color("#3B2E22");
        y.updated_at_ms = 5_000;

        let xy = merge_appearance_lww(&x, &y);
        let yx = merge_appearance_lww(&y, &x);
        assert_eq!(xy.config, yx.config);
        assert_ne!(xy.applied_remote, yx.applied_remote);
    }

    #[test]
    fn payload_roundtrips_through_msgpack() {
        let mut config = ReaderAppearanceConfig::default();
        config.set_paper_color("#F3E9D2");
        config.set_paper_texture(PaperTextureId::Linen, 0.7, 1.6);
        config.record_custom_paper_color("#aabbcc");
        config.updated_at_ms = 123_456;
        let payload = SyncPayload::preferences("tablet", config.clone());
        let encoded = payload.encode_msgpack().unwrap();
        let decoded = SyncPayload::decode_msgpack(&encoded).unwrap();
        assert_eq!(decoded, payload);
        assert_eq!(decoded.appearance().unwrap(), &config);
    }
}
