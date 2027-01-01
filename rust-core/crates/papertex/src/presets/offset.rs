//! `OffsetSmooth` — woodfree offset / book reading paper.

use super::{bake_field, scaled_period};
use crate::field::HeightField;
use crate::math::periodic_noise::{periodic_fbm_2d, periodic_perlin_2d, periodic_warp_uv};

/// Intrinsic shallow amplitude coefficient for reading paper.
pub const AMPLITUDE_COEFFICIENT: f32 = 0.12;

/// Generates a deterministic `OffsetSmooth` height field.
pub fn generate(
    width: u32,
    height: u32,
    seed: u64,
    grain_scale: f32,
    amplitude: f32,
) -> HeightField {
    let fine_period = scaled_period(128, grain_scale);
    let pulp_period = scaled_period(16, grain_scale);
    let w = width.max(1) as f32;
    let h = height.max(1) as f32;

    let warp_period = scaled_period(5, grain_scale);
    let warp_strength = 0.7 / pulp_period as f32;

    let mut field = bake_field(width, height, |x, y| {
        let u = x as f32 / w;
        let v = y as f32 / h;
        let (wu, wv) = periodic_warp_uv(
            u,
            v,
            warp_period,
            2,
            warp_strength,
            seed.wrapping_add(0x9999_AAAA_BBBB_CCCC),
        );
        let fine = periodic_perlin_2d(wu, wv, fine_period, fine_period, seed);
        let pulp = periodic_fbm_2d(
            wu,
            wv,
            pulp_period,
            3,
            2,
            0.5,
            seed.wrapping_add(0x1111_2222_3333_4444),
        );
        0.75 * fine + 0.25 * pulp
    });

    field.normalize_zero_mean(amplitude * AMPLITUDE_COEFFICIENT);
    field
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn is_deterministic_and_bounded() {
        let a = generate(128, 128, 42, 1.0, 1.0);
        let b = generate(128, 128, 42, 1.0, 1.0);
        assert_eq!(a.data, b.data);
        assert!(a.data.iter().all(|&v| (-0.5..=0.5).contains(&v)));
        let mean = a.data.iter().map(|&v| v as f64).sum::<f64>() / a.data.len() as f64;
        assert!(mean.abs() < 1e-6);
    }
}
