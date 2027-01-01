//! Reader L3 render pass: glyphon text + paper background + highlights +
//! images + header/footer chrome, composited through the page-curl shader.
//!
//! The CPU-side models (theme, plan, overlays, wave geometry, uniform layout
//! and shader validation) are deliberately GPU independent so they can be
//! unit tested on every host. The GPU half builds two offscreen page targets
//! (current/next) once and re-renders them only when their content or theme
//! changes; theme switches update uniforms/plans without rebuilding any GPU
//! pipeline or offscreen texture.

use std::collections::HashMap;
use std::mem::size_of;

use bytemuck::{Pod, Zeroable};
use cosmic_text::{
    Attrs, Buffer, Color as CosmicColor, Family, FontSystem, Metrics, Shaping,
    Style as CosmicStyle, SwashCache, Weight, Wrap,
};
use glyphon::{
    Cache as GlyphonCache, ColorMode, Resolution, TextArea, TextAtlas, TextBounds, TextRenderer,
    Viewport,
};
use thiserror::Error;

use vplib_common::config::color_math::{
    linear_to_srgb, mix_linear, relative_luminance_linear, ResolvedAppearancePalette,
    DARK_PAPER_LUMINANCE_THRESHOLD,
};
use vplib_common::config::ReaderAppearanceConfig;

use crate::dual_page::{compose_spread_plan, SpreadPageContent};
use crate::texture::gpu_paper::{PaperAppearanceUniform, PaperTextureManager};
use crate::layout::{
    code_block_badge_label, code_block_badge_width, code_line_number_text_width,
    script_baseline_shift, LayoutGlyph, LayoutLine, LayoutLineKind, PageLayout,
    CODE_BADGE_FONT_SIZE, CODE_BADGE_HEIGHT, CODE_BADGE_HORIZONTAL_PADDING, CODE_BADGE_MARGIN,
};
use crate::sanitizer::StyleColor;
use crate::style::TextAlign;

/// Embedded WGSL shader for the two-page curl / cover / scroll composite.
pub const PAGE_CURL_WGSL: &str = include_str!("../shaders/page_curl.wgsl");
/// Embedded WGSL shader for instanced SDF rounded rectangles.
pub const QUAD_WGSL: &str = include_str!("../shaders/quad.wgsl");
/// Height of the optional header status bar in page pixels.
pub const HEADER_BAR_HEIGHT: f32 = 30.0;
/// Height of the optional footer status bar in page pixels.
pub const FOOTER_BAR_HEIGHT: f32 = 32.0;
/// Default wave amplitude for wavy underlines.
pub const DEFAULT_WAVE_AMPLITUDE: f32 = 1.5;
/// Default wave wavelength for wavy underlines.
pub const DEFAULT_WAVE_WAVELENGTH: f32 = 6.0;
/// Default stroke thickness for wavy underlines.
pub const DEFAULT_WAVE_THICKNESS: f32 = 1.4;

const PAGE_TARGET_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8UnormSrgb;

fn srgb_channel_to_linear(channel: u8) -> f32 {
    let value = f32::from(channel) / 255.0;
    if value <= 0.04045 {
        value / 12.92
    } else {
        ((value + 0.055) / 1.055).powf(2.4)
    }
}

/// Straight (non-premultiplied) sRGB color with 8-bit channels.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct RgbaColor {
    pub r: u8,
    pub g: u8,
    pub b: u8,
    pub a: u8,
}

impl RgbaColor {
    pub const fn opaque(r: u8, g: u8, b: u8) -> Self {
        Self { r, g, b, a: 255 }
    }

    pub const fn new(r: u8, g: u8, b: u8, a: u8) -> Self {
        Self { r, g, b, a }
    }

    /// Parses #RRGGBB or #RRGGBBAA (leading # optional).
    pub fn from_hex(hex: &str) -> Result<Self, ThemeError> {
        let trimmed = hex.trim();
        let raw = trimmed.strip_prefix('#').unwrap_or(trimmed);
        if raw.len() != 6 && raw.len() != 8 {
            return Err(ThemeError::InvalidHex(hex.to_string()));
        }
        if !raw.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            return Err(ThemeError::InvalidHex(hex.to_string()));
        }
        let parse = |range: std::ops::Range<usize>| -> Result<u8, ThemeError> {
            u8::from_str_radix(&raw[range], 16)
                .map_err(|_| ThemeError::InvalidHex(hex.to_string()))
        };
        let r = parse(0..2)?;
        let g = parse(2..4)?;
        let b = parse(4..6)?;
        let a = if raw.len() == 8 { parse(6..8)? } else { 255 };
        Ok(Self { r, g, b, a })
    }

    pub fn to_hex(self) -> String {
        if self.a == 255 {
            format!("#{:02X}{:02X}{:02X}", self.r, self.g, self.b)
        } else {
            format!("#{:02X}{:02X}{:02X}{:02X}", self.r, self.g, self.b, self.a)
        }
    }

    pub fn with_alpha(self, alpha: u8) -> Self {
        Self {
            a: alpha,
            ..self
        }
    }

    /// Converts sRGB bytes into linear RGB + linear alpha for shader math.
    pub fn to_linear(self) -> [f32; 4] {
        [
            srgb_channel_to_linear(self.r),
            srgb_channel_to_linear(self.g),
            srgb_channel_to_linear(self.b),
            f32::from(self.a) / 255.0,
        ]
    }

    pub fn to_cosmic(self) -> CosmicColor {
        CosmicColor::rgba(self.r, self.g, self.b, self.a)
    }

    pub fn lerp(a: Self, b: Self, t: f32) -> Self {
        let t = t.clamp(0.0, 1.0);
        let mix = |x: u8, y: u8| -> u8 {
            (f32::from(x) + (f32::from(y) - f32::from(x)) * t)
                .round()
                .clamp(0.0, 255.0) as u8
        };
        Self {
            r: mix(a.r, b.r),
            g: mix(a.g, b.g),
            b: mix(a.b, b.b),
            a: mix(a.a, b.a),
        }
    }
}

#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum ThemeError {
    #[error("invalid hex color: {0}")]
    InvalidHex(String),
}

/// Procedural paper background style.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PaperStyle {
    #[default]
    Parchment,
    EyeCare,
    Night,
}

impl PaperStyle {
    pub fn shader_mode(self) -> f32 {
        match self {
            Self::Parchment => 0.0,
            Self::EyeCare => 1.0,
            Self::Night => 2.0,
        }
    }

    pub fn is_pure_black(self) -> bool {
        matches!(self, Self::Night)
    }
}

/// Complete reader theme (paper, ink, accents, highlight/underline colors,
/// chrome bars and curl backside tint).
#[derive(Debug, Clone, PartialEq)]
pub struct ReaderTheme {
    pub id: String,
    pub name: String,
    pub style: PaperStyle,
    pub background: RgbaColor,
    pub foreground: RgbaColor,
    pub accent: RgbaColor,
    pub highlight: RgbaColor,
    pub underline: RgbaColor,
    pub chrome_bar: RgbaColor,
    pub chrome_foreground: RgbaColor,
    pub paper_back: RgbaColor,
    pub grain_strength: f32,
    pub vignette_strength: f32,
    pub font_size_sp: f32,
    pub line_height: f32,
}

fn build_theme(
    id: &str,
    name: &str,
    style: PaperStyle,
    background: RgbaColor,
    foreground: RgbaColor,
    accent: RgbaColor,
    grain_strength: f32,
    vignette_strength: f32,
) -> ReaderTheme {
    let back_mix = if style.is_pure_black() { 0.055 } else { 0.07 };
    ReaderTheme {
        id: id.to_string(),
        name: name.to_string(),
        style,
        background,
        foreground,
        accent,
        highlight: accent.with_alpha(0x45),
        underline: accent,
        chrome_bar: RgbaColor::lerp(background, foreground, 0.07).with_alpha(255),
        chrome_foreground: RgbaColor::lerp(foreground, background, 0.28).with_alpha(255),
        paper_back: RgbaColor::lerp(background, RgbaColor::opaque(255, 255, 255), back_mix)
            .with_alpha(255),
        grain_strength,
        vignette_strength,
        font_size_sp: 18.0,
        line_height: 1.6,
    }
}

impl ReaderTheme {
    /// Warm parchment preset matching the default ReaderThemeDto contract.
    pub fn parchment() -> Self {
        build_theme(
            "parchment",
            "羊皮纸",
            PaperStyle::Parchment,
            RgbaColor::opaque(0xF5, 0xEC, 0xD7),
            RgbaColor::opaque(0x3B, 0x2F, 0x23),
            RgbaColor::opaque(0xB8, 0x86, 0x0B),
            0.055,
            0.16,
        )
    }

    /// Soft eye-care green preset.
    pub fn eye_care() -> Self {
        build_theme(
            "eye_care",
            "护眼绿",
            PaperStyle::EyeCare,
            RgbaColor::opaque(0xC7, 0xED, 0xCC),
            RgbaColor::opaque(0x26, 0x35, 0x28),
            RgbaColor::opaque(0x3F, 0x7D, 0x4E),
            0.022,
            0.09,
        )
    }

    /// Pure-black night preset (#000000 background, no grain/vignette lift).
    pub fn night() -> Self {
        build_theme(
            "night",
            "纯黑夜间",
            PaperStyle::Night,
            RgbaColor::opaque(0x00, 0x00, 0x00),
            RgbaColor::opaque(0xC9, 0xC9, 0xC9),
            RgbaColor::opaque(0xD4, 0xAF, 0x37),
            0.0,
            0.0,
        )
    }

    pub fn preset(id: &str) -> Option<Self> {
        let key = id.trim().to_ascii_lowercase().replace('-', "_");
        match key.as_str() {
            "parchment" | "paper" | "default" => Some(Self::parchment()),
            "eye_care" | "eyecare" | "green" => Some(Self::eye_care()),
            "night" | "black" | "pure_black" | "night_black" => Some(Self::night()),
            _ => None,
        }
    }

    /// Builds a theme from the DTO hex fields, deriving overlay/chrome colors.
    #[allow(clippy::too_many_arguments)]
    pub fn from_hex(
        id: impl Into<String>,
        name: impl Into<String>,
        background_hex: &str,
        foreground_hex: &str,
        accent_hex: &str,
        font_size_sp: f32,
        line_height: f32,
    ) -> Result<Self, ThemeError> {
        let background = RgbaColor::from_hex(background_hex)?.with_alpha(255);
        let foreground = RgbaColor::from_hex(foreground_hex)?.with_alpha(255);
        let accent = RgbaColor::from_hex(accent_hex)?.with_alpha(255);
        let style = if background.r == 0 && background.g == 0 && background.b == 0 {
            PaperStyle::Night
        } else if background.g > background.r && background.g >= background.b {
            PaperStyle::EyeCare
        } else {
            PaperStyle::Parchment
        };
        let (grain_strength, vignette_strength) = match style {
            PaperStyle::Parchment => (0.055, 0.16),
            PaperStyle::EyeCare => (0.022, 0.09),
            PaperStyle::Night => (0.0, 0.0),
        };
        let mut theme = build_theme(
            &id.into(),
            &name.into(),
            style,
            background,
            foreground,
            accent,
            grain_strength,
            vignette_strength,
        );
        theme.font_size_sp = if font_size_sp.is_finite() {
            font_size_sp.max(1.0)
        } else {
            18.0
        };
        theme.line_height = if line_height.is_finite() {
            line_height.max(1.0)
        } else {
            1.6
        };
        Ok(theme)
    }

    /// Build a reader theme from the V2.2 three-way appearance config so
    /// glyphon text colors and annotation highlights track paper/text colors.
    pub fn from_appearance(config: &ReaderAppearanceConfig) -> Self {
        let palette = ResolvedAppearancePalette::from_config(config);
        let background = RgbaColor::from_hex(&config.paper_color_hex)
            .unwrap_or(RgbaColor::opaque(0xFB, 0xF9, 0xF5))
            .with_alpha(255);
        let foreground = RgbaColor::from_hex(&config.text_color_hex)
            .unwrap_or(RgbaColor::opaque(0x18, 0x18, 0x18))
            .with_alpha(255);
        let highlight_rgb = linear_to_srgb([
            palette.highlight_rgba[0],
            palette.highlight_rgba[1],
            palette.highlight_rgba[2],
        ]);
        let highlight = RgbaColor::new(
            highlight_rgb[0],
            highlight_rgb[1],
            highlight_rgb[2],
            (palette.highlight_rgba[3].clamp(0.0, 1.0) * 255.0).round() as u8,
        );
        let style = if palette.is_dark_paper {
            PaperStyle::Night
        } else if background.g > background.r && background.g >= background.b {
            PaperStyle::EyeCare
        } else {
            PaperStyle::Parchment
        };
        let mut theme = build_theme(
            "appearance",
            "自定义外观",
            style,
            background,
            foreground,
            highlight.with_alpha(255),
            0.0,
            0.0,
        );
        theme.highlight = highlight;
        theme.underline = foreground;
        theme.paper_back = RgbaColor::lerp(
            background,
            RgbaColor::opaque(255, 255, 255),
            if style.is_pure_black() { 0.055 } else { 0.07 },
        )
        .with_alpha(255);
        theme
    }

    pub fn is_pure_black_background(&self) -> bool {
        self.style.is_pure_black()
            && self.background.r == 0
            && self.background.g == 0
            && self.background.b == 0
    }

    /// True when switching from self to next only changes colors, not GPU
    /// resources (all themes share the same pipeline/target formats).
    pub fn can_hot_switch_to(&self, next: &Self) -> bool {
        self.font_size_sp == next.font_size_sp || (self.font_size_sp > 0.0 && next.font_size_sp > 0.0)
    }
}

/// Axis-aligned rectangle in page pixels (top-left origin).
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

impl Rect {
    pub fn new(x: f32, y: f32, width: f32, height: f32) -> Self {
        Self {
            x,
            y,
            width,
            height,
        }
    }

    pub fn right(&self) -> f32 {
        self.x + self.width
    }

    pub fn bottom(&self) -> f32 {
        self.y + self.height
    }

    pub fn is_valid(&self) -> bool {
        self.width > 0.0 && self.height > 0.0
    }

    pub fn contains(&self, x: f32, y: f32) -> bool {
        x >= self.x && x <= self.right() && y >= self.y && y <= self.bottom()
    }
}

/// Reader page-turn mode selected by the UI.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PageTurnMode {
    #[default]
    Curl3D,
    SmoothCover,
    VerticalScroll,
    /// Dual-page spread curl hinged at the centre spine (`x = 0.5`).
    SpreadCurl,
}

impl PageTurnMode {
    pub fn shader_mode(self) -> u32 {
        match self {
            Self::Curl3D => 0,
            Self::SmoothCover => 1,
            Self::VerticalScroll => 2,
            Self::SpreadCurl => 3,
        }
    }

    pub fn is_spread(self) -> bool {
        matches!(self, Self::SpreadCurl)
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Curl3D => "Curl3D",
            Self::SmoothCover => "SmoothCover",
            Self::VerticalScroll => "VerticalScroll",
            Self::SpreadCurl => "SpreadCurl",
        }
    }
}

/// Per-frame page turn state driving the page-curl shader.
#[derive(Debug, Clone, PartialEq)]
pub struct PageCurlState {
    pub mode: PageTurnMode,
    pub progress: f32,
    pub pointer_start: [f32; 2],
    pub pointer_current: [f32; 2],
    pub radius: f32,
    pub shadow_strength: f32,
    pub vertical_offset: f32,
}

impl Default for PageCurlState {
    fn default() -> Self {
        Self {
            mode: PageTurnMode::Curl3D,
            progress: 0.0,
            pointer_start: [0.0, 0.0],
            pointer_current: [0.0, 0.0],
            radius: 72.0,
            shadow_strength: 0.85,
            vertical_offset: 0.0,
        }
    }
}

impl PageCurlState {
    pub fn new(mode: PageTurnMode, progress: f32) -> Self {
        Self {
            mode,
            progress,
            ..Self::default()
        }
    }

    pub fn with_pointer(mut self, start: [f32; 2], current: [f32; 2]) -> Self {
        self.pointer_start = start;
        self.pointer_current = current;
        self
    }

    pub fn with_radius(mut self, radius: f32) -> Self {
        self.radius = radius;
        self
    }

    pub fn with_shadow(mut self, shadow_strength: f32) -> Self {
        self.shadow_strength = shadow_strength;
        self
    }

    pub fn with_vertical_offset(mut self, offset: f32) -> Self {
        self.vertical_offset = offset;
        self
    }

    fn sanitize_pair(pair: [f32; 2]) -> [f32; 2] {
        [
            if pair[0].is_finite() { pair[0] } else { 0.0 },
            if pair[1].is_finite() { pair[1] } else { 0.0 },
        ]
    }

