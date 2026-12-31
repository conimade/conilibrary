//! Color-space conversion, WCAG 2.1 contrast validation and derived palette math.
//!
//! All blending and shader-facing values are computed in linear light space so
//! that paper textures and highlights do not suffer from double gamma issues.

use crate::config::appearance::{
    normalize_hex, ReaderAppearanceConfig, DEFAULT_PAPER_COLOR_HEX, DEFAULT_TEXT_COLOR_HEX,
};

/// Minimum WCAG contrast ratio expected for normal body text (AA).
pub const WCAG_AA_NORMAL_RATIO: f32 = 4.5;
/// Contrast ratio below which the UI surfaces a low-contrast warning.
pub const WCAG_LOW_CONTRAST_WARNING_RATIO: f32 = 3.0;
/// Relative luminance threshold separating light and dark paper.
pub const DARK_PAPER_LUMINANCE_THRESHOLD: f32 = 0.18;

/// Neutral paper texture height midpoint used by the procedural baker.
pub const TEXTURE_HEIGHT_MIDPOINT: f32 = 0.5;

/// Convert one 8-bit sRGB channel to linear light.
pub fn srgb_channel_to_linear(c: u8) -> f32 {
    let s = f32::from(c) / 255.0;
    if s <= 0.04045 {
        s / 12.92
    } else {
        ((s + 0.055) / 1.055).powf(2.4)
    }
}

/// Convert one linear-light channel back to an 8-bit sRGB value.
pub fn linear_channel_to_srgb(l: f32) -> u8 {
    let clamped = if l.is_finite() {
        l.clamp(0.0, 1.0)
    } else {
        0.0
    };
    let s = if clamped <= 0.003_130_8 {
        clamped * 12.92
    } else {
        1.055 * clamped.powf(1.0 / 2.4) - 0.055
    };
    (s * 255.0).round().clamp(0.0, 255.0) as u8
}

/// Convert an 8-bit sRGB triple to linear light.
pub fn srgb_to_linear(rgb: [u8; 3]) -> [f32; 3] {
    [
        srgb_channel_to_linear(rgb[0]),
        srgb_channel_to_linear(rgb[1]),
        srgb_channel_to_linear(rgb[2]),
    ]
}

/// Convert a linear-light triple to 8-bit sRGB.
pub fn linear_to_srgb(linear: [f32; 3]) -> [u8; 3] {
    [
        linear_channel_to_srgb(linear[0]),
        linear_channel_to_srgb(linear[1]),
        linear_channel_to_srgb(linear[2]),
    ]
}

/// Parse a `#RRGGBB` (or tolerantly `RRGGBB`) hex string into 8-bit sRGB.
pub fn parse_hex_rgb(hex: &str) -> Option<[u8; 3]> {
    let normalized = normalize_hex(hex)?;
    let bytes = normalized.as_bytes();
    let channel = |i: usize| -> Option<u8> {
        let pair = std::str::from_utf8(&bytes[i..i + 2]).ok()?;
        u8::from_str_radix(pair, 16).ok()
    };
    Some([channel(1)?, channel(3)?, channel(5)?])
}

/// Parse a hex color directly into linear-light RGB, falling back on invalid input.
pub fn hex_to_linear(hex: &str) -> [f32; 3] {
    parse_hex_rgb(hex)
        .map(srgb_to_linear)
        .unwrap_or_else(|| srgb_to_linear(parse_hex_rgb(DEFAULT_PAPER_COLOR_HEX).unwrap()))
}

/// Parse a hex color into linear-light RGB without a fallback.
pub fn try_hex_to_linear(hex: &str) -> Option<[f32; 3]> {
    parse_hex_rgb(hex).map(srgb_to_linear)
}

/// Format a linear-light RGB triple as uppercase `#RRGGBB`.
pub fn linear_to_hex(linear: [f32; 3]) -> String {
    let [r, g, b] = linear_to_srgb(linear);
    format!("#{r:02X}{g:02X}{b:02X}")
}

/// Format 8-bit sRGB as uppercase `#RRGGBB`.
pub fn rgb_to_hex(rgb: [u8; 3]) -> String {
    format!("#{:02X}{:02X}{:02X}", rgb[0], rgb[1], rgb[2])
}

