//! L1 overview camera controller.
//!
//! The camera looks down at the library with a fixed tilt (north-up), supports
//! damped inertial single-finger panning, two-finger pinch zooming clamped to
//! safe viewing distances, and a one-tap reset back to the north overview.

use glam::{Mat4, Vec2, Vec3};

use crate::aabb::Aabb;
use crate::topology::{LIBRARY_MAX, LIBRARY_MIN};

/// Fixed downward elevation angle above the XZ ground plane.
pub const DEFAULT_PITCH_DEGREES: f32 = 58.0;
/// Vertical field of view used by the perspective projection.
pub const VERTICAL_FOV_DEGREES: f32 = 45.0;
pub const NEAR_PLANE: f32 = 0.5;
pub const FAR_PLANE: f32 = 320.0;

pub const MIN_VIEW_DISTANCE: f32 = 12.0;
pub const MAX_VIEW_DISTANCE: f32 = 260.0;
pub const DEFAULT_VIEW_DISTANCE: f32 = 56.0;
/// Fraction of the viewport occupied by the hall when fit to overview.
pub const OVERVIEW_FILL_FRACTION: f32 = 0.94;

/// Focus point stays this far inside the hall bounds.
pub const FOCUS_MARGIN: f32 = 2.0;

/// Exponential velocity decay rate (per second).
pub const INERTIA_DAMPING: f32 = 4.5;
/// Below this speed inertia is snapped to zero.
pub const MIN_INERTIA_SPEED: f32 = 0.05;
/// Maximum fling speed in world units per second.
pub const MAX_DRAG_SPEED: f32 = 120.0;

/// Camera controller tuned for the L1 top-down library overview.
#[derive(Debug, Clone)]
pub struct L1Camera {
    focus: Vec2,
    distance: f32,
    pitch_radians: f32,
    velocity: Vec2,
    /// True while a finger/pointer is actively dragging the map.
    ///
    /// Inertia is sampled from drag motion and only integrated after release,
    /// so the map stays locked to the finger while it is down.
    dragging: bool,
    default_focus: Vec2,
    focus_min: Vec2,
    focus_max: Vec2,
}

impl Default for L1Camera {
    fn default() -> Self {
        Self::for_library()
    }
}

impl L1Camera {
    /// Creates a camera whose focus is allowed to pan inside `hall_bounds`.
    pub fn new(hall_bounds: Aabb) -> Self {
        let inset = FOCUS_MARGIN;
        let min_x = hall_bounds.min.x + inset;
        let max_x = hall_bounds.max.x - inset;
        let min_z = hall_bounds.min.z + inset;
        let max_z = hall_bounds.max.z - inset;
        let (focus_min, focus_max) = if min_x <= max_x && min_z <= max_z {
            (Vec2::new(min_x, min_z), Vec2::new(max_x, max_z))
        } else {
            let center = Vec2::new(
                (hall_bounds.min.x + hall_bounds.max.x) * 0.5,
                (hall_bounds.min.z + hall_bounds.max.z) * 0.5,
            );
            (center, center)
        };
        let default_focus = Vec2::new(
            (hall_bounds.min.x + hall_bounds.max.x) * 0.5,
            (hall_bounds.min.z + hall_bounds.max.z) * 0.5,
        )
        .clamp(focus_min, focus_max);

        let mut camera = Self {
            focus: default_focus,
            distance: DEFAULT_VIEW_DISTANCE,
            pitch_radians: DEFAULT_PITCH_DEGREES.to_radians(),
            velocity: Vec2::ZERO,
            dragging: false,
            default_focus,
            focus_min,
            focus_max,
        };
        camera.focus = camera.clamp_focus(camera.focus);
        camera
    }

    /// Camera configured for the canonical library hall bounds.
    pub fn for_library() -> Self {
        Self::new(Aabb::new(LIBRARY_MIN, LIBRARY_MAX))
    }

