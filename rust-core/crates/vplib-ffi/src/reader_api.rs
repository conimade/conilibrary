//! V2.2 reader appearance API exposed through UniFFI (T-2207).
//!
//! Bridges [`ReaderAppearanceConfig`] to UDL DTOs, exposes preset catalogs,
//! WCAG contrast checks and the one-click text contrast optimizer, and merges
//! LAN-synced remote appearance with Last-Write-Wins semantics.

use std::time::{SystemTime, UNIX_EPOCH};

use vplib_common::config::appearance::{
    PAPER_COLOR_PRESETS, QUICK_APPEARANCE_PRESETS, TEXT_COLOR_PRESETS,
};
use vplib_common::config::color_math::{check_contrast, suggest_readable_text_hex};
use vplib_common::config::appearance::normalize_hex;
use vplib_common::config::{PaperTextureId, ReaderAppearanceConfig};

use crate::dto::{
    AppearanceContrastReportDto, PaperColorPresetDto, QuickAppearancePresetDto,
    ReaderAppearanceDto, TextColorPresetDto,
};

/// Current wall-clock time in Unix milliseconds.
pub fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis() as i64)
        .unwrap_or(0)
}

/// Convert a UDL DTO into the shared appearance config (normalized).
pub fn dto_to_config(dto: &ReaderAppearanceDto) -> ReaderAppearanceConfig {
    let mut config = ReaderAppearanceConfig {
        paper_color_preset: dto.paper_color_preset.clone(),
        paper_color_hex: dto.paper_color_hex.clone(),
        custom_paper_history: dto.custom_paper_history.clone(),
        text_color_preset: dto.text_color_preset.clone(),
        text_color_hex: dto.text_color_hex.clone(),
        custom_text_history: dto.custom_text_history.clone(),
        paper_texture_id: PaperTextureId::parse_id(&dto.paper_texture_id)
            .unwrap_or_default(),
        texture_intensity: dto.texture_intensity as f32,
        texture_scale: dto.texture_scale as f32,
        updated_at_ms: dto.updated_at_ms,
    };
    if let Some(hex) = normalize_hex(&dto.paper_color_hex) {
        config.set_paper_color(&hex);
    }
    if let Some(hex) = normalize_hex(&dto.text_color_hex) {
        config.set_text_color(&hex);
    }
    config.paper_color_preset = dto.paper_color_preset.clone();
    config.text_color_preset = dto.text_color_preset.clone();
    config.normalize();
    config
}

/// Convert the shared appearance config into a UDL DTO.
pub fn config_to_dto(config: &ReaderAppearanceConfig) -> ReaderAppearanceDto {
    ReaderAppearanceDto {
        paper_color_preset: config.paper_color_preset.clone(),
        paper_color_hex: config.paper_color_hex.clone(),
        custom_paper_history: config.custom_paper_history.clone(),
        text_color_preset: config.text_color_preset.clone(),
        text_color_hex: config.text_color_hex.clone(),
        custom_text_history: config.custom_text_history.clone(),
        paper_texture_id: config.paper_texture_id.as_str().to_string(),
        texture_intensity: f64::from(config.texture_intensity),
        texture_scale: f64::from(config.texture_scale),
        updated_at_ms: config.updated_at_ms,
    }
}

/// Built-in paper color presets.
pub fn paper_color_preset_dtos() -> Vec<PaperColorPresetDto> {
    PAPER_COLOR_PRESETS
        .iter()
        .map(|preset| PaperColorPresetDto {
            id: preset.id.to_string(),
            name_zh: preset.name_zh.to_string(),
            hex: preset.hex.to_string(),
        })
        .collect()
}

/// Built-in text color presets.
pub fn text_color_preset_dtos() -> Vec<TextColorPresetDto> {
    TEXT_COLOR_PRESETS
        .iter()
        .map(|preset| TextColorPresetDto {
            id: preset.id.to_string(),
            name_zh: preset.name_zh.to_string(),
            hex: preset.hex.to_string(),
        })
        .collect()
}

/// Quick combination presets.
pub fn quick_appearance_preset_dtos() -> Vec<QuickAppearancePresetDto> {
    QUICK_APPEARANCE_PRESETS
        .iter()
        .map(|preset| QuickAppearancePresetDto {
            id: preset.id.to_string(),
            name_zh: preset.name_zh.to_string(),
            paper_color_preset: preset.paper_color_preset.to_string(),
            paper_color_hex: preset.paper_color_hex.to_string(),
            text_color_preset: preset.text_color_preset.to_string(),
            text_color_hex: preset.text_color_hex.to_string(),
            paper_texture_id: preset.paper_texture_id.as_str().to_string(),
            texture_intensity: f64::from(preset.texture_intensity),
            texture_scale: f64::from(preset.texture_scale),
        })
        .collect()
}

/// WCAG contrast report for a paper/text hex pair.
pub fn contrast_report(paper_hex: &str, text_hex: &str) -> AppearanceContrastReportDto {
    let report = check_contrast(paper_hex, text_hex);
    AppearanceContrastReportDto {
        paper_hex: report.paper_hex,
        text_hex: report.text_hex,
        ratio: f64::from(report.ratio),
        is_low_contrast: report.is_low_contrast,
        meets_aa: report.meets_aa,
        suggested_text_hex: report.suggested_text_hex,
    }
}

