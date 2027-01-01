//! PBR channel baking (`Height` / `Normal` / `Roughness`) and CPU 2D pixel
//! blending helpers.

use crate::error::PaperError;
use crate::field::HeightField;

/// Standardized paper material output shared by procedural presets and photo
/// extraction.
#[derive(Debug, Clone, PartialEq)]
pub struct PaperMaterial {
    pub width: u32,
    pub height: u32,
    /// Zero-mean single-channel height map (R8Unorm), 128 = base plane.
    pub height_map: Vec<u8>,
    /// Optional tangent-space normal map (RGBA8Unorm, OpenGL +Y up).
    pub normal_map: Option<Vec<u8>>,
    /// Optional matte roughness map (R8Unorm).
    pub roughness_map: Option<Vec<u8>>,
}

#[inline]
fn quantize_unit(v: f32) -> u8 {
    (v.clamp(0.0, 1.0) * 255.0).round() as u8
}

/// Quantizes a zero-mean `[-0.5, 0.5]` height value to `R8` centered at 128.
#[inline]
pub fn quantize_height(h: f32) -> u8 {
    quantize_unit(h + 0.5)
}

/// Bakes a periodic `3x3` Sobel tangent-space normal map (RGBA8, +Y up).
pub fn bake_normal_map(field: &HeightField, strength: f32) -> Vec<u8> {
    let width = field.width as usize;
    let height = field.height as usize;
    let mut out = vec![0u8; width * height * 4];
    if width == 0 || height == 0 {
        return out;
    }
    let strength = if strength.is_finite() { strength } else { 1.0 };

    let sample = |x: i32, y: i32| -> f32 { field.get_wrap(x, y) };

    for y in 0..height {
        let yi = y as i32;
        for x in 0..width {
            let xi = x as i32;

            let tl = sample(xi - 1, yi - 1);
            let tc = sample(xi, yi - 1);
            let tr = sample(xi + 1, yi - 1);
            let ml = sample(xi - 1, yi);
            let mr = sample(xi + 1, yi);
            let bl = sample(xi - 1, yi + 1);
            let bc = sample(xi, yi + 1);
            let br = sample(xi + 1, yi + 1);

            let dx = (tr + 2.0 * mr + br) - (tl + 2.0 * ml + bl);
            let dy = (bl + 2.0 * bc + br) - (tl + 2.0 * tc + tr);

            let nx = -strength * dx;
            let ny = -strength * dy;
            let nz = 1.0_f32;
            let inv_len = 1.0 / (nx * nx + ny * ny + nz * nz).sqrt();
            let nx = nx * inv_len;
            let ny = ny * inv_len;
            let nz = nz * inv_len;

            let idx = (y * width + x) * 4;
            out[idx] = quantize_unit(nx * 0.5 + 0.5);
            out[idx + 1] = quantize_unit(ny * 0.5 + 0.5);
            out[idx + 2] = quantize_unit(nz * 0.5 + 0.5);
            out[idx + 3] = 255;
        }
    }
    out
}

/// Bakes a matte roughness map: recessed fiber crevices are rougher than
/// exposed fiber tops.
pub fn bake_roughness_map(field: &HeightField, roughness_range: (f32, f32)) -> Vec<u8> {
    let mut r_min = if roughness_range.0.is_finite() {
        roughness_range.0
    } else {
        0.75
    };
    let mut r_max = if roughness_range.1.is_finite() {
        roughness_range.1
    } else {
        0.95
    };
    r_min = r_min.clamp(0.0, 1.0);
    r_max = r_max.clamp(0.0, 1.0);
    if r_min > r_max {
        std::mem::swap(&mut r_min, &mut r_max);
    }

    field
        .data
        .iter()
        .map(|&h| {
            let t = (h + 0.5).clamp(0.0, 1.0);
            let r = r_max + (r_min - r_max) * t;
            quantize_unit(r)
        })
        .collect()
}

impl PaperMaterial {
    /// Bakes all requested channels from an intermediate height field.
    pub fn from_field(
        field: &HeightField,
        bake_normal: bool,
        normal_strength: f32,
        bake_roughness: bool,
        roughness_range: (f32, f32),
    ) -> Self {
        let height_map: Vec<u8> = field.data.iter().map(|&h| quantize_height(h)).collect();
        let normal_map = if bake_normal {
            Some(bake_normal_map(field, normal_strength))
        } else {
            None
        };
        let roughness_map = if bake_roughness {
            Some(bake_roughness_map(field, roughness_range))
        } else {
            None
        };
        Self {
            width: field.width,
            height: field.height,
            height_map,
            normal_map,
            roughness_map,
        }
    }

    /// Creates a height-only material from an existing `height_map`.
    pub fn from_height_map(width: u32, height: u32, height_map: Vec<u8>) -> Self {
        Self {
            width,
            height,
            height_map,
            normal_map: None,
            roughness_map: None,
        }
    }

    /// Produces an RGBA8 texture buffer by tinting every texel with
    /// `base_color` and modulating brightness by the zero-mean height map.
    ///
    /// `strength` is the brightness modulation depth (e.g. `0.2` = ±20%).
    pub fn tint_color(&self, base_color: [u8; 4], strength: f32) -> Vec<u8> {
        let strength = if strength.is_finite() { strength } else { 0.0 };
        let len = self.height_map.len();
        let mut out = Vec::with_capacity(len * 4);
        for &h_byte in &self.height_map {
            let h = (h_byte as f32 - 128.0) / 255.0;
            let factor = (1.0 + h * strength).max(0.0);
            for &channel in &base_color[..3] {
                out.push((channel as f32 * factor).round().clamp(0.0, 255.0) as u8);
            }
            out.push(base_color[3]);
        }
        out
    }