    /// Fits the entire hall inside the viewport for the current aspect ratio,
    /// choosing the closest distance that keeps all four floor corners visible
    /// both horizontally and vertically, then recentres the focus.
    pub fn fit_overview(&mut self, hall_bounds: &Aabb, aspect: f32) {
        if !aspect.is_finite() || aspect <= 0.01 {
            return;
        }
        let aspect = aspect.clamp(0.1, 10.0);
        let fill = OVERVIEW_FILL_FRACTION.clamp(0.5, 1.0);
        let center = Vec2::new(
            (hall_bounds.min.x + hall_bounds.max.x) * 0.5,
            (hall_bounds.min.z + hall_bounds.max.z) * 0.5,
        )
        .clamp(self.focus_min, self.focus_max);
        let half_width = hall_bounds.size().x * 0.5 / fill;
        let half_depth = hall_bounds.size().z * 0.5 / fill;
        let half_fov = (VERTICAL_FOV_DEGREES * 0.5).to_radians();
        let tan_half_v = half_fov.tan();
        let sin_pitch = self.pitch_radians.sin();
        let cos_pitch = self.pitch_radians.cos();
        // South corners are closer to the camera than the focus plane, so they
        // need extra distance to stay inside the horizontal frustum.
        let near_south = (hall_bounds.max.z - center.y).max(0.0);
        let distance_width =
            half_width / (tan_half_v * aspect) + near_south * cos_pitch;
        let south_span =
            (cos_pitch - sin_pitch / (self.pitch_radians + half_fov).tan()).max(0.05);
        let north_span =
            (sin_pitch / (self.pitch_radians - half_fov).tan() - cos_pitch).max(0.05);
        let distance_depth = half_depth / south_span.min(north_span);

        self.focus = center;
        self.distance =
            distance_width.max(distance_depth).clamp(MIN_VIEW_DISTANCE, MAX_VIEW_DISTANCE);
        self.velocity = Vec2::ZERO;
    }

    pub fn focus_xz(&self) -> Vec2 {
        self.focus
    }

    pub fn focus_point(&self) -> Vec3 {
        Vec3::new(self.focus.x, 0.0, self.focus.y)
    }

    /// Allowed focus region on the ground plane.
    pub fn focus_bounds(&self) -> Aabb {
        Aabb::new(
            Vec3::new(self.focus_min.x, 0.0, self.focus_min.y),
            Vec3::new(self.focus_max.x, 0.0, self.focus_max.y),
        )
    }

    pub fn distance(&self) -> f32 {
        self.distance
    }

    pub fn pitch_radians(&self) -> f32 {
        self.pitch_radians
    }

    /// Current pan inertia velocity in world units per second (X, Z).
    pub fn velocity(&self) -> Vec2 {
        self.velocity
    }

    /// Eye position derived from the fixed tilt and current viewing distance.
    pub fn eye_position(&self) -> Vec3 {
        let target = self.focus_point();
        let elevation = self.pitch_radians.sin();
        let horizontal = self.pitch_radians.cos();
        target + Vec3::new(0.0, self.distance * elevation, self.distance * horizontal)
    }

    pub fn view_matrix(&self) -> Mat4 {
        Mat4::look_at_rh(self.eye_position(), self.focus_point(), Vec3::Y)
    }

    pub fn projection_matrix(&self, aspect: f32) -> Mat4 {
        let aspect = if aspect.is_finite() && aspect > 0.01 {
            aspect
        } else {
            1.0
        };
        Mat4::perspective_rh(
            VERTICAL_FOV_DEGREES.to_radians(),
            aspect,
            NEAR_PLANE,
            FAR_PLANE,
        )
    }

    pub fn view_projection(&self, aspect: f32) -> Mat4 {
        self.projection_matrix(aspect) * self.view_matrix()
    }

