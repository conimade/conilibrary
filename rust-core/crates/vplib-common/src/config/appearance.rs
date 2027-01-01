//! Three-way decoupled reader appearance configuration (V2.2).
//!
//! Paper color, text color and paper texture are independent dimensions. Every
//! field carries a backward-compatible default so V2.0/V2.1 payloads (and older
//! JSON exports) deserialize cleanly to `ivory` + `ink_black` + `cotton` 35%.

use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Deserializer, Serialize};

/// Maximum number of custom colors retained in each LRU history list.
pub const CUSTOM_COLOR_HISTORY_LIMIT: usize = 4;

/// Default paper color (ivory).
pub const DEFAULT_PAPER_COLOR_HEX: &str = "#FBF9F5";
/// Default text color (ink black).
pub const DEFAULT_TEXT_COLOR_HEX: &str = "#181818";
/// Default preset identifiers.
pub const DEFAULT_PAPER_COLOR_PRESET: &str = "ivory";
pub const DEFAULT_TEXT_COLOR_PRESET: &str = "ink_black";
/// Default texture parameters.
pub const DEFAULT_TEXTURE_INTENSITY: f32 = 0.35;
pub const DEFAULT_TEXTURE_SCALE: f32 = 1.0;
/// Allowed texture parameter ranges.
pub const MIN_TEXTURE_INTENSITY: f32 = 0.0;
pub const MAX_TEXTURE_INTENSITY: f32 = 1.0;
pub const MIN_TEXTURE_SCALE: f32 = 0.5;
pub const MAX_TEXTURE_SCALE: f32 = 2.0;

/// Paper texture identifier: procedural presets plus the photo-extracted
/// sample paper library.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Hash)]
#[serde(rename_all = "snake_case")]
pub enum PaperTextureId {
    None,
    Cotton,
    Xuan,
    Laid,
    Linen,
    Kraft,
    #[serde(rename = "canvas_01")]
    Canvas01,
    #[serde(rename = "canvas_02")]
    Canvas02,
    #[serde(rename = "canvas_03")]
    Canvas03,
    #[serde(rename = "canvas_04")]
    Canvas04,
    #[serde(rename = "watercolor_01")]
    Watercolor01,
    #[serde(rename = "watercolor_02")]
    Watercolor02,
    #[serde(rename = "watercolor_03")]
    Watercolor03,
    #[serde(rename = "watercolor_04")]
    Watercolor04,
    #[serde(rename = "watercolor_05")]
    Watercolor05,
    #[serde(rename = "watercolor_06")]
    Watercolor06,
    #[serde(rename = "watercolor_07")]
    Watercolor07,
    #[serde(rename = "kraft_01")]
    Kraft01,
    #[serde(rename = "kraft_02")]
    Kraft02,
    #[serde(rename = "kraft_03")]
    Kraft03,
    #[serde(rename = "kraft_04")]
    Kraft04,
    #[serde(rename = "kraft_05")]
    Kraft05,
    #[serde(rename = "kraft_06")]
    Kraft06,
    #[serde(rename = "laid_01")]
    Laid01,
    #[serde(rename = "laid_02")]
    Laid02,
    #[serde(rename = "laid_03")]
    Laid03,
    #[serde(rename = "mulberry_01")]
    Mulberry01,
    #[serde(rename = "mulberry_02")]
    Mulberry02,
    #[serde(rename = "mulberry_03")]
    Mulberry03,
    #[serde(rename = "newsprint_01")]
    Newsprint01,
    #[serde(rename = "newsprint_02")]
    Newsprint02,
    #[serde(rename = "newsprint_03")]
    Newsprint03,
}

impl Default for PaperTextureId {
    fn default() -> Self {
        Self::Cotton
    }
}