/// WCAG relative luminance of a linear-light color.
pub fn relative_luminance_linear(linear: [f32; 3]) -> f32 {
    0.2126 * linear[0] + 0.7152 * linear[1] + 0.0722 * linear[2]
}

/// WCAG relative luminance of a hex color.
pub fn relative_luminance_hex(hex: &str) -> f32 {
    parse_hex_rgb(hex)
        .map(|rgb| relative_luminance_linear(srgb_to_linear(rgb)))
        .unwrap_or(0.0)
}

/// WCAG 2.1 contrast ratio between paper and text colors, in `1.0..=21.0`.
///
/// Invalid colors fall back to the default ivory paper and ink-black text.
pub fn wcag_contrast_ratio(paper_hex: &str, text_hex: &str) -> f32 {
    let paper = relative_luminance_hex(paper_hex);
    let text = relative_luminance_hex(if parse_hex_rgb(text_hex).is_some() {
        text_hex
    } else {
        DEFAULT_TEXT_COLOR_HEX
    });
    contrast_ratio_from_luminance(paper, text)
}

/// Contrast ratio from two relative luminances.
pub fn contrast_ratio_from_luminance(a: f32, b: f32) -> f32 {
    let (high, low) = if a >= b { (a, b) } else { (b, a) };
    (high + 0.05) / (low + 0.05)
}

/// Returns `true` when the contrast is below the warning threshold (`< 3.0`).
pub fn is_low_contrast(paper_hex: &str, text_hex: &str) -> bool {
    wcag_contrast_ratio(paper_hex, text_hex) < WCAG_LOW_CONTRAST_WARNING_RATIO
}

/// Returns `true` when the contrast meets the WCAG AA normal-text threshold.
pub fn meets_wcag_aa(paper_hex: &str, text_hex: &str) -> bool {
    wcag_contrast_ratio(paper_hex, text_hex) >= WCAG_AA_NORMAL_RATIO
}

/// Convert linear RGB to HSL. Hue is in degrees `[0, 360)`, S/L in `[0, 1]`.
pub fn linear_to_hsl(linear: [f32; 3]) -> [f32; 3] {
    let r = linear[0].clamp(0.0, 1.0);
    let g = linear[1].clamp(0.0, 1.0);
    let b = linear[2].clamp(0.0, 1.0);
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let l = (max + min) * 0.5;
    let delta = max - min;
    if delta <= 1.0e-6 {
        return [0.0, 0.0, l];
    }
    let s = if l > 0.5 {
        delta / (2.0 - max - min)
    } else {
        delta / (max + min)
    };
    let h = if max == r {
        ((g - b) / delta) % 6.0
    } else if max == g {
        (b - r) / delta + 2.0
    } else {
        (r - g) / delta + 4.0
    };
    let h = if h < 0.0 { h + 6.0 } else { h };
    [h * 60.0, s, l]
}

/// Convert HSL (hue degrees, saturation, lightness) to linear RGB.
pub fn hsl_to_linear(hsl: [f32; 3]) -> [f32; 3] {
    let h = hsl[0].rem_euclid(360.0) / 60.0;
    let s = hsl[1].clamp(0.0, 1.0);
    let l = hsl[2].clamp(0.0, 1.0);
    if s <= 1.0e-6 {
        return [l, l, l];
    }
    let c = (1.0 - (2.0 * l - 1.0).abs()) * s;
    let x = c * (1.0 - ((h % 2.0) - 1.0).abs());
    let m = l - c * 0.5;
    let (r, g, b) = match h as u32 {
        0 => (c, x, 0.0),
        1 => (x, c, 0.0),
        2 => (0.0, c, x),
        3 => (0.0, x, c),
        4 => (x, 0.0, c),
        _ => (c, 0.0, x),
    };
    [r + m, g + m, b + m]
}

