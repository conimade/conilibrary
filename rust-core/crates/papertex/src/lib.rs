//! `papertex` — cross-platform procedural paper materials and photo texture
//! extraction, written in pure Rust with zero C/C++ native dependencies.
//!
//! The crate exposes a deterministic procedural paper library, a photo texture
//! extraction pipeline, PBR channel baking, and ready-to-use WGSL / CPU
//! blending helpers.

#![forbid(unsafe_code)]

pub mod error;
pub mod extract;
pub mod field;
pub mod material;
pub mod math;
pub mod presets;
pub mod wgsl;

pub use error::PaperError;
pub use field::HeightField;
pub use material::PaperMaterial;
pub use wgsl::{PaperUniforms, PAPER_SURFACE_WGSL};

/// Built-in procedural paper presets.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PaperPreset {
    /// Woodfree offset / book reading paper.
    OffsetSmooth,
    /// Cold-press watercolor paper with felt dimples.
    ColdPressWatercolor,
    /// Laid paper with dense horizontal laid lines and vertical chain lines.
    LaidPaper,
    /// Mulberry washi with cloud pulp and long bast fibers.
    MulberryWashi,
    /// Kraft paper with crossed wood fibers and dark wood chips.
    KraftPaper,
    /// Orthogonal woven linen bookbinding canvas.
    LinenCanvas,
}

impl PaperPreset {
    /// Generates the preset's intermediate height field.
    fn generate_field(
        self,
        width: u32,
        height: u32,
        seed: u64,
        grain_scale: f32,
        amplitude: f32,
    ) -> HeightField {
        match self {
            PaperPreset::OffsetSmooth => {
                presets::offset::generate(width, height, seed, grain_scale, amplitude)
            }
            PaperPreset::ColdPressWatercolor => {
                presets::watercolor::generate(width, height, seed, grain_scale, amplitude)
            }
            PaperPreset::LaidPaper => {
                presets::laid::generate(width, height, seed, grain_scale, amplitude)
            }
            PaperPreset::MulberryWashi => {
                presets::washi::generate(width, height, seed, grain_scale, amplitude)
            }
            PaperPreset::KraftPaper => {
                presets::kraft::generate(width, height, seed, grain_scale, amplitude)
            }
            PaperPreset::LinenCanvas => {
                presets::linen::generate(width, height, seed, grain_scale, amplitude)
            }
        }
    }
}

/// Chainable builder for procedural paper material generation.
#[derive(Debug, Clone)]
pub struct PaperGenerator {
    preset: PaperPreset,
    width: u32,
    height: u32,
    seed: u64,
    grain_scale: f32,
    amplitude: f32,
    bake_normal: bool,
    normal_strength: f32,
    bake_roughness: bool,
    roughness_range: (f32, f32),
}

impl PaperGenerator {
    /// Creates a generator for `preset` with default `512x512` size.
    pub fn new(preset: PaperPreset) -> Self {
        Self {
            preset,
            width: 512,
            height: 512,
            seed: 0,
            grain_scale: 1.0,
            amplitude: 1.0,
            bake_normal: false,
            normal_strength: 1.0,
            bake_roughness: false,
            roughness_range: (0.75, 0.95),
        }
    }

    /// Sets the output resolution.
    pub fn size(mut self, width: u32, height: u32) -> Self {
        self.width = width;
        self.height = height;
        self
    }

    /// Sets the deterministic seed.
    pub fn seed(mut self, seed: u64) -> Self {
        self.seed = seed;
        self
    }

    /// Sets the physical grain scaling factor (default `1.0`).
    pub fn grain_scale(mut self, grain_scale: f32) -> Self {
        self.grain_scale = grain_scale;
        self
    }

    /// Sets the micro-surface amplitude multiplier (default `1.0`).
    pub fn amplitude(mut self, amplitude: f32) -> Self {
        self.amplitude = amplitude;
        self
    }

    /// Enables or disables normal map baking.
    pub fn bake_normal(mut self, bake: bool) -> Self {
        self.bake_normal = bake;
        self
    }

