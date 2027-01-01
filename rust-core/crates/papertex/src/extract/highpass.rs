//! Separable Gaussian high-pass illumination removal.

use super::LumaImage;
use crate::field::HeightField;

/// Builds a normalized 1D Gaussian kernel and its radius `ceil(3 * sigma)`.
pub fn gaussian_kernel(sigma: f32) -> (Vec<f32>, i32) {
    let sigma = if sigma.is_finite() && sigma > 0.0 {
        sigma.min(256.0)
    } else {
        return (vec![1.0], 0);
    };
    let radius = (3.0 * sigma).ceil() as i32;
    let mut kernel = Vec::with_capacity((radius * 2 + 1) as usize);
    let inv_two_sigma2 = 1.0 / (2.0 * sigma * sigma);
    let mut sum = 0.0_f32;
    for i in -radius..=radius {
        let x = i as f32;
        let w = (-(x * x) * inv_two_sigma2).exp();
        kernel.push(w);
        sum += w;
    }
    if sum > 0.0 {
        for w in &mut kernel {
            *w /= sum;
        }
    }
    (kernel, radius)
}

/// `Reflect101` mirror indexing without repeating the boundary sample.
#[inline]
pub fn reflect101(index: i32, len: i32) -> i32 {
    if len <= 1 {
        return 0;
    }
    let period = 2 * (len - 1);
    let m = index.rem_euclid(period);
    if m >= len {
        period - m
    } else {
        m
    }
}

fn blur_horizontal(src: &[f32], width: usize, height: usize, kernel: &[f32], radius: i32) -> Vec<f32> {
    let mut out = vec![0.0_f32; width * height];
    let w_i = width as i32;

    #[cfg(feature = "parallel")]
    {
        use rayon::prelude::*;
        out.par_chunks_mut(width).enumerate().for_each(|(y, row)| {
            let row_off = y * width;
            for (x, dst) in row.iter_mut().enumerate() {
                let mut acc = 0.0_f32;
                for (k_idx, &kv) in kernel.iter().enumerate() {
                    let sx = reflect101(x as i32 + k_idx as i32 - radius, w_i);
                    acc += src[row_off + sx as usize] * kv;
                }
                *dst = acc;
            }
        });
    }

    #[cfg(not(feature = "parallel"))]
    {
        for y in 0..height {
            let row_off = y * width;
            for x in 0..width {
                let mut acc = 0.0_f32;
                for (k_idx, &kv) in kernel.iter().enumerate() {
                    let sx = reflect101(x as i32 + k_idx as i32 - radius, w_i);
                    acc += src[row_off + sx as usize] * kv;
                }
                out[row_off + x] = acc;
            }
        }
    }

    out
}

fn blur_vertical(src: &[f32], width: usize, height: usize, kernel: &[f32], radius: i32) -> Vec<f32> {
    let mut out = vec![0.0_f32; width * height];
    let h_i = height as i32;

    #[cfg(feature = "parallel")]
    {
        use rayon::prelude::*;
        out.par_chunks_mut(width).enumerate().for_each(|(y, row)| {
            for (x, dst) in row.iter_mut().enumerate() {
                let mut acc = 0.0_f32;
                for (k_idx, &kv) in kernel.iter().enumerate() {
                    let sy = reflect101(y as i32 + k_idx as i32 - radius, h_i) as usize;
                    acc += src[sy * width + x] * kv;
                }
                *dst = acc;
            }
        });
    }

    #[cfg(not(feature = "parallel"))]
    {
        for y in 0..height {
            for x in 0..width {
                let mut acc = 0.0_f32;
                for (k_idx, &kv) in kernel.iter().enumerate() {
                    let sy = reflect101(y as i32 + k_idx as i32 - radius, h_i) as usize;
                    acc += src[sy * width + x] * kv;
                }
                out[y * width + x] = acc;
            }
        }
    }

    out
}

