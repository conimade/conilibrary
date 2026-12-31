//! Shared reader configuration models (V2.2 appearance system).

pub mod appearance;

pub use appearance::{
    matching_paper_preset_id, matching_text_preset_id, normalize_hex, paper_color_preset_by_id,
    quick_appearance_preset_by_id, text_color_preset_by_id, PaperColorPreset, PaperTextureId,
    QuickAppearancePreset, ReaderAppearanceConfig, TextColorPreset, CUSTOM_COLOR_HISTORY_LIMIT,
    DEFAULT_PAPER_COLOR_HEX, DEFAULT_PAPER_COLOR_PRESET, DEFAULT_TEXTURE_INTENSITY,
    DEFAULT_TEXTURE_SCALE, DEFAULT_TEXT_COLOR_HEX, DEFAULT_TEXT_COLOR_PRESET,
    MAX_TEXTURE_INTENSITY, MAX_TEXTURE_SCALE, MIN_TEXTURE_INTENSITY, MIN_TEXTURE_SCALE,
    PAPER_COLOR_PRESETS, QUICK_APPEARANCE_PRESETS, TEXT_COLOR_PRESETS,
};