    pub fn clamped(&self) -> Self {
        let progress = if self.progress.is_finite() {
            self.progress.clamp(0.0, 1.0)
        } else {
            0.0
        };
        let radius = if self.radius.is_finite() {
            self.radius.clamp(1.0, 4096.0)
        } else {
            72.0
        };
        let shadow = if self.shadow_strength.is_finite() {
            self.shadow_strength.clamp(0.0, 1.0)
        } else {
            0.85
        };
        let vertical = if self.vertical_offset.is_finite() {
            self.vertical_offset.clamp(0.0, 1.0)
        } else {
            0.0
        };
        Self {
            mode: self.mode,
            progress,
            pointer_start: Self::sanitize_pair(self.pointer_start),
            pointer_current: Self::sanitize_pair(self.pointer_current),
            radius,
            shadow_strength: shadow,
            vertical_offset: vertical,
        }
    }

    /// Progress value actually used for the current mode.
    pub fn applied_progress(&self) -> f32 {
        let clamped = self.clamped();
        match clamped.mode {
            PageTurnMode::VerticalScroll => clamped.vertical_offset,
            _ => clamped.progress,
        }
    }

    /// True when no page turn overlay needs to remain active.
    pub fn is_settled(&self) -> bool {
        let progress = self.applied_progress();
        progress <= 0.0001 || progress >= 0.9999
    }

    /// Builds the exact 80-byte uniform consumed by page_curl.wgsl.
    pub fn to_uniform(
        &self,
        width: f32,
        height: f32,
        paper_tint: [f32; 4],
        encode_srgb: bool,
    ) -> PageCurlUniform {
        let state = self.clamped();
        PageCurlUniform {
            screen_size: [width.max(1.0), height.max(1.0)],
            pointer_start: state.pointer_start,
            pointer_current: state.pointer_current,
            progress: state.progress,
            radius: state.radius,
            shadow_strength: state.shadow_strength,
            mode: state.mode.shader_mode(),
            vertical_offset: state.vertical_offset,
            encode_srgb: if encode_srgb { 1.0 } else { 0.0 },
            _pad1: 0.0,
            _pad2: 0.0,
            _pad3: 0.0,
            _pad4: 0.0,
            paper_tint,
        }
    }
}

/// Uniform layout shared with page_curl.wgsl (80 bytes).
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Pod, Zeroable)]
pub struct PageCurlUniform {
    pub screen_size: [f32; 2],
    pub pointer_start: [f32; 2],
    pub pointer_current: [f32; 2],
    pub progress: f32,
    pub radius: f32,
    pub shadow_strength: f32,
    pub mode: u32,
    pub vertical_offset: f32,
    pub encode_srgb: f32,
    pub _pad1: f32,
    pub _pad2: f32,
    pub _pad3: f32,
    pub _pad4: f32,
    pub paper_tint: [f32; 4],
}

/// Highlight/annotation range over chapter character offsets.
#[derive(Debug, Clone, PartialEq)]
pub struct HighlightRange {
    pub char_offset_start: u64,
    pub char_offset_end: u64,
    pub color: Option<RgbaColor>,
}

impl HighlightRange {
    pub fn new(char_offset_start: u64, char_offset_end: u64) -> Self {
        Self {
            char_offset_start,
            char_offset_end,
            color: None,
        }
    }

    pub fn with_color(mut self, color: RgbaColor) -> Self {
        self.color = Some(color);
        self
    }
}

/// Wavy underline range over chapter character offsets.
#[derive(Debug, Clone, PartialEq)]
pub struct WavyUnderlineRange {
    pub char_offset_start: u64,
    pub char_offset_end: u64,
    pub color: Option<RgbaColor>,
    pub amplitude: f32,
    pub wavelength: f32,
    pub thickness: f32,
}

impl WavyUnderlineRange {
    pub fn new(char_offset_start: u64, char_offset_end: u64) -> Self {
        Self {
            char_offset_start,
            char_offset_end,
            color: None,
            amplitude: DEFAULT_WAVE_AMPLITUDE,
            wavelength: DEFAULT_WAVE_WAVELENGTH,
            thickness: DEFAULT_WAVE_THICKNESS,
        }
    }

    pub fn with_color(mut self, color: RgbaColor) -> Self {
        self.color = Some(color);
        self
    }

    pub fn with_wave(mut self, amplitude: f32, wavelength: f32, thickness: f32) -> Self {
        self.amplitude = amplitude.max(0.0);
        self.wavelength = wavelength.max(1.0);
        self.thickness = thickness.max(0.5);
        self
    }
}

/// Header/footer status bar content.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct ReaderChrome {
    pub header: String,
    pub footer: String,
    pub show_header: bool,
    pub show_footer: bool,
    pub progress: Option<f32>,
}

impl ReaderChrome {
    pub fn new(header: impl Into<String>, footer: impl Into<String>) -> Self {
        let header = header.into();
        let footer = footer.into();
        let show_header = !header.is_empty();
        let show_footer = !footer.is_empty();
        Self {
            header,
            footer,
            show_header,
            show_footer,
            progress: None,
        }
    }

    pub fn with_header(mut self, header: impl Into<String>) -> Self {
        self.header = header.into();
        self.show_header = !self.header.is_empty();
        self
    }

    pub fn with_footer(mut self, footer: impl Into<String>) -> Self {
        self.footer = footer.into();
        self.show_footer = !self.footer.is_empty();
        self
    }

