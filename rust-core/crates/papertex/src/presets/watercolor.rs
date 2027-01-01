//! `ColdPressWatercolor` — cold-press watercolor paper.

use super::{bake_field, scaled_period, smoothstep};
use crate::field::HeightField;
use crate::math::periodic_noise::{periodic_cellular_2d, periodic_fbm_2d, periodic_warp_uv};

/// Generates a deterministic `ColdPressWatercolor` height field.
pub fn generate(
    width: u32,
    height: u32,
    seed: u64,
    grain_scale: f32,
    amplitude: f32,
) -> HeightField {
    let cellular_period = scaled_period(32, grain_scale);
    let fiber_period = scaled_period(64, grain_scale);
    let w = width.max(1) as f32;
    let h = height.max(1) as f32;

    let warp_period = scaled_period(5, grain_scale);
    // Strong multi-scale displacement (larger than one cell) destroys the
    // regular Voronoi grid, merging and stretching cells into irregular felt
    // clumps; a second low-amplitude warp adds fine edge wobble.
    let warp_strength = 1.15 / cellular_period as f32;
    let fine_warp_strength = 0.28 / cellular_period as f32;
    let coarse_period = scaled_period(17, grain_scale);

    let mut field = bake_field(width, height, |x, y| {
        let u = x as f32 / w;
        let v = y as f32 / h;

        let (wu, wv) = periodic_warp_uv(
            u,
            v,
            warp_period,
            3,
            warp_strength,
            seed.wrapping_add(0x1357_9BDF_2468_ACE0),
        );
        let (wu, wv) = periodic_warp_uv(
            wu,
            wv,
            scaled_period(20, grain_scale),
            2,
            fine_warp_strength,
            seed.wrapping_add(0x2468_ACE0_1357_9BDF),
        );

        let (f1, _f2) = periodic_cellular_2d(
            wu,
            wv,
            cellular_period,
            cellular_period,
            1.0,
            seed,
        );
        // Coarse secondary cells add larger uneven dents.
        let (g1, _g2) = periodic_cellular_2d(
            wu,
            wv,
            coarse_period,
            coarse_period,
            1.0,
            seed.wrapping_add(0xAAAA_BBBB_CCCC_DDDD),
        );
        // Vary the pit radius across the sheet so cells are not uniform.
        let size_mod = periodic_fbm_2d(
            u,
            v,
            scaled_period(7, grain_scale),
            2,
            2,
            0.5,
            seed.wrapping_add(0x3333_4444_5555_6666),
        );
        let radius = (0.58 + 0.22 * size_mod).clamp(0.3, 0.9);
        // Felt dimples: invert with a smoothstep so cell centers form pits.
        let c = 1.0 - smoothstep(0.0, radius, f1);
        let c2 = 1.0 - smoothstep(0.0, 0.75, g1);
        let f = periodic_fbm_2d(
            wu,
            wv,
            fiber_period,
            4,
            2,
            0.5,
            seed.wrapping_add(0x5555_6666_7777_8888),
        );
        0.48 * c + 0.20 * c2 + 0.32 * f
    });

    field.normalize_zero_mean(amplitude);
    field
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn is_periodic_and_zero_mean() {
        let field = generate(128, 128, 7, 1.0, 1.0);
        let mean = field.data.iter().map(|&v| v as f64).sum::<f64>() / field.data.len() as f64;
        assert!(mean.abs() < 1e-6);
        // The cellular layer is periodic; verify the combined field is close
        // across opposite edges with a finite-difference continuity check.
        for y in 0..128 {
            let left = field.get_wrap(0, y);
            let right = field.get_wrap(127, y);
            assert!((left - right).abs() < 0.5);
        }
    }
}
