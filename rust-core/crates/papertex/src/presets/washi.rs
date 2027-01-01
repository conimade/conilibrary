//! `MulberryWashi` — cloud-like pulp base plus long translucent bast fibers.

use super::{bake_field, scaled_period};
use crate::field::HeightField;
use crate::math::periodic_noise::{periodic_fbm_2d, periodic_warp_uv};

const FIBER_COUNT: usize = 180;
const CURVE_SEGMENTS: usize = 20;

#[inline]
fn next_unit(state: &mut u64) -> f32 {
    *state = crate::math::periodic_noise::splitmix64(*state);
    ((*state >> 40) as f32) / 16_777_216.0
}

fn bezier(p0: (f32, f32), p1: (f32, f32), p2: (f32, f32), p3: (f32, f32), t: f32) -> (f32, f32) {
    let mt = 1.0 - t;
    let mt2 = mt * mt;
    let t2 = t * t;
    let a = mt2 * mt;
    let b = 3.0 * mt2 * t;
    let c = 3.0 * mt * t2;
    let d = t2 * t;
    (
        a * p0.0 + b * p1.0 + c * p2.0 + d * p3.0,
        a * p0.1 + b * p1.1 + c * p2.1 + d * p3.1,
    )
}

#[allow(clippy::too_many_arguments)]
fn rasterize_segment(
    fibers: &mut [f32],
    width: usize,
    height: usize,
    x0: f32,
    y0: f32,
    x1: f32,
    y1: f32,
    radius: f32,
    opacity: f32,
) {
    let pad = radius + 1.0;
    let min_x = ((x0.min(x1) - pad).floor() as i64).max(0);
    let max_x = ((x0.max(x1) + pad).ceil() as i64).min(width as i64 - 1);
    let min_y = ((y0.min(y1) - pad).floor() as i64).max(0);
    let max_y = ((y0.max(y1) + pad).ceil() as i64).min(height as i64 - 1);
    if min_x > max_x || min_y > max_y {
        return;
    }

    let dx = x1 - x0;
    let dy = y1 - y0;
    let len2 = dx * dx + dy * dy;

    for py in min_y..=max_y {
        let cy = py as f32 + 0.5;
        for px in min_x..=max_x {
            let cx = px as f32 + 0.5;
            let t = if len2 > f32::EPSILON {
                (((cx - x0) * dx + (cy - y0) * dy) / len2).clamp(0.0, 1.0)
            } else {
                0.0
            };
            let nx = x0 + t * dx;
            let ny = y0 + t * dy;
            let dist = ((cx - nx) * (cx - nx) + (cy - ny) * (cy - ny)).sqrt();
            let cover = (radius + 0.5 - dist).clamp(0.0, 1.0) * opacity;
            if cover > 0.0 {
                let idx = py as usize * width + px as usize;
                if cover > fibers[idx] {
                    fibers[idx] = cover;
                }
            }
        }
    }
}

/// Rasterizes a single cubic Bezier curve with 3x3 periodic tiling copies.
#[allow(clippy::too_many_arguments)]
fn rasterize_curve_tiled(
    fibers: &mut [f32],
    width: usize,
    height: usize,
    control: [(f32, f32); 4],
    radius: f32,
    opacity: f32,
) {
    let mut points = [(0.0_f32, 0.0_f32); CURVE_SEGMENTS + 1];
    for (i, point) in points.iter_mut().enumerate() {
        let t = i as f32 / CURVE_SEGMENTS as f32;
        *point = bezier(
            control[0], control[1], control[2], control[3], t,
        );
    }

    for tile_y in -1..=1 {
        for tile_x in -1..=1 {
            let ox = tile_x as f32;
            let oy = tile_y as f32;
            for seg in 0..CURVE_SEGMENTS {
                let a = points[seg];
                let b = points[seg + 1];
                let x0 = (a.0 + ox) * width as f32;
                let y0 = (a.1 + oy) * height as f32;
                let x1 = (b.0 + ox) * width as f32;
                let y1 = (b.1 + oy) * height as f32;
                rasterize_segment(
                    fibers, width, height, x0, y0, x1, y1, radius, opacity,
                );
            }
        }
    }
}

