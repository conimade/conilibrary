//! Variance-compensated diamond-feathering seamless tiling.

use crate::field::HeightField;
use crate::math::periodic_noise::periodic_fbm_2d;

#[inline]
fn smoothstep_desc(edge_hi: f32, edge_lo: f32, x: f32) -> f32 {
    // Equivalent to GLSL smoothstep(edge_hi, edge_lo, x) for edge_hi > edge_lo.
    let t = ((x - edge_hi) / (edge_lo - edge_hi)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// Applies half-period shift + diamond mask blending with variance
/// compensation (`sqrt(w^2 + (1 - w)^2)` denominator) to remove seams while
/// preserving local contrast in the transition band.
pub fn diamond_seamless_tile(field: &HeightField, blend_ratio: f32) -> HeightField {
    let width = field.width;
    let height = field.height;
    let mut out = HeightField::new(width, height);
    if width == 0 || height == 0 {
        return out;
    }

    let alpha = if blend_ratio.is_finite() {
        blend_ratio.clamp(0.05, 0.95)
    } else {
        0.3
    };
    let wf = width as f32;
    let hf = height as f32;
    let half_w = (width / 2) as usize;
    let half_h = (height / 2) as usize;
    let w_usize = width as usize;
    let h_usize = height as usize;

    for y in 0..h_usize {
        let v = y as f32 / hf;
        let dy = ((2.0 * v) - 1.0).abs();
        let sy = (y + half_h) % h_usize;
        for x in 0..w_usize {
            let u = x as f32 / wf;
            let dx = ((2.0 * u) - 1.0).abs();
            let d = dx.max(dy);
            // Perturb the diamond distance with a periodic low-frequency field
            // so the blend boundary becomes an irregular organic contour
            // instead of a visible straight-edged diamond. The factor
            // `(1 - d)` keeps the outer border untouched (w = 0), preserving
            // exact periodicity across all four edges.
            let wobble = periodic_fbm_2d(
                u,
                v,
                4,
                2,
                2,
                0.5,
                0x5EED_0F5E_A5A5_1234,
            );
            let d_warp = (d + wobble * 0.32 * (1.0 - d)).clamp(0.0, 1.0);
            let w = smoothstep_desc(1.0, 1.0 - alpha, d_warp);
            let sx = (x + half_w) % w_usize;

            let orig = field.data[y * w_usize + x];
            let shifted = field.data[sy * w_usize + sx];
            let denom = (w * w + (1.0 - w) * (1.0 - w)).sqrt();
            let value = if denom > f32::EPSILON {
                (w * orig + (1.0 - w) * shifted) / denom
            } else {
                0.0
            };
            out.data[y * w_usize + x] = value.clamp(-0.5, 0.5);
        }
    }

    out.recenter_zero_mean();
    out
}

/// Alias for [`diamond_seamless_tile`].
pub fn seamless_tile(field: &HeightField, blend_ratio: f32) -> HeightField {
    diamond_seamless_tile(field, blend_ratio)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::math::periodic_noise::splitmix64;

    fn random_field(width: u32, height: u32) -> HeightField {
        let mut field = HeightField::new(width, height);
        let mut state = 0x2027_0101_u64;
        for v in &mut field.data {
            state = splitmix64(state);
            let u = ((state >> 40) as f32) / 16_777_216.0;
            *v = (u - 0.5) * 0.6;
        }
        field
    }

    fn std_dev(values: &[f32]) -> f64 {
        let mean = values.iter().map(|&v| v as f64).sum::<f64>() / values.len() as f64;
        let var = values
            .iter()
            .map(|&v| {
                let d = v as f64 - mean;
                d * d
            })
            .sum::<f64>()
            / values.len() as f64;
        var.sqrt()
    }

    #[test]
    fn boundary_gradient_continues_across_all_edges() {
        let f = random_field(128, 128);
        let out = diamond_seamless_tile(&f, 0.3);
        let w = 128usize;
        let h = 128usize;

        let mut internal_sum = 0.0_f64;
        let mut internal_count = 0usize;
        for y in 0..h {
            for x in 0..w - 1 {
                internal_sum += (out.data[y * w + x + 1] - out.data[y * w + x]).abs() as f64;
                internal_count += 1;
            }
        }
        let internal_avg = internal_sum / internal_count as f64;

        let mut seam_sum = 0.0_f64;
        for y in 0..h {
            seam_sum += (out.data[y * w] - out.data[y * w + (w - 1)]).abs() as f64;
        }
        let seam_left_right = seam_sum / h as f64;
        assert!(
            seam_left_right <= internal_avg * 1.5,
            "left/right seam {seam_left_right} vs internal {internal_avg}"
        );

        let mut seam_v = 0.0_f64;
        for x in 0..w {
            seam_v += (out.data[x] - out.data[(h - 1) * w + x]).abs() as f64;
        }
        let seam_top_bottom = seam_v / w as f64;
        assert!(
            seam_top_bottom <= internal_avg * 1.5,
            "top/bottom seam {seam_top_bottom} vs internal {internal_avg}"
        );
    }

    #[test]
    fn transition_band_std_fluctuation_below_5_percent() {
        let f = random_field(256, 256);
        let out = diamond_seamless_tile(&f, 0.3);
        let w = 256usize;
        let h = 256usize;

        let mut center = Vec::new();
        let mut transition = Vec::new();
        for y in 0..h {
            let dy = ((2.0 * y as f32 / h as f32) - 1.0).abs();
            for x in 0..w {
                let dx = ((2.0 * x as f32 / w as f32) - 1.0).abs();
                let d = dx.max(dy);
                let val = out.data[y * w + x];
                if d < 0.35 {
                    center.push(val);
                } else if d > 0.45 && d < 0.85 {
                    transition.push(val);
                }
            }
        }
        let s_center = std_dev(&center);
        let s_transition = std_dev(&transition);
        let rel = (s_transition - s_center).abs() / s_center;
        assert!(
            rel < 0.05,
            "std fluctuation {:.2}% (center={s_center}, transition={s_transition})",
            rel * 100.0
        );
    }

    #[test]
    fn output_is_zero_mean() {
        let f = random_field(64, 64);
        let out = diamond_seamless_tile(&f, 0.25);
        let mean = out.data.iter().map(|&v| v as f64).sum::<f64>() / out.data.len() as f64;
        assert!(mean.abs() < 1e-6);
    }
}