impl PaperTextureId {
    /// Stable snake_case identifier used in JSON, SQLite and sync payloads.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::Cotton => "cotton",
            Self::Xuan => "xuan",
            Self::Laid => "laid",
            Self::Linen => "linen",
            Self::Kraft => "kraft",
            Self::Canvas01 => "canvas_01",
            Self::Canvas02 => "canvas_02",
            Self::Canvas03 => "canvas_03",
            Self::Canvas04 => "canvas_04",
            Self::Watercolor01 => "watercolor_01",
            Self::Watercolor02 => "watercolor_02",
            Self::Watercolor03 => "watercolor_03",
            Self::Watercolor04 => "watercolor_04",
            Self::Watercolor05 => "watercolor_05",
            Self::Watercolor06 => "watercolor_06",
            Self::Watercolor07 => "watercolor_07",
            Self::Kraft01 => "kraft_01",
            Self::Kraft02 => "kraft_02",
            Self::Kraft03 => "kraft_03",
            Self::Kraft04 => "kraft_04",
            Self::Kraft05 => "kraft_05",
            Self::Kraft06 => "kraft_06",
            Self::Laid01 => "laid_01",
            Self::Laid02 => "laid_02",
            Self::Laid03 => "laid_03",
            Self::Mulberry01 => "mulberry_01",
            Self::Mulberry02 => "mulberry_02",
            Self::Mulberry03 => "mulberry_03",
            Self::Newsprint01 => "newsprint_01",
            Self::Newsprint02 => "newsprint_02",
            Self::Newsprint03 => "newsprint_03",
        }
    }

    /// Chinese display name for the appearance panel.
    pub const fn name_zh(self) -> &'static str {
        match self {
            Self::None => "无纹路",
            Self::Cotton => "细棉纸",
            Self::Xuan => "宣纸",
            Self::Laid => "复古罗纹",
            Self::Linen => "亚麻布纹",
            Self::Kraft => "粗牛皮",
            Self::Canvas01 => "帆布纸 01",
            Self::Canvas02 => "帆布纸 02",
            Self::Canvas03 => "帆布纸 03",
            Self::Canvas04 => "帆布纸 04",
            Self::Watercolor01 => "冷压水彩纸 01",
            Self::Watercolor02 => "冷压水彩纸 02",
            Self::Watercolor03 => "冷压水彩纸 03",
            Self::Watercolor04 => "冷压水彩纸 04",
            Self::Watercolor05 => "冷压水彩纸 05",
            Self::Watercolor06 => "冷压水彩纸 06",
            Self::Watercolor07 => "冷压水彩纸 07",
            Self::Kraft01 => "牛皮纸 01",
            Self::Kraft02 => "牛皮纸 02",
            Self::Kraft03 => "牛皮纸 03",
            Self::Kraft04 => "牛皮纸 04",
            Self::Kraft05 => "牛皮纸 05",
            Self::Kraft06 => "牛皮纸 06",
            Self::Laid01 => "罗纹纸 01",
            Self::Laid02 => "罗纹纸 02",
            Self::Laid03 => "罗纹纸 03",
            Self::Mulberry01 => "桑皮纸 01",
            Self::Mulberry02 => "桑皮纸 02",
            Self::Mulberry03 => "桑皮纸 03",
            Self::Newsprint01 => "新闻纸 01",
            Self::Newsprint02 => "新闻纸 02",
            Self::Newsprint03 => "新闻纸 03",
        }
    }

    /// True when the texture is baked from a bundled paper sample photo.
    pub const fn is_photo_sample(self) -> bool {
        !matches!(
            self,
            Self::None | Self::Cotton | Self::Xuan | Self::Laid | Self::Linen | Self::Kraft
        )
    }

    /// All built-in textures in panel display order.
    pub const ALL: [Self; 32] = [
        Self::None,
        Self::Cotton,
        Self::Xuan,
        Self::Laid,
        Self::Linen,
        Self::Kraft,
        Self::Canvas01,
        Self::Canvas02,
        Self::Canvas03,
        Self::Canvas04,
        Self::Watercolor01,
        Self::Watercolor02,
        Self::Watercolor03,
        Self::Watercolor04,
        Self::Watercolor05,
        Self::Watercolor06,
        Self::Watercolor07,
        Self::Kraft01,
        Self::Kraft02,
        Self::Kraft03,
        Self::Kraft04,
        Self::Kraft05,
        Self::Kraft06,
        Self::Laid01,
        Self::Laid02,
        Self::Laid03,
        Self::Mulberry01,
        Self::Mulberry02,
        Self::Mulberry03,
        Self::Newsprint01,
        Self::Newsprint02,
        Self::Newsprint03,
    ];

    /// Parse a snake_case identifier, returning `None` for unknown values.
    pub fn parse_id(value: &str) -> Option<Self> {
        let key = value.trim().to_ascii_lowercase();
        Self::ALL.into_iter().find(|id| id.as_str() == key)
    }
}