fn render_fiber_layer(width: u32, height: u32, seed: u64, grain_scale: f32) -> Vec<f32> {
    let w = width as usize;
    let h = height as usize;
    let mut fibers = vec![0.0_f32; w * h];
    if w == 0 || h == 0 {
        return fibers;
    }

    let radius_scale = if grain_scale.is_finite() {
        grain_scale.abs().max(0.05).sqrt().clamp(0.5, 4.0)
    } else {
        1.0
    };

    let mut state = seed ^ 0xA5A5_5A5A_1234_5678;
    for _ in 0..FIBER_COUNT {
        let p0 = (next_unit(&mut state), next_unit(&mut state));
        let p1 = (next_unit(&mut state), next_unit(&mut state));
        let p2 = (next_unit(&mut state), next_unit(&mut state));
        let p3 = (next_unit(&mut state), next_unit(&mut state));
        let radius = (0.55 + next_unit(&mut state) * 1.1) * radius_scale;
        let opacity = 0.55 + next_unit(&mut state) * 0.45;
        rasterize_curve_tiled(&mut fibers, w, h, [p0, p1, p2, p3], radius, opacity);
    }

    fibers
}

#[inline]
fn raw_base(u: f32, v: f32, seed: u64, grain_scale: f32) -> f32 {
    let base_period = scaled_period(6, grain_scale);
    let (wu, wv) = periodic_warp_uv(
        u,
        v,
        scaled_period(4, grain_scale),
        3,
        1.1 / base_period as f32,
        seed.wrapping_add(0x0F1E_2D3C_4B5A_6978),
    );
    periodic_fbm_2d(wu, wv, base_period, 4, 2, 0.5, seed)
}

/// Generates a deterministic `MulberryWashi` height field.
pub fn generate(
    width: u32,
    height: u32,
    seed: u64,
    grain_scale: f32,
    amplitude: f32,
) -> HeightField {
    let fibers = render_fiber_layer(width, height, seed, grain_scale);
    let w = width.max(1) as f32;
    let h = height.max(1) as f32;

    let mut field = bake_field(width, height, |x, y| {
        let u = x as f32 / w;
        let v = y as f32 / h;
        let base = raw_base(u, v, seed, grain_scale);
        let fiber = fibers[y as usize * width as usize + x as usize];
        0.40 * base + 0.60 * fiber
    });
    field.normalize_zero_mean(amplitude);
    field
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fibers_wrap_without_truncation_at_all_four_edges() {
        let (w, h) = (64usize, 64usize);
        let mut fibers = vec![0.0_f32; w * h];
        // Horizontal curve crossing the right/left seam and vertical curve
        // crossing the top/bottom seam.
        rasterize_curve_tiled(
            &mut fibers,
            w,
            h,
            [(0.97, 0.5), (1.0, 0.5), (1.03, 0.5), (1.06, 0.5)],
            1.2,
            1.0,
        );
        rasterize_curve_tiled(
            &mut fibers,
            w,
            h,
            [(0.5, 0.97), (0.5, 1.0), (0.5, 1.03), (0.5, 1.06)],
            1.2,
            1.0,
        );

        let right_edge = fibers[32 * w + (w - 1)];
        let left_edge = fibers[32 * w];
        assert!(right_edge > 0.2 && left_edge > 0.2, "horizontal seam left/right missing");
        let bottom_edge = fibers[(h - 1) * w + 32];
        let top_edge = fibers[32];
        assert!(bottom_edge > 0.2 && top_edge > 0.2, "vertical seam top/bottom missing");
    }

    #[test]
    fn generated_field_is_zero_mean_and_deterministic() {
        let a = generate(96, 96, 0x2027_0101, 1.0, 1.0);
        let b = generate(96, 96, 0x2027_0101, 1.0, 1.0);
        assert_eq!(a.data, b.data);
        let mean = a.data.iter().map(|&v| v as f64).sum::<f64>() / a.data.len() as f64;
        assert!(mean.abs() < 1e-6, "mean={mean}");
    }
}