/// Suggest a readable text color that keeps the hue/saturation of `text_hex`
/// while binary-searching lightness until contrast reaches WCAG AA (`>= 4.5`).
///
/// Returns a normalized uppercase `#RRGGBB`. Invalid inputs fall back to the
/// default ink-black text color (or a readable adjustment of it).
pub fn suggest_readable_text_hex(paper_hex: &str, text_hex: &str) -> String {
    let paper = parse_hex_rgb(paper_hex)
        .map(srgb_to_linear)
        .unwrap_or_else(|| srgb_to_linear(parse_hex_rgb(DEFAULT_PAPER_COLOR_HEX).unwrap()));
    let fallback_text = parse_hex_rgb(DEFAULT_TEXT_COLOR_HEX).unwrap();
    let text = parse_hex_rgb(text_hex)
        .map(srgb_to_linear)
        .unwrap_or_else(|| srgb_to_linear(fallback_text));

    let paper_lum = relative_luminance_linear(paper);
    if contrast_ratio_from_luminance(paper_lum, relative_luminance_linear(text))
        >= WCAG_AA_NORMAL_RATIO
    {
        return linear_to_hex(text);
    }

    let hsl = linear_to_hsl(text);
    let [hue, sat, orig_l] = hsl;

    // Pick the direction with the best achievable contrast.
    let dark_ratio = contrast_ratio_from_luminance(paper_lum, 0.0);
    let light_ratio = contrast_ratio_from_luminance(paper_lum, 1.0);
    let go_dark = if (paper_lum > DARK_PAPER_LUMINANCE_THRESHOLD) && dark_ratio >= light_ratio {
        true
    } else if light_ratio > dark_ratio {
        false
    } else {
        paper_lum > DARK_PAPER_LUMINANCE_THRESHOLD
    };

    let candidate_l = |lightness: f32| -> f32 {
        let lin = hsl_to_linear([hue, sat, lightness]);
        contrast_ratio_from_luminance(paper_lum, relative_luminance_linear(lin))
    };

    // Endpoint that satisfies AA (black or white always reaches at least 4.5
    // against any background luminance).
    let (mut low, mut high, mut best_l) = if go_dark {
        // Search in [0, orig_l] for the greatest L that still meets AA
        // (closest to original lightness).
        if candidate_l(0.0) < WCAG_AA_NORMAL_RATIO {
            return linear_to_hex([0.0, 0.0, 0.0]);
        }
        (0.0_f32, orig_l, 0.0_f32)
    } else {
        if candidate_l(1.0) < WCAG_AA_NORMAL_RATIO {
            return linear_to_hex([1.0, 1.0, 1.0]);
        }
        (orig_l, 1.0_f32, 1.0_f32)
    };

    for _ in 0..16 {
        let mid = (low + high) * 0.5;
        if candidate_l(mid) >= WCAG_AA_NORMAL_RATIO {
            best_l = mid;
            if go_dark {
                low = mid;
            } else {
                high = mid;
            }
        } else if go_dark {
            high = mid;
        } else {
            low = mid;
        }
    }

    // 16-step search lands on the exact boundary; 8-bit quantization can push
    // the rendered ratio a hair below 4.5. Nudge toward the extreme until the
    // quantized output verifiably satisfies AA.
    let paper_hex = linear_to_hex(paper);
    for _ in 0..64 {
        let hex = linear_to_hex(hsl_to_linear([hue, sat, best_l]));
        let ratio = wcag_contrast_ratio(&paper_hex, &hex);
        if ratio >= WCAG_AA_NORMAL_RATIO {
            return hex;
        }
        if go_dark {
            best_l = (best_l - 1.0 / 255.0).max(0.0);
        } else {
            best_l = (best_l + 1.0 / 255.0).min(1.0);
        }
    }
    linear_to_hex(hsl_to_linear([hue, sat, best_l]))
}

/// Fixed annotation highlight hues (yellow/green/pink/blue).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum HighlightHue {
    Yellow,
    Green,
    Pink,
    Blue,
}

impl HighlightHue {
    /// Base sRGB color for each annotation highlight hue.
    pub const fn base_srgb(self) -> [u8; 3] {
        match self {
            Self::Yellow => [0xFF, 0xD5, 0x4F],
            Self::Green => [0x9C, 0xE0, 0x8E],
            Self::Pink => [0xF4, 0x9A, 0xB8],
            Self::Blue => [0x8C, 0xC8, 0xF5],
        }
    }
}

/// Linearly interpolate two colors in linear light space.
pub fn mix_linear(a: [f32; 3], b: [f32; 3], t: f32) -> [f32; 3] {
    let t = t.clamp(0.0, 1.0);
    [
        a[0] + (b[0] - a[0]) * t,
        a[1] + (b[1] - a[1]) * t,
        a[2] + (b[2] - a[2]) * t,
    ]
}

