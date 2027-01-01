//! V2.2 end-to-end appearance regression tests (T-2210).
//!
//! Covers: three-way independent switching, restart persistence, low-contrast
//! repair, offline paper texture cache generation and cross-device LWW merge.

use vplib_common::config::appearance::{
    paper_color_preset_by_id, text_color_preset_by_id, PaperTextureId, ReaderAppearanceConfig,
};
use vplib_common::config::color_math::{check_contrast, wcag_contrast_ratio};
use vplib_common::db::settings::{load_reader_appearance, save_reader_appearance};
use vplib_common::db::Database;
use vplib_reader::texture::{load_or_bake_paper_texture, paper_texture_cache_file};
use vplib_reader::ReaderTheme;

#[test]
fn three_way_switching_never_resets_siblings() {
    let mut config = ReaderAppearanceConfig::default();
    config.set_paper_color(paper_color_preset_by_id("bean_green").unwrap().hex);
    config.set_text_color(text_color_preset_by_id("ancient_brown").unwrap().hex);
    config.set_paper_texture(PaperTextureId::Xuan, 0.8, 1.75);
    let paper_after = config.paper_color_hex.clone();
    let text_after = config.text_color_hex.clone();

    // Switch paper only; text and texture stay put.
    config.set_paper_color("#f3e9d2");
    assert_eq!(config.paper_color_hex, "#F3E9D2");
    assert_eq!(config.text_color_hex, text_after);
    assert_eq!(config.paper_texture_id, PaperTextureId::Xuan);
    assert_eq!((config.texture_intensity, config.texture_scale), (0.8, 1.75));

    // Switch text only; paper and texture stay put.
    config.set_text_color("#c8ccd0");
    assert_eq!(config.paper_color_hex, "#F3E9D2");
    assert_eq!(config.text_color_hex, "#C8CCD0");
    assert_eq!(config.paper_texture_id, PaperTextureId::Xuan);

    // Switch texture only; both colors stay put.
    config.set_paper_texture(PaperTextureId::Kraft, 0.5, 1.25);
    assert_eq!(config.paper_color_hex, "#F3E9D2");
    assert_eq!(config.text_color_hex, "#C8CCD0");
    assert_eq!(config.paper_texture_id, PaperTextureId::Kraft);
    assert_eq!((config.texture_intensity, config.texture_scale), (0.5, 1.25));
    let _ = paper_after;

    // Custom color history keeps only the 4 most recent values, newest first.
    for hex in ["#111111", "#222222", "#333333", "#444444", "#555555"] {
        config.record_custom_paper_color(hex);
    }
    assert_eq!(
        config.custom_paper_history,
        vec!["#555555", "#444444", "#333333", "#222222"]
    );
}

#[test]
fn restart_persistence_roundtrip() {
    let dir = tempfile::tempdir().unwrap();
    let db_path = dir.path().join("library_v2.db");
    let mut config = ReaderAppearanceConfig::default();
    config.set_paper_color("#1e2022");
    config.set_text_color("#e5dec9");
    config.set_paper_texture(PaperTextureId::Laid, 0.65, 1.5);
    config.record_custom_paper_color("#abcdef");
    config.record_custom_text_color("#123456");
    config.updated_at_ms = 1_700_000_123_456;

    {
        let db = Database::open(&db_path).unwrap();
        let saved = save_reader_appearance(db.connection(), &config).unwrap();
        assert_eq!(saved, config);
    }
    // Simulated app restart: reopen the same SQLite file.
    let reopened = Database::open(&db_path).unwrap();
    let loaded = load_reader_appearance(reopened.connection()).unwrap();
    assert_eq!(loaded, config);

    // Second write updates without resetting other dimensions.
    let mut changed = loaded.clone();
    changed.set_paper_texture(PaperTextureId::Linen, 0.2, 2.0);
    changed.updated_at_ms += 1000;
    save_reader_appearance(reopened.connection(), &changed).unwrap();
    drop(reopened);
    let third = Database::open(&db_path).unwrap();
    let reloaded = load_reader_appearance(third.connection()).unwrap();
    assert_eq!(reloaded.paper_color_hex, "#1E2022");
    assert_eq!(reloaded.text_color_hex, "#E5DEC9");
    assert_eq!(reloaded.paper_texture_id, PaperTextureId::Linen);
}