/// Removes low-frequency illumination via separable Gaussian blur.
///
/// Computes `(Y - L(Y)) * contrast`, then strictly centers to zero mean and
/// clamps to the `HeightField` range `[-0.5, 0.5]`.
pub fn remove_illumination(luma: &LumaImage, sigma: f32, contrast: f32) -> HeightField {
    let width = luma.width as usize;
    let height = luma.height as usize;
    let mut field = HeightField::new(luma.width, luma.height);
    if width == 0 || height == 0 {
        return field;
    }
    let contrast = if contrast.is_finite() {
        contrast.max(0.0)
    } else {
        1.0
    };

    let (kernel, radius) = gaussian_kernel(sigma);
    let low_freq = if radius == 0 {
        luma.data.clone()
    } else {
        let tmp = blur_horizontal(&luma.data, width, height, &kernel, radius);
        blur_vertical(&tmp, width, height, &kernel, radius)
    };

    for (dst, (&y, &low)) in field.data.iter_mut().zip(luma.data.iter().zip(low_freq.iter())) {
        *dst = (y - low) * contrast;
    }

    // Strict zero-mean calibration with clamp protection.
    field.recenter_zero_mean();
    for v in &mut field.data {
        *v = v.clamp(-0.5, 0.5);
    }
    field.recenter_zero_mean();
    let max_abs = field.data.iter().fold(0.0_f32, |a, &v| a.max(v.abs()));
    if max_abs > 0.5 {
        let scale = 0.5 / max_abs;
        for v in &mut field.data {
            *v *= scale;
        }
        field.recenter_zero_mean();
    }

    field
}

/// Alias for [`remove_illumination`].
pub fn high_pass(luma: &LumaImage, sigma: f32, contrast: f32) -> HeightField {
    remove_illumination(luma, sigma, contrast)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reflect101_matches_definition() {
        assert_eq!(reflect101(-1, 5), 1);
        assert_eq!(reflect101(-2, 5), 2);
        assert_eq!(reflect101(5, 5), 3);
        assert_eq!(reflect101(6, 5), 2);
        assert_eq!(reflect101(0, 1), 0);
    }

    #[test]
    fn removes_strong_horizontal_illumination_gradient() {
        let (w, h) = (512u32, 128u32);
        let mut luma = LumaImage::new(w, h);
        for y in 0..h {
            for x in 0..w {
                let t = x as f32 / (w - 1) as f32;
                // Strong left-dark to right-bright ramp plus fine texture.
                let texture = ((x as f32 * 0.7).sin() * 0.01)
                    + (((x * 13 + y * 7) % 11) as f32 - 5.0) * 0.0008;
                luma.data[y as usize * w as usize + x as usize] =
                    (0.15 + 0.7 * t + texture).clamp(0.0, 1.0);
            }
        }

        let field = remove_illumination(&luma, 16.0, 1.0);
        let half = w as usize / 2;
        let h_usize = h as usize;
        let mut left_sum = 0.0_f64;
        let mut right_sum = 0.0_f64;
        for y in 0..h_usize {
            for x in 0..w as usize {
                if x < half {
                    left_sum += field.data[y * w as usize + x] as f64;
                } else {
                    right_sum += field.data[y * w as usize + x] as f64;
                }
            }
        }
        let count = (half * h_usize) as f64;
        let left_mean = left_sum / count;
        let right_mean = right_sum / count;
        assert!(
            (left_mean - right_mean).abs() < 0.005,
            "left={left_mean}, right={right_mean}"
        );

        let mean = field.data.iter().map(|&v| v as f64).sum::<f64>() / field.data.len() as f64;
        assert!(mean.abs() < 1e-6, "mean={mean}");
    }

    #[test]
    fn zero_sigma_returns_zero_field() {
        let luma = LumaImage {
            width: 4,
            height: 4,
            data: vec![0.5; 16],
        };
        let field = remove_illumination(&luma, 0.0, 1.0);
        assert!(field.data.iter().all(|&v| v.abs() < 1e-6));
    }
}