    /// Sets the Sobel normal strength (default `1.0`).
    pub fn normal_strength(mut self, strength: f32) -> Self {
        self.normal_strength = strength;
        self
    }

    /// Enables or disables roughness map baking.
    pub fn bake_roughness(mut self, bake: bool) -> Self {
        self.bake_roughness = bake;
        self
    }

    /// Sets the matte roughness range `(min, max)` in `[0.0, 1.0]`.
    pub fn roughness_range(mut self, min: f32, max: f32) -> Self {
        self.roughness_range = (min, max);
        self
    }

    /// Validates parameters and generates the [`PaperMaterial`].
    pub fn generate(&self) -> Result<PaperMaterial, PaperError> {
        if self.width == 0 || self.height == 0 {
            return Err(PaperError::InvalidDimensions {
                width: self.width,
                height: self.height,
            });
        }
        if !self.grain_scale.is_finite() || self.grain_scale <= 0.0 {
            return Err(PaperError::InvalidParameter(
                "grain_scale must be finite and positive".into(),
            ));
        }
        if !self.amplitude.is_finite() || self.amplitude < 0.0 {
            return Err(PaperError::InvalidParameter(
                "amplitude must be finite and non-negative".into(),
            ));
        }
        if !self.normal_strength.is_finite() {
            return Err(PaperError::InvalidParameter(
                "normal_strength must be finite".into(),
            ));
        }

        let field = self.preset.generate_field(
            self.width,
            self.height,
            self.seed,
            self.grain_scale,
            self.amplitude,
        );
        Ok(PaperMaterial::from_field(
            &field,
            self.bake_normal,
            self.normal_strength,
            self.bake_roughness,
            self.roughness_range,
        ))
    }
}

/// Source image for [`PaperExtractor`].
#[derive(Debug, Clone)]
pub enum ImageSource<'a> {
    /// In-memory encoded PNG/JPEG bytes.
    Encoded(&'a [u8]),
    /// Owned encoded bytes (used by [`PaperExtractor::from_file`]).
    EncodedOwned(Vec<u8>),
    /// Raw RGBA8 pixels.
    RawRgba {
        /// Pixel buffer of length `width * height * 4`.
        data: &'a [u8],
        /// Source width in pixels.
        width: u32,
        /// Source height in pixels.
        height: u32,
    },
    /// Raw grayscale8 pixels (already linear luminance).
    RawLuma {
        /// Pixel buffer of length `width * height`.
        data: &'a [u8],
        /// Source width in pixels.
        width: u32,
        /// Source height in pixels.
        height: u32,
    },
}

/// Chainable builder for extracting a seamless paper material from a photo.
#[derive(Debug, Clone)]
pub struct PaperExtractor<'a> {
    source: ImageSource<'a>,
    target_width: u32,
    target_height: u32,
    high_pass_radius: f32,
    contrast: f32,
    seamless_blend_ratio: f32,
    bake_normal: bool,
    normal_strength: f32,
    bake_roughness: bool,
    roughness_range: (f32, f32),
}

impl<'a> PaperExtractor<'a> {
    /// Creates an extractor for the given image source.
    ///
    /// Raw pixel sources default the target size to their source dimensions;
    /// encoded sources default to `512x512` until overridden by
    /// [`PaperExtractor::target_size`].
    pub fn new(source: ImageSource<'a>) -> Self {
        let (mut target_width, mut target_height) = (512, 512);
        match &source {
            ImageSource::RawRgba { width, height, .. }
            | ImageSource::RawLuma { width, height, .. } => {
                target_width = *width;
                target_height = *height;
            }
            ImageSource::Encoded(_) | ImageSource::EncodedOwned(_) => {}
        }
        Self {
            source,
            target_width,
            target_height,
            high_pass_radius: 16.0,
            contrast: 1.0,
            seamless_blend_ratio: 0.3,
            bake_normal: false,
            normal_strength: 1.0,
            bake_roughness: false,
            roughness_range: (0.75, 0.95),
        }
    }

