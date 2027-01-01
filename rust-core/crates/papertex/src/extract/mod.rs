//! Photo texture extraction pipeline: input decoding, linear luminance
//! conversion, resampling, high-pass illumination removal and seamless tiling.

pub mod highpass;
pub mod seamless;

use crate::error::PaperError;

/// Linear-light grayscale image in `[0.0, 1.0]`.
#[derive(Debug, Clone, PartialEq)]
pub struct LumaImage {
    pub width: u32,
    pub height: u32,
    /// Row-major linear luminance `(y * width + x)`.
    pub data: Vec<f32>,
}

impl LumaImage {
    /// Creates a black luminance image.
    pub fn new(width: u32, height: u32) -> Self {
        Self {
            width,
            height,
            data: vec![0.0; width as usize * height as usize],
        }
    }

    /// Reads a texel with clamped edge addressing.
    #[inline]
    pub fn get_clamped(&self, x: i32, y: i32) -> f32 {
        if self.width == 0 || self.height == 0 {
            return 0.0;
        }
        let x = x.clamp(0, self.width as i32 - 1) as usize;
        let y = y.clamp(0, self.height as i32 - 1) as usize;
        self.data[y * self.width as usize + x]
    }
}

/// Converts one sRGB-encoded channel value in `[0, 1]` to linear light.
#[inline]
pub fn srgb_to_linear(c: f32) -> f32 {
    let c = c.clamp(0.0, 1.0);
    if c <= 0.04045 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

/// ITU-R BT.709 linear luminance from linear RGB channels in `[0, 1]`.
#[inline]
pub fn luma_bt709(r_lin: f32, g_lin: f32, b_lin: f32) -> f32 {
    0.2126 * r_lin + 0.7152 * g_lin + 0.0722 * b_lin
}

#[inline]
fn srgb_u8_to_linear(v: u8) -> f32 {
    srgb_to_linear(v as f32 / 255.0)
}

fn validate_source(data_len: usize, width: u32, height: u32, stride: usize) -> Result<(), PaperError> {
    if width == 0 || height == 0 {
        return Err(PaperError::InvalidDimensions { width, height });
    }
    let expected = width as usize * height as usize * stride;
    if data_len != expected {
        return Err(PaperError::InvalidParameter(format!(
            "pixel buffer length {data_len} does not match {width}x{height}x{stride} = {expected}"
        )));
    }
    Ok(())
}

fn validate_target(target_width: u32, target_height: u32) -> Result<(), PaperError> {
    if target_width == 0 || target_height == 0 {
        return Err(PaperError::InvalidDimensions {
            width: target_width,
            height: target_height,
        });
    }
    Ok(())
}

/// Bilinear resampling of a luminance image with clamped edge addressing.
pub fn resample_bilinear(
    src: &LumaImage,
    target_width: u32,
    target_height: u32,
) -> Result<LumaImage, PaperError> {
    validate_target(target_width, target_height)?;
    if src.width == 0 || src.height == 0 {
        return Err(PaperError::InvalidDimensions {
            width: src.width,
            height: src.height,
        });
    }
    if src.width == target_width && src.height == target_height {
        return Ok(src.clone());
    }

    let mut out = LumaImage::new(target_width, target_height);
    let scale_x = src.width as f32 / target_width as f32;
    let scale_y = src.height as f32 / target_height as f32;

    for y in 0..target_height {
        let sy = (y as f32 + 0.5) * scale_y - 0.5;
        let y0 = sy.floor() as i32;
        let fy = sy - y0 as f32;
        for x in 0..target_width {
            let sx = (x as f32 + 0.5) * scale_x - 0.5;
            let x0 = sx.floor() as i32;
            let fx = sx - x0 as f32;

            let v00 = src.get_clamped(x0, y0);
            let v10 = src.get_clamped(x0 + 1, y0);
            let v01 = src.get_clamped(x0, y0 + 1);
            let v11 = src.get_clamped(x0 + 1, y0 + 1);
            let top = v00 + (v10 - v00) * fx;
            let bottom = v01 + (v11 - v01) * fx;
            let value = top + (bottom - top) * fy;
            out.data[y as usize * target_width as usize + x as usize] = value.clamp(0.0, 1.0);
        }
    }
    Ok(out)
}

/// Nearest-neighbor resampling of a luminance image.
pub fn resample_nearest(
    src: &LumaImage,
    target_width: u32,
    target_height: u32,
) -> Result<LumaImage, PaperError> {
    validate_target(target_width, target_height)?;
    if src.width == 0 || src.height == 0 {
        return Err(PaperError::InvalidDimensions {
            width: src.width,
            height: src.height,
        });
    }
    let mut out = LumaImage::new(target_width, target_height);
    let scale_x = src.width as f32 / target_width as f32;
    let scale_y = src.height as f32 / target_height as f32;
    for y in 0..target_height {
        let sy = ((y as f32 + 0.5) * scale_y).floor() as i32;
        let sy = sy.clamp(0, src.height as i32 - 1);
        for x in 0..target_width {
            let sx = ((x as f32 + 0.5) * scale_x).floor() as i32;
            let sx = sx.clamp(0, src.width as i32 - 1);
            out.data[y as usize * target_width as usize + x as usize] =
                src.data[sy as usize * src.width as usize + sx as usize];
        }
    }
    Ok(out)
}

fn resample_to(
    src: LumaImage,
    target_width: u32,
    target_height: u32,
) -> Result<LumaImage, PaperError> {
    resample_bilinear(&src, target_width, target_height)
}

/// Builds a linear luminance image from sRGB-encoded RGBA8 pixels and
/// resamples it to `(target_width, target_height)`.
pub fn from_raw_rgba(
    data: &[u8],
    width: u32,
    height: u32,
    target_width: u32,
    target_height: u32,
) -> Result<LumaImage, PaperError> {
    validate_source(data.len(), width, height, 4)?;
    validate_target(target_width, target_height)?;

    let mut src = LumaImage::new(width, height);
    for (i, px) in data.chunks_exact(4).enumerate() {
        let r = srgb_u8_to_linear(px[0]);
        let g = srgb_u8_to_linear(px[1]);
        let b = srgb_u8_to_linear(px[2]);
        src.data[i] = luma_bt709(r, g, b).clamp(0.0, 1.0);
    }
    resample_to(src, target_width, target_height)
}

/// Builds a linear luminance image from raw 8-bit grayscale pixels (already
/// linear `[0, 1]`) and resamples it to `(target_width, target_height)`.
pub fn from_raw_luma(
    data: &[u8],
    width: u32,
    height: u32,
    target_width: u32,
    target_height: u32,
) -> Result<LumaImage, PaperError> {
    validate_source(data.len(), width, height, 1)?;
    validate_target(target_width, target_height)?;

    let mut src = LumaImage::new(width, height);
    for (dst, &v) in src.data.iter_mut().zip(data.iter()) {
        *dst = v as f32 / 255.0;
    }
    resample_to(src, target_width, target_height)
}

/// Decodes an in-memory PNG/JPEG byte stream, converts it to linear BT.709
/// luminance, and resamples it to `(target_width, target_height)`.
#[cfg(feature = "image-io")]
pub fn from_encoded_bytes(
    bytes: &[u8],
    target_width: u32,
    target_height: u32,
) -> Result<LumaImage, PaperError> {
    validate_target(target_width, target_height)?;
    let image = image::load_from_memory(bytes).map_err(|e| PaperError::Decode(e.to_string()))?;
    let rgba = image.to_rgba8();
    let (width, height) = rgba.dimensions();
    let raw = rgba.into_raw();
    from_raw_rgba(&raw, width, height, target_width, target_height)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn raw_luma_preserves_values_and_resamples() {
        let data: Vec<u8> = (0..16).map(|i| (i * 17) as u8).collect();
        let img = from_raw_luma(&data, 4, 4, 4, 4).unwrap();
        assert_eq!(img.width, 4);
        assert_eq!(img.height, 4);
        assert!((img.data[5] - data[5] as f32 / 255.0).abs() < 1e-6);

        let up = from_raw_luma(&data, 4, 4, 8, 8).unwrap();
        assert_eq!(up.data.len(), 64);
        assert!(up.data.iter().all(|&v| (0.0..=1.0).contains(&v)));
    }

    #[test]
    fn raw_rgba_converts_with_bt709_linear_weights() {
        // Pure red, green, blue pixels.
        let rgba = [255u8, 0, 0, 255, 0, 255, 0, 255, 0, 0, 255, 255];
        let img = from_raw_rgba(&rgba, 3, 1, 3, 1).unwrap();
        assert!((img.data[0] - 0.2126).abs() < 1e-4, "r={}", img.data[0]);
        assert!((img.data[1] - 0.7152).abs() < 1e-4, "g={}", img.data[1]);
        assert!((img.data[2] - 0.0722).abs() < 1e-4, "b={}", img.data[2]);
    }

    #[test]
    fn invalid_buffers_report_errors() {
        assert!(from_raw_rgba(&[0; 3], 1, 1, 1, 1).is_err());
        assert!(from_raw_luma(&[0; 4], 2, 2, 0, 1).is_err());
        assert!(from_raw_luma(&[0; 4], 0, 2, 1, 1).is_err());
    }

    #[test]
    fn nearest_and_bilinear_resample_shapes() {
        let data: Vec<u8> = (0..16).map(|i| (i * 16) as u8).collect();
        let img = from_raw_luma(&data, 4, 4, 4, 4).unwrap();
        let near = resample_nearest(&img, 2, 2).unwrap();
        assert_eq!((near.width, near.height), (2, 2));
        let bil = resample_bilinear(&img, 2, 2).unwrap();
        assert_eq!((bil.width, bil.height), (2, 2));
    }

    #[cfg(feature = "image-io")]
    #[test]
    fn encoded_png_bytes_decode() {
        use image::ImageEncoder;

        let mut rgba = vec![0u8; 2 * 2 * 4];
        for px in rgba.chunks_exact_mut(4) {
            px[0] = 128;
            px[1] = 128;
            px[2] = 128;
            px[3] = 255;
        }
        let mut png = Vec::new();
        let encoder = image::codecs::png::PngEncoder::new(&mut png);
        encoder
            .write_image(&rgba, 2, 2, image::ExtendedColorType::Rgba8)
            .unwrap();
        let img = from_encoded_bytes(&png, 2, 2).unwrap();
        assert_eq!((img.width, img.height), (2, 2));
        // Mid-gray sRGB ~= 0.216 linear.
        assert!((img.data[0] - 0.2158).abs() < 0.01, "got {}", img.data[0]);
        assert!(from_encoded_bytes(b"not an image", 2, 2).is_err());
    }
}