    /// Projects a viewport pixel onto the ground plane (`y = 0`) and returns
    /// its world-space X/Z coordinates. Returns `None` for invalid inputs or a
    /// ray that does not point down at the floor.
    pub fn ground_point_at(
        &self,
        screen_x: f32,
        screen_y: f32,
        viewport_width: f32,
        viewport_height: f32,
    ) -> Option<Vec2> {
        if !screen_x.is_finite()
            || !screen_y.is_finite()
            || !viewport_width.is_finite()
            || !viewport_height.is_finite()
            || viewport_width <= 0.0
            || viewport_height <= 0.0
        {
            return None;
        }
        let inverse = self.view_projection(viewport_width / viewport_height).inverse();
        if !inverse
            .to_cols_array()
            .iter()
            .all(|value| value.is_finite())
        {
            return None;
        }
        let ndc_x = (screen_x / viewport_width) * 2.0 - 1.0;
        let ndc_y = 1.0 - (screen_y / viewport_height) * 2.0;
        let near = inverse.project_point3(Vec3::new(ndc_x, ndc_y, 0.0));
        let far = inverse.project_point3(Vec3::new(ndc_x, ndc_y, 1.0));
        let direction = far - near;
        if !near.is_finite()
            || !direction.is_finite()
            || direction.length_squared() <= 1.0e-12
            || direction.y >= -1.0e-6
        {
            return None;
        }
        let t = -near.y / direction.y;
        if !t.is_finite() || t <= 0.0 {
            return None;
        }
        let hit = near + direction * t;
        if hit.is_finite() {
            Some(Vec2::new(hit.x, hit.z))
        } else {
            None
        }
    }

    fn clamp_focus(&self, focus: Vec2) -> Vec2 {
        let x = focus.x.clamp(self.focus_min.x, self.focus_max.x);
        let z = focus.y.clamp(self.focus_min.y, self.focus_max.y);
        Vec2::new(x, z)
    }

    /// Applies an immediate pan (focus delta in world X/Z) without touching
    /// the inertia velocity. Used while a drag is active so the map follows
    /// the pointer exactly.
    pub fn pan_world_immediate(&mut self, delta_x: f32, delta_z: f32) {
        if !delta_x.is_finite() || !delta_z.is_finite() {
            return;
        }
        let desired = self.focus + Vec2::new(delta_x, delta_z);
        self.focus = self.clamp_focus(desired);
    }

    /// Replaces the inertia velocity, clamped to the maximum fling speed.
    pub fn set_velocity(&mut self, velocity: Vec2) {
        if !velocity.is_finite() {
            self.velocity = Vec2::ZERO;
            return;
        }
        let speed = velocity.length();
        self.velocity = if speed > MAX_DRAG_SPEED {
            velocity * (MAX_DRAG_SPEED / speed)
        } else {
            velocity
        };
    }

    /// Marks the start of a drag gesture: stops any previous inertia and
    /// suppresses inertia integration until [`L1Camera::end_drag`].
    pub fn begin_drag(&mut self) {
        self.velocity = Vec2::ZERO;
        self.dragging = true;
    }

    /// Ends a drag gesture, keeping the sampled velocity so inertia continues
    /// naturally after release.
    pub fn end_drag(&mut self) {
        self.dragging = false;
    }

    /// Cancels a drag gesture (multi-touch switch, cancel, mode change) without
    /// launching inertial movement.
    pub fn cancel_drag(&mut self) {
        self.dragging = false;
        self.velocity = Vec2::ZERO;
    }

    pub fn is_dragging(&self) -> bool {
        self.dragging
    }

    /// Applies an immediate pan (focus delta in world X/Z) and updates the
    /// inertia velocity using the frame's duration.
    pub fn pan_world_delta(&mut self, delta_x: f32, delta_z: f32, dt_seconds: f32) {
        if !delta_x.is_finite() || !delta_z.is_finite() {
            return;
        }
        self.pan_world_immediate(delta_x, delta_z);
        let dt = if dt_seconds.is_finite() && dt_seconds > 0.0 {
            dt_seconds.clamp(1.0 / 240.0, 0.25)
        } else {
            1.0 / 60.0
        };
        let mut velocity = Vec2::new(delta_x, delta_z) / dt;
        let speed = velocity.length();
        if !speed.is_finite() {
            velocity = Vec2::ZERO;
        }
        self.set_velocity(velocity);
    }

