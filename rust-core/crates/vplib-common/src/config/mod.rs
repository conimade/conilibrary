//! Shared reader configuration models (V2.2 appearance system).

pub mod appearance;
pub mod color_math;

pub use color_math::{
    check_contrast, hsl_to_linear, is_low_contrast, linear_channel_to_srgb, linear_to_hex,
    linear_to_hsl, linear_to_srgb, meets_wcag_aa, mix_linear, parse_hex_rgb,
    relative_luminance_hex, relative_luminance_linear, rgb_to_hex, srgb_channel_to_linear,
    srgb_to_linear, suggest_readable_text_hex, try_hex_to_linear, wcag_contrast_ratio,
    ContrastReport, HighlightHue, ResolvedAppearancePalette,
    DARK_PAPER_LUMINANCE_THRESHOLD, TEXTURE_HEIGHT_MIDPOINT,
    WCAG_AA_NORMAL_RATIO, WCAG_LOW_CONTRAST_WARNING_RATIO,
};

pub use appearance::{
    matching_paper_preset_id, matching_text_preset_id, normalize_hex, paper_color_preset_by_id,
    quick_appearance_preset_by_id, text_color_preset_by_id, PaperColorPreset, PaperTextureId,
    QuickAppearancePreset, ReaderAppearanceConfig, TextColorPreset, CUSTOM_COLOR_HISTORY_LIMIT,
    DEFAULT_PAPER_COLOR_HEX, DEFAULT_PAPER_COLOR_PRESET, DEFAULT_TEXTURE_INTENSITY,
    DEFAULT_TEXTURE_SCALE, DEFAULT_TEXT_COLOR_HEX, DEFAULT_TEXT_COLOR_PRESET,
    MAX_TEXTURE_INTENSITY, MAX_TEXTURE_SCALE, MIN_TEXTURE_INTENSITY, MIN_TEXTURE_SCALE,
    PAPER_COLOR_PRESETS, QUICK_APPEARANCE_PRESETS, TEXT_COLOR_PRESETS,
};