    pub fn with_progress(mut self, progress: f32) -> Self {
        self.progress = Some(if progress.is_finite() {
            progress.clamp(0.0, 1.0)
        } else {
            0.0
        });
        self
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TextRole {
    Body,
    Header,
    Footer,
    /// Uppercase language badge painted on the top-right of a code block.
    CodeBadge,
    /// Non-selectable right-aligned line number painted in a code gutter.
    CodeLineNumber,
}

#[derive(Debug, Clone, PartialEq)]
pub struct TextSpanPlan {
    pub text: String,
    pub bold: bool,
    pub italic: bool,
    pub code: bool,
    pub color: RgbaColor,
}

#[derive(Debug, Clone, PartialEq)]
pub struct TextLinePlan {
    pub spans: Vec<TextSpanPlan>,
    pub x: f32,
    pub y: f32,
    pub font_size: f32,
    pub line_height: f32,
    pub role: TextRole,
    /// Horizontal alignment anchor: `x` is the left edge for `Left`, the
    /// center for `Center`, and the right edge for `Right`.
    pub align: TextAlign,
    pub max_width: Option<f32>,
}

impl TextLinePlan {
    pub fn text(&self) -> String {
        self.spans.iter().map(|span| span.text.as_str()).collect()
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ColoredRect {
    pub rect: Rect,
    pub color: RgbaColor,
}

/// One rounded-rectangle decoration instance for the SDF quad pipeline.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DecorationQuad {
    pub rect: Rect,
    pub bg_color: RgbaColor,
    pub border_color: RgbaColor,
    pub border_width: f32,
    /// Corner radius of the top corners in pixels.
    pub corner_radius: f32,
    /// Corner radius of the bottom corners in pixels.
    pub corner_radius_bottom: f32,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct WavyStroke {
    pub x0: f32,
    pub x1: f32,
    pub y: f32,
    pub amplitude: f32,
    pub wavelength: f32,
    pub thickness: f32,
    pub color: RgbaColor,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct WaveSegment {
    pub start: [f32; 2],
    pub end: [f32; 2],
    pub thickness: f32,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ImagePlacement {
    pub src: String,
    pub rect: Rect,
}

/// Semi-transparent language badge drawn at the top-right of a code block.
#[derive(Debug, Clone, PartialEq)]
pub struct CodeBlockBadgePlan {
    pub rect: Rect,
    /// Uppercase label, e.g. `GO` or `RUST`.
    pub label: String,
    /// Normalized lowercase language tag from the sanitizer.
    pub language: String,
    pub background: RgbaColor,
    pub text_color: RgbaColor,
    pub font_size: f32,
}

/// Fully resolved CPU render plan for one page.
#[derive(Debug, Clone, PartialEq)]
pub struct PageRenderPlan {
    pub size: [f32; 2],
    pub content_origin: [f32; 2],
    pub background: RgbaColor,
    pub highlight_rects: Vec<ColoredRect>,
    /// Rounded decoration quads (code block / blockquote boxes, inline-code
    /// capsules) drawn below the text layer.
    pub decoration_quads: Vec<DecorationQuad>,
    pub underline_strokes: Vec<WavyStroke>,
    pub divider_rects: Vec<ColoredRect>,
    pub image_rects: Vec<ImagePlacement>,
    pub image_placeholder_rects: Vec<ColoredRect>,
    pub header_bar: Option<ColoredRect>,
    pub footer_bar: Option<ColoredRect>,
    pub progress_track: Option<ColoredRect>,
    pub progress_fill: Option<ColoredRect>,
    /// Soft spine gutter shadow strips for composed dual-page spreads.
    pub gutter_shadow_rects: Vec<ColoredRect>,
    /// Code block language badges (top-right corner capsules).
    pub code_badges: Vec<CodeBlockBadgePlan>,
    /// Maximum horizontal overflow of non-wrapped code rows; zero when all
    /// code fits or when wrapping is enabled.
    pub code_overflow_extent: f32,
    pub text_lines: Vec<TextLinePlan>,
}

/// Input content for one page slot of the renderer.
#[derive(Debug, Clone, PartialEq)]
pub struct PageContent {
    pub layout: PageLayout,
    pub chrome: ReaderChrome,
    pub highlights: Vec<HighlightRange>,
    pub underlines: Vec<WavyUnderlineRange>,
}

impl PageContent {
    pub fn new(layout: PageLayout) -> Self {
        Self {
            layout,
            chrome: ReaderChrome::default(),
            highlights: Vec::new(),
            underlines: Vec::new(),
        }
    }

    pub fn with_chrome(mut self, chrome: ReaderChrome) -> Self {
        self.chrome = chrome;
        self
    }

    pub fn with_highlights(mut self, highlights: Vec<HighlightRange>) -> Self {
        self.highlights = highlights;
        self
    }

    pub fn with_underlines(mut self, underlines: Vec<WavyUnderlineRange>) -> Self {
        self.underlines = underlines;
        self
    }

    pub fn add_highlight(&mut self, range: HighlightRange) {
        self.highlights.push(range);
    }

    pub fn add_underline(&mut self, range: WavyUnderlineRange) {
        self.underlines.push(range);
    }
}

/// Converts style flags to a compact grouping key.
fn style_color_to_rgba(color: StyleColor) -> RgbaColor {
    RgbaColor::new(color.0[0], color.0[1], color.0[2], color.0[3])
}

fn rgba_luminance(color: RgbaColor) -> f32 {
    (0.299 * f32::from(color.r) + 0.587 * f32::from(color.g) + 0.114 * f32::from(color.b))
        / 255.0
}

fn theme_is_dark(theme: &ReaderTheme) -> bool {
    rgba_luminance(theme.background) < 0.5
}

/// Maps light EPUB backgrounds (e.g. `#f5f5f5`) to a dark neutral box in dark
/// themes so code blocks do not glare inside night mode.
fn adapt_block_background(color: RgbaColor, theme: &ReaderTheme) -> RgbaColor {
    if theme_is_dark(theme) && rgba_luminance(color) > 0.55 {
        RgbaColor::new(0x1E, 0x1E, 0x1E, color.a)
    } else {
        color
    }
}

fn adapt_border_color(color: RgbaColor, theme: &ReaderTheme) -> RgbaColor {
    if theme_is_dark(theme) && rgba_luminance(color) < 0.45 {
        RgbaColor::new(0x66, 0x66, 0x66, color.a)
    } else {
        color
    }
}

fn srgb_to_linear(channel: u8) -> f32 {
    let value = f32::from(channel) / 255.0;
    if value <= 0.04045 {
        value / 12.92
    } else {
        ((value + 0.055) / 1.055).powf(2.4)
    }
}

/// WCAG relative luminance of an opaque colour (alpha is ignored).
fn wcag_luminance(color: RgbaColor) -> f32 {
    0.2126 * srgb_to_linear(color.r)
        + 0.7152 * srgb_to_linear(color.g)
        + 0.0722 * srgb_to_linear(color.b)
}

/// WCAG contrast ratio between two colours, in `1.0..=21.0`.
fn contrast_ratio(first: RgbaColor, second: RgbaColor) -> f32 {
    let a = wcag_luminance(first);
    let b = wcag_luminance(second);
    let (high, low) = if a >= b { (a, b) } else { (b, a) };
    (high + 0.05) / (low + 0.05)
}

fn mix_rgb(from: RgbaColor, to: RgbaColor, amount: f32) -> RgbaColor {
    let t = amount.clamp(0.0, 1.0);
    let blend = |start: u8, end: u8| -> u8 {
        (f32::from(start) + (f32::from(end) - f32::from(start)) * t)
            .round()
            .clamp(0.0, 255.0) as u8
    };
    RgbaColor::new(
        blend(from.r, to.r),
        blend(from.g, to.g),
        blend(from.b, to.b),
        from.a,
    )
}

/// Keeps explicit EPUB text readable: when contrast against the effective
/// background is below WCAG AA, tint the colour toward white (dark themes) or
/// black (light themes) just enough to reach the target. Tinting keeps the
/// hue, so dark navy `#000080` becomes light blue instead of flat grey.
fn adapt_ink_color(
    color: RgbaColor,
    theme: &ReaderTheme,
    background: RgbaColor,
    large_text: bool,
) -> RgbaColor {
    let target = if large_text { 3.0 } else { 4.5 };
    if contrast_ratio(color, background) >= target {
        return color;
    }
    let anchor = if theme_is_dark(theme) {
        RgbaColor::new(255, 255, 255, color.a)
    } else {
        RgbaColor::new(0, 0, 0, color.a)
    };
    let mut low = 0.0f32;
    let mut high = 1.0f32;
    let mut best = anchor;
    for _ in 0..24 {
        let mid = (low + high) * 0.5;
        let candidate = mix_rgb(color, anchor, mid);
        if contrast_ratio(candidate, background) >= target {
            best = candidate;
            high = mid;
        } else {
            low = mid;
        }
    }
    best
}

fn default_inline_code_bg(theme: &ReaderTheme) -> RgbaColor {
    if theme_is_dark(theme) {
        RgbaColor::new(255, 255, 255, 30)
    } else {
        RgbaColor::new(0, 0, 0, 18)
    }
}

#[allow(clippy::too_many_arguments)]
fn push_plan_span(
    spans: &mut Vec<TextSpanPlan>,
    ch: char,
    bold: bool,
    italic: bool,
    code: bool,
    color: RgbaColor,
) {
    let extend = spans.last().is_some_and(|span| {
        span.bold == bold
            && span.italic == italic
            && span.code == code
            && span.color == color
    });
    if extend {
        if let Some(span) = spans.last_mut() {
            span.text.push(ch);
        }
    } else {
        spans.push(TextSpanPlan {
            text: ch.to_string(),
            bold,
            italic,
            code,
            color,
        });
    }
}

fn script_text_line(
    spans: Vec<TextSpanPlan>,
    x: f32,
    y: f32,
    font_size: f32,
    line_height: f32,
) -> TextLinePlan {
    TextLinePlan {
        spans,
        x,
        y,
        font_size: font_size.max(1.0),
        line_height: line_height.max(font_size.max(1.0) * 1.05),
        role: TextRole::Body,
        align: TextAlign::Left,
        max_width: None,
    }
}

#[allow(clippy::too_many_arguments)]
fn push_inline_capsule(
    quads: &mut Vec<DecorationQuad>,
    glyphs: &[LayoutGlyph],
    start: usize,
    end: usize,
    line_base_x: f32,
    line_base_y: f32,
    line_height: f32,
    background: Option<StyleColor>,
    theme: &ReaderTheme,
) {
    if end <= start || start >= glyphs.len() {
        return;
    }
    let first = &glyphs[start];
    let last = &glyphs[end - 1];
    let x0 = line_base_x + first.x - 1.5;
    let x1 = line_base_x + last.x + last.width.max(0.1) + 1.5;
    let height = (line_height * 0.78).max(1.0);
    let rect = Rect::new(
        x0,
        line_base_y + (line_height - height) * 0.5,
        (x1 - x0).max(1.0),
        height,
    );
    let color = background
        .map(style_color_to_rgba)
        .unwrap_or_else(|| default_inline_code_bg(theme));
    quads.push(DecorationQuad {
        rect,
        bg_color: adapt_block_background(color, theme),
        border_color: RgbaColor::new(0, 0, 0, 0),
        border_width: 0.0,
        corner_radius: 3.0,
        corner_radius_bottom: 3.0,
    });
}

/// Returns horizontal runs (absolute page x start/end) whose glyphs fall
/// inside [start, end) for one layout line.
fn glyph_runs_in_line(
    line: &LayoutLine,
    line_base_x: f32,
    start: u64,
    end: u64,
) -> Vec<(f32, f32)> {
    let mut runs = Vec::new();
    if end <= start {
        return runs;
    }
    let mut current: Option<(f32, f32)> = None;
    for glyph in &line.glyphs {
        let inside = glyph.char_offset >= start && glyph.char_offset < end;
        if inside {
            let gx = line_base_x + glyph.x;
            let gw = glyph.width.max(0.5);
            match current.as_mut() {
                Some((_, run_end)) => {
                    if gx + gw > *run_end {
                        *run_end = gx + gw;
                    }
                }
                None => current = Some((gx, gx + gw)),
            }
        } else if let Some(run) = current.take() {
            runs.push(run);
        }
    }
    if let Some(run) = current {
        runs.push(run);
    }
    runs
}

fn clip_rect(rect: Rect, page: [f32; 2]) -> Option<Rect> {
    let x0 = rect.x.max(0.0);
    let y0 = rect.y.max(0.0);
    let x1 = rect.right().min(page[0]);
    let y1 = rect.bottom().min(page[1]);
    if x1 <= x0 || y1 <= y0 {
        None
    } else {
        Some(Rect::new(x0, y0, x1 - x0, y1 - y0))
    }
}

/// Builds the complete render plan for one page.
pub fn build_page_plan(
    content: &PageContent,
    theme: &ReaderTheme,
    page_size: [f32; 2],
) -> PageRenderPlan {
    let page_w = page_size[0].max(1.0);
    let page_h = page_size[1].max(1.0);
    let layout = &content.layout;
    let content_w = layout.width.max(1.0);
    // Content-box origin comes from the page layout itself (single-page
    // insets or the left/right dual-page pane origins), never re-derived by
    // centering assumptions in the render layer.
    let padding_x = layout.content_origin[0].max(0.0);
    let padding_y = layout.content_origin[1].max(0.0);

    let mut highlight_rects = Vec::new();
    let mut decoration_quads: Vec<DecorationQuad> = Vec::new();
    let mut underline_strokes = Vec::new();
    let mut divider_rects = Vec::new();
    let mut image_rects = Vec::new();
    let mut image_placeholder_rects = Vec::new();
    let mut text_lines = Vec::new();
    let mut code_badges: Vec<CodeBlockBadgePlan> = Vec::new();
    let mut badge_text_lines: Vec<TextLinePlan> = Vec::new();

    // Code block / blockquote boxes and quote borders.
    for block in &layout.block_boxes {
        let rect = Rect::new(
            padding_x + block.x,
            padding_y + block.y,
            block.width,
            block.height,
        );
        let Some(clipped) = clip_rect(rect, [page_w, page_h]) else {
            continue;
        };
        let radius = f32::from(block.style.border_radius);
        let top_radius = if block.rounded_top { radius } else { 0.0 };
        let bottom_radius = if block.rounded_bottom { radius } else { 0.0 };
        if let Some(background) = block.style.background_color {
            decoration_quads.push(DecorationQuad {
                rect: clipped,
                bg_color: adapt_block_background(style_color_to_rgba(background), theme),
                border_color: RgbaColor::new(0, 0, 0, 0),
                border_width: 0.0,
                corner_radius: top_radius,
                corner_radius_bottom: bottom_radius,
            });
        }
        if block.style.border_width > 0 {
            if let Some(border_color) = block.style.border_color {
                let width = block
                    .style
                    .border_width_f32()
                    .min(clipped.width * 0.5)
                    .max(1.0);
                decoration_quads.push(DecorationQuad {
                    rect: Rect::new(clipped.x, clipped.y, width, clipped.height),
                    bg_color: adapt_border_color(style_color_to_rgba(border_color), theme),
                    border_color: RgbaColor::new(0, 0, 0, 0),
                    border_width: 0.0,
                    corner_radius: 0.0,
                    corner_radius_bottom: 0.0,
                });
            }
        }
        // Language badge on the top-right of the first fragment of a
        // language-tagged code block. Layout reserves `CODE_BADGE_TOP_RESERVE`
        // above the first line so the badge never covers code glyphs.
        if block.rounded_top && block.code_text.is_some() {
            if let Some(language) = block.language.as_deref() {
                let label = code_block_badge_label(language);
                if !label.is_empty() {
                    let badge_width = code_block_badge_width(&label);
                    let badge_rect = Rect::new(
                        clipped.right() - CODE_BADGE_MARGIN - badge_width,
                        clipped.y + CODE_BADGE_MARGIN,
                        badge_width,
                        CODE_BADGE_HEIGHT,
                    );
                    if let Some(badge_rect) = clip_rect(badge_rect, [page_w, page_h]) {
                        let background = theme.foreground.with_alpha(0xB0);
                        let text_color = theme.background.with_alpha(0xFF);
                        decoration_quads.push(DecorationQuad {
                            rect: badge_rect,
                            bg_color: background,
                            border_color: RgbaColor::new(0, 0, 0, 0),
                            border_width: 0.0,
                            corner_radius: 4.0,
                            corner_radius_bottom: 4.0,
                        });
                        let estimated_text =
                            label.chars().count().max(1) as f32 * CODE_BADGE_FONT_SIZE * 0.64;
                        let text_x = badge_rect.x
                            + ((badge_rect.width - estimated_text) * 0.5)
                                .max(CODE_BADGE_HORIZONTAL_PADDING * 0.5);
                        badge_text_lines.push(TextLinePlan {
                            spans: vec![TextSpanPlan {
                                text: label.clone(),
                                bold: true,
                                italic: false,
                                code: true,
                                color: text_color,
                            }],
                            x: text_x,
                            y: badge_rect.y
                                + ((badge_rect.height - CODE_BADGE_FONT_SIZE) * 0.5)
                                    .max(0.0),
                            font_size: CODE_BADGE_FONT_SIZE,
                            line_height: CODE_BADGE_HEIGHT,
                            role: TextRole::CodeBadge,
                            align: TextAlign::Left,
                            max_width: Some(badge_rect.width.max(1.0)),
                        });
                        code_badges.push(CodeBlockBadgePlan {
                            rect: badge_rect,
                            label,
                            language: language.to_string(),
                            background,
                            text_color,
                            font_size: CODE_BADGE_FONT_SIZE,
                        });
                    }
                }
            }
        }
    }

    for line in &layout.lines {
        let line_base_x = padding_x + line.x;
        let line_base_y = padding_y + line.y;
        match &line.kind {
            LayoutLineKind::Text => {
                // Right-aligned, non-selectable line number in the code
                // gutter. It is painted from plan metadata only, never from
                // `line.glyphs`, so selection/char_offset stay raw-code only.
                if let Some(number) = line.code_line_number {
                    let label = number.number.max(1).to_string();
                    let number_font_size = line.font_size.max(1.0);
                    let label_width = code_line_number_text_width(number.number, number_font_size)
                        .max(1.0);
                    text_lines.push(TextLinePlan {
                        spans: vec![TextSpanPlan {
                            text: label,
                            bold: false,
                            italic: false,
                            code: true,
                            color: theme.foreground.with_alpha(140),
                        }],
                        x: padding_x + number.right_x - label_width,
                        y: line_base_y,
                        font_size: number_font_size,
                        line_height: line.height.max(number_font_size * 1.05),
                        role: TextRole::CodeLineNumber,
                        align: TextAlign::Left,
                        max_width: Some(label_width),
                    });
                }
                // Determine whether this line sits on a dark block background
                // (code block in night theme) so default ink stays readable.
                let line_center_y = line_base_y + line.height * 0.5;
                let line_bg_dark = layout.block_boxes.iter().any(|block| {
                    let top = padding_y + block.y;
                    let bottom = top + block.height;
                    line_center_y >= top
                        && line_center_y <= bottom
                        && block
                            .style
                            .background_color
                            .is_some_and(|background| {
                                rgba_luminance(adapt_block_background(
                                    style_color_to_rgba(background),
                                    theme,
                                )) < 0.45
                            })
                });

                // Inline code capsules and highlighted inline spans.
                let mut capsule_start: Option<usize> = None;
                for (index, glyph) in line.glyphs.iter().enumerate() {
                    let capsule = glyph.style.inline_code || glyph.style.background_color.is_some();
                    if capsule {
                        if capsule_start.is_none() {
                            capsule_start = Some(index);
                        }
                    } else if let Some(start) = capsule_start.take() {
                        push_inline_capsule(
                            &mut decoration_quads,
                            &line.glyphs,
                            start,
                            index,
                            line_base_x,
                            line_base_y,
                            line.height,
                            line.glyphs[start].style.background_color,
                            theme,
                        );
                    }
                }
                if let Some(start) = capsule_start {
                    push_inline_capsule(
                        &mut decoration_quads,
                        &line.glyphs,
                        start,
                        line.glyphs.len(),
                        line_base_x,
                        line_base_y,
                        line.height,
                        line.glyphs[start].style.background_color,
                        theme,
                    );
                }

                // Highlight rectangles.
                for range in &content.highlights {
                    let color = range.color.unwrap_or(theme.highlight);
                    for (run_start, run_end) in glyph_runs_in_line(
                        line,
                        line_base_x,
                        range.char_offset_start,
                        range.char_offset_end,
                    ) {
                        let rect = Rect::new(
                            run_start,
                            line_base_y + line.height * 0.08,
                            (run_end - run_start).max(1.0),
                            (line.height * 0.84).max(1.0),
                        );
                        if let Some(rect) = clip_rect(rect, [page_w, page_h]) {
                            highlight_rects.push(ColoredRect { rect, color });
                        }
                    }
                }

                // Wavy underline strokes.
                for range in &content.underlines {
                    let color = range.color.unwrap_or(theme.underline);
                    let baseline = line_base_y + line.height * 0.86;
                    for (run_start, run_end) in glyph_runs_in_line(
                        line,
                        line_base_x,
                        range.char_offset_start,
                        range.char_offset_end,
                    ) {
                        if run_end - run_start < 0.5 {
                            continue;
                        }
                        underline_strokes.push(WavyStroke {
                            x0: run_start,
                            x1: run_end,
                            y: baseline,
                            amplitude: range.amplitude.max(0.0),
                            wavelength: range.wavelength.max(1.0),
                            thickness: range.thickness.max(0.5),
                            color,
                        });
                    }
                }

                // Body text spans grouped by consecutive style and colour.
                let effective_background = if line_bg_dark {
                    RgbaColor::new(0x1E, 0x1E, 0x1E, 255)
                } else {
                    theme.background
                };
                let mut spans: Vec<TextSpanPlan> = Vec::new();
                // Body runs are split by glyph font size: hosts paint one
                // `TextLinePlan` with a single font size, so mixing sizes in
                // one plan would render smaller runs (footnotes, captions) at
                // the largest size and push the line past the page edge.
                let mut run_font_size = 0.0f32;
                let mut run_start_x = line_base_x;
                let mut script_lines: Vec<TextLinePlan> = Vec::new();
                let mut script_spans: Vec<TextSpanPlan> = Vec::new();
                let mut script_x = 0.0f32;
                let mut script_shift = 0.0f32;
                let mut script_font_size = line.font_size.max(1.0);
                for glyph in &line.glyphs {
                    let color = match glyph.style.text_color {
                        Some(explicit) => adapt_ink_color(
                            style_color_to_rgba(explicit),
                            theme,
                            effective_background,
                            glyph.font_size >= 24.0
                                || (glyph.style.bold && glyph.font_size >= 18.66),
                        ),
                        None if line_bg_dark => RgbaColor::new(0xE6, 0xE6, 0xE6, 255),
                        None => theme.foreground,
                    };
                    let bold = glyph.style.bold;
                    let italic = glyph.style.italic;
                    let code = glyph.style.code;
                    let glyph_shift =
                        script_baseline_shift(&glyph.style, glyph.font_size.max(1.0));
                    if glyph_shift.abs() > 0.01 {
                        let new_run = script_spans.is_empty()
                            || (script_shift - glyph_shift).abs() > 0.01;
                        if new_run {
                            if !script_spans.is_empty() {
                                script_lines.push(script_text_line(
                                    std::mem::take(&mut script_spans),
                                    script_x,
                                    line_base_y + script_shift,
                                    script_font_size,
                                    line.height,
                                ));
                            }
                            script_x = line_base_x + glyph.x;
                            script_shift = glyph_shift;
                            script_font_size = glyph.font_size.max(1.0);
                        }
                        script_font_size = script_font_size.max(glyph.font_size.max(1.0));
                        push_plan_span(&mut script_spans, glyph.ch, bold, italic, code, color);
                        continue;
                    }
                    if !script_spans.is_empty() {
                        script_lines.push(script_text_line(
                            std::mem::take(&mut script_spans),
                            script_x,
                            line_base_y + script_shift,
                            script_font_size,
                            line.height,
                        ));
                    }
                    let glyph_size = glyph.font_size.max(1.0);
                    if spans.is_empty() {
                        run_font_size = glyph_size;
                        run_start_x = line_base_x + glyph.x;
                    } else if (run_font_size - glyph_size).abs() > 0.01 {
                        let offset_x = (run_start_x - line_base_x).max(0.0);
                        text_lines.push(TextLinePlan {
                            spans: std::mem::take(&mut spans),
                            x: run_start_x,
                            y: line_base_y,
                            font_size: run_font_size,
                            line_height: line.height.max(run_font_size * 1.05),
                            role: TextRole::Body,
                            align: TextAlign::Left,
                            max_width: Some((content_w - line.x - offset_x).max(1.0)),
                        });
                        run_font_size = glyph_size;
                        run_start_x = line_base_x + glyph.x;
                    }
                    push_plan_span(&mut spans, glyph.ch, bold, italic, code, color);
                }
                if !script_spans.is_empty() {
                    script_lines.push(script_text_line(
                        script_spans,
                        script_x,
                        line_base_y + script_shift,
                        script_font_size,
                        line.height,
                    ));
                }
                if !spans.is_empty() {
                    let offset_x = (run_start_x - line_base_x).max(0.0);
                    text_lines.push(TextLinePlan {
                        spans,
                        x: run_start_x,
                        y: line_base_y,
                        font_size: run_font_size.max(1.0),
                        line_height: line.height.max(run_font_size.max(1.0) * 1.05),
                        role: TextRole::Body,
                        align: TextAlign::Left,
                        max_width: Some((content_w - line.x - offset_x).max(1.0)),
                    });
                }
                text_lines.extend(script_lines);
            }
            LayoutLineKind::Image { src } => {
                let rect = Rect::new(
                    line_base_x,
                    line_base_y,
                    line.width.max(1.0),
                    line.height.max(1.0),
                );
                image_placeholder_rects.push(ColoredRect {
                    rect,
                    color: theme.chrome_bar.with_alpha(210),
                });
                image_rects.push(ImagePlacement {
                    src: src.clone(),
                    rect,
                });
            }
            LayoutLineKind::Divider => {
                let width = (line.width.max(1.0) * 0.62).max(1.0);
                let x = line_base_x + (line.width.max(1.0) - width) * 0.5;
                let y = line_base_y + line.height * 0.5 - 0.75;
                divider_rects.push(ColoredRect {
                    rect: Rect::new(x, y, width, 1.5),
                    color: theme.foreground.with_alpha(90),
                });
            }
            LayoutLineKind::TableDivider => {
                let width = line.width.max(1.0);
                let y = line_base_y + line.height * 0.5 - 0.5;
                divider_rects.push(ColoredRect {
                    rect: Rect::new(line_base_x, y, width, 1.0),
                    color: theme.foreground.with_alpha(70),
                });
            }
        }
    }

    text_lines.extend(badge_text_lines);

    // Header / footer status bars.
    let chrome_px = padding_x.max(12.0);
    let mut header_bar = None;
    if content.chrome.show_header && !content.chrome.header.is_empty() {
        let rect = Rect::new(0.0, 0.0, page_w, HEADER_BAR_HEIGHT);
        header_bar = Some(ColoredRect {
            rect,
            color: theme.chrome_bar,
        });
        text_lines.push(TextLinePlan {
            spans: vec![TextSpanPlan {
                text: content.chrome.header.clone(),
                bold: false,
                italic: false,
                code: false,
                color: theme.chrome_foreground,
            }],
            x: chrome_px,
            y: 7.0,
            font_size: 11.0,
            line_height: 16.0,
            role: TextRole::Header,
            align: TextAlign::Left,
            max_width: Some((page_w - chrome_px * 2.0).max(1.0)),
        });
    }

    // Footer page numbers sit directly on the paper (no background bar) and
    // are anchored to the horizontal center of each page/leaf.
    let footer_bar = None;
    if content.chrome.show_footer && !content.chrome.footer.is_empty() {
        text_lines.push(TextLinePlan {
            spans: vec![TextSpanPlan {
                text: content.chrome.footer.clone(),
                bold: false,
                italic: false,
                code: false,
                color: theme.chrome_foreground,
            }],
            x: page_w * 0.5,
            // Keep the footer inside the bottom inset instead of pinning it
            // a few pixels from the window edge.
            y: (page_h - FOOTER_BAR_HEIGHT).max(0.0),
            font_size: 11.0,
            line_height: 16.0,
            role: TextRole::Footer,
            align: TextAlign::Center,
            max_width: Some((page_w - chrome_px * 2.0).max(1.0)),
        });
    }

    let mut progress_track = None;
    let mut progress_fill = None;
    if let Some(progress) = content.chrome.progress {
        let p = if progress.is_finite() {
            progress.clamp(0.0, 1.0)
        } else {
            0.0
        };
        let track = Rect::new(0.0, page_h - 3.0, page_w, 3.0);
        progress_track = Some(ColoredRect {
            rect: track,
            color: theme.chrome_bar.with_alpha(190),
        });
        if p > 0.0 {
            progress_fill = Some(ColoredRect {
                rect: Rect::new(0.0, page_h - 3.0, page_w * p, 3.0),
                color: theme.accent,
            });
        }
    }

    PageRenderPlan {
        size: [page_w, page_h],
        content_origin: [padding_x, padding_y],
        background: theme.background,
        highlight_rects,
        decoration_quads,
        underline_strokes,
        divider_rects,
        image_rects,
        image_placeholder_rects,
        header_bar,
        footer_bar,
        progress_track,
        progress_fill,
        gutter_shadow_rects: Vec::new(),
        code_badges,
        code_overflow_extent: layout.code_overflow_extent(),
        text_lines,
    }
}

/// Expands a wavy underline stroke into short line segments following a sine
/// wave. Segment count stays bounded even for very long underlines.
pub fn expand_wavy_stroke(stroke: &WavyStroke) -> Vec<WaveSegment> {
    let mut segments = Vec::new();
    let span = stroke.x1 - stroke.x0;
    if span <= 0.0 || !span.is_finite() {
        return segments;
    }
    let wavelength = stroke.wavelength.max(1.0);
    let step = (wavelength / 8.0).max(0.75);
    let raw_steps = (span / step).ceil();
    let steps = if raw_steps.is_finite() {
        (raw_steps as usize).clamp(1, 4096)
    } else {
        1
    };
    let amplitude = if stroke.amplitude.is_finite() {
        stroke.amplitude.max(0.0)
    } else {
        0.0
    };
    let thickness = stroke.thickness.max(0.5);
    let mut prev = [stroke.x0, stroke.y];
    for index in 1..=steps {
        let t = index as f32 / steps as f32;
        let x = stroke.x0 + span * t;
        let phase = (x - stroke.x0) / wavelength * std::f32::consts::TAU;
        let y = stroke.y + phase.sin() * amplitude;
        let point = [x, y];
        segments.push(WaveSegment {
            start: prev,
            end: point,
            thickness,
        });
        prev = point;
    }
    segments
}

fn to_ndc(x: f32, y: f32, page_size: [f32; 2]) -> [f32; 2] {
    let w = page_size[0].max(1.0);
    let h = page_size[1].max(1.0);
    [x / w * 2.0 - 1.0, 1.0 - y / h * 2.0]
}

#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Pod, Zeroable)]
pub(crate) struct OverlayVertex {
    pos: [f32; 2],
    color: [f32; 4],
}

impl OverlayVertex {
    fn layout() -> wgpu::VertexBufferLayout<'static> {
        const ATTRIBUTES: [wgpu::VertexAttribute; 2] =
            wgpu::vertex_attr_array![0 => Float32x2, 1 => Float32x4];
        wgpu::VertexBufferLayout {
            array_stride: size_of::<Self>() as wgpu::BufferAddress,
            step_mode: wgpu::VertexStepMode::Vertex,
            attributes: &ATTRIBUTES,
        }
    }
}

fn push_colored_quad(
    vertices: &mut Vec<OverlayVertex>,
    rect: Rect,
    color: [f32; 4],
    page_size: [f32; 2],
) {
    if !rect.is_valid() {
        return;
    }
    let tl = to_ndc(rect.x, rect.y, page_size);
    let tr = to_ndc(rect.right(), rect.y, page_size);
    let br = to_ndc(rect.right(), rect.bottom(), page_size);
    let bl = to_ndc(rect.x, rect.bottom(), page_size);
    let vertex = |pos: [f32; 2]| OverlayVertex { pos, color };
    vertices.push(vertex(tl));
    vertices.push(vertex(tr));
    vertices.push(vertex(br));
    vertices.push(vertex(tl));
    vertices.push(vertex(br));
    vertices.push(vertex(bl));
}

fn push_wave_segment(
    vertices: &mut Vec<OverlayVertex>,
    segment: WaveSegment,
    color: [f32; 4],
    page_size: [f32; 2],
) {
    let dx = segment.end[0] - segment.start[0];
    let dy = segment.end[1] - segment.start[1];
    let len = (dx * dx + dy * dy).sqrt();
    if len <= 0.0001 {
        return;
    }
    let nx = -dy / len * segment.thickness * 0.5;
    let ny = dx / len * segment.thickness * 0.5;
    let a = to_ndc(segment.start[0] + nx, segment.start[1] + ny, page_size);
    let b = to_ndc(segment.end[0] + nx, segment.end[1] + ny, page_size);
    let c = to_ndc(segment.end[0] - nx, segment.end[1] - ny, page_size);
    let d = to_ndc(segment.start[0] - nx, segment.start[1] - ny, page_size);
    let vertex = |pos: [f32; 2]| OverlayVertex { pos, color };
    vertices.push(vertex(a));
    vertices.push(vertex(b));
    vertices.push(vertex(c));
    vertices.push(vertex(a));
    vertices.push(vertex(c));
    vertices.push(vertex(d));
}

#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Pod, Zeroable)]
struct QuadUniform {
    screen_size: [f32; 2],
    _padding: [f32; 2],
}

#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Pod, Zeroable)]
struct QuadInstanceGpu {
    rect: [f32; 4],
    bg_color: [f32; 4],
    border_color: [f32; 4],
    border_width: f32,
    corner_radius: f32,
    corner_radius_bottom: f32,
    _padding: f32,
}

impl QuadInstanceGpu {
    fn layout() -> wgpu::VertexBufferLayout<'static> {
        const ATTRIBUTES: [wgpu::VertexAttribute; 6] = wgpu::vertex_attr_array![
            0 => Float32x4,
            1 => Float32x4,
            2 => Float32x4,
            3 => Float32,
            4 => Float32,
            5 => Float32
        ];
        wgpu::VertexBufferLayout {
            array_stride: size_of::<Self>() as wgpu::BufferAddress,
            step_mode: wgpu::VertexStepMode::Instance,
            attributes: &ATTRIBUTES,
        }
    }
}

/// Converts the CPU plan's decoration quads into instanced GPU data.
pub(crate) fn build_quad_instances(plan: &PageRenderPlan) -> Vec<QuadInstanceGpu> {
    plan.decoration_quads
        .iter()
        .filter(|quad| quad.rect.is_valid())
        .map(|quad| QuadInstanceGpu {
            rect: [quad.rect.x, quad.rect.y, quad.rect.width, quad.rect.height],
            bg_color: quad.bg_color.to_linear(),
            border_color: quad.border_color.to_linear(),
            border_width: quad.border_width.max(0.0),
            corner_radius: quad.corner_radius.max(0.0),
            corner_radius_bottom: quad.corner_radius_bottom.max(0.0),
            _padding: 0.0,
        })
        .collect()
}

/// Converts the CPU plan's solid/wavy overlays into GPU overlay vertices.
pub(crate) fn build_overlay_vertices(
    plan: &PageRenderPlan,
    page_size: [f32; 2],
) -> Vec<OverlayVertex> {
    let mut vertices = Vec::new();
    for colored in &plan.highlight_rects {
        push_colored_quad(
            &mut vertices,
            colored.rect,
            colored.color.to_linear(),
            page_size,
        );
    }
    for colored in &plan.image_placeholder_rects {
        push_colored_quad(
            &mut vertices,
            colored.rect,
            colored.color.to_linear(),
            page_size,
        );
    }
    for colored in &plan.divider_rects {
        push_colored_quad(
            &mut vertices,
            colored.rect,
            colored.color.to_linear(),
            page_size,
        );
    }
    for colored in &plan.gutter_shadow_rects {
        push_colored_quad(
            &mut vertices,
            colored.rect,
            colored.color.to_linear(),
            page_size,
        );
    }
    for stroke in &plan.underline_strokes {
        let color = stroke.color.to_linear();
        for segment in expand_wavy_stroke(stroke) {
            push_wave_segment(&mut vertices, segment, color, page_size);
        }
    }
    for colored in [&plan.header_bar, &plan.footer_bar]
        .into_iter()
        .flatten()
    {
        push_colored_quad(
            &mut vertices,
            colored.rect,
            colored.color.to_linear(),
            page_size,
        );
    }
    for colored in [&plan.progress_track, &plan.progress_fill]
        .into_iter()
        .flatten()
    {
        push_colored_quad(
            &mut vertices,
            colored.rect,
            colored.color.to_linear(),
            page_size,
        );
    }
    vertices
}

#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Pod, Zeroable)]
struct ImageVertex {
    pos: [f32; 2],
    uv: [f32; 2],
}

impl ImageVertex {
    fn layout() -> wgpu::VertexBufferLayout<'static> {
        const ATTRIBUTES: [wgpu::VertexAttribute; 2] =
            wgpu::vertex_attr_array![0 => Float32x2, 1 => Float32x2];
        wgpu::VertexBufferLayout {
            array_stride: size_of::<Self>() as wgpu::BufferAddress,
            step_mode: wgpu::VertexStepMode::Vertex,
            attributes: &ATTRIBUTES,
        }
    }
}

/// Fits an image box inside `outer` while preserving its intrinsic aspect
/// ratio, centered on both axes.
pub fn fit_aspect_rect(outer: Rect, intrinsic: [u32; 2]) -> Rect {
    let [intrinsic_w, intrinsic_h] = intrinsic;
    if intrinsic_w == 0 || intrinsic_h == 0 || !outer.is_valid() {
        return outer;
    }
    let scale = (outer.width / intrinsic_w as f32)
        .min(outer.height / intrinsic_h as f32)
        .max(0.0001);
    let width = (intrinsic_w as f32 * scale).min(outer.width).max(1.0);
    let height = (intrinsic_h as f32 * scale).min(outer.height).max(1.0);
    Rect::new(
        outer.x + (outer.width - width) * 0.5,
        outer.y + (outer.height - height) * 0.5,
        width,
        height,
    )
}

fn build_image_vertices(placement: &ImagePlacement, page_size: [f32; 2]) -> [ImageVertex; 6] {
    let rect = placement.rect;
    let tl = to_ndc(rect.x, rect.y, page_size);
    let tr = to_ndc(rect.right(), rect.y, page_size);
    let br = to_ndc(rect.right(), rect.bottom(), page_size);
    let bl = to_ndc(rect.x, rect.bottom(), page_size);
    [
        ImageVertex {
            pos: tl,
            uv: [0.0, 0.0],
        },
        ImageVertex {
            pos: tr,
            uv: [1.0, 0.0],
        },
        ImageVertex {
            pos: br,
            uv: [1.0, 1.0],
        },
        ImageVertex {
            pos: tl,
            uv: [0.0, 0.0],
        },
        ImageVertex {
            pos: br,
            uv: [1.0, 1.0],
        },
        ImageVertex {
            pos: bl,
            uv: [0.0, 1.0],
        },
    ]
}

/// Build the paper appearance uniform for a legacy theme-only path. The V2.2
/// appearance path uses [`PaperAppearanceUniform::from_config`] directly.
fn paper_uniform_for_theme(theme: &ReaderTheme, width: f32, height: f32) -> PaperAppearanceUniform {
    let paper_color = theme.background.to_linear();
    let text_color = theme.foreground.to_linear();
    let secondary = mix_linear(
        [paper_color[0], paper_color[1], paper_color[2]],
        [text_color[0], text_color[1], text_color[2]],
        0.50,
    );
    let dark = relative_luminance_linear([paper_color[0], paper_color[1], paper_color[2]])
        <= DARK_PAPER_LUMINANCE_THRESHOLD;
    PaperAppearanceUniform {
        paper_color,
        text_color,
        secondary_text_color: [secondary[0], secondary[1], secondary[2], 1.0],
        texture_intensity: if theme.style.is_pure_black() {
            0.0
        } else {
            theme.grain_strength.max(0.0)
        },
        texture_scale: 1.0,
        page_aspect_ratio: width.max(1.0) / height.max(1.0),
        is_dark_paper: if dark { 1.0 } else { 0.0 },
    }
}

const PAPER_WGSL: &str = r#"
struct PaperAppearance {
    paper_color: vec4<f32>,
    text_color: vec4<f32>,
    secondary_text_color: vec4<f32>,
    // x: texture_intensity, y: texture_scale, z: page_aspect_ratio, w: is_dark_paper
    texture_params: vec4<f32>,
};

@group(0) @binding(0) var paper_tex: texture_2d<f32>;
@group(0) @binding(1) var paper_sampler: sampler;
@group(0) @binding(2) var<uniform> mat: PaperAppearance;

struct VertexOutput {
    @builtin(position) clip_position: vec4<f32>,
    @location(0) uv: vec2<f32>,
};

@vertex
fn vs_main(@builtin(vertex_index) vertex_index: u32) -> VertexOutput {
    var corners = array<vec2<f32>, 3>(
        vec2<f32>(-1.0, -1.0),
        vec2<f32>(3.0, -1.0),
        vec2<f32>(-1.0, 3.0),
    );
    let corner = corners[vertex_index];
    var out: VertexOutput;
    out.clip_position = vec4<f32>(corner, 0.0, 1.0);
    out.uv = vec2<f32>((corner.x + 1.0) * 0.5, (1.0 - corner.y) * 0.5);
    return out;
}

fn spine_gutter_shadow(uv: vec2<f32>) -> f32 {
    let d = abs(uv.x - 0.5) / 0.022;
    if (d >= 1.0) {
        return 0.0;
    }
    let falloff = 1.0 - d;
    return 0.72 * exp(-6.0 * d * d) + 0.28 * falloff * falloff;
}

@fragment
fn fs_main(in: VertexOutput) -> @location(0) vec4<f32> {
    let aspect = max(mat.texture_params.z, 0.1);
    let spread = aspect >= 1.25;
    let intensity = clamp(mat.texture_params.x, 0.0, 1.0);
    let scale = max(mat.texture_params.y, 0.1);
    let dark = mat.texture_params.w > 0.5;

    // Logical page-local UV: left/right spread pages tile independently.
    let page_aspect = select(aspect, aspect * 0.5, spread);
    let local_uv = select(in.uv, vec2<f32>(fract(in.uv.x * 2.0), in.uv.y), spread);
    let base_tiling = 4.0 / scale;
    let tiled_uv = vec2<f32>(local_uv.x * page_aspect * base_tiling, local_uv.y * base_tiling);

    var color = mat.paper_color.rgb;
    var micro = vec2<f32>(0.0, 0.0);
    if (intensity > 0.001) {
        let texel = textureSample(paper_tex, paper_sampler, tiled_uv);
        let signed_height = (texel.r - 0.5) * 2.0;
        let grain_amp = select(0.08, 0.004, dark);
        color = clamp(color + vec3<f32>(signed_height * intensity * grain_amp), vec3<f32>(0.0), vec3<f32>(1.0));
        micro = (texel.gb * 2.0 - 1.0) * intensity * 0.35;
    }

    // Micro-normal modulation gives the paper grain a soft directional response.
    let normal = normalize(vec3<f32>(micro.x, micro.y, 1.0));
    let light_dir = normalize(vec3<f32>(-0.35, -0.55, 0.76));
    let light = 0.86 + 0.14 * clamp(dot(normal, light_dir), 0.0, 1.0);
    color = color * light;

    if (spread) {
        let gutter = spine_gutter_shadow(in.uv);
        let dark_strength = select(1.0, 0.35, dark);
        color = color * (1.0 - 0.16 * 0.85 * gutter * dark_strength);
    }
    return vec4<f32>(max(color, vec3<f32>(0.0)), 1.0);
}
"#;

const OVERLAY_WGSL: &str = r#"
struct VertexInput {
    @location(0) position: vec2<f32>,
    @location(1) color: vec4<f32>,
};

struct VertexOutput {
    @builtin(position) clip_position: vec4<f32>,
    @location(0) color: vec4<f32>,
};

@vertex
fn vs_main(in: VertexInput) -> VertexOutput {
    var out: VertexOutput;
    out.clip_position = vec4<f32>(in.position, 0.0, 1.0);
    out.color = in.color;
    return out;
}

@fragment
fn fs_main(in: VertexOutput) -> @location(0) vec4<f32> {
    return in.color;
}
"#;

const IMAGE_WGSL: &str = r#"
struct VertexInput {
    @location(0) position: vec2<f32>,
    @location(1) uv: vec2<f32>,
};

struct VertexOutput {
    @builtin(position) clip_position: vec4<f32>,
    @location(0) uv: vec2<f32>,
};

@group(0) @binding(0) var image_texture: texture_2d<f32>;
@group(0) @binding(1) var image_sampler: sampler;

@vertex
fn vs_main(in: VertexInput) -> VertexOutput {
    var out: VertexOutput;
    out.clip_position = vec4<f32>(in.position, 0.0, 1.0);
    out.uv = in.uv;
    return out;
}

@fragment
fn fs_main(in: VertexOutput) -> @location(0) vec4<f32> {
    return textureSample(image_texture, image_sampler, in.uv);
}
"#;

#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum ImageUploadError {
    #[error("invalid image dimensions: {width}x{height}")]
    InvalidDimensions { width: u32, height: u32 },
    #[error("image RGBA buffer length {actual} does not match expected {expected}")]
    InvalidLength { expected: usize, actual: usize },
}

struct ImageResource {
    _texture: wgpu::Texture,
    bind_group: wgpu::BindGroup,
    width: u32,
    height: u32,
}

fn build_pipeline(
    device: &wgpu::Device,
    label: &str,
    shader: &wgpu::ShaderModule,
    layout: &wgpu::PipelineLayout,
    vertex_buffers: &[wgpu::VertexBufferLayout<'static>],
    target_format: wgpu::TextureFormat,
    blend: wgpu::BlendState,
) -> wgpu::RenderPipeline {
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some(label),
        layout: Some(layout),
        vertex: wgpu::VertexState {
            module: shader,
            entry_point: Some("vs_main"),
            compilation_options: wgpu::PipelineCompilationOptions::default(),
            buffers: vertex_buffers,
        },
        fragment: Some(wgpu::FragmentState {
            module: shader,
            entry_point: Some("fs_main"),
            compilation_options: wgpu::PipelineCompilationOptions::default(),
            targets: &[Some(wgpu::ColorTargetState {
                format: target_format,
                blend: Some(blend),
                write_mask: wgpu::ColorWrites::ALL,
            })],
        }),
        primitive: wgpu::PrimitiveState::default(),
        depth_stencil: None,
        multisample: wgpu::MultisampleState::default(),
        multiview: None,
        cache: None,
    })
}

fn create_page_targets(
    device: &wgpu::Device,
    width: u32,
    height: u32,
) -> ([wgpu::Texture; 2], [wgpu::TextureView; 2]) {
    let create = || {
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("vplib-reader-page-target"),
            size: wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: PAGE_TARGET_FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        });
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        (texture, view)
    };
    let (t0, v0) = create();
    let (t1, v1) = create();
    ([t0, t1], [v0, v1])
}

