//! `LinenCanvas` — orthogonal warp/weft woven bookbinding cloth.

use super::{bake_field, scaled_period};
use crate::field::HeightField;
use crate::math::periodic_noise::{periodic_fbm_2d, periodic_warp_uv};

const PI: f32 = std::f32::consts::PI;

#[inline]
fn raw_height(u: f32, v: f32, seed: u64, grain_scale: f32) -> f32 {
    let p = scaled_period(64, grain_scale) as f32;

    // Strong low-frequency warp plus thread-scale wobble: threads drift and
    // bend so no machine-perfect orthogonal lattice remains.
    let (wu, wv) = periodic_warp_uv(
        u,
        v,
        scaled_period(5, grain_scale),
        3,
        1.8 / p,
        seed.wrapping_add(0x1122_3344_5566_7788),
    );
    let (wu, wv) = periodic_warp_uv(
        wu,
        wv,
        scaled_period(41, grain_scale),
        2,
        0.5 / p,
        seed.wrapping_add(0x99AA_BBCC_DDEE_FF00),
    );
    let pu = PI * p * wu;
    let pv = PI * p * wv;

    let wx = pu.sin().abs() * pv.cos();
    let wy = pv.sin().abs() * pu.cos();

    // Per-thread slub and local fading: some threads are thick, some thin and
    // some nearly vanish, breaking the uniform repeating cell rhythm.
    let slub = periodic_fbm_2d(
        u,
        v,
        scaled_period(11, grain_scale),
        3,
        2,
        0.5,
        seed.wrapping_add(0x2233_4455_6677_8899),
    );
    let fade_x = 0.55
        + 0.45
            * periodic_fbm_2d(
                u,
                v,
                scaled_period(7, grain_scale),
                2,
                2,
                0.5,
                seed.wrapping_add(0x3344_5566_7788_99AA),
            );
    let fade_y = 0.55
        + 0.45
            * periodic_fbm_2d(
                u,
                v,
                scaled_period(7, grain_scale),
                2,
                2,
                0.5,
                seed.wrapping_add(0x4455_6677_8899_AABB),
            );
    let weave = (wx * fade_x).max(wy * fade_y) * (1.0 + 0.35 * slub);

    let micro = periodic_fbm_2d(
        wu,
        wv,
        scaled_period(128, grain_scale),
        3,
        2,
        0.5,
        seed.wrapping_add(0xABCD_EF01_2345_6789),
    );

    0.72 * weave + 0.28 * micro
}

/// Generates a deterministic `LinenCanvas` height field.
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
            let a = raw_height(t, 0.19, seed, 1.0);
            let b = raw_height(t + 1.0, 0.19, seed, 1.0);
            assert!((a - b).abs() < 1e-3, "u seam: {a} vs {b}");
            let c = raw_height(0.19, t, seed, 1.0);
            let d = raw_height(0.19, t + 1.0, seed, 1.0);
            assert!((c - d).abs() < 1e-3, "v seam: {c} vs {d}");
        }
    }

    #[test]
    fn generated_field_is_zero_mean() {
        let field = generate(128, 128, 11, 1.0, 1.0);
        let mean = field.data.iter().map(|&v| v as f64).sum::<f64>() / field.data.len() as f64;
        assert!(mean.abs() < 1e-6);
        assert!(field.data.iter().all(|&v| (-0.5..=0.5).contains(&v)));
    }
}