impl fmt::Display for PaperTextureId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for PaperTextureId {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        Self::parse_id(s).ok_or_else(|| format!("unknown paper texture id: {s}"))
    }
}

/// Built-in paper color preset swatch.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PaperColorPreset {
    pub id: &'static str,
    pub name_zh: &'static str,
    pub hex: &'static str,
}

/// Built-in text color preset swatch.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TextColorPreset {
    pub id: &'static str,
    pub name_zh: &'static str,
    pub hex: &'static str,
}

/// Quick combination preset that fills all three dimensions at once.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct QuickAppearancePreset {
    pub id: &'static str,
    pub name_zh: &'static str,
    pub paper_color_preset: &'static str,
    pub paper_color_hex: &'static str,
    pub text_color_preset: &'static str,
    pub text_color_hex: &'static str,
    pub paper_texture_id: PaperTextureId,
    pub texture_intensity: f32,
    pub texture_scale: f32,
}

/// 8 built-in paper color presets (PRD §2.2).
pub const PAPER_COLOR_PRESETS: [PaperColorPreset; 8] = [
    PaperColorPreset {
        id: "white",
        name_zh: "纯白",
        hex: "#FFFFFF",
    },
    PaperColorPreset {
        id: "ivory",
        name_zh: "象牙白",
        hex: DEFAULT_PAPER_COLOR_HEX,
    },
    PaperColorPreset {
        id: "parchment",
        name_zh: "羊皮黄",
        hex: "#F3E9D2",
    },
    PaperColorPreset {
        id: "bean_green",
        name_zh: "豆沙绿",
        hex: "#E4EFE7",
    },
    PaperColorPreset {
        id: "warm_brown",
        name_zh: "暖茶棕",
        hex: "#E6D7C3",
    },
    PaperColorPreset {
        id: "cool_gray",
        name_zh: "冷灰雾",
        hex: "#EAECEF",
    },
    PaperColorPreset {
        id: "charcoal",
        name_zh: "深炭灰",
        hex: "#1E2022",
    },
    PaperColorPreset {
        id: "oled_black",
        name_zh: "OLED 纯黑",
        hex: "#000000",
    },
];

/// 7 built-in text color presets (PRD §2.3).
pub const TEXT_COLOR_PRESETS: [TextColorPreset; 7] = [
    TextColorPreset {
        id: "ink_black",
        name_zh: "浓墨黑",
        hex: DEFAULT_TEXT_COLOR_HEX,
    },
    TextColorPreset {
        id: "soft_charcoal",
        name_zh: "柔炭黑",
        hex: "#2C2C2C",
    },
    TextColorPreset {
        id: "ancient_brown",
        name_zh: "古籍褐",
        hex: "#3B2E22",
    },
    TextColorPreset {
        id: "pine_ash",
        name_zh: "松烟灰",
        hex: "#4A4F55",
    },
    TextColorPreset {
        id: "moonlight_silver",
        name_zh: "月光银",
        hex: "#C8CCD0",
    },
    TextColorPreset {
        id: "warm_cream",
        name_zh: "暖米白",
        hex: "#E5DEC9",
    },
    TextColorPreset {
        id: "amber",
        name_zh: "护眼琥珀",
        hex: "#D4A359",
    },
];