/// GPU renderer for L3 reader pages. Owns two offscreen page targets and the
/// page-curl composite pipeline.
pub struct ReaderRenderPass {
    format: wgpu::TextureFormat,
    page_size: [u32; 2],
    theme: ReaderTheme,
    encode_srgb_output: bool,

    page_textures: [wgpu::Texture; 2],
    page_views: [wgpu::TextureView; 2],

    paper_pipeline: wgpu::RenderPipeline,
    paper_textures: PaperTextureManager,

    overlay_pipeline: wgpu::RenderPipeline,

    quad_pipeline: wgpu::RenderPipeline,
    quad_uniform: wgpu::Buffer,
    quad_bind_group: wgpu::BindGroup,

    image_pipeline: wgpu::RenderPipeline,
    image_bind_group_layout: wgpu::BindGroupLayout,
    image_sampler: wgpu::Sampler,
    images: HashMap<String, ImageResource>,

    curl_pipeline: wgpu::RenderPipeline,
    curl_bind_group: wgpu::BindGroup,
    curl_uniform: wgpu::Buffer,
    curl_bind_group_layout: wgpu::BindGroupLayout,

    font_system: FontSystem,
    swash_cache: SwashCache,
    text_atlas: TextAtlas,
    text_renderer: TextRenderer,
    text_viewport: Viewport,