    /// Converts a single-finger pixel drag into a focus delta. Dragging right
    /// moves the map right (camera focus moves west), dragging down moves the
    /// map down (camera focus moves north).
    pub fn pan_screen_delta(
        &mut self,
        dx_pixels: f32,
        dy_pixels: f32,
        viewport_height: f32,
        dt_seconds: f32,
    ) {
        if !dx_pixels.is_finite() || !dy_pixels.is_finite() {
            return;
        }
        let world_per_pixel = self.world_units_per_pixel(viewport_height);
        if !world_per_pixel.is_finite() || world_per_pixel <= 0.0 {
            return;
        }
        let sin_pitch = self.pitch_radians.sin().max(0.1);
        let delta_x = -dx_pixels * world_per_pixel;
        let delta_z = -dy_pixels * world_per_pixel / sin_pitch;
        self.pan_world_delta(delta_x, delta_z, dt_seconds);
    }

    /// Approximate world distances covered by one screen pixel at the current
    /// zoom distance for the given viewport height in pixels.
    pub fn world_units_per_pixel(&self, viewport_height: f32) -> f32 {
        if !viewport_height.is_finite() || viewport_height <= 0.0 {
            return 0.0;
        }
        let half_fov = (VERTICAL_FOV_DEGREES * 0.5).to_radians();
        (2.0 * self.distance * half_fov.tan()) / viewport_height
    }

    /// Clears any residual pan velocity (e.g. when a new touch starts).
    pub fn stop_inertia(&mut self) {
        self.velocity = Vec2::ZERO;
    }

    /// Advances damped inertial panning by `dt_seconds`.
    pub fn update(&mut self, dt_seconds: f32) {
        // While the pointer is down the map is driven directly by drag deltas
        // and must not also integrate the sampled fling velocity.
        if self.dragging {
            return;
        }
        if !dt_seconds.is_finite() || dt_seconds <= 0.0 {
            return;
        }
        let dt = dt_seconds.min(0.1);
        if self.velocity.length_squared() <= MIN_INERTIA_SPEED * MIN_INERTIA_SPEED {
            self.velocity = Vec2::ZERO;
            return;
        }

        let desired = self.focus + self.velocity * dt;
        let clamped = self.clamp_focus(desired);
        if (clamped.x - desired.x).abs() > f32::EPSILON {
            self.velocity.x = 0.0;
        }
        if (clamped.y - desired.y).abs() > f32::EPSILON {
            self.velocity.y = 0.0;
        }
        self.focus = clamped;

        let decay = (-INERTIA_DAMPING * dt).exp();
        self.velocity *= decay;
        if self.velocity.length_squared() <= MIN_INERTIA_SPEED * MIN_INERTIA_SPEED {
            self.velocity = Vec2::ZERO;
        }
    }

    /// Zooms around the viewport centre. `scale_factor > 1` zooms in.
    pub fn zoom_by(&mut self, scale_factor: f32) {
        if !scale_factor.is_finite() || scale_factor <= 0.0 {
            return;
        }
        self.distance = (self.distance / scale_factor).clamp(MIN_VIEW_DISTANCE, MAX_VIEW_DISTANCE);
    }

    /// Pinch zoom anchored on the screen focus point in pixels. The ground
    /// point under the pinch focus stays under the fingers while zooming.
    pub fn pinch(
        &mut self,
        scale_factor: f32,
        focus_x: f32,
        focus_y: f32,
        viewport_width: f32,
        viewport_height: f32,
    ) {
        if !scale_factor.is_finite()
            || scale_factor <= 0.0
            || !focus_x.is_finite()
            || !focus_y.is_finite()
            || !viewport_width.is_finite()
            || !viewport_height.is_finite()
            || viewport_width <= 0.0
            || viewport_height <= 0.0
        {
            return;
        }

        let old_distance = self.distance;
        let new_distance =
            (old_distance / scale_factor).clamp(MIN_VIEW_DISTANCE, MAX_VIEW_DISTANCE);
        if (new_distance - old_distance).abs() <= f32::EPSILON {
            return;
        }

        let world_per_pixel = self.world_units_per_pixel(viewport_height);
        let sin_pitch = self.pitch_radians.sin().max(0.1);
        let offset_x = (focus_x - viewport_width * 0.5) * world_per_pixel;
        let offset_z = (focus_y - viewport_height * 0.5) * world_per_pixel / sin_pitch;
        let offset = Vec2::new(offset_x, offset_z);
        let focus_shift = offset * (1.0 - new_distance / old_distance);

        self.distance = new_distance;
        self.focus = self.clamp_focus(self.focus + focus_shift);
        self.velocity = Vec2::ZERO;
    }

