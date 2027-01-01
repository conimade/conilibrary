//! Deterministic periodic 2D noise primitives.
//!
//! Everything in this module is pure integer-hash mathematics; there is no
//! dependency on OS randomness, floating point transcendental functions in
//! lattice indexing, or platform-specific behavior. Given the same `seed` and
//! parameters, output is bit-for-bit identical across platforms.

/// SplitMix64 finalizer / generator step.
pub fn splitmix64(mut x: u64) -> u64 {
    x = x.wrapping_add(0x9E37_79B9_7F4A_7C15);
    x = (x ^ (x >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    x = (x ^ (x >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    x ^ (x >> 31)
}

/// Deterministic 2D coordinate hash following the technical spec formula.
#[inline]
pub fn hash2d(x: i64, y: i64, seed: u64) -> u64 {
    let mixed = seed
        ^ (x as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15)
        ^ (y as u64).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    splitmix64(mixed)
}

#[inline]
fn fade(t: f32) -> f32 {
    // Perlin's quintic smoothstep: 6t^5 - 15t^4 + 10t^3
    t * t * t * (t * (t * 6.0 - 15.0) + 10.0)
}

#[inline]
fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

#[inline]
fn periodic_wrap(v: i64, period: i64) -> i64 {
    v.rem_euclid(period)
}

/// Eight evenly distributed unit gradient directions.
const GRADIENTS: [(f32, f32); 8] = [
    (1.0, 0.0),
    (0.707_106_77, 0.707_106_77),
    (0.0, 1.0),
    (-0.707_106_77, 0.707_106_77),
    (-1.0, 0.0),
    (-0.707_106_77, -0.707_106_77),
    (0.0, -1.0),
    (0.707_106_77, -0.707_106_77),
];

#[inline]
fn gradient(hash: u64) -> (f32, f32) {
    GRADIENTS[(hash & 7) as usize]
}

/// 2D periodic Perlin noise with quintic interpolation.
///
/// `u` and `v` are normalized texture coordinates; the lattice repeats every
/// `period_x` / `period_y` cells, guaranteeing seamless tileability.
pub fn periodic_perlin_2d(u: f32, v: f32, period_x: u32, period_y: u32, seed: u64) -> f32 {
    let px = period_x.max(1) as i64;
    let py = period_y.max(1) as i64;

    let x = u * px as f32;
    let y = v * py as f32;
    let x_floor = x.floor();
    let y_floor = y.floor();
    let tx = x - x_floor;
    let ty = y - y_floor;

    let x0 = x_floor as i64;
    let y0 = y_floor as i64;
    let x1 = x0 + 1;
    let y1 = y0 + 1;

    let ix0 = periodic_wrap(x0, px);
    let ix1 = periodic_wrap(x1, px);
    let iy0 = periodic_wrap(y0, py);
    let iy1 = periodic_wrap(y1, py);

    let (g00x, g00y) = gradient(hash2d(ix0, iy0, seed));
    let (g10x, g10y) = gradient(hash2d(ix1, iy0, seed));
    let (g01x, g01y) = gradient(hash2d(ix0, iy1, seed));
    let (g11x, g11y) = gradient(hash2d(ix1, iy1, seed));

    let n00 = g00x * tx + g00y * ty;
    let n10 = g10x * (tx - 1.0) + g10y * ty;
    let n01 = g01x * tx + g01y * (ty - 1.0);
    let n11 = g11x * (tx - 1.0) + g11y * (ty - 1.0);

    let fx = fade(tx);
    let fy = fade(ty);
    let nx0 = lerp(n00, n10, fx);
    let nx1 = lerp(n01, n11, fx);
    lerp(nx0, nx1, fy)
}

/// Integer-lacunarity periodic fractal Brownian motion.
///
/// `lacunarity` is an integer (e.g. `2`) so every octave period remains an
/// exact multiple of the base period and tiles seamlessly. The result is
/// normalized by the sum of amplitudes.
pub fn periodic_fbm_2d(
    u: f32,
    v: f32,
    base_period: u32,
    octaves: u32,
    lacunarity: u32,
    gain: f32,
    seed: u64,
) -> f32 {
    if octaves == 0 || base_period == 0 {
        return 0.0;
    }
    let lac = lacunarity.max(1);
    let mut sum = 0.0_f32;
    let mut amp = 1.0_f32;
    let mut amp_total = 0.0_f32;
    let mut period = base_period;
    for octave in 0..octaves {
        let octave_seed = seed.wrapping_add((octave as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15));
        sum += periodic_perlin_2d(u, v, period, period, octave_seed) * amp;
        amp_total += amp;
        amp *= gain;
        period = period.saturating_mul(lac);
        if period == 0 {
            break;
        }
    }
    if amp_total.abs() <= f32::EPSILON {
        0.0
    } else {
        sum / amp_total
    }
}

/// Periodic smooth domain warp.
///
/// Displaces the normalized coordinate `(u, v)` by a low-frequency, zero-mean
/// periodic fBm field along both axes and wraps the result back into `[0, 1)`.
/// Because the displacement field itself is periodic, any generator evaluated
/// at the warped coordinate remains exactly tileable, while regular lattice
/// features (Voronoi cells, woven threads, laid lines, fiber streaks) lose
/// their rigid straight edges and grid alignment.
///
/// `strength` is expressed in normalized UV units (the full texture spans
/// `[0, 1)`), so callers typically derive it from the feature size, e.g.
/// `0.45 / cell_period`.
pub fn periodic_warp_uv(
    u: f32,
    v: f32,
    base_period: u32,
    octaves: u32,
    strength: f32,
    seed: u64,
) -> (f32, f32) {
    if !strength.is_finite() || strength == 0.0 || base_period == 0 || octaves == 0 {
        return (u.rem_euclid(1.0), v.rem_euclid(1.0));
    }
    let dx = periodic_fbm_2d(
        u,
        v,
        base_period,
        octaves,
        2,
        0.5,
        seed ^ 0x6A09_E667_F3BC_C909,
    );
    let dy = periodic_fbm_2d(
        u,
        v,
        base_period,
        octaves,
        2,
        0.5,
        seed ^ 0xBB67_AE85_84CA_A73B,
    );
    (
        (u + dx * strength).rem_euclid(1.0),
        (v + dy * strength).rem_euclid(1.0),
    )
}

/// 2D periodic Cellular (Voronoi) noise.
///
/// Returns `(f1, f2)`: the distances from the sample point to the nearest and
/// second-nearest feature points, in lattice-cell units. A `3x3` neighbor
/// neighborhood is evaluated with periodic lattice wrapping, so every sample
/// including texture borders is seamless.
pub fn periodic_cellular_2d(
    u: f32,
    v: f32,
    period_x: u32,
    period_y: u32,
    jitter: f32,
    seed: u64,
) -> (f32, f32) {
    let px = period_x.max(1) as i64;
    let py = period_y.max(1) as i64;
    let jitter = if jitter.is_finite() {
        jitter.clamp(0.0, 1.0)
    } else {
        0.0
    };

    let x = u * px as f32;
    let y = v * py as f32;
    let cx = x.floor() as i64;
    let cy = y.floor() as i64;

    let mut f1 = f32::MAX;
    let mut f2 = f32::MAX;

    for dy in -1..=1 {
        for dx in -1..=1 {
            let ncx = cx + dx;
            let ncy = cy + dy;
            let wcx = periodic_wrap(ncx, px);
            let wcy = periodic_wrap(ncy, py);

            let h = hash2d(wcx, wcy, seed);
            let hx = splitmix64(h ^ 0x9E37_79B9_7F4A_7C15);
            let hy = splitmix64(h ^ 0xC2B2_AE3D_27D4_EB4F);
            // Map top 24 bits into [0, 1).
            let jx = (hx >> 40) as f32 / 16_777_216.0;
            let jy = (hy >> 40) as f32 / 16_777_216.0;

            let fx = ncx as f32 + 0.5 + (jx - 0.5) * jitter;
            let fy = ncy as f32 + 0.5 + (jy - 0.5) * jitter;
            let ddx = x - fx;
            let ddy = y - fy;
            let dist = (ddx * ddx + ddy * ddy).sqrt();

            if dist < f1 {
                f2 = f1;
                f1 = dist;
            } else if dist < f2 {
                f2 = dist;
            }
        }
    }

    (f1, f2)
}

/// Rotates a 2D coordinate pair by `angle_rad` radians.
#[inline]
pub fn rotate_coords(x: f32, y: f32, angle_rad: f32) -> (f32, f32) {
    let (sin_a, cos_a) = angle_rad.sin_cos();
    (x * cos_a - y * sin_a, x * sin_a + y * cos_a)
}

/// Scales a 2D coordinate pair along each axis (anisotropic stretch/compress).
#[inline]
pub fn stretch_coords(x: f32, y: f32, stretch_x: f32, stretch_y: f32) -> (f32, f32) {
    (x * stretch_x, y * stretch_y)
}

/// Rotates then anisotropically stretches a 2D coordinate pair.
#[inline]
pub fn transform_anisotropic(
    x: f32,
    y: f32,
    angle_rad: f32,
    stretch_x: f32,
    stretch_y: f32,
) -> (f32, f32) {
    let (rx, ry) = rotate_coords(x, y, angle_rad);
    stretch_coords(rx, ry, stretch_x, stretch_y)
}

/// Anisotropic periodic fBm with independent X/Y base periods and integer
/// lacunarity, useful for stretched fiber layers.
#[allow(clippy::too_many_arguments)]
pub fn periodic_fbm_anisotropic_2d(
    u: f32,
    v: f32,
    period_x: u32,
    period_y: u32,
    octaves: u32,
    lacunarity: u32,
    gain: f32,
    seed: u64,
) -> f32 {
    if octaves == 0 || period_x == 0 || period_y == 0 {
        return 0.0;
    }
    let lac = lacunarity.max(1);
    let mut sum = 0.0_f32;
    let mut amp = 1.0_f32;
    let mut amp_total = 0.0_f32;
    let mut px = period_x;
    let mut py = period_y;
    for octave in 0..octaves {
        let octave_seed = seed.wrapping_add((octave as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15));
        sum += periodic_perlin_2d(u, v, px, py, octave_seed) * amp;
        amp_total += amp;
        amp *= gain;
        px = px.saturating_mul(lac);
        py = py.saturating_mul(lac);
        if px == 0 || py == 0 {
            break;
        }
    }
    if amp_total.abs() <= f32::EPSILON {
        0.0
    } else {
        sum / amp_total
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splitmix64_is_deterministic() {
        assert_eq!(splitmix64(0), 0xE220_A839_7B1D_CDAF);
        assert_eq!(splitmix64(1), 10_451_216_379_200_822_465);
        assert_eq!(hash2d(3, -7, 42), hash2d(3, -7, 42));
    }

    #[test]
    fn perlin_is_periodic_in_both_axes() {
        let seed = 0x2027_0101;
        for i in 0..16 {
            let t = i as f32 / 16.0;
            let a = periodic_perlin_2d(t, 0.37, 8, 8, seed);
            let b = periodic_perlin_2d(t + 1.0, 0.37, 8, 8, seed);
            assert!((a - b).abs() < 1e-5, "u seam mismatch {a} vs {b}");
            let c = periodic_perlin_2d(0.37, t, 8, 8, seed);
            let d = periodic_perlin_2d(0.37, t + 1.0, 8, 8, seed);
            assert!((c - d).abs() < 1e-5, "v seam mismatch {c} vs {d}");
        }
    }

    #[test]
    fn perlin_is_c0_c1_continuous_across_seam() {
        let seed = 0xDEAD_BEEF;
        let period = 8;
        let v = 0.31;
        let h = 1e-3;
        let f0 = periodic_perlin_2d(0.0, v, period, period, seed);
        let f_end = periodic_perlin_2d(1.0, v, period, period, seed);
        assert!((f0 - f_end).abs() < 1e-5);

        let slope_right = (periodic_perlin_2d(h, v, period, period, seed) - f0) / h;
        let slope_left =
            (f_end - periodic_perlin_2d(1.0 - h, v, period, period, seed)) / h;
        assert!(
            (slope_right - slope_left).abs() < 0.15,
            "slope mismatch: {slope_right} vs {slope_left}"
        );

        let u = 0.23;
        let g0 = periodic_perlin_2d(u, 0.0, period, period, seed);
        let g_end = periodic_perlin_2d(u, 1.0, period, period, seed);
        assert!((g0 - g_end).abs() < 1e-5);
        let slope_v_right = (periodic_perlin_2d(u, h, period, period, seed) - g0) / h;
        let slope_v_left =
            (g_end - periodic_perlin_2d(u, 1.0 - h, period, period, seed)) / h;
        assert!((slope_v_right - slope_v_left).abs() < 0.15);
    }

    #[test]
    fn perlin_is_bitwise_deterministic() {
        let a: Vec<u32> = (0..64)
            .map(|i| {
                let v = periodic_perlin_2d(
                    i as f32 / 64.0,
                    (i * 7 % 64) as f32 / 64.0,
                    16,
                    16,
                    0x2027_0101,
                );
                v.to_bits()
            })
            .collect();
        let b: Vec<u32> = (0..64)
            .map(|i| {
                let v = periodic_perlin_2d(
                    i as f32 / 64.0,
                    (i * 7 % 64) as f32 / 64.0,
                    16,
                    16,
                    0x2027_0101,
                );
                v.to_bits()
            })
            .collect();
        assert_eq!(a, b);
    }

    #[test]
    fn fbm_is_periodic_and_bounded() {
        let seed = 7;
        for i in 0..8 {
            let t = i as f32 / 8.0;
            let a = periodic_fbm_2d(t, 0.4, 8, 4, 2, 0.5, seed);
            let b = periodic_fbm_2d(t + 1.0, 0.4, 8, 4, 2, 0.5, seed);
            assert!((a - b).abs() < 1e-5);
            assert!(a.abs() <= 1.0 + 1e-4);
        }
        assert_eq!(periodic_fbm_2d(0.1, 0.2, 8, 0, 2, 0.5, seed), 0.0);
    }

    #[test]
    fn domain_warp_is_periodic_and_bounded_displacement() {
        let seed = 0x2027_0101;
        let strength = 0.02;
        for i in 0..16 {
            let t = i as f32 / 16.0;
            let a = periodic_warp_uv(t, 0.31, 6, 2, strength, seed);
            let b = periodic_warp_uv(t + 1.0, 0.31, 6, 2, strength, seed);
            assert!((a.0 - b.0).abs() < 1e-5, "u seam warp mismatch");
            assert!((a.1 - b.1).abs() < 1e-5, "u seam warp mismatch");
            assert!((0.0..1.0).contains(&a.0) && (0.0..1.0).contains(&a.1));
            let c = periodic_warp_uv(0.31, t, 6, 2, strength, seed);
            let d = periodic_warp_uv(0.31, t + 1.0, 6, 2, strength, seed);
            assert!((c.0 - d.0).abs() < 1e-5, "v seam warp mismatch");
            assert!((c.1 - d.1).abs() < 1e-5, "v seam warp mismatch");
        }
        // Zero strength is a pure wrap.
        let same = periodic_warp_uv(1.25, -0.25, 6, 2, 0.0, seed);
        assert!((same.0 - 0.25).abs() < 1e-6 && (same.1 - 0.75).abs() < 1e-6);
    }

    #[test]
    fn cellular_is_periodic_and_ordered() {
        let seed = 0x1234_5678;
        for i in 0..12 {
            let t = i as f32 / 12.0;
            let a = periodic_cellular_2d(t, 0.33, 8, 8, 0.9, seed);
            let b = periodic_cellular_2d(t + 1.0, 0.33, 8, 8, 0.9, seed);
            assert!((a.0 - b.0).abs() < 1e-5);
            assert!((a.1 - b.1).abs() < 1e-5);
            assert!(a.0 <= a.1);
            let c = periodic_cellular_2d(0.33, t, 8, 8, 0.9, seed);
            let d = periodic_cellular_2d(0.33, t + 1.0, 8, 8, 0.9, seed);
            assert!((c.0 - d.0).abs() < 1e-5);
            assert!((c.1 - d.1).abs() < 1e-5);
        }
    }

    #[test]
    fn cellular_without_jitter_is_regular_grid() {
        // At a cell corner (0, 0) in cell units, the nearest feature point is
        // a cell center at distance sqrt(0.5^2 + 0.5^2).
        let (f1, f2) = periodic_cellular_2d(0.0, 0.0, 4, 4, 0.0, 9);
        assert!((f1 - 0.707_106_77).abs() < 1e-5, "f1={f1}");
        assert!(f2 >= f1);
    }

    #[test]
    fn anisotropic_helpers_transform_coordinates() {
        let (rx, ry) = rotate_coords(1.0, 0.0, std::f32::consts::FRAC_PI_2);
        assert!(rx.abs() < 1e-5);
        assert!((ry - 1.0).abs() < 1e-5);

        let (sx, sy) = stretch_coords(2.0, 3.0, 0.5, 4.0);
        assert!((sx - 1.0).abs() < 1e-6);
        assert!((sy - 12.0).abs() < 1e-6);

        let (ax, ay) = transform_anisotropic(1.0, 0.0, std::f32::consts::FRAC_PI_2, 2.0, 3.0);
        assert!(ax.abs() < 1e-4);
        assert!((ay - 3.0).abs() < 1e-4);
    }
}