    /// Convenience constructor from raw RGBA8 pixels.
    pub fn from_raw_rgba(data: &'a [u8], width: u32, height: u32) -> Self {
        Self::new(ImageSource::RawRgba {
            data,
            width,
            height,
        })
    }

    /// Convenience constructor from raw grayscale8 pixels.
    pub fn from_raw_luma(data: &'a [u8], width: u32, height: u32) -> Self {
        Self::new(ImageSource::RawLuma {
            data,
            width,
            height,
        })
    }

    /// Convenience constructor from in-memory encoded PNG/JPEG bytes.
    pub fn from_encoded_bytes(bytes: &'a [u8]) -> Self {
        Self::new(ImageSource::Encoded(bytes))
    }

    /// Convenience constructor that reads an image file from disk (desktop
    /// convenience helper; requires the `image-io` feature).
    #[cfg(feature = "image-io")]
    pub fn from_file(path: impl AsRef<std::path::Path>) -> Result<PaperExtractor<'static>, PaperError> {
        let bytes = std::fs::read(path)?;
        Ok(PaperExtractor::new(ImageSource::EncodedOwned(bytes)))
    }

    /// Sets the output resolution.
    pub fn target_size(mut self, width: u32, height: u32) -> Self {
        self.target_width = width;
        self.target_height = height;
        self
    }

    /// Sets the high-pass Gaussian sigma radius (default `16.0`).
    pub fn high_pass_radius(mut self, radius: f32) -> Self {
        self.high_pass_radius = radius;
        self
    }

    /// Sets the high-pass contrast multiplier (default `1.0`).
    pub fn contrast(mut self, contrast: f32) -> Self {
        self.contrast = contrast;
        self
    }

    /// Sets the diamond feather blend ratio in `[0.15, 0.45]` (default `0.3`).
    pub fn seamless_blend_ratio(mut self, ratio: f32) -> Self {
        self.seamless_blend_ratio = ratio;
        self
    }

    /// Enables or disables normal map baking.
    pub fn bake_normal(mut self, bake: bool) -> Self {
        self.bake_normal = bake;
        self
    }

    /// Sets the Sobel normal strength (default `1.0`).
    pub fn normal_strength(mut self, strength: f32) -> Self {
        self.normal_strength = strength;
        self
    }

    /// Enables or disables roughness map baking.
    pub fn bake_roughness(mut self, bake: bool) -> Self {
        self.bake_roughness = bake;
        self
    }

    /// Sets the matte roughness range `(min, max)` in `[0.0, 1.0]`.
    pub fn roughness_range(mut self, min: f32, max: f32) -> Self {
        self.roughness_range = (min, max);
        self
    }

    /// Runs decode → high-pass → seamless blend → PBR baking.
    pub fn extract(&self) -> Result<PaperMaterial, PaperError> {
        if self.target_width == 0 || self.target_height == 0 {
            return Err(PaperError::InvalidDimensions {
                width: self.target_width,
                height: self.target_height,
            });
        }
        if !self.high_pass_radius.is_finite() || self.high_pass_radius < 0.0 {
            return Err(PaperError::InvalidParameter(
                "high_pass_radius must be finite and non-negative".into(),
            ));
        }
        if !self.contrast.is_finite() || self.contrast < 0.0 {
            return Err(PaperError::InvalidParameter(
                "contrast must be finite and non-negative".into(),
            ));
        }
        if !self.seamless_blend_ratio.is_finite() {
            return Err(PaperError::InvalidParameter(
                "seamless_blend_ratio must be finite".into(),
            ));
        }
        if !self.normal_strength.is_finite() {
            return Err(PaperError::InvalidParameter(
                "normal_strength must be finite".into(),
            ));
        }

        let luma = match &self.source {
            ImageSource::Encoded(bytes) => decode_encoded(
                bytes,
                self.target_width,
                self.target_height,
            )?,
            ImageSource::EncodedOwned(bytes) => decode_encoded(
                bytes,
                self.target_width,
                self.target_height,
            )?,
            ImageSource::RawRgba {
                data,
                width,
                height,
            } => extract::from_raw_rgba(
                data,
                *width,
                *height,
                self.target_width,
                self.target_height,
            )?,
            ImageSource::RawLuma {
                data,
                width,
                height,
            } => extract::from_raw_luma(
                data,
                *width,
                *height,
                self.target_width,
                self.target_height,
            )?,
        };

        let hp = extract::highpass::remove_illumination(
            &luma,
            self.high_pass_radius,
            self.contrast,
        );
        let seamless = extract::seamless::diamond_seamless_tile(
            &hp,
            self.seamless_blend_ratio,
        );
        Ok(PaperMaterial::from_field(
            &seamless,
            self.bake_normal,
            self.normal_strength,
            self.bake_roughness,
            self.roughness_range,
        ))
    }
}