#[test]
fn low_contrast_detection_and_repair_reaches_aa() {
    // Near-white text on ivory paper must be flagged low contrast.
    let report = check_contrast("#FBF9F5", "#FFFDF5");
    assert!(report.is_low_contrast);
    assert!(!report.meets_aa);
    assert!(report.ratio < 3.0);
    assert!(report.suggested_text_hex.starts_with('#'));
    assert!(
        wcag_contrast_ratio("#FBF9F5", &report.suggested_text_hex) >= 4.5,
        "suggested {} should meet AA on ivory",
        report.suggested_text_hex
    );

    // Dark paper with dark text: repair must move lightness the other way.
    let dark = check_contrast("#1E2022", "#101010");
    assert!(dark.is_low_contrast);
    assert!(wcag_contrast_ratio("#1E2022", &dark.suggested_text_hex) >= 4.5);

    // Already-readable pair is left untouched.
    let good = check_contrast("#FBF9F5", "#181818");
    assert!(good.meets_aa);
    assert!(!good.is_low_contrast);
    assert_eq!(good.suggested_text_hex, "#181818");

    // ReaderTheme mirrors appearance colors for text/highlight rendering.
    let mut config = ReaderAppearanceConfig::default();
    config.set_paper_color("#F3E9D2");
    config.set_text_color("#3B2E22");
    let theme = ReaderTheme::from_appearance(&config);
    assert_eq!((theme.background.r, theme.background.g, theme.background.b), (243, 233, 210));
    assert_eq!((theme.foreground.r, theme.foreground.g, theme.foreground.b), (59, 46, 34));
}

#[test]
fn offline_paper_texture_cache_is_generated_and_reused() {
    let dir = tempfile::tempdir().unwrap();
    for id in [
        PaperTextureId::Cotton,
        PaperTextureId::Xuan,
        PaperTextureId::Laid,
        PaperTextureId::Linen,
        PaperTextureId::Kraft,
    ] {
        let first = load_or_bake_paper_texture(dir.path(), id);
        assert_eq!(first.size, 512);
        assert_eq!(first.pixels.len(), 512 * 512 * 4);
        let cache_file = paper_texture_cache_file(dir.path(), id);
        assert!(cache_file.exists(), "baked texture should be cached on disk");

        // Second load must come from disk and match the first bake byte for byte.
        let second = load_or_bake_paper_texture(dir.path(), id);
        assert_eq!(first.pixels, second.pixels);
    }
    // None is neutral and never touches the cache.
    let none = load_or_bake_paper_texture(dir.path(), PaperTextureId::None);
    assert_eq!(none.size, 512);
    assert!(none.pixels.chunks_exact(4).all(|px| px[0] == 128 && px[3] == 0));
}

#[cfg(feature = "library")]
#[test]
fn sync_payload_roundtrip_and_lww_merge() {
    use vplib_common::config::PaperTextureId;
    use vplib_sync::sync_payload::{merge_appearance_lww, SyncPayload};

    let mut local = ReaderAppearanceConfig::default();
    local.set_paper_color("#E4EFE7");
    local.set_paper_texture(PaperTextureId::Cotton, 0.3, 1.0);
    local.updated_at_ms = 1_000;

    let mut remote = local.clone();
    remote.set_paper_color("#1E2022");
    remote.set_text_color("#C8CCD0");
    remote.updated_at_ms = 2_000;

    // MessagePack envelope roundtrip keeps all decoupled fields.
    let payload = SyncPayload::preferences("android-phone", remote.clone());
    let encoded = payload.encode_msgpack().unwrap();
    let decoded = SyncPayload::decode_msgpack(&encoded).unwrap();
    assert_eq!(decoded.appearance(), Some(&remote));

    // Newer remote wins and applies.
    let newer = merge_appearance_lww(&local, &remote);
    assert!(newer.applied_remote);
    assert_eq!(newer.config.paper_color_hex, "#1E2022");
    assert_eq!(newer.config.text_color_hex, "#C8CCD0");
    assert_eq!(newer.config.paper_texture_id, PaperTextureId::Cotton);

    // Older remote is ignored.
    let older = merge_appearance_lww(&remote, &local);
    assert!(!older.applied_remote);
    assert_eq!(older.config.paper_color_hex, "#1E2022");

    // Equal timestamps converge to the same winner from both sides.
    let mut a = local.clone();
    let mut b = local.clone();
    a.set_paper_color("#F3E9D2");
    b.set_paper_color("#EAECEF");
    a.updated_at_ms = 5_000;
    b.updated_at_ms = 5_000;
    let ab = merge_appearance_lww(&a, &b);
    let ba = merge_appearance_lww(&b, &a);
    assert_eq!(ab.config, ba.config);
    assert_eq!(ab.applied_remote, !ba.applied_remote);
}
