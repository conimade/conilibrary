//! Built-in deterministic procedural paper presets.

pub mod kraft;
pub mod laid;
pub mod linen;
pub mod offset;
pub mod washi;
pub mod watercolor;

use crate::field::HeightField;

/// Converts a fractional lattice period scaled by `grain_scale` into a safe
/// positive integer period.
#[inline]
pub(crate) fn scaled_period(base: u32, grain_scale: f32) -> u32 {
    let scale = if grain_scale.is_finite() {
        grain_scale.abs().max(0.01)
    } else {
        1.0
    };
    ((base as f32 * scale).round() as i64).clamp(1, 1 << 20) as u32
}

/// Evaluates `f(x, y)` for every texel, optionally in parallel row-by-row.
pub(crate) fn bake_field<F>(width: u32, height: u32, f: F) -> HeightField
where
    F: Fn(u32, u32) -> f32 + Sync,
{
    let mut field = HeightField::new(width, height);
    if width == 0 || height == 0 {
        return field;
    }
    let w = width as usize;

    #[cfg(feature = "parallel")]
    {
        use rayon::prelude::*;
        field
            .data
            .par_chunks_mut(w)
            .enumerate()
            .for_each(|(y, row)| {
                for (x, value) in row.iter_mut().enumerate() {
                    *value = f(x as u32, y as u32);
                }
            });
    }

    #[cfg(not(feature = "parallel"))]
    {
        for (y, row) in field.data.chunks_mut(w).enumerate() {
            for (x, value) in row.iter_mut().enumerate() {
                *value = f(x as u32, y as u32);
            }
        }
    }

    field
}

#[inline]
pub(crate) fn smoothstep(edge0: f32, edge1: f32, x: f32) -> f32 {
    if (edge1 - edge0).abs() <= f32::EPSILON {
        return if x < edge0 { 0.0 } else { 1.0 };
    }
    let t = ((x - edge0) / (edge1 - edge0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn presets_are_zero_mean_512() {
        let presets: [(&str, HeightField); 6] = [
            ("offset", offset::generate(512, 512, 0x2027_0101, 1.0, 1.0)),
            (
                "watercolor",
                watercolor::generate(512, 512, 0x2027_0101, 1.0, 1.0),
            ),
            ("laid", laid::generate(512, 512, 0x2027_0101, 1.0, 1.0)),
            ("linen", linen::generate(512, 512, 0x2027_0101, 1.0, 1.0)),
            ("washi", washi::generate(512, 512, 0x2027_0101, 1.0, 1.0)),
            ("kraft", kraft::generate(512, 512, 0x2027_0101, 1.0, 1.0)),
        ];
        for (name, field) in presets {
            assert_eq!(field.width, 512);
            assert_eq!(field.height, 512);
            let mean =
                field.data.iter().map(|&v| v as f64).sum::<f64>() / field.data.len() as f64;
            assert!(mean.abs() < 1e-6, "{name} mean = {mean}");
        }
    }
}
