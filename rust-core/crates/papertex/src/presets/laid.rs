//! `LaidPaper` — laid lines with sparse vertical chain lines.

use super::{bake_field, scaled_period};
use crate::field::HeightField;
use crate::math::periodic_noise::{periodic_fbm_2d, periodic_warp_uv};

const TAU: f32 = std::f32::consts::TAU;

#[inline]
fn raw_height(u: f32, v: f32, seed: u64, grain_scale: f32) -> f32 {
    let laid_freq = scaled_period(96, grain_scale) as f32;
    let chain_freq = scaled_period(12, grain_scale) as f32;
    let pulp_period = scaled_period(48, grain_scale);

    // Multi-octave periodic phase jitter simulates hand-made wire distortion;
    // the large amplitude breaks the uniform line rhythm.
    let jitter = periodic_fbm_2d(
        u,
        v,
        scaled_period(6, grain_scale),
        4,
        2,
        0.5,
        seed.wrapping_add(0x0F0F_0F0F_0F0F_0F0F),
    ) * 1.1;
    let chain_jitter = periodic_fbm_2d(
        u,
        v,
        scaled_period(5, grain_scale),
        3,
        2,
        0.5,
        seed.wrapping_add(0x1E1E_2E2E_3E3E_4E4E),
    ) * 0.45;

    // Smooth periodic warp bends the laid/chain grid so the lines undulate
    // like hand-made wire marks instead of perfectly straight rails.
    let (wu, wv) = periodic_warp_uv(
        u,
        v,
        scaled_period(5, grain_scale),
        3,
        1.25 / laid_freq,
        seed.wrapping_add(0x7777_8888_9999_AAAA),
    );

    // Fade line families in and out locally so no continuous grid forms.
    let laid_fade = 0.65 + 0.35
        * periodic_fbm_2d(
            u,
            v,
            scaled_period(10, grain_scale),
            3,
            2,
            0.5,
            seed.wrapping_add(0x5555_1111_2222_3333),
        );
    let chain_fade = 0.55 + 0.45
        * periodic_fbm_2d(
            u,
            v,
            scaled_period(9, grain_scale),
            3,
            2,
            0.5,
            seed.wrapping_add(0x6666_4444_5555_6666),
        );

    let laid = (TAU * (wv * laid_freq + jitter)).sin() * laid_fade;
    let chain_arg = std::f32::consts::PI * (wu * chain_freq + chain_jitter);
    let chain_sin = chain_arg.sin();
    let chain = (-6.0 * chain_sin * chain_sin).exp() * chain_fade;

    let pulp = periodic_fbm_2d(
        wu,
        wv,
        pulp_period,
        3,
        2,
        0.5,
        seed.wrapping_add(0x2222_3333_4444_5555),
    );

    0.45 * laid - 0.30 * chain + 0.25 * pulp
}

/// Generates a deterministic `LaidPaper` height field.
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
            let a = raw_height(t, 0.27, seed, 1.0);
            let b = raw_height(t + 1.0, 0.27, seed, 1.0);
            assert!((a - b).abs() < 1e-4, "u seam: {a} vs {b}");
            let c = raw_height(0.27, t, seed, 1.0);
            let d = raw_height(0.27, t + 1.0, seed, 1.0);
            assert!((c - d).abs() < 1e-4, "v seam: {c} vs {d}");
        }
    }

    #[test]
    fn generated_field_is_zero_mean() {
        let field = generate(128, 128, 3, 1.0, 1.0);
        let mean = field.data.iter().map(|&v| v as f64).sum::<f64>() / field.data.len() as f64;
        assert!(mean.abs() < 1e-6);
        assert!(field.data.iter().all(|&v| (-0.5..=0.5).contains(&v)));
    }
}