/// One-click readability optimizer keeping the text hue/saturation.
pub fn optimize_text_contrast(paper_hex: &str, text_hex: &str) -> String {
    suggest_readable_text_hex(paper_hex, text_hex)
}

/// Normalize a local edit and advance `updated_at_ms` so the change wins LWW.
pub fn apply_local_update(
    current: &ReaderAppearanceConfig,
    mut next: ReaderAppearanceConfig,
) -> ReaderAppearanceConfig {
    next.normalize();
    let now = now_ms();
    if next.updated_at_ms <= current.updated_at_ms {
        next.updated_at_ms = now.max(current.updated_at_ms.saturating_add(1));
    }
    next
}

/// Last-Write-Wins merge of a remote appearance config into the local one.
/// Equal timestamps converge deterministically on the canonical JSON order.
pub fn merge_remote_appearance(
    local: &ReaderAppearanceConfig,
    remote: &ReaderAppearanceConfig,
) -> (ReaderAppearanceConfig, bool) {
    let mut local_norm = local.clone();
    local_norm.normalize();
    let mut remote_norm = remote.clone();
    remote_norm.normalize();
    let remote_wins = if remote_norm.updated_at_ms != local_norm.updated_at_ms {
        remote_norm.updated_at_ms > local_norm.updated_at_ms
    } else {
        let key = |config: &ReaderAppearanceConfig| {
            serde_json::to_string(config).unwrap_or_default()
        };
        key(&remote_norm) > key(&local_norm)
    };
    if remote_wins {
        (remote_norm, true)
    } else {
        (local_norm, false)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dto_roundtrip_normalizes_hex_and_clamps_params() {
        let dto = ReaderAppearanceDto {
            paper_color_preset: None,
            paper_color_hex: "#f3e9d2".to_string(),
            custom_paper_history: vec!["#aabbcc".to_string()],
            text_color_preset: Some("ancient_brown".to_string()),
            text_color_hex: "#3b2e22".to_string(),
            custom_text_history: vec![],
            paper_texture_id: "xuan".to_string(),
            texture_intensity: 2.5,
            texture_scale: 0.1,
            updated_at_ms: 123,
        };
        let config = dto_to_config(&dto);
        assert_eq!(config.paper_color_hex, "#F3E9D2");
        assert_eq!(config.text_color_hex, "#3B2E22");
        assert_eq!(config.paper_texture_id, PaperTextureId::Xuan);
        assert_eq!(config.texture_intensity, 1.0);
        assert_eq!(config.texture_scale, 0.5);
        let back = config_to_dto(&config);
        assert_eq!(back.paper_texture_id, "xuan");
        assert_eq!(back.custom_paper_history, vec!["#AABBCC".to_string()]);
        assert_eq!(back.updated_at_ms, 123);
    }

    #[test]
    fn preset_catalogs_and_contrast_helpers_expose_v22_contract() {
        assert_eq!(paper_color_preset_dtos().len(), 8);
        assert_eq!(text_color_preset_dtos().len(), 7);
        assert_eq!(quick_appearance_preset_dtos().len(), 4);

        let report = contrast_report("#FFFFFF", "#000000");
        assert!((report.ratio - 21.0).abs() < 0.01);
        assert!(!report.is_low_contrast);
        assert!(report.meets_aa);

        let low = contrast_report("#FFFFFF", "#F0F0F0");
        assert!(low.is_low_contrast);
        assert!(!low.meets_aa);
        let optimized = optimize_text_contrast("#FFFFFF", "#F0F0F0");
        let after = contrast_report("#FFFFFF", &optimized);
        assert!(after.meets_aa, "optimized {optimized} ratio {}", after.ratio);
    }

    #[test]
    fn local_update_advances_timestamp_and_lww_merge_picks_newer() {
        let current = ReaderAppearanceConfig::default();
        let mut next = current.clone();
        next.set_paper_color("#F3E9D2");
        let updated = apply_local_update(&current, next);
        assert!(updated.updated_at_ms > current.updated_at_ms);

        let mut older_remote = ReaderAppearanceConfig::default();
        older_remote.set_paper_color("#FFFFFF");
        older_remote.updated_at_ms = 1;
        let (merged, remote_wins) = merge_remote_appearance(&updated, &older_remote);
        assert!(!remote_wins);
        assert_eq!(merged.paper_color_hex, "#F3E9D2");

        let mut newer_remote = ReaderAppearanceConfig::default();
        newer_remote.set_text_color("#C8CCD0");
        newer_remote.updated_at_ms = updated.updated_at_ms + 10;
        let (merged, remote_wins) = merge_remote_appearance(&updated, &newer_remote);
        assert!(remote_wins);
        assert_eq!(merged.text_color_hex, "#C8CCD0");

        // Equal timestamps converge to the same winner from both directions.
        let mut a = ReaderAppearanceConfig::default();
        a.set_paper_color("#FFFFFF");
        a.updated_at_ms = 50;
        let mut b = ReaderAppearanceConfig::default();
        b.set_text_color("#3B2E22");
        b.updated_at_ms = 50;
        let ab = merge_remote_appearance(&a, &b).0;
        let ba = merge_remote_appearance(&b, &a).0;
        assert_eq!(ab, ba);
    }
}
