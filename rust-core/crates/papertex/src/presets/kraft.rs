//! `KraftPaper` — crossed short wood fibers and dark wood-chip speckles.

use super::{bake_field, scaled_period, smoothstep};
use crate::field::HeightField;
use crate::math::periodic_noise::{
    periodic_cellular_2d, periodic_fbm_2d, periodic_fbm_anisotropic_2d, periodic_perlin_2d,
    periodic_warp_uv,
};

/// Evaluates the raw, tileable Kraft height at normalized coordinates.
///
/// An anisotropic stretch is realised on the torus by shearing the coordinate
/// (`(u ± v) mod 1, v`) while using a high frequency across the shear and a low
/// frequency along it. This yields two crossed families of elongated fibers
/// while preserving exact periodicity at `u = 0/1` and `v = 0/1`.
#[inline]
fn raw_height(u: f32, v: f32, seed: u64, grain_scale: f32) -> f32 {
    let across = scaled_period(48, grain_scale);
    let along = scaled_period(6, grain_scale);
    let chip_period = scaled_period(40, grain_scale);

    // Strong warp of the crossed fiber coordinates plus a second fine warp;
    // straight diagonal fiber bands become wavy, irregular strands. A third
    // shear direction further breaks the regular diamond crosshatch.
    let (wu, wv) = periodic_warp_uv(
        u,
        v,
        scaled_period(5, grain_scale),
        3,
        1.2 / across as f32,
        seed.wrapping_add(0x0BAD_F00D_CAFE_BABE),
    );
    let (wu, wv) = periodic_warp_uv(
        wu,
        wv,
        scaled_period(29, grain_scale),
        2,
        0.35 / across as f32,
        seed.wrapping_add(0x1234_ABCD_5678_EF01),
    );
    let (cu, cv) = periodic_warp_uv(
        u,
        v,
        scaled_period(7, grain_scale),
        3,
        1.0 / chip_period as f32,
        seed.wrapping_add(0xFEED_FACE_1234_5678),
    );

    let shear_pos = (wu + wv).rem_euclid(1.0);
    let fiber_a = periodic_fbm_anisotropic_2d(
        shear_pos,
        wv,
        across,
        along,
        3,
        2,
        0.5,
        seed.wrapping_add(0x1111_AAAA_2222_BBBB),
    );

    let shear_neg = (wu - wv).rem_euclid(1.0);
    let fiber_b = periodic_fbm_anisotropic_2d(
        shear_neg,
        wv,
        across,
        along,
        3,
        2,
        0.5,
        seed.wrapping_add(0x3333_CCCC_4444_DDDD),
    );

    let shear_diag = (wu + 2.0 * wv).rem_euclid(1.0);
    let fiber_c = periodic_fbm_anisotropic_2d(
        shear_diag,
        wv,
        scaled_period(36, grain_scale),
        scaled_period(8, grain_scale),
        2,
        2,
        0.5,
        seed.wrapping_add(0x9999_1111_AAAA_2222),
    );

    // Locally fade each fiber family so no full-length crosshatch survives.
    let fade_a = 0.55
        + 0.45
            * periodic_fbm_2d(
                u,
                v,
                scaled_period(9, grain_scale),
                3,
                2,
                0.5,
                seed.wrapping_add(0xAAAA_0001_BBBB_0002),
            );
    let fade_b = 0.55
        + 0.45
            * periodic_fbm_2d(
                u,
                v,
                scaled_period(11, grain_scale),
                3,
                2,
                0.5,
                seed.wrapping_add(0xCCCC_0003_DDDD_0004),
            );
    let fiber_a = fiber_a * fade_a;
    let fiber_b = fiber_b * fade_b;

    // High-threshold cellular pulse produces sparse dark wood chips.
    let (f1, _f2) = periodic_cellular_2d(
        cu,
        cv,
        chip_period,
        chip_period,
        0.95,
        seed.wrapping_add(0x5555_EEEE_6666_FFFF),
    );
    let chip = 1.0 - smoothstep(0.02, 0.14, f1);

    let grain = periodic_perlin_2d(
        wu,
        wv,
        scaled_period(96, grain_scale),
        scaled_period(96, grain_scale),
        seed.wrapping_add(0x7777_1234_8888_5678),
    );

    0.34 * fiber_a + 0.34 * fiber_b + 0.14 * fiber_c - 0.26 * chip + 0.22 * grain
}

/// Generates a deterministic `KraftPaper` height field.
pub fn generate(
    width: u32,
    height: u32,
    seed: u64,
    grain_scale: f32,
    amplitude: f32,
) -> HeightField {
    let w = width.max(1) as f32;
    let h = height.max(1) as f32;
    let mut field = bake_field(width, height, |x, y| {
        raw_height(x as f32 / w, y as f32 / h, seed, grain_scale)
    });
    field.normalize_zero_mean(amplitude);
    field
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn raw_is_periodic_across_both_axes() {
        let seed = 0x2027_0101;
        for i in 0..16 {
            let t = i as f32 / 16.0;
            let a = raw_height(t, 0.21, seed, 1.0);
            let b = raw_height(t + 1.0, 0.21, seed, 1.0);
            assert!((a - b).abs() < 1e-4, "u seam: {a} vs {b}");
            let c = raw_height(0.21, t, seed, 1.0);
            let d = raw_height(0.21, t + 1.0, seed, 1.0);
            assert!((c - d).abs() < 1e-4, "v seam: {c} vs {d}");
        }
    }

    #[test]
    fn generated_field_is_zero_mean() {
        let field = generate(128, 128, 5, 1.0, 1.0);
        let mean = field.data.iter().map(|&v| v as f64).sum::<f64>() / field.data.len() as f64;
        assert!(mean.abs() < 1e-6);
    }
}