/// 4 quick combination capsule presets (PRD §2.5).
pub const QUICK_APPEARANCE_PRESETS: [QuickAppearancePreset; 4] = [
    QuickAppearancePreset {
        id: "default_ivory",
        name_zh: "默认象牙",
        paper_color_preset: "ivory",
        paper_color_hex: DEFAULT_PAPER_COLOR_HEX,
        text_color_preset: "ink_black",
        text_color_hex: DEFAULT_TEXT_COLOR_HEX,
        paper_texture_id: PaperTextureId::Cotton,
        texture_intensity: DEFAULT_TEXTURE_INTENSITY,
        texture_scale: DEFAULT_TEXTURE_SCALE,
    },
    QuickAppearancePreset {
        id: "ancient_parchment",
        name_zh: "古籍羊皮",
        paper_color_preset: "parchment",
        paper_color_hex: "#F3E9D2",
        text_color_preset: "ancient_brown",
        text_color_hex: "#3B2E22",
        paper_texture_id: PaperTextureId::Xuan,
        texture_intensity: 0.45,
        texture_scale: 1.0,
    },
    QuickAppearancePreset {
        id: "eye_care_green",
        name_zh: "护眼豆绿",
        paper_color_preset: "bean_green",
        paper_color_hex: "#E4EFE7",
        text_color_preset: "soft_charcoal",
        text_color_hex: "#2C2C2C",
        paper_texture_id: PaperTextureId::Cotton,
        texture_intensity: 0.3,
        texture_scale: 1.0,
    },
    QuickAppearancePreset {
        id: "night_ink",
        name_zh: "夜间墨黑",
        paper_color_preset: "charcoal",
        paper_color_hex: "#1E2022",
        text_color_preset: "moonlight_silver",
        text_color_hex: "#C8CCD0",
        paper_texture_id: PaperTextureId::Cotton,
        texture_intensity: 0.25,
        texture_scale: 1.0,
    },
];

/// Look up a built-in paper color preset by id.
pub fn paper_color_preset_by_id(id: &str) -> Option<&'static PaperColorPreset> {
    PAPER_COLOR_PRESETS.iter().find(|preset| preset.id == id)
}

/// Look up a built-in text color preset by id.
pub fn text_color_preset_by_id(id: &str) -> Option<&'static TextColorPreset> {
    TEXT_COLOR_PRESETS.iter().find(|preset| preset.id == id)
}

/// Look up a quick combination preset by id.
pub fn quick_appearance_preset_by_id(id: &str) -> Option<&'static QuickAppearancePreset> {
    QUICK_APPEARANCE_PRESETS
        .iter()
        .find(|preset| preset.id == id)
}

/// Return the id of a built-in paper color preset matching `hex`, if any.
pub fn matching_paper_preset_id(hex: &str) -> Option<&'static str> {
    let normalized = normalize_hex(hex)?;
    PAPER_COLOR_PRESETS
        .iter()
        .find(|preset| preset.hex == normalized)
        .map(|preset| preset.id)
}

/// Return the id of a built-in text color preset matching `hex`, if any.
pub fn matching_text_preset_id(hex: &str) -> Option<&'static str> {
    let normalized = normalize_hex(hex)?;
    TEXT_COLOR_PRESETS
        .iter()
        .find(|preset| preset.hex == normalized)
        .map(|preset| preset.id)
}

/// Reader appearance configuration (V2.2 three-way decoupled model).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ReaderAppearanceConfig {
    pub paper_color_preset: Option<String>,
    pub paper_color_hex: String,
    #[serde(deserialize_with = "deserialize_history")]
    pub custom_paper_history: Vec<String>,

    pub text_color_preset: Option<String>,
    pub text_color_hex: String,
    #[serde(deserialize_with = "deserialize_history")]
    pub custom_text_history: Vec<String>,

    pub paper_texture_id: PaperTextureId,
    #[serde(deserialize_with = "deserialize_intensity")]
    pub texture_intensity: f32,
    #[serde(deserialize_with = "deserialize_scale")]
    pub texture_scale: f32,

    pub updated_at_ms: i64,
}

impl Default for ReaderAppearanceConfig {
    fn default() -> Self {
        Self {
            paper_color_preset: Some(DEFAULT_PAPER_COLOR_PRESET.to_owned()),
            paper_color_hex: DEFAULT_PAPER_COLOR_HEX.to_owned(),
            custom_paper_history: Vec::new(),
            text_color_preset: Some(DEFAULT_TEXT_COLOR_PRESET.to_owned()),
            text_color_hex: DEFAULT_TEXT_COLOR_HEX.to_owned(),
            custom_text_history: Vec::new(),
            paper_texture_id: PaperTextureId::Cotton,
            texture_intensity: DEFAULT_TEXTURE_INTENSITY,
            texture_scale: DEFAULT_TEXTURE_SCALE,
            updated_at_ms: 0,
        }
    }
}

impl ReaderAppearanceConfig {
    /// Clamp numeric parameters and sanitize both custom color history lists.
    pub fn normalize(&mut self) {
        self.texture_intensity = clamp_intensity(self.texture_intensity);
        self.texture_scale = clamp_scale(self.texture_scale);
        self.custom_paper_history = normalize_history(&self.custom_paper_history);
        self.custom_text_history = normalize_history(&self.custom_text_history);
    }