fn decode_encoded(
    bytes: &[u8],
    target_width: u32,
    target_height: u32,
) -> Result<extract::LumaImage, PaperError> {
    #[cfg(feature = "image-io")]
    {
        extract::from_encoded_bytes(bytes, target_width, target_height)
    }
    #[cfg(not(feature = "image-io"))]
    {
        let _ = (bytes, target_width, target_height);
        Err(PaperError::InvalidParameter(
            "image-io feature is disabled; decode the image externally and use raw pixels".into(),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn generator_builds_all_presets_with_channels() {
        let presets = [
            PaperPreset::OffsetSmooth,
            PaperPreset::ColdPressWatercolor,
            PaperPreset::LaidPaper,
            PaperPreset::MulberryWashi,
            PaperPreset::KraftPaper,
            PaperPreset::LinenCanvas,
        ];
        for preset in presets {
            let mat = PaperGenerator::new(preset)
                .seed(0x2027_0101)
                .size(64, 64)
                .bake_normal(true)
                .bake_roughness(true)
                .generate()
                .unwrap();
            assert_eq!(mat.width, 64);
            assert_eq!(mat.height, 64);
            assert_eq!(mat.height_map.len(), 64 * 64);
            assert_eq!(mat.normal_map.as_ref().unwrap().len(), 64 * 64 * 4);
            assert_eq!(mat.roughness_map.as_ref().unwrap().len(), 64 * 64);
            let mean = mat.height_map.iter().map(|&v| v as f64).sum::<f64>() / mat.height_map.len() as f64;
            assert!((127.0..=129.0).contains(&mean), "{preset:?} mean={mean}");
        }
    }

    #[test]
    fn generator_rejects_invalid_parameters() {
        assert!(PaperGenerator::new(PaperPreset::OffsetSmooth)
            .size(0, 32)
            .generate()
            .is_err());
        assert!(PaperGenerator::new(PaperPreset::OffsetSmooth)
            .grain_scale(0.0)
            .generate()
            .is_err());
        assert!(PaperGenerator::new(PaperPreset::OffsetSmooth)
            .amplitude(-1.0)
            .generate()
            .is_err());
    }

    #[test]
    fn extractor_handles_raw_luma() {
        let w = 32u32;
        let h = 32u32;
        let mut data = Vec::new();
        for y in 0..h {
            for x in 0..w {
                let base = 40.0 + 150.0 * x as f32 / w as f32;
                let tex = ((x * 7 + y * 13) % 9) as f32 * 2.0;
                data.push((base + tex).clamp(0.0, 255.0) as u8);
            }
        }
        let mat = PaperExtractor::from_raw_luma(&data, w, h)
            .target_size(32, 32)
            .high_pass_radius(6.0)
            .bake_normal(true)
            .bake_roughness(true)
            .extract()
            .unwrap();
        assert_eq!(mat.height_map.len(), w as usize * h as usize);
        assert!(mat.normal_map.is_some());
        assert!(mat.roughness_map.is_some());
        let mean = mat.height_map.iter().map(|&v| v as f64).sum::<f64>() / mat.height_map.len() as f64;
        assert!((127.0..=129.0).contains(&mean), "mean={mean}");
    }
}