/// Palette derived from the current paper and text colors.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ResolvedAppearancePalette {
    /// Paper background in linear light.
    pub paper_linear: [f32; 3],
    /// Primary body text in linear light.
    pub text_linear: [f32; 3],
    /// Header/footer/page-number color: `mix(paper, text, 0.50)`.
    pub secondary_text_linear: [f32; 3],
    /// Divider/quote-bar/table-border color: `mix(paper, text, 0.22)`.
    pub divider_linear: [f32; 3],
    /// Annotation highlight in linear light RGBA (alpha 0.28 light paper / 0.22 dark paper).
    pub highlight_rgba: [f32; 4],
    /// Paper relative luminance.
    pub paper_luminance: f32,
    /// `true` when the paper is considered dark (`paper_luminance <= 0.18`).
    pub is_dark_paper: bool,
    /// Contrast ratio between paper and text.
    pub contrast_ratio: f32,
    /// `true` when contrast falls below 3.0.
    pub is_low_contrast: bool,
}

impl ResolvedAppearancePalette {
    /// Resolve the complete derived palette from paper and text hex colors.
    pub fn from_hex(paper_hex: &str, text_hex: &str) -> Self {
        let paper = parse_hex_rgb(paper_hex)
            .map(srgb_to_linear)
            .unwrap_or_else(|| srgb_to_linear(parse_hex_rgb(DEFAULT_PAPER_COLOR_HEX).unwrap()));
        let text = parse_hex_rgb(text_hex)
            .map(srgb_to_linear)
            .unwrap_or_else(|| srgb_to_linear(parse_hex_rgb(DEFAULT_TEXT_COLOR_HEX).unwrap()));
        Self::from_linear(paper, text)
    }

    /// Resolve the palette using the default highlight hue (yellow).
    pub fn from_linear(paper_linear: [f32; 3], text_linear: [f32; 3]) -> Self {
        Self::from_linear_with_highlight(paper_linear, text_linear, HighlightHue::Yellow)
    }

    /// Resolve the palette from a `ReaderAppearanceConfig`.
    pub fn from_config(config: &ReaderAppearanceConfig) -> Self {
        Self::from_hex(&config.paper_color_hex, &config.text_color_hex)
    }

    /// Resolve the palette with an explicit annotation highlight hue.
    pub fn from_linear_with_highlight(
        paper_linear: [f32; 3],
        text_linear: [f32; 3],
        highlight_hue: HighlightHue,
    ) -> Self {
        let paper_luminance = relative_luminance_linear(paper_linear);
        let text_luminance = relative_luminance_linear(text_linear);
        let is_dark_paper = paper_luminance <= DARK_PAPER_LUMINANCE_THRESHOLD;
        let contrast_ratio = contrast_ratio_from_luminance(paper_luminance, text_luminance);

        let secondary = mix_linear(paper_linear, text_linear, 0.50);
        let divider = mix_linear(paper_linear, text_linear, 0.22);

        let base = srgb_to_linear(highlight_hue.base_srgb());
        let highlight_rgb = if is_dark_paper {
            // Low-saturation soft-light lift for dark paper.
            let mut lifted = [0.0_f32; 3];
            for i in 0..3 {
                let desaturated = base[i] * 0.45 + 0.55 * average(base);
                lifted[i] = (desaturated * 0.75 + paper_linear[i] * 0.25).clamp(0.0, 1.0);
            }
            lifted
        } else {
            // Multiply-like low-transparency tint on light paper.
            base
        };
        let alpha = if is_dark_paper { 0.22 } else { 0.28 };

        Self {
            paper_linear,
            text_linear,
            secondary_text_linear: secondary,
            divider_linear: divider,
            highlight_rgba: [highlight_rgb[0], highlight_rgb[1], highlight_rgb[2], alpha],
            paper_luminance,
            is_dark_paper,
            contrast_ratio,
            is_low_contrast: contrast_ratio < WCAG_LOW_CONTRAST_WARNING_RATIO,
        }
    }

    /// Gutter shadow strength; attenuated to `0.35` on dark paper to avoid a dead-black seam.
    pub fn gutter_shadow_strength(&self) -> f32 {
        if self.is_dark_paper {
            0.35
        } else {
            1.0
        }
    }