    /// Record a custom paper color in the 4-slot LRU history (most recent first).
    pub fn record_custom_paper_color(&mut self, hex: &str) -> bool {
        if let Some(normalized) = normalize_hex(hex) {
            push_lru(&mut self.custom_paper_history, normalized);
            true
        } else {
            false
        }
    }

    /// Record a custom text color in the 4-slot LRU history (most recent first).
    pub fn record_custom_text_color(&mut self, hex: &str) -> bool {
        if let Some(normalized) = normalize_hex(hex) {
            push_lru(&mut self.custom_text_history, normalized);
            true
        } else {
            false
        }
    }

    /// Apply only the paper color dimension, leaving text and texture untouched.
    pub fn set_paper_color(&mut self, hex: &str) {
        if let Some(normalized) = normalize_hex(hex) {
            self.paper_color_preset = matching_paper_preset_id(&normalized).map(str::to_owned);
            self.paper_color_hex = normalized;
        }
    }

    /// Apply only the text color dimension, leaving paper and texture untouched.
    pub fn set_text_color(&mut self, hex: &str) {
        if let Some(normalized) = normalize_hex(hex) {
            self.text_color_preset = matching_text_preset_id(&normalized).map(str::to_owned);
            self.text_color_hex = normalized;
        }
    }

    /// Apply only the paper texture dimension, leaving both colors untouched.
    pub fn set_paper_texture(
        &mut self,
        texture: PaperTextureId,
        intensity: f32,
        scale: f32,
    ) {
        self.paper_texture_id = texture;
        self.texture_intensity = clamp_intensity(intensity);
        self.texture_scale = clamp_scale(scale);
    }

    /// Fill paper color, text color and recommended texture from a quick preset.
    pub fn apply_quick_preset(&mut self, preset: &QuickAppearancePreset) {
        self.paper_color_preset = Some(preset.paper_color_preset.to_owned());
        self.paper_color_hex = preset.paper_color_hex.to_owned();
        self.text_color_preset = Some(preset.text_color_preset.to_owned());
        self.text_color_hex = preset.text_color_hex.to_owned();
        self.paper_texture_id = preset.paper_texture_id;
        self.texture_intensity = clamp_intensity(preset.texture_intensity);
        self.texture_scale = clamp_scale(preset.texture_scale);
    }
}

fn clamp_intensity(value: f32) -> f32 {
    if value.is_finite() {
        value.clamp(MIN_TEXTURE_INTENSITY, MAX_TEXTURE_INTENSITY)
    } else {
        DEFAULT_TEXTURE_INTENSITY
    }
}

fn clamp_scale(value: f32) -> f32 {
    if value.is_finite() {
        value.clamp(MIN_TEXTURE_SCALE, MAX_TEXTURE_SCALE)
    } else {
        DEFAULT_TEXTURE_SCALE
    }
}

fn deserialize_intensity<'de, D>(deserializer: D) -> Result<f32, D::Error>
where
    D: Deserializer<'de>,
{
    let value = f32::deserialize(deserializer)?;
    Ok(clamp_intensity(value))
}

fn deserialize_scale<'de, D>(deserializer: D) -> Result<f32, D::Error>
where
    D: Deserializer<'de>,
{
    let value = f32::deserialize(deserializer)?;
    Ok(clamp_scale(value))
}

fn deserialize_history<'de, D>(deserializer: D) -> Result<Vec<String>, D::Error>
where
    D: Deserializer<'de>,
{
    let raw = Vec::<String>::deserialize(deserializer)?;
    Ok(normalize_history(&raw))
}

/// Normalize a color to uppercase `#RRGGBB`; `None` if it is not a valid hex color.
pub fn normalize_hex(input: &str) -> Option<String> {
    let trimmed = input.trim();
    let body = trimmed.strip_prefix('#').unwrap_or(trimmed);
    if body.len() != 6 || !body.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let mut out = String::with_capacity(7);
    out.push('#');
    out.push_str(&body.to_ascii_uppercase());
    Some(out)
}

