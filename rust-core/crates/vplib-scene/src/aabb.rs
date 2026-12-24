//! Axis-aligned bounding box and ray intersection primitives used by the
//! scene topology and picking logic.

use glam::Vec3;

/// Ray with an origin and direction. `direction` does not need to be
/// normalized; the returned `t` is always in `origin + direction * t` units.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Ray {
    pub origin: Vec3,
    pub direction: Vec3,
}

impl Ray {
    pub const fn new(origin: Vec3, direction: Vec3) -> Self {
        Self { origin, direction }
    }

    pub fn at(&self, t: f32) -> Vec3 {
        self.origin + self.direction * t
    }

    pub fn normalized(self) -> Self {
        Self {
            origin: self.origin,
            direction: self.direction.normalize_or_zero(),
        }
    }
}

/// 3D axis-aligned bounding box stored with canonical min/max corners.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Aabb {
    pub min: Vec3,
    pub max: Vec3,
}

impl Aabb {
    /// Builds a box, normalizing swapped corners.
    pub fn new(min: Vec3, max: Vec3) -> Self {
        Self {
            min: min.min(max),
            max: min.max(max),
        }
    }

    pub fn from_center_half_extents(center: Vec3, half_extents: Vec3) -> Self {
        let half = half_extents.abs();
        Self {
            min: center - half,
            max: center + half,
        }
    }

    /// Box for a floor standing object centered at `(center_x, center_z)`.
    pub fn from_floor_center(
        center_x: f32,
        center_z: f32,
        width_x: f32,
        height_y: f32,
        depth_z: f32,
    ) -> Self {
        let hx = width_x.abs() * 0.5;
        let hz = depth_z.abs() * 0.5;
        Self::new(
            Vec3::new(center_x - hx, 0.0, center_z - hz),
            Vec3::new(center_x + hx, height_y.abs(), center_z + hz),
        )
    }

    pub fn center(&self) -> Vec3 {
        (self.min + self.max) * 0.5
    }

    pub fn size(&self) -> Vec3 {
        self.max - self.min
    }

    pub fn half_extents(&self) -> Vec3 {
        self.size() * 0.5
    }

    pub fn contains_point(&self, point: Vec3) -> bool {
        point.x >= self.min.x
            && point.x <= self.max.x
            && point.y >= self.min.y
            && point.y <= self.max.y
            && point.z >= self.min.z
            && point.z <= self.max.z
    }

    /// Strict overlap test: touching faces/edges are considered separate.
    pub fn overlaps(&self, other: &Aabb) -> bool {
        self.min.x < other.max.x
            && self.max.x > other.min.x
            && self.min.y < other.max.y
            && self.max.y > other.min.y
            && self.min.z < other.max.z
            && self.max.z > other.min.z
    }

    pub fn contains_aabb(&self, other: &Aabb) -> bool {
        self.min.x <= other.min.x
            && self.min.y <= other.min.y
            && self.min.z <= other.min.z
            && self.max.x >= other.max.x
            && self.max.y >= other.max.y
            && self.max.z >= other.max.z
    }

    /// Slab ray test returning the nearest non-negative hit parameter `t`,
    /// or `None` if the ray misses. A ray starting inside returns `Some(0.0)`.
    pub fn ray_intersection(&self, ray: &Ray) -> Option<f32> {
        let direction_len_sq = ray.direction.length_squared();
        if direction_len_sq <= f32::EPSILON * f32::EPSILON || !direction_len_sq.is_finite() {
            return self.contains_point(ray.origin).then_some(0.0);
        }

        let mut t_min = 0.0_f32;
        let mut t_max = f32::INFINITY;
        let origin = ray.origin.to_array();
        let direction = ray.direction.to_array();
        let min = self.min.to_array();
        let max = self.max.to_array();

        for axis in 0..3 {
            let d = direction[axis];
            if d.abs() <= f32::EPSILON {
                if origin[axis] < min[axis] || origin[axis] > max[axis] {
                    return None;
                }
                continue;
            }

            let inv = 1.0 / d;
            let mut t1 = (min[axis] - origin[axis]) * inv;
            let mut t2 = (max[axis] - origin[axis]) * inv;
            if t1 > t2 {
                std::mem::swap(&mut t1, &mut t2);
            }
            t_min = t_min.max(t1);
            t_max = t_max.min(t2);
            if t_min > t_max {
                return None;
            }
        }

        Some(t_min)
    }