    /// Apply the gutter shadow factor to the paper color with clamping.
    pub fn apply_gutter_shadow(&self, base: [f32; 3], gutter_factor: f32) -> [f32; 3] {
        let factor = (1.0 - gutter_factor.clamp(0.0, 1.0) * self.gutter_shadow_strength())
            .clamp(0.0, 1.0);
        [base[0] * factor, base[1] * factor, base[2] * factor]
    }
}

fn average(rgb: [f32; 3]) -> f32 {
    (rgb[0] + rgb[1] + rgb[2]) / 3.0
}

/// Convenience helper: warning info for UI panels.
#[derive(Debug, Clone, PartialEq)]
pub struct ContrastReport {
    pub paper_hex: String,
    pub text_hex: String,
    pub ratio: f32,
    pub is_low_contrast: bool,
    pub meets_aa: bool,
    pub suggested_text_hex: String,
}

/// Build a contrast report, including a one-click optimized text color suggestion.
pub fn check_contrast(paper_hex: &str, text_hex: &str) -> ContrastReport {
    let ratio = wcag_contrast_ratio(paper_hex, text_hex);
    ContrastReport {
        paper_hex: normalize_hex(paper_hex).unwrap_or_else(|| DEFAULT_PAPER_COLOR_HEX.to_owned()),
        text_hex: normalize_hex(text_hex).unwrap_or_else(|| DEFAULT_TEXT_COLOR_HEX.to_owned()),
        ratio,
        is_low_contrast: ratio < WCAG_LOW_CONTRAST_WARNING_RATIO,
        meets_aa: ratio >= WCAG_AA_NORMAL_RATIO,
        suggested_text_hex: suggest_readable_text_hex(paper_hex, text_hex),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn approx(a: f32, b: f32, eps: f32) {
        assert!((a - b).abs() <= eps, "expected {a} ~= {b} (eps {eps})");
    }

    #[test]
    fn srgb_linear_roundtrip_endpoints_and_midtones() {
        assert_eq!(srgb_channel_to_linear(0), 0.0);
        assert_eq!(srgb_channel_to_linear(255), 1.0);
        assert_eq!(linear_channel_to_srgb(0.0), 0);
        assert_eq!(linear_channel_to_srgb(1.0), 255);
        for c in [1u8, 13, 64, 128, 187, 254] {
            assert_eq!(linear_channel_to_srgb(srgb_channel_to_linear(c)), c);
        }
        approx(srgb_channel_to_linear(0), 0.0, 1e-6);
        approx(srgb_channel_to_linear(255), 1.0, 1e-6);
    }

    #[test]
    fn white_on_black_is_maximum_21() {
        let ratio = wcag_contrast_ratio("#FFFFFF", "#000000");
        approx(ratio, 21.0, 0.001);
        approx(wcag_contrast_ratio("#000000", "#FFFFFF"), 21.0, 0.001);
        approx(wcag_contrast_ratio("#777777", "#777777"), 1.0, 0.001);
    }

    #[test]
    fn default_palette_exceeds_wcag_aa() {
        let ratio = wcag_contrast_ratio("#FBF9F5", "#181818");
        assert!(ratio > 15.0, "ratio = {ratio}");
        assert!(!is_low_contrast("#FBF9F5", "#181818"));
    }

    #[test]
    fn low_contrast_threshold_is_three() {
        // #777777 on #FFFFFF is ~4.48; use near-equal grays for low contrast.
        let ratio = wcag_contrast_ratio("#F0F0F0", "#E0E0E0");
        assert!(ratio < 3.0, "ratio = {ratio}");
        assert!(is_low_contrast("#F0F0F0", "#E0E0E0"));
        let report = check_contrast("#F0F0F0", "#E0E0E0");
        assert!(report.is_low_contrast);
        assert!(!report.meets_aa);
        assert!(wcag_contrast_ratio("#F0F0F0", &report.suggested_text_hex) >= 4.5);
    }

    #[test]
    fn suggest_darkens_on_light_paper_and_preserves_passing_colors() {
        let suggested = suggest_readable_text_hex("#FFFFFF", "#EEEEEE");
        assert_ne!(suggested, "#EEEEEE");
        assert!(suggested.starts_with('#'));
        assert_eq!(suggested.len(), 7);
        assert!(wcag_contrast_ratio("#FFFFFF", &suggested) >= 4.5);
        // White on black already passes; result is normalized unchanged.
        assert_eq!(suggest_readable_text_hex("#000000", "#ffffff"), "#FFFFFF");
    }

    #[test]
    fn suggest_preserves_hue_and_saturation_while_lightening_on_dark_paper() {
        let paper = "#202020";
        let text = "#403020";
        assert!(wcag_contrast_ratio(paper, text) < 3.0);
        let suggested = suggest_readable_text_hex(paper, text);
        assert!(wcag_contrast_ratio(paper, &suggested) >= 4.5);
        let orig = parse_hex_rgb(text).map(srgb_to_linear).unwrap();
        let fixed = parse_hex_rgb(&suggested).map(srgb_to_linear).unwrap();
        let orig_hsl = linear_to_hsl(orig);
        let fixed_hsl = linear_to_hsl(fixed);
        // Hue should be preserved when saturation survives rounding.
        if fixed_hsl[1] > 0.15 {
            let hue_diff = (orig_hsl[0] - fixed_hsl[0]).abs().min(360.0 - (orig_hsl[0] - fixed_hsl[0]).abs());
            assert!(hue_diff < 6.0, "hue shifted: {orig_hsl:?} -> {fixed_hsl:?}");
        }
        assert!(fixed_hsl[2] > orig_hsl[2] || fixed_hsl[2] == 1.0);
    }

    #[test]
    fn derived_palette_uses_linear_mix_ratios() {
        let palette = ResolvedAppearancePalette::from_hex("#FFFFFF", "#000000");
        assert!(!palette.is_dark_paper);
        approx(palette.paper_linear[0], 1.0, 1e-6);
        approx(palette.text_linear[0], 0.0, 1e-6);
        approx(palette.secondary_text_linear[0], 0.5, 1e-6);
        // 22% linear mix from white paper toward black text leaves 78% paper.
        approx(palette.divider_linear[0], 0.78, 1e-6);
        approx(palette.highlight_rgba[3], 0.28, 1e-6);
        approx(palette.contrast_ratio, 21.0, 0.001);
        approx(palette.gutter_shadow_strength(), 1.0, 1e-6);
    }

    #[test]
    fn dark_paper_uses_attenuated_highlight_and_gutter() {
        let palette = ResolvedAppearancePalette::from_hex("#000000", "#C8CCD0");
        assert!(palette.is_dark_paper);
        approx(palette.highlight_rgba[3], 0.22, 1e-6);
        approx(palette.gutter_shadow_strength(), 0.35, 1e-6);
        let base = [1.0, 1.0, 1.0];
        let shaded = palette.apply_gutter_shadow(base, 1.0);
        approx(shaded[0], 0.65, 1e-5);
        // Pure-black paper still accepts zero-mean positive texture lift.
        let oled = ResolvedAppearancePalette::from_hex("#000000", "#C8CCD0");
        assert!(oled.highlight_rgba[0] + oled.highlight_rgba[1] + oled.highlight_rgba[2] > 0.0);
    }

    #[test]
    fn invalid_hex_is_tolerated() {
        assert_eq!(parse_hex_rgb("not-a-color"), None);
        assert_eq!(parse_hex_rgb("#fff"), None);
        // Tolerant without leading '#' and lowercase input.
        assert_eq!(parse_hex_rgb("fbf9f5"), Some([0xFB, 0xF9, 0xF5]));
        assert!(wcag_contrast_ratio("bad", "#181818").is_finite());
        let palette = ResolvedAppearancePalette::from_config(&ReaderAppearanceConfig::default());
        assert!(palette.contrast_ratio > 15.0);
    }

    #[test]
    fn hsl_roundtrip_handles_primary_and_gray() {
        for hex in ["#FF0000", "#00FF00", "#0000FF", "#808080", "#F3E9D2"] {
            let lin = parse_hex_rgb(hex).map(srgb_to_linear).unwrap();
            let back = hsl_to_linear(linear_to_hsl(lin));
            let out = linear_to_hex(back);
            assert_eq!(out, hex, "roundtrip failed for {hex}");
        }
    }
}