    /// Applies the tiled paper height modulation onto an existing RGBA8
    /// software canvas in place.
    ///
    /// Alpha is preserved. The texture is tiled periodically to cover the
    /// target dimensions.
    pub fn apply_to_rgba_buffer(
        &self,
        buffer: &mut [u8],
        target_width: u32,
        target_height: u32,
        strength: f32,
    ) -> Result<(), PaperError> {
        if target_width == 0 || target_height == 0 {
            return Err(PaperError::InvalidDimensions {
                width: target_width,
                height: target_height,
            });
        }
        if self.width == 0 || self.height == 0 || self.height_map.is_empty() {
            return Err(PaperError::InvalidDimensions {
                width: self.width,
                height: self.height,
            });
        }
        let expected = target_width as usize * target_height as usize * 4;
        if buffer.len() != expected {
            return Err(PaperError::InvalidParameter(format!(
                "RGBA buffer length {} does not match {expected}",
                buffer.len()
            )));
        }
        let strength = if strength.is_finite() { strength } else { 0.0 };
        let tw = target_width as usize;
        let mw = self.width as usize;
        let mh = self.height as usize;

        for y in 0..target_height as usize {
            let my = y % mh;
            for x in 0..tw {
                let mx = x % mw;
                let h_byte = self.height_map[my * mw + mx];
                let h = (h_byte as f32 - 128.0) / 255.0;
                let factor = (1.0 + h * strength).max(0.0);
                let idx = (y * tw + x) * 4;
                for c in 0..3 {
                    buffer[idx + c] = (buffer[idx + c] as f32 * factor)
                        .round()
                        .clamp(0.0, 255.0) as u8;
                }
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_field(width: u32, height: u32) -> HeightField {
        let mut field = HeightField::new(width, height);
        for (i, v) in field.data.iter_mut().enumerate() {
            let x = (i as u32 % width) as f32 / width as f32;
            let y = (i as u32 / width) as f32 / height as f32;
            *v = ((x * std::f32::consts::TAU).sin() * (y * std::f32::consts::TAU).cos()) * 0.4;
        }
        field.normalize_zero_mean(1.0);
        field
    }

    #[test]
    fn height_map_mean_is_128() {
        let field = sample_field(64, 64);
        let mat = PaperMaterial::from_field(&field, false, 1.0, false, (0.75, 0.95));
        assert_eq!(mat.height_map.len(), 64 * 64);
        let mean = mat.height_map.iter().map(|&v| v as f64).sum::<f64>() / mat.height_map.len() as f64;
        assert!((127.0..=129.0).contains(&mean), "mean={mean}");
    }

    #[test]
    fn normal_vectors_are_unit_length() {
        let field = sample_field(64, 64);
        let mat = PaperMaterial::from_field(&field, true, 1.5, false, (0.75, 0.95));
        let normals = mat.normal_map.as_ref().unwrap();
        assert_eq!(normals.len(), 64 * 64 * 4);
        for px in normals.chunks_exact(4) {
            let nx = px[0] as f32 / 255.0 * 2.0 - 1.0;
            let ny = px[1] as f32 / 255.0 * 2.0 - 1.0;
            let nz = px[2] as f32 / 255.0 * 2.0 - 1.0;
            let len = (nx * nx + ny * ny + nz * nz).sqrt();
            assert!((0.98..=1.02).contains(&len), "len={len}");
            assert_eq!(px[3], 255);
        }
    }

    #[test]
    fn flat_field_normal_is_blue_and_roughness_in_range() {
        let field = HeightField::new(8, 8);
        let mat = PaperMaterial::from_field(&field, true, 1.0, true, (0.75, 0.95));
        let normals = mat.normal_map.unwrap();
        for px in normals.chunks_exact(4) {
            assert_eq!(px[0], 128);
            assert_eq!(px[1], 128);
            assert_eq!(px[2], 255);
        }
        let roughness = mat.roughness_map.unwrap();
        // At t=0.5, r = mix(0.95, 0.75, 0.5) = 0.85 -> 217.
        assert!(roughness.iter().all(|&v| v == 217), "got {:?}", &roughness[..4]);
    }

    #[test]
    fn cpu_blending_preserves_alpha_and_shape() {
        let field = sample_field(16, 16);
        let mat = PaperMaterial::from_field(&field, false, 1.0, true, (0.75, 0.95));
        let tinted = mat.tint_color([200, 180, 160, 255], 0.2);
        assert_eq!(tinted.len(), 16 * 16 * 4);
        assert!(tinted.chunks_exact(4).all(|p| p[3] == 255));

        let mut canvas = vec![128u8; 32 * 32 * 4];
        for px in canvas.chunks_exact_mut(4) {
            px[3] = 77;
        }
        mat.apply_to_rgba_buffer(&mut canvas, 32, 32, 0.2).unwrap();
        assert!(canvas.chunks_exact(4).all(|p| p[3] == 77));
        assert!(mat.apply_to_rgba_buffer(&mut canvas, 32, 32, 0.2).is_ok());
        assert!(mat.apply_to_rgba_buffer(&mut canvas[..10], 32, 32, 0.2).is_err());
    }
}