    contents: [Option<PageContent>; 2],
    plans: [Option<PageRenderPlan>; 2],
    page_dirty: [bool; 2],
    spread_enabled: bool,
    spread_contents: [Option<SpreadPageContent>; 2],
}

impl ReaderRenderPass {
    pub fn new(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        output_format: wgpu::TextureFormat,
        width: u32,
        height: u32,
        theme: ReaderTheme,
    ) -> Self {
        let width = width.max(1);
        let height = height.max(1);

        // ---- Paper texture + appearance pipeline ----
        let mut paper_textures = PaperTextureManager::new(device, queue);
        paper_textures.update_uniform(
            queue,
            paper_uniform_for_theme(&theme, width as f32, height as f32),
        );
        let paper_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("vplib-reader-paper-shader"),
            source: wgpu::ShaderSource::Wgsl(PAPER_WGSL.into()),
        });
        let paper_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("vplib-reader-paper-pipeline-layout"),
            bind_group_layouts: &[paper_textures.bind_group_layout()],
            push_constant_ranges: &[],
        });
        let paper_pipeline = build_pipeline(
            device,
            "vplib-reader-paper-pipeline",
            &paper_shader,
            &paper_layout,
            &[],
            PAGE_TARGET_FORMAT,
            wgpu::BlendState::REPLACE,
        );

        // ---- Overlay (rects + wavy underlines) pipeline ----
        let overlay_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("vplib-reader-overlay-shader"),
            source: wgpu::ShaderSource::Wgsl(OVERLAY_WGSL.into()),
        });
        let overlay_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("vplib-reader-overlay-pipeline-layout"),
            bind_group_layouts: &[],
            push_constant_ranges: &[],
        });
        let overlay_vertex_layouts = [OverlayVertex::layout()];
        let overlay_pipeline = build_pipeline(
            device,
            "vplib-reader-overlay-pipeline",
            &overlay_shader,
            &overlay_layout,
            &overlay_vertex_layouts,
            PAGE_TARGET_FORMAT,
            wgpu::BlendState::ALPHA_BLENDING,
        );

        // ---- SDF rounded-rectangle decoration pipeline ----
        let quad_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("vplib-reader-quad-shader"),
            source: wgpu::ShaderSource::Wgsl(QUAD_WGSL.into()),
        });
        let quad_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("vplib-reader-quad-bgl"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::VERTEX,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            }],
        });
        let quad_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("vplib-reader-quad-pipeline-layout"),
            bind_group_layouts: &[&quad_bgl],
            push_constant_ranges: &[],
        });
        let quad_vertex_layouts = [QuadInstanceGpu::layout()];
        let quad_pipeline = build_pipeline(
            device,
            "vplib-reader-quad-pipeline",
            &quad_shader,
            &quad_layout,
            &quad_vertex_layouts,
            PAGE_TARGET_FORMAT,
            wgpu::BlendState::ALPHA_BLENDING,
        );
        let quad_uniform = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("vplib-reader-quad-uniform"),
            size: size_of::<QuadUniform>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let initial_quad = QuadUniform {
            screen_size: [width as f32, height as f32],
            _padding: [0.0, 0.0],
        };
        queue.write_buffer(&quad_uniform, 0, bytemuck::bytes_of(&initial_quad));
        let quad_bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("vplib-reader-quad-bind-group"),
            layout: &quad_bgl,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: quad_uniform.as_entire_binding(),
            }],
        });

        // ---- Image pipeline ----
        let image_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("vplib-reader-image-shader"),
            source: wgpu::ShaderSource::Wgsl(IMAGE_WGSL.into()),
        });
        let image_bind_group_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("vplib-reader-image-bgl"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });
        let image_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("vplib-reader-image-pipeline-layout"),
            bind_group_layouts: &[&image_bind_group_layout],
            push_constant_ranges: &[],
        });
        let image_vertex_layouts = [ImageVertex::layout()];
        let image_pipeline = build_pipeline(
            device,
            "vplib-reader-image-pipeline",
            &image_shader,
            &image_layout,
            &image_vertex_layouts,
            PAGE_TARGET_FORMAT,
            wgpu::BlendState::ALPHA_BLENDING,
        );
        let image_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("vplib-reader-image-sampler"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            address_mode_w: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::FilterMode::Nearest,
            ..Default::default()
        });

        // ---- Page curl composite pipeline ----
        let curl_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("vplib-reader-page-curl-shader"),
            source: wgpu::ShaderSource::Wgsl(PAGE_CURL_WGSL.into()),
        });
        let curl_bind_group_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("vplib-reader-page-curl-bgl"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 3,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });
        let curl_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("vplib-reader-page-curl-pipeline-layout"),
            bind_group_layouts: &[&curl_bind_group_layout, paper_textures.bind_group_layout()],
            push_constant_ranges: &[],
        });
        let curl_pipeline = build_pipeline(
            device,
            "vplib-reader-page-curl-pipeline",
            &curl_shader,
            &curl_layout,
            &[],
            output_format,
            wgpu::BlendState::REPLACE,
        );
        let curl_uniform = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("vplib-reader-page-curl-uniform"),
            size: size_of::<PageCurlUniform>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let initial_curl = PageCurlState::default().to_uniform(
            width as f32,
            height as f32,
            theme.paper_back.to_linear(),
            !output_format.is_srgb(),
        );
        queue.write_buffer(&curl_uniform, 0, bytemuck::bytes_of(&initial_curl));
        let page_textures_views = create_page_targets(device, width, height);
        let page_textures = page_textures_views.0;
        let page_views = page_textures_views.1;
        let curl_bind_group = Self::create_curl_bind_group(
            device,
            &curl_bind_group_layout,
            &curl_uniform,
            &page_views,
            &image_sampler,
        );

        // ---- glyphon text pipeline ----
        let mut font_system = FontSystem::new();
        crate::layout::configure_system_fonts(&mut font_system);
        let swash_cache = SwashCache::new();
        let text_cache = GlyphonCache::new(device);
        let mut text_atlas = TextAtlas::with_color_mode(
            device,
            queue,
            &text_cache,
            PAGE_TARGET_FORMAT,
            ColorMode::Accurate,
        );
        let mut text_viewport = Viewport::new(device, &text_cache);
        text_viewport.update(
            queue,
            Resolution {
                width,
                height,
            },
        );
        let text_renderer = TextRenderer::new(
            &mut text_atlas,
            device,
            wgpu::MultisampleState::default(),
            None,
        );

        Self {
            format: output_format,
            page_size: [width, height],
            encode_srgb_output: !output_format.is_srgb(),
            theme,
            page_textures,
            page_views,
            paper_pipeline,
            paper_textures,
            overlay_pipeline,
            quad_pipeline,
            quad_uniform,
            quad_bind_group,
            image_pipeline,
            image_bind_group_layout,
            image_sampler,
            images: HashMap::new(),
            curl_pipeline,
            curl_bind_group,
            curl_uniform,
            curl_bind_group_layout,
            font_system,
            swash_cache,
            text_atlas,
            text_renderer,
            text_viewport,
            contents: [None, None],
            plans: [None, None],
            page_dirty: [true, true],
            spread_enabled: false,
            spread_contents: [None, None],
        }
    }

    fn create_curl_bind_group(
        device: &wgpu::Device,
        layout: &wgpu::BindGroupLayout,
        uniform: &wgpu::Buffer,
        views: &[wgpu::TextureView; 2],
        sampler: &wgpu::Sampler,
    ) -> wgpu::BindGroup {
        device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("vplib-reader-page-curl-bind-group"),
            layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: uniform.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(&views[0]),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::TextureView(&views[1]),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: wgpu::BindingResource::Sampler(sampler),
                },
            ],
        })
    }

    pub fn theme(&self) -> &ReaderTheme {
        &self.theme
    }

    pub fn page_size(&self) -> [u32; 2] {
        self.page_size
    }

    pub fn output_format(&self) -> wgpu::TextureFormat {
        self.format
    }

    pub fn plan(&self, slot: usize) -> Option<&PageRenderPlan> {
        self.plans.get(slot).and_then(|plan| plan.as_ref())
    }

    pub fn is_page_dirty(&self, slot: usize) -> bool {
        self.page_dirty.get(slot).copied().unwrap_or(false)
    }

    /// Hot-swaps theme colors. Pipelines, samplers, font system, glyphon
    /// atlas and offscreen targets are reused; only uniforms and plans are
    /// rebuilt so parchment <-> pure-black switching is seamless.
    pub fn set_theme(&mut self, queue: &wgpu::Queue, theme: ReaderTheme) {
        if self.theme == theme {
            return;
        }
        self.theme = theme;
        let [width, height] = self.page_size;
        let uniform = paper_uniform_for_theme(&self.theme, width as f32, height as f32);
        self.paper_textures.update_uniform(queue, uniform);
        self.rebuild_all_plans();
    }

    /// V2.2 live appearance update: paper color, text color, paper texture,
    /// intensity and scale. Only uniforms are rewritten; glyphon re-renders
    /// text/highlights with the new colors on the next frame.
    pub fn set_appearance(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        cache_root: &std::path::Path,
        config: &ReaderAppearanceConfig,
    ) {
        let theme = ReaderTheme::from_appearance(config);
        self.set_theme(queue, theme);
        let [width, height] = self.page_size;
        self.paper_textures.update_appearance(
            queue,
            config,
            width as f32 / height.max(1) as f32,
        );
        self.paper_textures
            .set_paper_texture(device, queue, cache_root, config.paper_texture_id);
        self.rebuild_all_plans();
    }

    /// Read access to the paper texture cache / appearance binding group.
    pub fn paper_textures(&self) -> &PaperTextureManager {
        &self.paper_textures
    }

    /// Recreates the offscreen page targets after a viewport size change.
    pub fn resize(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, width: u32, height: u32) {
        let width = width.max(1);
        let height = height.max(1);
        if self.page_size == [width, height] {
            return;
        }
        self.page_size = [width, height];
        let (textures, views) = create_page_targets(device, width, height);
        self.page_textures = textures;
        self.page_views = views;
        self.curl_bind_group = Self::create_curl_bind_group(
            device,
            &self.curl_bind_group_layout,
            &self.curl_uniform,
            &self.page_views,
            &self.image_sampler,
        );
        self.text_viewport.update(
            queue,
            Resolution {
                width,
                height,
            },
        );
        let paper = paper_uniform_for_theme(&self.theme, width as f32, height as f32);
        self.paper_textures.update_uniform(queue, paper);
        let quad = QuadUniform {
            screen_size: [width as f32, height as f32],
            _padding: [0.0, 0.0],
        };
        queue.write_buffer(&self.quad_uniform, 0, bytemuck::bytes_of(&quad));
        self.rebuild_all_plans();
    }

    /// Sets the current page (slot 0). Pass None to clear the slot.
    pub fn set_current_page(&mut self, content: Option<&PageContent>) {
        self.set_slot(0, content);
    }

    /// Sets the next page (slot 1) used as the reveal target during a turn.
    pub fn set_next_page(&mut self, content: Option<&PageContent>) {
        self.set_slot(1, content);
    }

    /// Sets both page slots at once (single-page mode).
    pub fn set_pages(&mut self, current: Option<&PageContent>, next: Option<&PageContent>) {
        self.spread_enabled = false;
        self.contents[0] = current.cloned();
        self.contents[1] = next.cloned();
        self.rebuild_all_plans();
    }

    /// Enables or disables dual-page spread compositing. In spread mode the
    /// slots hold left/right pans that are packed into full-viewport plans
    /// with the centered spine gutter and rendered with `SpreadCurl`.
    pub fn set_spread_enabled(&mut self, enabled: bool) {
        if self.spread_enabled == enabled {
            return;
        }
        self.spread_enabled = enabled;
        self.rebuild_all_plans();
    }

    pub fn spread_enabled(&self) -> bool {
        self.spread_enabled
    }

    /// Sets both spread slots (current spread and next spread).
    pub fn set_spread_pages(
        &mut self,
        current: Option<&SpreadPageContent>,
        next: Option<&SpreadPageContent>,
    ) {
        self.spread_enabled = true;
        self.spread_contents[0] = current.cloned();
        self.spread_contents[1] = next.cloned();
        self.rebuild_all_plans();
    }

    fn build_slot_plan(&self, slot: usize) -> Option<PageRenderPlan> {
        let page_size = [self.page_size[0] as f32, self.page_size[1] as f32];
        if self.spread_enabled {
            self.spread_contents.get(slot).and_then(|slot| slot.as_ref()).map(
                |spread| {
                    compose_spread_plan(
                        spread.left.as_ref(),
                        spread.right.as_ref(),
                        &self.theme,
                        page_size,
                    )
                },
            )
        } else {
            self.contents.get(slot).and_then(|slot| slot.as_ref()).map(
                |content| build_page_plan(content, &self.theme, page_size),
            )
        }
    }

    fn rebuild_all_plans(&mut self) {
        for slot in 0..2 {
            self.plans[slot] = self.build_slot_plan(slot);
            self.page_dirty[slot] = true;
        }
    }

    fn set_slot(&mut self, slot: usize, content: Option<&PageContent>) {
        if slot >= 2 {
            return;
        }
        self.spread_enabled = false;
        self.contents[slot] = content.cloned();
        self.plans[slot] = self.build_slot_plan(slot);
        self.page_dirty[slot] = true;
    }

    /// Uploads or replaces an image texture used by PageLayout image lines.
    pub fn update_image(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        src: &str,
        width: u32,
        height: u32,
        rgba: &[u8],
    ) -> Result<(), ImageUploadError> {
        if width == 0 || height == 0 {
            return Err(ImageUploadError::InvalidDimensions { width, height });
        }
        let expected = width as usize * height as usize * 4;
        if rgba.len() != expected {
            return Err(ImageUploadError::InvalidLength {
                expected,
                actual: rgba.len(),
            });
        }
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("vplib-reader-image-texture"),
            size: wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8UnormSrgb,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &texture,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            rgba,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(width * 4),
                rows_per_image: Some(height),
            },
            wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
        );
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("vplib-reader-image-bind-group"),
            layout: &self.image_bind_group_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Sampler(&self.image_sampler),
                },
            ],
        });
        self.images.insert(
            src.to_string(),
            ImageResource {
                _texture: texture,
                bind_group,
                width,
                height,
            },
        );
        self.page_dirty[0] = true;
        self.page_dirty[1] = true;
        Ok(())
    }

    pub fn remove_image(&mut self, src: &str) {
        if self.images.remove(src).is_some() {
            self.page_dirty[0] = true;
            self.page_dirty[1] = true;
        }
    }

    fn prepare_text(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        plan: &PageRenderPlan,
    ) -> Result<(), glyphon::PrepareError> {
        let mut buffers: Vec<Buffer> = Vec::with_capacity(plan.text_lines.len());
        for line in &plan.text_lines {
            let font_size = line.font_size.max(1.0);
            let line_height = line.line_height.max(font_size * 1.05);
            let metrics = Metrics::new(font_size, line_height);
            let default_color = line
                .spans
                .first()
                .map(|span| span.color)
                .unwrap_or(self.theme.foreground);
            let default_attrs = Attrs::new()
                .family(Family::Serif)
                .color(default_color.to_cosmic());
            let mut buffer = Buffer::new_empty(metrics);
            buffer.set_wrap(&mut self.font_system, Wrap::None);
            let spans: Vec<(&str, Attrs)> = line
                .spans
                .iter()
                .map(|span| {
                    let attrs = Attrs::new()
                        .family(if span.code {
                            Family::Monospace
                        } else {
                            Family::Serif
                        })
                        .weight(if span.bold {
                            Weight::BOLD
                        } else {
                            Weight::NORMAL
                        })
                        .style(if span.italic {
                            CosmicStyle::Italic
                        } else {
                            CosmicStyle::Normal
                        })
                        .color(span.color.to_cosmic());
                    (span.text.as_str(), attrs)
                })
                .collect();
            buffer.set_rich_text(
                &mut self.font_system,
                spans,
                default_attrs,
                Shaping::Advanced,
            );
            buffer.shape_until_scroll(&mut self.font_system, false);
            buffers.push(buffer);
        }

        let areas: Vec<TextArea<'_>> = buffers
            .iter()
            .zip(plan.text_lines.iter())
            .map(|(buffer, line)| {
                let default_color = line
                    .spans
                    .first()
                    .map(|span| span.color)
                    .unwrap_or(self.theme.foreground);
                let width = buffer
                    .layout_runs()
                    .next()
                    .map(|run| run.line_w.max(0.0))
                    .unwrap_or(0.0);
                let left = match line.align {
                    TextAlign::Center => line.x - width * 0.5,
                    TextAlign::Right => line.x - width,
                    TextAlign::Left | TextAlign::Justify => line.x,
                };
                TextArea {
                    buffer,
                    left,
                    top: line.y,
                    scale: 1.0,
                    bounds: TextBounds::default(),
                    default_color: default_color.to_cosmic(),
                    custom_glyphs: &[],
                }
            })
            .collect();

        self.text_renderer.prepare(
            device,
            queue,
            &mut self.font_system,
            &mut self.text_atlas,
            &self.text_viewport,
            areas,
            &mut self.swash_cache,
        )
    }

    fn encode_page(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        slot: usize,
    ) {
        if !self.page_dirty[slot] {
            return;
        }
        self.page_dirty[slot] = false;

        let page_size = [self.page_size[0] as f32, self.page_size[1] as f32];
        let background = self.theme.background.to_linear();
        let clear = wgpu::Color {
            r: f64::from(background[0]),
            g: f64::from(background[1]),
            b: f64::from(background[2]),
            a: 1.0,
        };

        let Some(plan) = self.plans[slot].clone() else {
            let _pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("vplib-reader-page-clear-pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &self.page_views[slot],
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(clear),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
            });
            return;
        };

        if let Err(err) = self.prepare_text(device, queue, &plan) {
            log::warn!("vplib-reader: glyphon text prepare failed: {err:?}");
        }

        let quad_instances = build_quad_instances(&plan);
        let quad_buffer = if quad_instances.is_empty() {
            None
        } else {
            let bytes: &[u8] = bytemuck::cast_slice(&quad_instances);
            let buffer = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("vplib-reader-quad-instances"),
                size: bytes.len() as u64,
                usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            queue.write_buffer(&buffer, 0, bytes);
            Some(buffer)
        };

        let overlay_vertices = build_overlay_vertices(&plan, page_size);
        let overlay_buffer = if overlay_vertices.is_empty() {
            None
        } else {
            let bytes: &[u8] = bytemuck::cast_slice(&overlay_vertices);
            let buffer = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("vplib-reader-overlay-vertices"),
                size: bytes.len() as u64,
                usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            queue.write_buffer(&buffer, 0, bytes);
            Some(buffer)
        };

        let mut image_draws: Vec<(wgpu::Buffer, String)> = Vec::new();
        for placement in &plan.image_rects {
            let Some(image) = self.images.get(&placement.src) else {
                continue;
            };
            let fitted = ImagePlacement {
                src: placement.src.clone(),
                rect: fit_aspect_rect(placement.rect, [image.width, image.height]),
            };
            let vertices = build_image_vertices(&fitted, page_size);
            let bytes: &[u8] = bytemuck::cast_slice(&vertices);
            let buffer = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("vplib-reader-image-vertices"),
                size: bytes.len() as u64,
                usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            queue.write_buffer(&buffer, 0, bytes);
            image_draws.push((buffer, placement.src.clone()));
        }

        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("vplib-reader-page-pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &self.page_views[slot],
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(clear),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
            });

            // 1. Paper background with procedural grain texture.
            pass.set_pipeline(&self.paper_pipeline);
            pass.set_bind_group(0, self.paper_textures.bind_group(), &[]);
            pass.draw(0..3, 0..1);

            // 2. Decoration layer: instanced SDF rounded rectangles (code
            // block / blockquote boxes and inline-code capsules).
            if let Some(buffer) = quad_buffer.as_ref() {
                pass.set_pipeline(&self.quad_pipeline);
                pass.set_bind_group(0, &self.quad_bind_group, &[]);
                pass.set_vertex_buffer(0, buffer.slice(..));
                pass.draw(0..6, 0..quad_instances.len() as u32);
            }

            // 3. Highlights, placeholders, dividers, wavy underlines, chrome.
            if let Some(buffer) = overlay_buffer.as_ref() {
                pass.set_pipeline(&self.overlay_pipeline);
                pass.set_vertex_buffer(0, buffer.slice(..));
                pass.draw(0..overlay_vertices.len() as u32, 0..1);
            }

            // 4. Uploaded inline images.
            if !image_draws.is_empty() {
                pass.set_pipeline(&self.image_pipeline);
                for (buffer, src) in &image_draws {
                    if let Some(image) = self.images.get(src) {
                        pass.set_bind_group(0, &image.bind_group, &[]);
                        pass.set_vertex_buffer(0, buffer.slice(..));
                        pass.draw(0..6, 0..1);
                    }
                }
            }

            // 5. glyphon shaped text (always on top of decorations).
            if let Err(err) =
                self.text_renderer
                    .render(&self.text_atlas, &self.text_viewport, &mut pass)
            {
                log::warn!("vplib-reader: glyphon text render failed: {err:?}");
            }
        }
    }

    /// Records both offscreen page updates (when dirty) and composites the
    /// current/next pair into output_view using curl.
    pub fn render(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        output_view: &wgpu::TextureView,
        curl: &PageCurlState,
    ) {
        let [width, height] = self.page_size;
        let mut effective_curl = curl.clone();
        if self.spread_enabled && effective_curl.mode == PageTurnMode::Curl3D {
            effective_curl.mode = PageTurnMode::SpreadCurl;
        } else if !self.spread_enabled && effective_curl.mode.is_spread() {
            effective_curl.mode = PageTurnMode::Curl3D;
        }
        let uniform = effective_curl.to_uniform(
            width as f32,
            height as f32,
            self.theme.paper_back.to_linear(),
            self.encode_srgb_output,
        );
        queue.write_buffer(&self.curl_uniform, 0, bytemuck::bytes_of(&uniform));

        self.encode_page(device, queue, encoder, 0);
        self.encode_page(device, queue, encoder, 1);
        self.text_atlas.trim();

        {
            let _pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("vplib-reader-page-curl-pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: output_view,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
            });
            let mut pass = _pass;
            pass.set_pipeline(&self.curl_pipeline);
            pass.set_bind_group(0, &self.curl_bind_group, &[]);
            pass.set_bind_group(1, self.paper_textures.bind_group(), &[]);
            pass.draw(0..3, 0..1);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sanitizer::TextStyle;

    fn sample_page_layout() -> PageLayout {
        let style = TextStyle::default();
        let bold = TextStyle {
            bold: true,
            ..TextStyle::default()
        };
        let line1 = LayoutLine {
            kind: LayoutLineKind::Text,
            glyphs: vec![
                LayoutGlyph {
                    ch: '你',
                    char_offset: 0,
                    is_marker: false,
                    x: 0.0,
                    width: 18.0,
                    style,
                    font_size: 18.0,
                },
                LayoutGlyph {
                    ch: '好',
                    char_offset: 1,
                    is_marker: false,
                    x: 18.0,
                    width: 18.0,
                    style,
                    font_size: 18.0,
                },
                LayoutGlyph {
                    ch: '!',
                    char_offset: 2,
                    is_marker: false,
                    x: 36.0,
                    width: 9.0,
                    style: bold,
                    font_size: 18.0,
                },
            ],
            x: 0.0,
            y: 0.0,
            width: 45.0,
            height: 28.8,
            font_size: 18.0,
            char_offset_start: 0,
            char_offset_end: 3,
            code_line_number: None,
            code_overflow: false,
        };
        let line2 = LayoutLine {
            kind: LayoutLineKind::Text,
            glyphs: vec![
                LayoutGlyph {
                    ch: '世',
                    char_offset: 3,
                    is_marker: false,
                    x: 0.0,
                    width: 18.0,
                    style,
                    font_size: 18.0,
                },
                LayoutGlyph {
                    ch: '界',
                    char_offset: 4,
                    is_marker: false,
                    x: 18.0,
                    width: 18.0,
                    style,
                    font_size: 18.0,
                },
            ],
            x: 12.0,
            y: 28.8,
            width: 36.0,
            height: 28.8,
            font_size: 18.0,
            char_offset_start: 3,
            char_offset_end: 5,
            code_line_number: None,
            code_overflow: false,
        };
        let image_line = LayoutLine {
            kind: LayoutLineKind::Image {
                src: "images/map.png".to_string(),
            },
            glyphs: Vec::new(),
            x: 0.0,
            y: 60.0,
            width: 312.0,
            height: 160.0,
            font_size: 18.0,
            char_offset_start: 5,
            char_offset_end: 6,
            code_line_number: None,
            code_overflow: false,
        };
        let divider_line = LayoutLine {
            kind: LayoutLineKind::Divider,
            glyphs: Vec::new(),
            x: 0.0,
            y: 222.0,
            width: 312.0,
            height: 24.0,
            font_size: 18.0,
            char_offset_start: 6,
            char_offset_end: 7,
            code_line_number: None,
            code_overflow: false,
        };
        PageLayout {
            chapter_index: 2,
            page_index: 7,
            char_offset_start: 0,
            char_offset_end: 7,
            width: 312.0,
            height: 576.0,
            content_origin: [24.0, 32.0],
            lines: vec![line1, line2, image_line, divider_line],
            block_boxes: Vec::new(),
        }
    }

    fn sample_page_content() -> PageContent {
        let chrome = ReaderChrome::new("第二章 测试", "7 / 42").with_progress(0.25);
        PageContent::new(sample_page_layout())
            .with_chrome(chrome)
            .with_highlights(vec![HighlightRange::new(1, 4)])
            .with_underlines(vec![WavyUnderlineRange::new(0, 5)])
    }

    #[test]
    fn theme_presets_match_product_contract() {
        let parchment = ReaderTheme::parchment();
        assert_eq!(parchment.background, RgbaColor::opaque(0xF5, 0xEC, 0xD7));
        assert_eq!(parchment.foreground, RgbaColor::opaque(0x3B, 0x2F, 0x23));
        assert_eq!(parchment.accent, RgbaColor::opaque(0xB8, 0x86, 0x0B));
        assert_eq!(parchment.style, PaperStyle::Parchment);

        let eye = ReaderTheme::eye_care();
        assert!(eye.background.g > eye.background.r);
        assert_eq!(eye.style, PaperStyle::EyeCare);

        let night = ReaderTheme::night();
        assert_eq!(night.background, RgbaColor::opaque(0x00, 0x00, 0x00));
        assert!(night.is_pure_black_background());
        assert_eq!(night.grain_strength, 0.0);
        assert_eq!(night.vignette_strength, 0.0);
        assert!(night.can_hot_switch_to(&parchment));

        assert!(ReaderTheme::preset("green").is_some());
        assert!(ReaderTheme::preset("night").is_some());
        assert!(ReaderTheme::preset("unknown").is_none());
    }

    #[test]
    fn theme_from_hex_and_color_parsing() {
        let color = RgbaColor::from_hex("#F5ECD7").unwrap();
        assert_eq!(color, RgbaColor::opaque(0xF5, 0xEC, 0xD7));
        assert_eq!(color.to_hex(), "#F5ECD7");
        let alpha = RgbaColor::from_hex("11223380").unwrap();
        assert_eq!(alpha.a, 0x80);
        assert_eq!(alpha.to_hex(), "#11223380");
        assert!(RgbaColor::from_hex("#XYZ").is_err());
        assert!(RgbaColor::from_hex("#12345").is_err());

        let theme = ReaderTheme::from_hex(
            "custom",
            "自定义",
            "#F5ECD7",
            "#3B2F23",
            "#B8860B",
            20.0,
            1.8,
        )
        .unwrap();
        assert_eq!(theme.style, PaperStyle::Parchment);
        assert_eq!(theme.font_size_sp, 20.0);
        assert_eq!(theme.line_height, 1.8);
        assert_eq!(theme.highlight.a, 0x45);

        let night = ReaderTheme::from_hex("n", "夜", "#000000", "#FFFFFF", "#FFCC00", 18.0, 1.6).unwrap();
        assert_eq!(night.style, PaperStyle::Night);
        assert!(night.is_pure_black_background());
    }

    #[test]
    fn srgb_linear_conversion_endpoints() {
        assert_eq!(RgbaColor::opaque(0, 0, 0).to_linear()[0], 0.0);
        assert_eq!(RgbaColor::opaque(255, 255, 255).to_linear()[0], 1.0);
        let mid = RgbaColor::opaque(128, 128, 128).to_linear()[0];
        assert!(mid > 0.2 && mid < 0.25);
        assert_eq!(RgbaColor::opaque(10, 20, 30).with_alpha(64).to_linear()[3], 64.0 / 255.0);
    }

    #[test]
    fn page_curl_uniform_layout_matches_shader_size() {
        assert_eq!(size_of::<PageCurlUniform>(), 80);
        assert_eq!(std::mem::offset_of!(PageCurlUniform, screen_size), 0);
        assert_eq!(std::mem::offset_of!(PageCurlUniform, pointer_start), 8);
        assert_eq!(std::mem::offset_of!(PageCurlUniform, pointer_current), 16);
        assert_eq!(std::mem::offset_of!(PageCurlUniform, progress), 24);
        assert_eq!(std::mem::offset_of!(PageCurlUniform, radius), 28);
        assert_eq!(std::mem::offset_of!(PageCurlUniform, shadow_strength), 32);
        assert_eq!(std::mem::offset_of!(PageCurlUniform, mode), 36);
        assert_eq!(std::mem::offset_of!(PageCurlUniform, vertical_offset), 40);
        assert_eq!(std::mem::offset_of!(PageCurlUniform, encode_srgb), 44);
        assert_eq!(std::mem::offset_of!(PageCurlUniform, paper_tint), 64);
        assert_eq!(size_of::<PaperAppearanceUniform>(), 64);
    }

    #[test]
    fn page_curl_state_clamps_and_maps_modes() {
        let mut state = PageCurlState::new(PageTurnMode::Curl3D, 1.5)
            .with_pointer([f32::NAN, 10.0], [20.0, 30.0])
            .with_radius(-4.0)
            .with_shadow(9.0);
        let clamped = state.clamped();
        assert_eq!(clamped.progress, 1.0);
        assert_eq!(clamped.pointer_start, [0.0, 10.0]);
        assert_eq!(clamped.radius, 1.0);
        assert_eq!(clamped.shadow_strength, 1.0);
        assert!(clamped.is_settled());

        let uniform = state.to_uniform(360.0, 640.0, [0.5, 0.4, 0.3, 1.0], true);
        assert_eq!(uniform.mode, 0);
        assert_eq!(uniform.screen_size, [360.0, 640.0]);
        assert_eq!(uniform.encode_srgb, 1.0);
        assert_eq!(uniform.paper_tint, [0.5, 0.4, 0.3, 1.0]);

        state.mode = PageTurnMode::SmoothCover;
        assert_eq!(state.to_uniform(360.0, 640.0, [0.0; 4], false).mode, 1);
        assert_eq!(
            state.to_uniform(360.0, 640.0, [0.0; 4], false).encode_srgb,
            0.0
        );

        let scroll = PageCurlState::new(PageTurnMode::VerticalScroll, 0.0)
            .with_vertical_offset(0.4);
        assert_eq!(scroll.to_uniform(360.0, 640.0, [0.0; 4], false).mode, 2);
        assert!((scroll.applied_progress() - 0.4).abs() < 1e-6);
        assert!(!scroll.is_settled());
        assert_eq!(PageTurnMode::SmoothCover.label(), "SmoothCover");

        let spread = PageCurlState::new(PageTurnMode::SpreadCurl, 0.5);
        assert_eq!(spread.to_uniform(1360.0, 910.0, [0.0; 4], false).mode, 3);
        assert_eq!(PageTurnMode::SpreadCurl.shader_mode(), 3);
        assert_eq!(PageTurnMode::SpreadCurl.label(), "SpreadCurl");
        assert!(PageTurnMode::SpreadCurl.is_spread());
        assert!(!PageTurnMode::Curl3D.is_spread());
        assert!((spread.applied_progress() - 0.5).abs() < 1e-6);
    }

    #[test]
    fn plan_maps_text_highlights_underlines_images_and_chrome() {
        let theme = ReaderTheme::parchment();
        let content = sample_page_content();
        let plan = build_page_plan(&content, &theme, [360.0, 640.0]);
        assert_eq!(plan.size, [360.0, 640.0]);
        assert_eq!(plan.background, theme.background);
        assert_eq!(plan.content_origin, [24.0, 32.0]);

        // Text: first line has normal span + bold span, second line one span,
        // plus header and footer chrome lines.
        let body: Vec<_> = plan
            .text_lines
            .iter()
            .filter(|line| line.role == TextRole::Body)
            .collect();
        assert_eq!(body.len(), 2);
        assert_eq!(body[0].text(), "你好!");
        assert_eq!(body[0].spans.len(), 2);
        assert!(!body[0].spans[0].bold);
        assert!(body[0].spans[1].bold);
        assert_eq!(body[0].x, 24.0);
        assert_eq!(body[0].y, 32.0);
        assert_eq!(body[1].x, 36.0);
        assert_eq!(body[1].y, 32.0 + 28.8);

        // Highlight range [1,4) covers "好!" on line 1 and "世" on line 2.
        assert_eq!(plan.highlight_rects.len(), 2);
        let first = plan.highlight_rects[0];
        assert!((first.rect.x - (24.0 + 18.0)).abs() < 0.01);
        assert!((first.rect.width - 27.0).abs() < 0.01);
        assert_eq!(first.color, theme.highlight);
        let second = plan.highlight_rects[1];
        assert!((second.rect.x - (24.0 + 12.0)).abs() < 0.01);
        assert!((second.rect.width - 18.0).abs() < 0.01);

        // Wavy underlines cover ranges [0,5): two strokes (one per line).
        assert_eq!(plan.underline_strokes.len(), 2);
        let segments = expand_wavy_stroke(&plan.underline_strokes[0]);
        assert!(!segments.is_empty());
        assert!((segments.first().unwrap().start[0] - (24.0)).abs() < 0.01);
        assert!((segments.last().unwrap().end[0] - (24.0 + 45.0)).abs() < 0.01);
        let min_y = segments
            .iter()
            .flat_map(|seg| [seg.start[1], seg.end[1]])
            .fold(f32::MAX, f32::min);
        let max_y = segments
            .iter()
            .flat_map(|seg| [seg.start[1], seg.end[1]])
            .fold(f32::MIN, f32::max);
        let baseline = plan.underline_strokes[0].y;
        assert!(min_y < baseline - 1.0);
        assert!(max_y > baseline + 1.0);

        // Image placement + placeholder and divider.
        assert_eq!(plan.image_rects.len(), 1);
        assert_eq!(plan.image_rects[0].src, "images/map.png");
        assert_eq!(plan.image_rects[0].rect, Rect::new(24.0, 32.0 + 60.0, 312.0, 160.0));
        assert_eq!(plan.image_placeholder_rects.len(), 1);
        assert_eq!(plan.divider_rects.len(), 1);
        assert!(plan.divider_rects[0].rect.width <= 312.0 * 0.63);

        // Header/footer bars + chrome text + progress. The footer has no
        // background bar and its text is centered on the page.
        let header = plan.header_bar.unwrap();
        assert_eq!(header.rect, Rect::new(0.0, 0.0, 360.0, HEADER_BAR_HEIGHT));
        assert!(plan.footer_bar.is_none());
        assert!(plan
            .text_lines
            .iter()
            .any(|line| line.role == TextRole::Header && line.text() == "第二章 测试"));
        let footer = plan
            .text_lines
            .iter()
            .find(|line| line.role == TextRole::Footer)
            .unwrap();
        assert_eq!(footer.text(), "7 / 42");
        assert_eq!(footer.x, 180.0);
        assert_eq!(footer.align, TextAlign::Center);
        assert_eq!(plan.progress_track.unwrap().rect.width, 360.0);
        assert!((plan.progress_fill.unwrap().rect.width - 90.0).abs() < 0.01);
    }

    #[test]
    fn plan_handles_empty_pages_and_out_of_range_annotations() {
        let theme = ReaderTheme::night();
        let content = PageContent::new(PageLayout {
            chapter_index: 0,
            page_index: 0,
            char_offset_start: 10,
            char_offset_end: 11,
            width: 312.0,
            height: 576.0,
            content_origin: [24.0, 32.0],
            lines: Vec::new(),
            block_boxes: Vec::new(),
        })
        .with_highlights(vec![HighlightRange::new(100, 200)])
        .with_underlines(vec![WavyUnderlineRange::new(100, 200)]);
        let plan = build_page_plan(&content, &theme, [360.0, 640.0]);
        assert!(plan.highlight_rects.is_empty());
        assert!(plan.underline_strokes.is_empty());
        assert!(plan.text_lines.is_empty());
        assert!(plan.image_rects.is_empty());
        assert!(plan.header_bar.is_none());
        assert_eq!(plan.background, RgbaColor::opaque(0, 0, 0));

        // Empty/invalid wave spans expand to nothing.
        let stroke = WavyStroke {
            x0: 10.0,
            x1: 10.0,
            y: 20.0,
            amplitude: 2.0,
            wavelength: 6.0,
            thickness: 1.0,
            color: theme.underline,
        };
        assert!(expand_wavy_stroke(&stroke).is_empty());
    }

    #[test]
    fn overlay_vertices_are_ndc_and_quads_have_six_vertices() {
        let theme = ReaderTheme::parchment();
        let content = sample_page_content();
        let plan = build_page_plan(&content, &theme, [360.0, 640.0]);
        let vertices = build_overlay_vertices(&plan, [360.0, 640.0]);
        assert!(!vertices.is_empty());
        assert_eq!(vertices.len() % 3, 0);
        for vertex in &vertices {
            assert!(vertex.pos[0] >= -1.001 && vertex.pos[0] <= 1.001);
            assert!(vertex.pos[1] >= -1.001 && vertex.pos[1] <= 1.001);
            assert!(vertex.color.iter().all(|c| c.is_finite()));
        }

        // One solid rect produces exactly 6 vertices.
        let mut only_highlight = PageRenderPlan {
            size: [100.0, 100.0],
            content_origin: [0.0, 0.0],
            background: theme.background,
            decoration_quads: Vec::new(),
            highlight_rects: vec![ColoredRect {
                rect: Rect::new(10.0, 20.0, 30.0, 40.0),
                color: theme.highlight,
            }],
            underline_strokes: Vec::new(),
            divider_rects: Vec::new(),
            image_rects: Vec::new(),
            image_placeholder_rects: Vec::new(),
            header_bar: None,
            footer_bar: None,
            progress_track: None,
            progress_fill: None,
            gutter_shadow_rects: Vec::new(),
            code_badges: Vec::new(),
            code_overflow_extent: 0.0,
            text_lines: Vec::new(),
        };
        let quad = build_overlay_vertices(&only_highlight, [100.0, 100.0]);
        assert_eq!(quad.len(), 6);
        // Top-left pixel (10,20) maps to NDC (-0.8, 0.6).
        assert!((quad[0].pos[0] - (-0.8)).abs() < 1e-5);
        assert!((quad[0].pos[1] - 0.6).abs() < 1e-5);
        only_highlight.highlight_rects.clear();

        let placement = ImagePlacement {
            src: "x".to_string(),
            rect: Rect::new(0.0, 0.0, 100.0, 50.0),
        };
        let image_vertices = build_image_vertices(&placement, [100.0, 100.0]);
        assert_eq!(image_vertices.len(), 6);
        assert_eq!(image_vertices[0].pos, [-1.0, 1.0]);
        assert_eq!(image_vertices[0].uv, [0.0, 0.0]);
        assert_eq!(image_vertices[2].uv, [1.0, 1.0]);
    }

    #[test]
    fn plan_draws_code_language_badge_top_right_without_covering_first_line() {
        use crate::layout::{LayoutBlockBox, CODE_BADGE_MARGIN, CODE_BADGE_TOP_RESERVE};
        use crate::sanitizer::{BlockStyle, StyleColor};
        use crate::style::FontKind;

        let line = LayoutLine {
            kind: LayoutLineKind::Text,
            glyphs: vec![LayoutGlyph {
                ch: 'f',
                char_offset: 0,
                    is_marker: false,
                x: 0.0,
                width: 10.0,
                style: TextStyle {
                    code: true,
                    font_kind: FontKind::Monospace,
                    ..TextStyle::default()
                },
                font_size: 16.0,
            }],
            x: 16.0,
            y: 40.0 + CODE_BADGE_TOP_RESERVE,
            width: 10.0,
            height: 24.0,
            font_size: 16.0,
            char_offset_start: 0,
            char_offset_end: 1,
            code_line_number: None,
            code_overflow: false,
        };
        let layout = PageLayout {
            chapter_index: 0,
            page_index: 0,
            char_offset_start: 0,
            char_offset_end: 1,
            width: 312.0,
            height: 576.0,
            content_origin: [24.0, 32.0],
            lines: vec![line],
            block_boxes: vec![LayoutBlockBox {
                x: 0.0,
                y: 40.0,
                width: 312.0,
                height: 120.0,
                style: BlockStyle {
                    background_color: Some(StyleColor::rgba(0xF5, 0xF5, 0xF5, 255)),
                    border_radius: 6,
                    padding: [12, 16, 12, 16],
                    ..BlockStyle::default()
                },
                rounded_top: true,
                rounded_bottom: true,
                language: Some("rust".to_string()),
                code_text: Some("fn main() {}".to_string()),
                code_char_offset: Some(7),
            }],
        };
        let plan = build_page_plan(&PageContent::new(layout), &ReaderTheme::parchment(), [360.0, 640.0]);
        assert_eq!(plan.code_badges.len(), 1);
        let badge = &plan.code_badges[0];
        assert_eq!(badge.label, "RUST");
        assert_eq!(badge.language, "rust");
        assert!(badge.background.a > 0 && badge.background.a < 255);
        assert_eq!(plan.decoration_quads.len(), 2);
        let block_rect = plan.decoration_quads[0].rect;
        // Badge sits in the top-right corner of the block box.
        assert!((block_rect.right() - badge.rect.right() - CODE_BADGE_MARGIN).abs() < 0.01);
        assert!((badge.rect.y - (block_rect.y + CODE_BADGE_MARGIN)).abs() < 0.01);
        assert!(badge.rect.x >= block_rect.x);
        // Badge capsule decoration is the second quad.
        assert_eq!(plan.decoration_quads[1].rect, badge.rect);
        // Badge never covers the first code line (layout reserves top strip).
        let first_body = plan
            .text_lines
            .iter()
            .find(|line| line.role == TextRole::Body)
            .expect("body line");
        assert!(badge.rect.bottom() <= first_body.y + 0.01);
        assert!(badge.rect.bottom() <= block_rect.y + CODE_BADGE_TOP_RESERVE + 0.01);
        let badge_text = plan
            .text_lines
            .iter()
            .find(|line| line.role == TextRole::CodeBadge)
            .expect("badge text line");
        assert_eq!(badge_text.text(), "RUST");
        assert!(badge_text.spans.iter().all(|span| span.code && span.bold));
    }

    #[test]
    fn plan_maps_block_boxes_and_inline_code_into_decoration_quads() {
        use crate::layout::LayoutBlockBox;
        use crate::sanitizer::{BlockStyle, StyleColor};

        let inline_code = TextStyle {
            code: true,
            inline_code: true,
            ..TextStyle::default()
        };
        let line = LayoutLine {
            kind: LayoutLineKind::Text,
            glyphs: vec![
                LayoutGlyph {
                    ch: 'a',
                    char_offset: 0,
                    is_marker: false,
                    x: 0.0,
                    width: 10.0,
                    style: inline_code,
                    font_size: 18.0,
                },
                LayoutGlyph {
                    ch: 'b',
                    char_offset: 1,
                    is_marker: false,
                    x: 10.0,
                    width: 10.0,
                    style: inline_code,
                    font_size: 18.0,
                },
            ],
            x: 0.0,
            y: 0.0,
            width: 20.0,
            height: 28.0,
            font_size: 18.0,
            char_offset_start: 0,
            char_offset_end: 2,
            code_line_number: None,
            code_overflow: false,
        };
        let block_box = LayoutBlockBox {
            x: 0.0,
            y: 40.0,
            width: 312.0,
            height: 60.0,
            style: BlockStyle {
                background_color: Some(StyleColor::rgba(0xF5, 0xF5, 0xF5, 255)),
                border_color: Some(StyleColor::rgba(0xAA, 0xAA, 0xAA, 255)),
                border_width: 3,
                border_radius: 6,
                padding: [12, 16, 12, 16],
                ..BlockStyle::default()
            },
            rounded_top: true,
            rounded_bottom: false,
            language: None,
            code_text: None,
            code_char_offset: None,
        };
        let layout = PageLayout {
            chapter_index: 0,
            page_index: 0,
            char_offset_start: 0,
            char_offset_end: 2,
            width: 312.0,
            height: 576.0,
            content_origin: [24.0, 32.0],
            lines: vec![line],
            block_boxes: vec![block_box],
        };

        let light = build_page_plan(
            &PageContent::new(layout.clone()),
            &ReaderTheme::parchment(),
            [360.0, 640.0],
        );
        // Block background + left border + inline capsule.
        assert_eq!(light.decoration_quads.len(), 3);
        let block = light.decoration_quads[0];
        assert_eq!(block.rect, Rect::new(24.0, 32.0 + 40.0, 312.0, 60.0));
        assert_eq!(block.bg_color, RgbaColor::new(0xF5, 0xF5, 0xF5, 255));
        assert_eq!(block.corner_radius, 6.0);
        assert_eq!(block.corner_radius_bottom, 0.0);
        let border = light.decoration_quads[1];
        assert_eq!(border.rect.width, 3.0);
        assert_eq!(border.bg_color, RgbaColor::new(0xAA, 0xAA, 0xAA, 255));
        let capsule = light.decoration_quads[2];
        assert!(capsule.rect.y > 32.0 && capsule.rect.y < 64.0);
        assert!(capsule.rect.width >= 22.0);
        assert_eq!(capsule.corner_radius, 3.0);

        let night = build_page_plan(
            &PageContent::new(layout),
            &ReaderTheme::night(),
            [360.0, 640.0],
        );
        // Light CSS code background maps to a dark neutral block in night mode.
        assert_eq!(
            night.decoration_quads[0].bg_color,
            RgbaColor::new(0x1E, 0x1E, 0x1E, 255)
        );
        assert_eq!(
            adapt_border_color(RgbaColor::opaque(0x33, 0x33, 0x33), &ReaderTheme::night()),
            RgbaColor::new(0x66, 0x66, 0x66, 255)
        );

        let gpu = build_quad_instances(&night);
        assert_eq!(gpu.len(), 3);
        assert_eq!(gpu[0].rect, [24.0, 72.0, 312.0, 60.0]);
        assert_eq!(gpu[0].corner_radius, 6.0);
        assert_eq!(gpu[0].corner_radius_bottom, 0.0);
    }

    #[test]
    fn night_ink_keeps_hue_while_reaching_wcag_contrast() {
        let night = ReaderTheme::night();
        let background = RgbaColor::new(0x1E, 0x1E, 0x1E, 255);
        // Deep navy is unreadable on the dark code box; it must become a
        // lighter blue (blue channel dominates), not flat grey.
        let navy = RgbaColor::opaque(0x00, 0x00, 0x80);
        let adapted = adapt_ink_color(navy, &night, background, false);
        assert!(
            contrast_ratio(adapted, background) >= 4.5,
            "contrast: {}",
            contrast_ratio(adapted, background)
        );
        assert!(
            adapted.b > adapted.r && adapted.b > adapted.g,
            "blue hue must be preserved: {adapted:?}"
        );
        assert_ne!(adapted, RgbaColor::opaque(0xD8, 0xD8, 0xD8));
        // Readable colours stay unchanged.
        let light = RgbaColor::opaque(0xE6, 0xE6, 0xE6);
        assert_eq!(adapt_ink_color(light, &night, background, false), light);
        // Large text only needs 3:1.
        let mid = RgbaColor::opaque(0x80, 0x80, 0x80);
        let large = adapt_ink_color(mid, &night, background, true);
        assert!(contrast_ratio(large, background) >= 3.0);
        // Light theme: near-white text is darkened while keeping its warm hue.
        let paper = ReaderTheme::parchment();
        let near_white = RgbaColor::opaque(0xFF, 0xFC, 0xF0);
        let darkened = adapt_ink_color(near_white, &paper, paper.background, false);
        assert!(contrast_ratio(darkened, paper.background) >= 4.5);
        assert!(
            darkened.r >= darkened.b,
            "warm hue must be preserved: {darkened:?}"
        );
        assert!(wcag_luminance(darkened) < wcag_luminance(near_white));
    }

    #[test]
    fn paper_uniform_keeps_night_pure_black() {
        let night = ReaderTheme::night();
        let uniform = paper_uniform_for_theme(&night, 360.0, 640.0);
        assert_eq!(uniform.is_dark_paper, 1.0);
        assert_eq!(uniform.paper_color[0], 0.0);
        assert_eq!(uniform.paper_color[1], 0.0);
        assert_eq!(uniform.paper_color[2], 0.0);
        assert_eq!(uniform.texture_intensity, 0.0);
        assert!((uniform.page_aspect_ratio - 360.0 / 640.0).abs() < 1e-6);

        let parchment = paper_uniform_for_theme(&ReaderTheme::parchment(), 360.0, 640.0);
        assert_eq!(parchment.is_dark_paper, 0.0);
        assert!(parchment.texture_intensity > 0.0);
        assert!(parchment.paper_color[0] < 1.0 && parchment.paper_color[0] > 0.8);
    }

    #[test]
    fn appearance_theme_tracks_paper_text_and_highlight_colors() {
        let mut config = ReaderAppearanceConfig::default();
        config.set_paper_color("#1E2022");
        config.set_text_color("#C8CCD0");
        let dark = ReaderTheme::from_appearance(&config);
        assert_eq!(dark.style, PaperStyle::Night);
        assert_eq!(dark.background.to_hex(), "#1E2022");
        assert_eq!(dark.foreground.to_hex(), "#C8CCD0");
        // Dark paper: soft-light highlight alpha 0.22 (~56).
        assert!(dark.highlight.a <= 60 && dark.highlight.a >= 50);

        config.set_paper_color("#FBF9F5");
        config.set_text_color("#181818");
        let light = ReaderTheme::from_appearance(&config);
        assert_eq!(light.style, PaperStyle::Parchment);
        assert_eq!(light.background.to_hex(), "#FBF9F5");
        assert_eq!(light.foreground.to_hex(), "#181818");
        // Light paper: multiply tint alpha 0.28 (~71).
        assert!(light.highlight.a >= 66 && light.highlight.a <= 76);
    }

    fn validate_wgsl(source: &str) {
        let module = naga::front::wgsl::parse_str(source).expect("WGSL must parse");
        let mut validator = naga::valid::Validator::new(
            naga::valid::ValidationFlags::all(),
            naga::valid::Capabilities::empty(),
        );
        validator.validate(&module).expect("WGSL must validate");
    }

    #[test]
    fn all_reader_shaders_parse_and_validate() {
        validate_wgsl(PAGE_CURL_WGSL);
        validate_wgsl(PAPER_WGSL);
        validate_wgsl(OVERLAY_WGSL);
        validate_wgsl(IMAGE_WGSL);
        validate_wgsl(QUAD_WGSL);
        assert!(PAGE_CURL_WGSL.contains("TexCurrent") || PAGE_CURL_WGSL.contains("tex_current"));
        assert!(PAGE_CURL_WGSL.contains("tex_next"));
        assert!(PAGE_CURL_WGSL.contains("mode_curl"));
        assert!(PAGE_CURL_WGSL.contains("mode_smooth_cover"));
        assert!(PAGE_CURL_WGSL.contains("mode_vertical_scroll"));
        assert!(PAGE_CURL_WGSL.contains("mode_spread_curl"));
        assert!(PAGE_CURL_WGSL.contains("spine_gutter_shadow"));
        // V2.2 paper texture fusion hooks.
        assert!(PAGE_CURL_WGSL.contains("paper_tex"));
        assert!(PAGE_CURL_WGSL.contains("paper_uv_for_page"));
        assert!(PAGE_CURL_WGSL.contains("micro_normal"));
        assert!(PAPER_WGSL.contains("paper_tex"));
        assert!(PAPER_WGSL.contains("spine_gutter_shadow"));
    }

    #[test]
    fn superscript_and_subscript_spans_render_on_shifted_smaller_lines() {
        let mut glyphs = vec![LayoutGlyph {
            ch: 'x',
            char_offset: 0,
                    is_marker: false,
            x: 0.0,
            width: 18.0,
            style: TextStyle::default(),
            font_size: 18.0,
        }];
        let mut sup = TextStyle::default();
        sup.superscript = true;
        glyphs.push(LayoutGlyph {
            ch: '2',
            char_offset: 1,
                    is_marker: false,
            x: 18.0,
            width: 12.6,
            style: sup,
            font_size: 12.6,
        });
        glyphs.push(LayoutGlyph {
            ch: 'y',
            char_offset: 2,
                    is_marker: false,
            x: 30.6,
            width: 18.0,
            style: TextStyle::default(),
            font_size: 18.0,
        });
        let mut sub = TextStyle::default();
        sub.subscript = true;
        glyphs.push(LayoutGlyph {
            ch: '1',
            char_offset: 3,
                    is_marker: false,
            x: 48.6,
            width: 12.6,
            style: sub,
            font_size: 12.6,
        });
        let layout = PageLayout {
            chapter_index: 0,
            page_index: 0,
            char_offset_start: 0,
            char_offset_end: 4,
            width: 300.0,
            height: 400.0,
            content_origin: [0.0, 0.0],
            lines: vec![LayoutLine {
                kind: LayoutLineKind::Text,
                glyphs,
                x: 0.0,
                y: 0.0,
                width: 61.2,
                height: 28.8,
                font_size: 18.0,
                char_offset_start: 0,
                char_offset_end: 4,
                code_line_number: None,
                code_overflow: false,
            }],
            block_boxes: Vec::new(),
        };
        let theme = ReaderTheme::parchment();
        let plan = build_page_plan(&PageContent::new(layout), &theme, [300.0, 400.0]);
        let body: Vec<&TextLinePlan> = plan
            .text_lines
            .iter()
            .filter(|line| line.role == TextRole::Body)
            .collect();
        assert_eq!(body.len(), 3, "main text plus one line per script run");
        let main = body.iter().find(|line| line.text() == "xy").expect("main line");
        assert!((main.font_size - 18.0).abs() < 0.01);
        let sup_line = body.iter().find(|line| line.text() == "2").expect("sup line");
        assert!((sup_line.font_size - 12.6).abs() < 0.01);
        assert!(sup_line.y < main.y, "superscript is drawn above the baseline");
        assert!((sup_line.x - 18.0).abs() < 0.01);
        let sub_line = body.iter().find(|line| line.text() == "1").expect("sub line");
        assert!((sub_line.font_size - 12.6).abs() < 0.01);
        assert!(sub_line.y > main.y, "subscript is drawn below the baseline");
    }

    #[test]
    fn code_line_number_plans_are_non_selectable_metadata_and_overflow_reported() {
        use crate::layout::{paginate_chapter, LayoutConfig, TextMeasurer};
        use crate::sanitizer::{BlockStyle, SemanticBlock};

        let text = "let alpha = beta + gamma + delta + epsilon + zeta + eta;\nlet y = 2;";
        let block = SemanticBlock::CodeBlock {
            text: text.to_string(),
            spans: Vec::new(),
            language: Some("rust".to_string()),
            style: BlockStyle {
                preserve_whitespace: true,
                font_size_percent: 90,
                ..BlockStyle::default()
            },
            char_offset: 5,
            char_len: text.chars().count() as u64,
        };
        let config = LayoutConfig::new(240.0, 640.0, 18.0)
            .with_insets(20.0, 30.0, 20.0, 30.0)
            .with_code_block_wrap(false)
            .with_code_line_numbers(true);
        let pages = paginate_chapter(0, &[block], &config, &TextMeasurer::shared(), None);
        assert_eq!(pages.len(), 1);
        let page = &pages[0];
        assert!(page.lines.iter().all(|line| line.code_line_number.is_some()));
        assert!(page.lines[0].code_overflow);
        assert_eq!(
            page.text(),
            "let alpha = beta + gamma + delta + epsilon + zeta + eta;\nlet y = 2;\n"
        );

        let page_size = [240.0, 640.0];
        let plan = build_page_plan(
            &PageContent::new(page.clone()),
            &ReaderTheme::parchment(),
            page_size,
        );
        assert!(plan.code_overflow_extent > 0.0);
        let numbers: Vec<&TextLinePlan> = plan
            .text_lines
            .iter()
            .filter(|line| line.role == TextRole::CodeLineNumber)
            .collect();
        assert_eq!(numbers.len(), 2);
        assert_eq!(numbers[0].text(), "1");
        assert_eq!(numbers[1].text(), "2");
        assert!(numbers.iter().all(|line| line.spans.iter().all(|span| span.code)));
        let padding_x = page.content_origin[0];
        for (line, number_plan) in page.lines.iter().zip(&numbers) {
            let gap = crate::layout::code_line_number_gap(line.font_size);
            let right_edge = number_plan.x + number_plan.max_width.unwrap_or(0.0);
            assert!(
                (right_edge - (padding_x + line.x - gap)).abs() < 0.05,
                "line number is right-aligned before the code body"
            );
            assert!(number_plan.x >= padding_x);
        }
        // Line-number labels are only in CodeLineNumber plans; body text
        // plans never include the gutter digits and keep raw code text.
        assert!(plan
            .text_lines
            .iter()
            .filter(|line| line.role == TextRole::Body)
            .any(|line| line.text().starts_with("let alpha")));

        // Wrapping ON clears overflow metadata while keeping number plans.
        let wrap_pages = paginate_chapter(
            0,
            &[SemanticBlock::CodeBlock {
                text: text.to_string(),
                spans: Vec::new(),
                language: Some("rust".to_string()),
                style: BlockStyle {
                    preserve_whitespace: true,
                    font_size_percent: 90,
                    ..BlockStyle::default()
                },
                char_offset: 5,
                char_len: text.chars().count() as u64,
            }],
            &config.clone().with_code_block_wrap(true),
            &TextMeasurer::shared(),
            None,
        );
        let wrap_plan = build_page_plan(
            &PageContent::new(wrap_pages[0].clone()),
            &ReaderTheme::parchment(),
            page_size,
        );
        assert_eq!(wrap_plan.code_overflow_extent, 0.0);
        let wrap_numbers = wrap_plan
            .text_lines
            .iter()
            .filter(|line| line.role == TextRole::CodeLineNumber)
            .count();
        assert_eq!(wrap_numbers, 2);
        assert!(wrap_plan
            .text_lines
            .iter()
            .filter(|line| line.role == TextRole::Body)
            .all(|line| !line.text().starts_with('1') && !line.text().starts_with('2')));
    }

    #[test]
    fn smaller_font_paragraphs_keep_their_glyph_size_in_render_plan() {
        use crate::layout::{paginate_chapter, LayoutConfig, TextMeasurer};
        use crate::sanitizer::{SemanticBlock, TextSpan};

        // Footnote-style paragraph at 80% font size, inside a dual-page leaf.
        let text = "[1] 伯克希尔的电力子公司中美能源控股公司最近宣布，公司计划在艾奥瓦州新建两家发电厂。";
        let footnote_style = TextStyle {
            font_size_percent: 80,
            ..TextStyle::default()
        };
        let block = SemanticBlock::Paragraph {
            spans: vec![TextSpan {
                text: text.to_string(),
                style: footnote_style,
                char_offset: 0,
            }],
            char_offset: 0,
            char_len: text.chars().count() as u64,
        };
        let config = LayoutConfig::new(680.0, 910.0, 18.0)
            .with_insets(59.0, 37.0, 59.0, 61.0)
            .with_dual_page(true);
        let pages = paginate_chapter(0, &[block], &config, &TextMeasurer::shared(), None);
        assert!(!pages.is_empty());
        let page = &pages[0];
        let expected_size = 18.0 * 0.8;
        for line in &page.lines {
            assert!(
                (line.font_size - expected_size).abs() < 0.05,
                "small-font line must report its glyph size, got {}",
                line.font_size
            );
            assert!(
                line.x + line.width <= config.content_width() + 0.5,
                "line must stay inside the content width"
            );
        }
        let plan = build_page_plan(
            &PageContent::new(page.clone()),
            &ReaderTheme::parchment(),
            [680.0, 910.0],
        );
        let body: Vec<&TextLinePlan> = plan
            .text_lines
            .iter()
            .filter(|line| line.role == TextRole::Body)
            .collect();
        assert!(!body.is_empty());
        for line in body {
            assert!(
                (line.font_size - expected_size).abs() < 0.05,
                "render plan must paint small-font text at its measured size, got {}",
                line.font_size
            );
        }
    }

    #[test]
    fn mixed_font_size_line_splits_into_separate_text_plans() {
        let base = TextStyle::default();
        let small = TextStyle {
            font_size_percent: 80,
            ..TextStyle::default()
        };
        let glyph = |ch: char, offset: u64, x: f32, style: TextStyle, font_size: f32| LayoutGlyph {
            ch,
            char_offset: offset,
            is_marker: false,
            x,
            width: font_size,
            style,
            font_size,
        };
        let layout = PageLayout {
            chapter_index: 0,
            page_index: 0,
            char_offset_start: 0,
            char_offset_end: 4,
            width: 300.0,
            height: 400.0,
            content_origin: [20.0, 20.0],
            lines: vec![LayoutLine {
                kind: LayoutLineKind::Text,
                glyphs: vec![
                    glyph('大', 0, 0.0, base, 18.0),
                    glyph('字', 1, 18.0, base, 18.0),
                    glyph('小', 2, 36.0, small, 14.4),
                    glyph('字', 3, 50.4, small, 14.4),
                ],
                x: 0.0,
                y: 0.0,
                width: 64.8,
                height: 25.2,
                font_size: 18.0,
                char_offset_start: 0,
                char_offset_end: 4,
                code_line_number: None,
                code_overflow: false,
            }],
            block_boxes: Vec::new(),
        };
        let plan = build_page_plan(
            &PageContent::new(layout),
            &ReaderTheme::parchment(),
            [340.0, 440.0],
        );
        let body: Vec<&TextLinePlan> = plan
            .text_lines
            .iter()
            .filter(|line| line.role == TextRole::Body)
            .collect();
        assert_eq!(body.len(), 2);
        assert_eq!(body[0].text(), "大字");
        assert!((body[0].font_size - 18.0).abs() < 0.01);
        assert!((body[0].x - 20.0).abs() < 0.01);
        assert_eq!(body[1].text(), "小字");
        assert!((body[1].font_size - 14.4).abs() < 0.01);
        assert!((body[1].x - 56.0).abs() < 0.01);
    }
}