fn normalize_history(history: &[String]) -> Vec<String> {
    let mut out = Vec::with_capacity(CUSTOM_COLOR_HISTORY_LIMIT);
    for item in history {
        if let Some(hex) = normalize_hex(item) {
            push_lru(&mut out, hex);
        }
    }
    out
}

fn push_lru(history: &mut Vec<String>, normalized_hex: String) {
    history.retain(|existing| existing != &normalized_hex);
    history.insert(0, normalized_hex);
    history.truncate(CUSTOM_COLOR_HISTORY_LIMIT);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_matches_v22_contract() {
        let config = ReaderAppearanceConfig::default();
        assert_eq!(config.paper_color_preset.as_deref(), Some("ivory"));
        assert_eq!(config.paper_color_hex, "#FBF9F5");
        assert_eq!(config.text_color_preset.as_deref(), Some("ink_black"));
        assert_eq!(config.text_color_hex, "#181818");
        assert_eq!(config.paper_texture_id, PaperTextureId::Cotton);
        assert!((config.texture_intensity - 0.35).abs() < f32::EPSILON);
        assert!((config.texture_scale - 1.0).abs() < f32::EPSILON);
        assert_eq!(config.updated_at_ms, 0);
    }

    #[test]
    fn missing_fields_deserialize_to_defaults() {
        let config: ReaderAppearanceConfig = serde_json::from_str("{}").unwrap();
        assert_eq!(config, ReaderAppearanceConfig::default());

        let legacy: ReaderAppearanceConfig =
            serde_json::from_str(r##"{"paper_color_hex":"#FFFFFF"}"##).unwrap();
        assert_eq!(legacy.paper_color_hex, "#FFFFFF");
        assert_eq!(legacy.text_color_hex, "#181818");
        assert_eq!(legacy.paper_texture_id, PaperTextureId::Cotton);
        assert!((legacy.texture_intensity - 0.35).abs() < f32::EPSILON);
        assert!((legacy.texture_scale - 1.0).abs() < f32::EPSILON);
    }

    #[test]
    fn texture_ids_use_snake_case_strings() {
        for texture in PaperTextureId::ALL {
            let json = serde_json::to_string(&texture).unwrap();
            assert_eq!(json, format!("\"{}\"", texture.as_str()));
            let back: PaperTextureId = serde_json::from_str(&json).unwrap();
            assert_eq!(back, texture);
            assert_eq!(texture.to_string().parse::<PaperTextureId>().unwrap(), texture);
        }
        assert_eq!(
            serde_json::to_string(&PaperTextureId::Cotton).unwrap(),
            "\"cotton\""
        );
        assert_eq!(
            serde_json::from_str::<PaperTextureId>("\"xuan\"").unwrap(),
            PaperTextureId::Xuan
        );
        assert!(PaperTextureId::parse_id("unknown").is_none());
    }

    #[test]
    fn builtin_preset_catalogs_match_prd() {
        assert_eq!(PAPER_COLOR_PRESETS.len(), 8);
        assert_eq!(TEXT_COLOR_PRESETS.len(), 7);
        assert_eq!(QUICK_APPEARANCE_PRESETS.len(), 4);

        assert_eq!(
            PAPER_COLOR_PRESETS.map(|p| p.hex),
            [
                "#FFFFFF", "#FBF9F5", "#F3E9D2", "#E4EFE7", "#E6D7C3", "#EAECEF", "#1E2022",
                "#000000"
            ]
        );
        assert_eq!(
            TEXT_COLOR_PRESETS.map(|p| p.hex),
            [
                "#181818", "#2C2C2C", "#3B2E22", "#4A4F55", "#C8CCD0", "#E5DEC9", "#D4A359"
            ]
        );
        assert_eq!(
            QUICK_APPEARANCE_PRESETS.map(|p| p.name_zh),
            ["默认象牙", "古籍羊皮", "护眼豆绿", "夜间墨黑"]
        );
        assert_eq!(
            paper_color_preset_by_id("parchment").unwrap().hex,
            "#F3E9D2"
        );
        assert_eq!(
            text_color_preset_by_id("ancient_brown").unwrap().hex,
            "#3B2E22"
        );
        assert_eq!(
            quick_appearance_preset_by_id("ancient_parchment")
                .unwrap()
                .paper_texture_id,
            PaperTextureId::Xuan
        );
    }

    #[test]
    fn quick_preset_fills_all_three_dimensions() {
        let mut config = ReaderAppearanceConfig::default();
        let preset = quick_appearance_preset_by_id("ancient_parchment").unwrap();
        config.apply_quick_preset(preset);
        assert_eq!(config.paper_color_preset.as_deref(), Some("parchment"));
        assert_eq!(config.paper_color_hex, "#F3E9D2");
        assert_eq!(config.text_color_preset.as_deref(), Some("ancient_brown"));
        assert_eq!(config.text_color_hex, "#3B2E22");
        assert_eq!(config.paper_texture_id, PaperTextureId::Xuan);
        assert!((config.texture_intensity - 0.45).abs() < f32::EPSILON);
    }

    #[test]
    fn dimension_updates_are_independent() {
        let mut config = ReaderAppearanceConfig::default();
        config.set_paper_color("#f3e9d2");
        assert_eq!(config.paper_color_hex, "#F3E9D2");
        assert_eq!(config.paper_color_preset.as_deref(), Some("parchment"));
        assert_eq!(config.text_color_hex, "#181818");
        assert_eq!(config.paper_texture_id, PaperTextureId::Cotton);

        config.set_text_color("#3b2e22");
        assert_eq!(config.text_color_hex, "#3B2E22");
        assert_eq!(config.text_color_preset.as_deref(), Some("ancient_brown"));
        assert_eq!(config.paper_color_hex, "#F3E9D2");
        assert_eq!(config.paper_texture_id, PaperTextureId::Cotton);

        config.set_paper_texture(PaperTextureId::Linen, 0.8, 1.5);
        assert_eq!(config.paper_texture_id, PaperTextureId::Linen);
        assert_eq!(config.paper_color_hex, "#F3E9D2");
        assert_eq!(config.text_color_hex, "#3B2E22");

        config.set_paper_color("#123456");
        assert_eq!(config.paper_color_preset, None);
    }

    #[test]
    fn custom_history_is_uppercase_lru_with_four_entries() {
        let mut config = ReaderAppearanceConfig::default();
        assert!(config.record_custom_paper_color("#aabbcc"));
        assert!(config.record_custom_paper_color("112233"));
        assert!(config.record_custom_paper_color("#445566"));
        assert!(config.record_custom_paper_color("#778899"));
        assert!(config.record_custom_paper_color("#aabbcc"));
        assert_eq!(
            config.custom_paper_history,
            vec!["#AABBCC", "#778899", "#445566", "#112233"]
        );
        assert!(config.record_custom_paper_color("#9900FF"));
        assert_eq!(config.custom_paper_history.len(), 4);
        assert_eq!(config.custom_paper_history[0], "#9900FF");
        assert!(!config.custom_paper_history.contains(&"#112233".to_owned()));
        assert!(!config.record_custom_paper_color("not-a-color"));
        assert_eq!(config.custom_paper_history.len(), 4);

        assert!(config.record_custom_text_color("#abcdef"));
        assert_eq!(config.custom_text_history, vec!["#ABCDEF"]);
    }

    #[test]
    fn serde_clamps_params_and_normalizes_history() {
        let json = r##"{
            "texture_intensity": 2.5,
            "texture_scale": 0.1,
            "custom_paper_history": ["#aabbcc", "bad", "#AABBCC", "#111111", "#222222", "#333333", "#444444"],
            "custom_text_history": ["#ddEEff"]
        }"##;
        let config: ReaderAppearanceConfig = serde_json::from_str(json).unwrap();
        assert_eq!(config.texture_intensity, 1.0);
        assert_eq!(config.texture_scale, 0.5);
        assert_eq!(
            config.custom_paper_history,
            vec!["#444444", "#333333", "#222222", "#111111"]
        );
        assert_eq!(config.custom_text_history, vec!["#DDEEFF"]);
    }

    #[test]
    fn roundtrip_serialization() {
        let mut config = ReaderAppearanceConfig::default();
        config.record_custom_paper_color("#abcdef");
        config.set_paper_texture(PaperTextureId::Kraft, 0.7, 1.75);
        config.updated_at_ms = 1_700_000_000_000;
        let json = serde_json::to_string(&config).unwrap();
        let back: ReaderAppearanceConfig = serde_json::from_str(&json).unwrap();
        assert_eq!(back, config);
    }
}