    /// Resets to the north-up overview at default distance and zero inertia.
    pub fn reset_north(&mut self) {
        self.focus = self.default_focus;
        self.distance = DEFAULT_VIEW_DISTANCE;
        self.velocity = Vec2::ZERO;
        self.dragging = false;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::topology::LibraryTopology;

    fn assert_focus_legal(camera: &L1Camera, hall: &Aabb) {
        let focus = camera.focus_point();
        assert!(camera.focus_bounds().contains_point(focus), "focus outside pan bounds: {focus:?}");
        assert!(hall.contains_point(focus), "focus outside hall bounds: {focus:?}");
    }

    #[test]
    fn default_camera_has_fixed_tilt_and_north_up_eye() {
        let hall = LibraryTopology::generate_l1().bounds;
        let camera = L1Camera::new(hall);
        assert_eq!(camera.distance(), DEFAULT_VIEW_DISTANCE);
        assert_eq!(camera.focus_xz(), Vec2::ZERO);
        assert_eq!(camera.velocity(), Vec2::ZERO);
        assert!((camera.pitch_radians().to_degrees() - DEFAULT_PITCH_DEGREES).abs() < 1e-4);

        let target = camera.focus_point();
        let offset = camera.eye_position() - target;
        assert!(offset.y > 0.0 && offset.z > 0.0);
        assert!((offset.length() - camera.distance()).abs() < 1e-4);
        assert!((offset.x).abs() < 1e-5, "north-up view should not yaw sideways");
        let horizontal = (offset.x * offset.x + offset.z * offset.z).sqrt();
        let pitch = offset.y.atan2(horizontal);
        assert!((pitch - camera.pitch_radians()).abs() < 1e-4);

        let vp = camera.view_projection(16.0 / 9.0);
        assert!(vp.is_finite());
        assert!(vp.determinant().abs() > 1e-8);
        let projected_target = vp.project_point3(target);
        assert!(projected_target.x.abs() < 1e-4);
        assert!(projected_target.y.abs() < 1e-4);
        assert!((0.0..=1.0).contains(&projected_target.z));
    }

    #[test]
    fn continuous_out_of_bounds_drags_stay_clamped_to_library() {
        let hall = LibraryTopology::generate_l1().bounds;
        let mut camera = L1Camera::new(hall);

        let directions = [
            (20_000.0_f32, 0.0_f32),
            (-20_000.0, 0.0),
            (0.0, 20_000.0),
            (0.0, -20_000.0),
            (15_000.0, 15_000.0),
            (-15_000.0, -15_000.0),
        ];
        for (dx, dy) in directions {
            for _ in 0..120 {
                camera.pan_screen_delta(dx, dy, 2200.0, 1.0 / 60.0);
                assert_focus_legal(&camera, &hall);
            }
            // Inertia must never push the viewpoint out of the legal bounds.
            for _ in 0..120 {
                camera.update(1.0 / 60.0);
                assert_focus_legal(&camera, &hall);
            }
        }

        let bounds = camera.focus_bounds();
        assert!(bounds.min.x < bounds.max.x && bounds.min.z < bounds.max.z);
        assert!(bounds.min.x >= hall.min.x && bounds.max.x <= hall.max.x);
        assert!(bounds.min.z >= hall.min.z && bounds.max.z <= hall.max.z);
    }

    #[test]
    fn extreme_zoom_is_clamped_and_pinch_anchor_stays_legal() {
        let hall = LibraryTopology::generate_l1().bounds;
        let mut camera = L1Camera::new(hall);

        camera.zoom_by(1_000_000.0);
        assert_eq!(camera.distance(), MIN_VIEW_DISTANCE);
        camera.zoom_by(0.000001);
        assert_eq!(camera.distance(), MAX_VIEW_DISTANCE);
        camera.zoom_by(f32::NAN);
        camera.zoom_by(0.0);
        camera.zoom_by(-5.0);
        assert_eq!(camera.distance(), MAX_VIEW_DISTANCE);

        camera.reset_north();
        for _ in 0..120 {
            camera.pinch(50.0, 10.0, 10.0, 1080.0, 2340.0);
            assert!((MIN_VIEW_DISTANCE..=MAX_VIEW_DISTANCE).contains(&camera.distance()));
            assert_focus_legal(&camera, &hall);
        }
        for _ in 0..120 {
            camera.pinch(0.02, 1070.0, 2330.0, 1080.0, 2340.0);
            assert!((MIN_VIEW_DISTANCE..=MAX_VIEW_DISTANCE).contains(&camera.distance()));
            assert_focus_legal(&camera, &hall);
        }
        camera.pinch(0.0, 540.0, 1200.0, 1080.0, 2340.0);
        camera.pinch(f32::INFINITY, 540.0, 1200.0, 1080.0, 2340.0);
        assert!((MIN_VIEW_DISTANCE..=MAX_VIEW_DISTANCE).contains(&camera.distance()));
        assert_focus_legal(&camera, &hall);
    }

    #[test]
    fn inertial_pan_moves_then_damps_to_rest() {
        let hall = LibraryTopology::generate_l1().bounds;
        let mut camera = L1Camera::new(hall);
        camera.pan_world_delta(2.0, 1.0, 1.0 / 60.0);
        let speed_after_drag = camera.velocity().length();
        assert!(speed_after_drag > MIN_INERTIA_SPEED);
        let start = camera.focus_xz();

        camera.update(1.0 / 60.0);
        let moved = camera.focus_xz() - start;
        assert!(moved.x > 0.0 && moved.y > 0.0);
        assert!(camera.velocity().length() < speed_after_drag);

        let mut previous_speed = camera.velocity().length();
        let mut stopped = false;
        for _ in 0..600 {
            camera.update(1.0 / 60.0);
            let speed = camera.velocity().length();
            assert!(speed <= previous_speed + 1e-5);
            previous_speed = speed;
            assert_focus_legal(&camera, &hall);
            if speed == 0.0 {
                stopped = true;
                break;
            }
        }
        assert!(stopped, "inertia should decay to zero");
        let rest_position = camera.focus_xz();
        camera.update(1.0);
        assert_eq!(camera.focus_xz(), rest_position);
    }

    #[test]
    fn reset_north_restores_default_view_and_clears_inertia() {
        let hall = LibraryTopology::generate_l1().bounds;
        let mut camera = L1Camera::new(hall);
        camera.pan_world_delta(15.0, -12.0, 1.0 / 60.0);
        camera.pinch(2.0, 540.0, 1200.0, 1080.0, 2340.0);
        assert!(camera.focus_xz() != Vec2::ZERO || camera.distance() != DEFAULT_VIEW_DISTANCE);

        camera.reset_north();
        assert_eq!(camera.focus_xz(), Vec2::ZERO);
        assert_eq!(camera.distance(), DEFAULT_VIEW_DISTANCE);
        assert_eq!(camera.velocity(), Vec2::ZERO);
        let eye = camera.eye_position();
        assert!((eye.x - camera.focus_point().x).abs() < 1e-5);
        assert!(eye.z > camera.focus_point().z);
    }

    #[test]
    fn ground_point_at_inverts_view_projection_for_portrait_and_landscape() {
        let bounds = LibraryTopology::generate_l1().bounds;
        for (width, height) in [(1080.0_f32, 2203.0_f32), (2203.0_f32, 1080.0_f32)] {
            let mut camera = L1Camera::new(bounds);
            camera.fit_overview(&bounds, width / height);
            let vp = camera.view_projection(width / height);
            for (x, y) in [
                (width * 0.5, height * 0.5),
                (width * 0.2, height * 0.3),
                (width * 0.8, height * 0.7),
            ] {
                let ground = camera
                    .ground_point_at(x, y, width, height)
                    .expect("screen point should hit the ground plane");
                let ndc = vp.project_point3(Vec3::new(ground.x, 0.0, ground.y));
                let projected_x = (ndc.x * 0.5 + 0.5) * width;
                let projected_y = (1.0 - (ndc.y * 0.5 + 0.5)) * height;
                assert!(
                    (projected_x - x).abs() < 0.05 && (projected_y - y).abs() < 0.05,
                    "roundtrip mismatch at ({x}, {y}) -> {ground:?} -> ({projected_x}, {projected_y})"
                );
            }
            assert!(camera.ground_point_at(0.0, 0.0, 0.0, height).is_none());
            assert!(camera.ground_point_at(f32::NAN, 0.0, width, height).is_none());
        }
    }

    #[test]
    fn anchored_drag_keeps_ground_point_under_finger_and_ignores_inertia_while_held() {
        let bounds = LibraryTopology::generate_l1().bounds;
        let mut camera = L1Camera::new(bounds);
        let (width, height) = (1080.0_f32, 2203.0_f32);
        camera.fit_overview(&bounds, width / height);
        camera.begin_drag();

        let mut pointer = Vec2::new(420.0, 1000.0);
        for step in 0..24 {
            let from = pointer;
            let to = Vec2::new(from.x + 7.0, from.y + 4.0);
            let anchored = camera.ground_point_at(from.x, from.y, width, height).unwrap();
            let under_target = camera.ground_point_at(to.x, to.y, width, height).unwrap();
            let delta = anchored - under_target;
            camera.pan_world_immediate(delta.x, delta.y);

            let after = camera.ground_point_at(to.x, to.y, width, height).unwrap();
            assert!(
                (after - anchored).length() < 1.0e-2,
                "step {step}: ground point drifted by {:?}",
                after - anchored
            );
            let held = camera.focus_xz();
            camera.update(1.0 / 60.0);
            assert_eq!(
                camera.focus_xz(),
                held,
                "inertia must not move the map while the finger is down"
            );
            pointer = to;
        }
    }

    #[test]
    fn drag_inertia_only_starts_after_release_and_cancel_drops_it() {
        let bounds = LibraryTopology::generate_l1().bounds;
        let mut camera = L1Camera::new(bounds);
        camera.begin_drag();
        camera.pan_world_immediate(-3.0, 0.0);
        camera.set_velocity(Vec2::new(-30.0, 0.0));
        let held = camera.focus_xz();
        camera.update(1.0 / 60.0);
        assert_eq!(camera.focus_xz(), held);

        camera.end_drag();
        camera.update(1.0 / 60.0);
        let released = camera.focus_xz();
        assert!(released.x < held.x);

        camera.begin_drag();
        camera.set_velocity(Vec2::new(-30.0, 0.0));
        camera.cancel_drag();
        let cancelled = camera.focus_xz();
        for _ in 0..30 {
            camera.update(1.0 / 60.0);
        }
        assert_eq!(camera.focus_xz(), cancelled);
    }

    #[test]
    fn fit_overview_frames_entire_library_in_portrait_and_landscape() {
        let bounds = LibraryTopology::generate_l1().bounds;
        for (width, height) in [(1080.0_f32, 2203.0_f32), (2203.0_f32, 1080.0_f32)] {
            let mut camera = L1Camera::new(bounds);
            camera.fit_overview(&bounds, width / height);
            assert!((MIN_VIEW_DISTANCE..=MAX_VIEW_DISTANCE).contains(&camera.distance()));
            assert!(camera.distance() < FAR_PLANE - 20.0);
            assert_eq!(camera.focus_xz(), Vec2::ZERO);
            assert_eq!(camera.velocity(), Vec2::ZERO);

            let vp = camera.view_projection(width / height);
            for x in [bounds.min.x, bounds.max.x] {
                for z in [bounds.min.z, bounds.max.z] {
                    let corner = Vec3::new(x, 0.0, z);
                    let ndc = vp.project_point3(corner);
                    assert!(
                        ndc.x.abs() <= 1.0 && ndc.y.abs() <= 1.0,
                        "corner {corner:?} clipped for {width}x{height}: {ndc:?}"
                    );
                    assert!(
                        (0.0..=1.0).contains(&ndc.z),
                        "corner depth outside clip range: {ndc:?}"
                    );
                }
            }
        }

        let mut camera = L1Camera::new(bounds);
        camera.fit_overview(&bounds, 0.0);
        assert_eq!(camera.distance(), DEFAULT_VIEW_DISTANCE);
    }
}
