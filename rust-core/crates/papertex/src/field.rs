//! High precision intermediate height field shared by procedural presets and
//! photo extraction.

/// Row-major floating point height field.
///
/// Values are nominally in `[-0.5, 0.5]` and the whole image is kept strictly
/// zero-mean so compositing it over any page color does not change the average
/// brightness.
#[derive(Debug, Clone, PartialEq)]
pub struct HeightField {
    pub width: u32,
    pub height: u32,
    /// Row-major storage `(y * width + x)`.
    pub data: Vec<f32>,
}

impl HeightField {
    /// Creates a zero-filled field of the given dimensions.
    pub fn new(width: u32, height: u32) -> Self {
        let len = width as usize * height as usize;
        Self {
            width,
            height,
            data: vec![0.0; len],
        }
    }

    /// Number of texels in the field.
    pub fn len(&self) -> usize {
        self.data.len()
    }

    /// Returns `true` when the field contains no texels.
    pub fn is_empty(&self) -> bool {
        self.data.is_empty()
    }

    /// Reads a texel at integer coordinates with wrapping (periodic) indexing.
    pub fn get_wrap(&self, x: i32, y: i32) -> f32 {
        if self.width == 0 || self.height == 0 {
            return 0.0;
        }
        let w = self.width as i32;
        let h = self.height as i32;
        let x = x.rem_euclid(w) as usize;
        let y = y.rem_euclid(h) as usize;
        self.data[y * self.width as usize + x]
    }

    /// Periodic sample at integer texel coordinates.
    pub fn sample_wrap(&self, x: i32, y: i32) -> f32 {
        self.get_wrap(x, y)
    }

    /// Periodic bilinear sample using normalized coordinates `u, v` where
    /// `[0, 1)` spans the full repeating texture.
    pub fn sample_bilinear(&self, u: f32, v: f32) -> f32 {
        if self.width == 0 || self.height == 0 {
            return 0.0;
        }
        let x = u * self.width as f32;
        let y = v * self.height as f32;
        let x0 = x.floor();
        let y0 = y.floor();
        let fx = x - x0;
        let fy = y - y0;
        let xi = x0 as i32;
        let yi = y0 as i32;

        let v00 = self.get_wrap(xi, yi);
        let v10 = self.get_wrap(xi + 1, yi);
        let v01 = self.get_wrap(xi, yi + 1);
        let v11 = self.get_wrap(xi + 1, yi + 1);

        let top = v00 + (v10 - v00) * fx;
        let bottom = v01 + (v11 - v01) * fx;
        top + (bottom - top) * fy
    }

    /// Subtracts the global mean without changing the contrast.
    pub fn recenter_zero_mean(&mut self) {
        if self.data.is_empty() {
            return;
        }
        let mean = self.data.iter().map(|&v| v as f64).sum::<f64>() / self.data.len() as f64;
        let mean = mean as f32;
        for v in &mut self.data {
            *v -= mean;
        }
    }

    /// Strictly zero-mean normalization.
    ///
    /// The field is centered at `0.0` and scaled so its peak absolute value is
    /// `0.5 * clamp(|amplitude|, 0, 1)`, guaranteeing values stay within
    /// `[-0.5, 0.5]`.
    pub fn normalize_zero_mean(&mut self, amplitude: f32) {
        if self.data.is_empty() {
            return;
        }
        let amplitude = if amplitude.is_finite() {
            amplitude.abs().min(1.0)
        } else {
            0.0
        };

        self.recenter_zero_mean();
        if amplitude == 0.0 {
            self.data.fill(0.0);
            return;
        }

        let max_abs = self
            .data
            .iter()
            .fold(0.0_f32, |acc, &v| acc.max(v.abs()));
        if max_abs <= f32::EPSILON {
            self.data.fill(0.0);
            return;
        }

        let scale = (0.5 * amplitude) / max_abs;
        for v in &mut self.data {
            *v = (*v * scale).clamp(-0.5, 0.5);
        }
        // Scaling preserves a zero mean up to floating point rounding; remove
        // any residual drift so the invariant holds to < 1e-6.
        self.recenter_zero_mean();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalize_zero_mean_removes_mean() {
        let mut field = HeightField::new(64, 64);
        for (i, v) in field.data.iter_mut().enumerate() {
            *v = 10.0 + (i as f32 % 17.0) * 0.7;
        }
        field.normalize_zero_mean(1.0);
        let mean = field.data.iter().map(|&v| v as f64).sum::<f64>() / field.data.len() as f64;
        assert!(mean.abs() < 1e-6, "mean was {mean}");
        assert!(field.data.iter().all(|&v| (-0.5..=0.5).contains(&v)));
    }

    #[test]
    fn normalize_amplitude_limits_peak() {
        let mut field = HeightField::new(16, 16);
        field.data[0] = 5.0;
        field.data[1] = -3.0;
        field.normalize_zero_mean(0.5);
        let max_abs = field.data.iter().fold(0.0_f32, |a, &v| a.max(v.abs()));
        assert!((max_abs - 0.25).abs() < 1e-5);
    }

    #[test]
    fn sample_wrap_is_periodic() {
        let mut field = HeightField::new(8, 8);
        for (i, v) in field.data.iter_mut().enumerate() {
            *v = i as f32;
        }
        assert_eq!(field.sample_wrap(0, 0), field.sample_wrap(8, 0));
        assert_eq!(field.sample_wrap(-1, 0), field.sample_wrap(7, 0));
        assert_eq!(field.sample_wrap(3, -1), field.sample_wrap(3, 7));
    }

    #[test]
    fn sample_bilinear_interpolates() {
        let mut field = HeightField::new(2, 2);
        field.data = vec![0.0, 1.0, 1.0, 0.0];
        // At texel (0, 0) exact value, and midpoint between 0 and 1 is 0.5.
        assert!((field.sample_bilinear(0.0, 0.0) - 0.0).abs() < 1e-6);
        assert!((field.sample_bilinear(0.25, 0.0) - 0.5).abs() < 1e-6);
        // Wrapping across the edge interpolates between last and first texel.
        assert!((field.sample_bilinear(0.75, 0.0) - 0.5).abs() < 1e-6);
    }
}