    /// Convenience wrapper returning whether the ray hits this box.
    pub fn intersects_ray(&self, ray: &Ray) -> bool {
        self.ray_intersection(ray).is_some()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn aabb_normalizes_corners_and_reports_bounds() {
        let boxed = Aabb::new(Vec3::new(2.0, 3.0, 4.0), Vec3::new(-1.0, -2.0, 0.0));
        assert_eq!(boxed.min, Vec3::new(-1.0, -2.0, 0.0));
        assert_eq!(boxed.max, Vec3::new(2.0, 3.0, 4.0));
        assert_eq!(boxed.center(), Vec3::new(0.5, 0.5, 2.0));
        assert_eq!(boxed.size(), Vec3::new(3.0, 5.0, 4.0));
    }

    #[test]
    fn contains_point_and_strict_overlap() {
        let a = Aabb::new(Vec3::ZERO, Vec3::splat(2.0));
        let b = Aabb::new(Vec3::new(1.0, 1.0, 1.0), Vec3::new(3.0, 3.0, 3.0));
        let touching = Aabb::new(Vec3::new(2.0, 0.0, 0.0), Vec3::new(4.0, 2.0, 2.0));
        let far = Aabb::new(Vec3::new(5.0, 5.0, 5.0), Vec3::new(6.0, 6.0, 6.0));

        assert!(a.overlaps(&b));
        assert!(b.overlaps(&a));
        assert!(!a.overlaps(&touching));
        assert!(!a.overlaps(&far));
        assert!(a.contains_aabb(&Aabb::new(Vec3::ZERO, Vec3::splat(1.0))));
        assert!(!a.contains_aabb(&b));
        assert!(a.contains_point(Vec3::splat(2.0)));
        assert!(a.contains_point(Vec3::ZERO));
        assert!(!a.contains_point(Vec3::new(2.1, 0.0, 0.0)));
        assert!(!a.contains_point(Vec3::new(-0.1, 0.0, 0.0)));
    }

    #[test]
    fn ray_hits_axis_aligned_faces_at_exact_distances() {
        let unit = Aabb::new(Vec3::splat(-1.0), Vec3::splat(1.0));

        let from_left = Ray::new(Vec3::new(-5.0, 0.0, 0.0), Vec3::X);
        assert_eq!(unit.ray_intersection(&from_left), Some(4.0));

        let from_above = Ray::new(Vec3::new(0.0, 5.0, 0.0), -Vec3::Y);
        assert_eq!(unit.ray_intersection(&from_above), Some(4.0));

        let from_front = Ray::new(Vec3::new(0.0, 0.0, 6.0), -Vec3::Z);
        assert_eq!(unit.ray_intersection(&from_front), Some(5.0));

        let inside = Ray::new(Vec3::ZERO, Vec3::X);
        assert_eq!(unit.ray_intersection(&inside), Some(0.0));
    }

    #[test]
    fn ray_misses_when_parallel_behind_or_outside() {
        let unit = Aabb::new(Vec3::splat(-1.0), Vec3::splat(1.0));

        let above_parallel = Ray::new(Vec3::new(-5.0, 1.5, 0.0), Vec3::X);
        assert_eq!(unit.ray_intersection(&above_parallel), None);

        let pointing_away = Ray::new(Vec3::new(-5.0, 0.0, 0.0), -Vec3::X);
        assert_eq!(unit.ray_intersection(&pointing_away), None);

        let outside_parallel = Ray::new(Vec3::new(-5.0, 0.5, 1.5), Vec3::X);
        assert_eq!(unit.ray_intersection(&outside_parallel), None);

        let degenerate_inside = Ray::new(Vec3::ZERO, Vec3::ZERO);
        assert_eq!(unit.ray_intersection(&degenerate_inside), Some(0.0));
        let degenerate_outside = Ray::new(Vec3::splat(3.0), Vec3::ZERO);
        assert_eq!(unit.ray_intersection(&degenerate_outside), None);
    }

    #[test]
    fn diagonal_ray_parameter_matches_normalized_distance() {
        let target = Aabb::new(Vec3::splat(-1.0), Vec3::splat(1.0));
        let ray = Ray::new(Vec3::new(-4.0, 0.5, 0.0), Vec3::new(1.0, 0.0, 0.1)).normalized();
        let parameter = target
            .ray_intersection(&ray)
            .expect("diagonal ray should hit");
        let expected = 3.0 * (1.0_f32 + 0.1_f32 * 0.1_f32).sqrt();
        assert!(
            (parameter - expected).abs() < 1e-4,
            "parameter = {parameter}, expected = {expected}"
        );
        let hit_point = ray.at(parameter);
        assert!((hit_point.x + 1.0).abs() < 1e-4);
        assert!((hit_point.y - 0.5).abs() < 1e-4);
        assert!((hit_point.z - 0.3).abs() < 1e-4);
        assert!(target.intersects_ray(&ray));
    }
}
