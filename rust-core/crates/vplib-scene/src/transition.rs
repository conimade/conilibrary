//! Unified L1 ↔ L2 ↔ L3 scene transition state machine.
//!
//! The state machine owns the logical scene state, the active camera pose and
//! the forward/reverse book animations. Geometry/rendering code consumes the
//! camera pose and progress values without duplicating transition rules.
//!
//! Forward chain:
//! `OverviewL1 -> FlyingToShelf -> ShelfViewL2 -> BookPulledOut -> OpeningBook -> ReadingL3`
//!
//! Reverse chain:
//! `ReadingL3 -> OpeningBook(reverse) -> BookPulledOut(reshelve) -> ShelfViewL2`

use std::fmt;

use glam::{Mat4, Vec2, Vec3};

use crate::l1_camera::{L1Camera, FAR_PLANE, NEAR_PLANE, VERTICAL_FOV_DEGREES};
use crate::topology::{LibraryTopology, ShelfGroup, Zone};

/// Duration of the cinematic L1 -> L2 camera flight.
pub const FLY_TO_SHELF_DURATION: f32 = 0.85;
/// Duration of the L2 -> L1 return flight.
pub const RETURN_TO_OVERVIEW_DURATION: f32 = 0.75;
/// Duration of the 40% book pull animation.
pub const BOOK_PULL_DURATION: f32 = 0.25;
/// Duration of the spine-to-open-book transition.
pub const OPEN_BOOK_DURATION: f32 = 0.55;

/// Fraction of the L2 viewport occupied by the shelf front.
pub const L2_FILL_FRACTION: f32 = 0.82;
/// Eye height of the frontal L2 shelf camera.
pub const L2_CAMERA_EYE_HEIGHT: f32 = 1.55;
/// Look-at height of the frontal L2 shelf camera.
pub const L2_CAMERA_TARGET_HEIGHT: f32 = 1.10;
/// How far the L3 reading camera dollies towards the shelf from L2.
pub const READING_DOLLY_FRACTION: f32 = 0.18;

const BEZIER_EASE_X1: f32 = 0.22;
const BEZIER_EASE_Y1: f32 = 0.61;
const BEZIER_EASE_X2: f32 = 0.36;
const BEZIER_EASE_Y2: f32 = 1.0;

/// Logical scene states in the unified L1/L2/L3 experience.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SceneState {
    OverviewL1,
    FlyingToShelf,
    ShelfViewL2,
    BookPulledOut,
    OpeningBook,
    ReadingL3,
}

impl SceneState {
    pub const ALL: [SceneState; 6] = [
        SceneState::OverviewL1,
        SceneState::FlyingToShelf,
        SceneState::ShelfViewL2,
        SceneState::BookPulledOut,
        SceneState::OpeningBook,
        SceneState::ReadingL3,
    ];

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::OverviewL1 => "OverviewL1",
            Self::FlyingToShelf => "FlyingToShelf",
            Self::ShelfViewL2 => "ShelfViewL2",
            Self::BookPulledOut => "BookPulledOut",
            Self::OpeningBook => "OpeningBook",
            Self::ReadingL3 => "ReadingL3",
        }
    }
}

impl fmt::Display for SceneState {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Direction of the current animated transition.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TransitionDirection {
    Forward,
    Reverse,
}

/// Errors returned when a transition request is illegal for the current state.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TransitionError {
    InvalidState {
        state: SceneState,
        action: &'static str,
    },
    UnknownShelf(u64),
}

impl fmt::Display for TransitionError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidState { state, action } => {
                write!(f, "cannot {action} while in {state}")
            }
            Self::UnknownShelf(id) => write!(f, "unknown shelf id {id}"),
        }
    }
}

impl std::error::Error for TransitionError {}

/// Camera pose shared by the L1, L2 and L3 scene renderers.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CameraPose {
    pub eye: Vec3,
    pub target: Vec3,
    pub up: Vec3,
    pub fov_y_degrees: f32,
}

impl CameraPose {
    pub fn new(eye: Vec3, target: Vec3, up: Vec3, fov_y_degrees: f32) -> Self {
        Self {
            eye,
            target,
            up,
            fov_y_degrees,
        }
    }

    /// Captures the current overview camera as a transition endpoint.
    pub fn from_l1_camera(camera: &L1Camera) -> Self {
        Self {
            eye: camera.eye_position(),
            target: camera.focus_point(),
            up: Vec3::Y,
            fov_y_degrees: VERTICAL_FOV_DEGREES,
        }
    }

    pub fn is_finite(&self) -> bool {
        self.eye.is_finite()
            && self.target.is_finite()
            && self.up.is_finite()
            && self.fov_y_degrees.is_finite()
            && self.fov_y_degrees > 1.0
            && self.fov_y_degrees < 170.0
            && self.eye.distance_squared(self.target) > 1.0e-8
            && self.up.length_squared() > 1.0e-8
    }

    /// Smooth pose interpolation with exact endpoints at `t <= 0`/`t >= 1`.
    pub fn interpolate(start: Self, end: Self, t: f32) -> Self {
        if !t.is_finite() || t <= 0.0 {
            return start;
        }
        if t >= 1.0 {
            return end;
        }
        let eased = cubic_bezier_ease(t);
        let up = start.up.lerp(end.up, eased);
        Self {
            eye: start.eye.lerp(end.eye, eased),
            target: start.target.lerp(end.target, eased),
            up: if up.length_squared() > 1.0e-8 {
                up.normalize()
            } else {
                end.up
            },
            fov_y_degrees: start.fov_y_degrees
                + (end.fov_y_degrees - start.fov_y_degrees) * eased,
        }
    }

    pub fn view_matrix(&self) -> Mat4 {
        let up = if self.up.length_squared() > 1.0e-8 {
            self.up.normalize()
        } else {
            Vec3::Y
        };
        Mat4::look_at_rh(self.eye, self.target, up)
    }

    pub fn projection_matrix(&self, aspect: f32) -> Mat4 {
        let aspect = if aspect.is_finite() && aspect > 0.01 {
            aspect
        } else {
            1.0
        };
        Mat4::perspective_rh(
            self.fov_y_degrees.to_radians(),
            aspect,
            NEAR_PLANE,
            FAR_PLANE,
        )
    }

    pub fn view_projection(&self, aspect: f32) -> Mat4 {
        self.projection_matrix(aspect) * self.view_matrix()
    }
}

/// Unit direction pointing out of a shelf's front face into the room.
pub fn shelf_front_direction(zone: Zone) -> Vec3 {
    match zone {
        Zone::A => Vec3::X,
        Zone::B | Zone::C | Zone::D => Vec3::Z,
        Zone::E => -Vec3::Z,
    }
}

/// Builds the frontal L2 camera pose for a shelf group at the given aspect.
pub fn shelf_view_pose(group: &ShelfGroup, viewport_aspect: f32) -> CameraPose {
    let center = group.aabb.center();
    let size = group.aabb.size();
    let front = shelf_front_direction(group.zone);
    let aspect = if viewport_aspect.is_finite() && viewport_aspect > 0.0 {
        viewport_aspect.clamp(0.25, 8.0)
    } else {
        1.0
    };
    let half_fov = (VERTICAL_FOV_DEGREES * 0.5).to_radians();
    let tan_half = half_fov.tan();
    let fill = L2_FILL_FRACTION.clamp(0.4, 1.0);
    let face_width = size.x.max(size.z);
    // Distance from the shelf center to the face nearest the camera. Curved
    // shelf arcs have deeper axis-aligned colliders than a flat box, so the
    // near face must be included when fitting the whole collider on screen.
    let near_offset = if front.x.abs() > front.z.abs() {
        size.x * 0.5
    } else {
        size.z * 0.5
    };
    let distance_height = (size.y * 0.5) / (tan_half * fill) + near_offset;
    let distance_width = (face_width * 0.5) / (tan_half * aspect * fill) + near_offset;
    let distance = distance_height.max(distance_width).clamp(4.0, 20.0);
    let target = Vec3::new(center.x, L2_CAMERA_TARGET_HEIGHT, center.z);
    let eye = Vec3::new(
        center.x + front.x * distance,
        L2_CAMERA_EYE_HEIGHT,
        center.z + front.z * distance,
    );
    CameraPose::new(eye, target, Vec3::Y, VERTICAL_FOV_DEGREES)
}

/// Builds the frontal L2 camera pose for a shelf id.
pub fn shelf_view_pose_by_id(
    topology: &LibraryTopology,
    shelf_id: u64,
    viewport_aspect: f32,
) -> Option<CameraPose> {
    topology
        .shelf_group(shelf_id)
        .map(|group| shelf_view_pose(group, viewport_aspect))
}

/// Dolly-in reading pose derived from the L2 shelf pose.
pub fn reading_pose_from_l2(l2_pose: CameraPose) -> CameraPose {
    let to_target = l2_pose.target - l2_pose.eye;
    CameraPose {
        eye: l2_pose.eye + to_target * READING_DOLLY_FRACTION,
        target: l2_pose.target,
        up: l2_pose.up,
        fov_y_degrees: l2_pose.fov_y_degrees,
    }
}

/// Cubic Bezier easing solver for the x-coordinate parameterisation.
pub fn cubic_bezier_ease(t: f32) -> f32 {
    if !t.is_finite() || t <= 0.0 {
        return 0.0;
    }
    if t >= 1.0 {
        return 1.0;
    }
    let p1 = Vec2::new(BEZIER_EASE_X1, BEZIER_EASE_Y1);
    let p2 = Vec2::new(BEZIER_EASE_X2, BEZIER_EASE_Y2);
    let x_at = |u: f32| {
        let inv = 1.0 - u;
        3.0 * inv * inv * u * p1.x + 3.0 * inv * u * u * p2.x + u * u * u
    };
    let y_at = |u: f32| {
        let inv = 1.0 - u;
        3.0 * inv * inv * u * p1.y + 3.0 * inv * u * u * p2.y + u * u * u
    };
    let dx_at = |u: f32| {
        let inv = 1.0 - u;
        3.0 * inv * inv * p1.x + 6.0 * inv * u * (p2.x - p1.x) + 3.0 * u * u * (1.0 - p2.x)
    };

    let mut u = t;
    for _ in 0..8 {
        let x = x_at(u) - t;
        if x.abs() < 1.0e-6 {
            break;
        }
        let dx = dx_at(u);
        if dx.abs() < 1.0e-6 {
            break;
        }
        u = (u - x / dx).clamp(0.0, 1.0);
    }
    if (x_at(u) - t).abs() > 1.0e-4 {
        let (mut lo, mut hi) = (0.0_f32, 1.0_f32);
        for _ in 0..24 {
            let mid = (lo + hi) * 0.5;
            if x_at(mid) < t {
                lo = mid;
            } else {
                hi = mid;
            }
        }
        u = (lo + hi) * 0.5;
    }
    y_at(u).clamp(0.0, 1.0)
}

fn cubic_bezier_point(points: [Vec3; 4], t: f32) -> Vec3 {
    let inv = 1.0 - t;
    let inv2 = inv * inv;
    let t2 = t * t;
    points[0] * (inv2 * inv)
        + points[1] * (3.0 * inv2 * t)
        + points[2] * (3.0 * inv * t2)
        + points[3] * (t2 * t)
}

fn build_flight_path(start: Vec3, end: Vec3) -> [Vec3; 4] {
    let delta = end - start;
    let lift = (delta.length() * 0.10).clamp(1.0, 12.0);
    let c1 = start.lerp(end, 0.28) + Vec3::Y * lift;
    let c2 = start.lerp(end, 0.72) + Vec3::Y * (lift * 0.35);
    [start, c1, c2, end]
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FlightGoal {
    ShelfViewL2,
    OverviewL1,
}

#[derive(Debug, Clone)]
struct CameraFlight {
    start: CameraPose,
    end: CameraPose,
    path: [Vec3; 4],
    duration: f32,
    elapsed: f32,
    goal: FlightGoal,
}

impl CameraFlight {
    fn new(start: CameraPose, end: CameraPose, duration: f32, goal: FlightGoal) -> Self {
        Self {
            start,
            end,
            path: build_flight_path(start.eye, end.eye),
            duration: duration.max(1.0e-3),
            elapsed: 0.0,
            goal,
        }
    }

    fn progress(&self) -> f32 {
        (self.elapsed / self.duration).clamp(0.0, 1.0)
    }

    fn pose(&self) -> CameraPose {
        let raw_t = self.progress();
        if raw_t <= 0.0 {
            return self.start;
        }
        if raw_t >= 1.0 {
            return self.end;
        }
        let eased = cubic_bezier_ease(raw_t);
        let up = self.start.up.lerp(self.end.up, eased);
        CameraPose {
            eye: cubic_bezier_point(self.path, eased),
            target: self.start.target.lerp(self.end.target, eased),
            up: if up.length_squared() > 1.0e-8 {
                up.normalize()
            } else {
                self.end.up
            },
            fov_y_degrees: self.start.fov_y_degrees
                + (self.end.fov_y_degrees - self.start.fov_y_degrees) * eased,
        }
    }
}

/// Unified scene state machine covering camera flights and book animations.
#[derive(Debug, Clone)]
pub struct SceneTransition {
    state: SceneState,
    direction: TransitionDirection,
    camera: CameraPose,
    overview_pose: CameraPose,
    shelf_id: Option<u64>,
    book_id: Option<u64>,
    l2_pose: Option<CameraPose>,
    flight: Option<CameraFlight>,
    pull_progress: f32,
    pull_active: bool,
    open_progress: f32,
    open_active: bool,
}

impl SceneTransition {
    /// Creates the state machine in `OverviewL1` using the supplied camera pose.
    pub fn new(overview_pose: CameraPose) -> Self {
        Self {
            state: SceneState::OverviewL1,
            direction: TransitionDirection::Forward,
            camera: overview_pose,
            overview_pose,
            shelf_id: None,
            book_id: None,
            l2_pose: None,
            flight: None,
            pull_progress: 0.0,
            pull_active: false,
            open_progress: 0.0,
            open_active: false,
        }
    }

    /// Creates the state machine from the live L1 overview camera controller.
    pub fn from_l1_camera(camera: &L1Camera) -> Self {
        Self::new(CameraPose::from_l1_camera(camera))
    }

    pub fn state(&self) -> SceneState {
        self.state
    }

    pub fn direction(&self) -> TransitionDirection {
        self.direction
    }

    pub fn camera_pose(&self) -> CameraPose {
        self.camera
    }

    pub fn overview_pose(&self) -> CameraPose {
        self.overview_pose
    }

    pub fn l2_pose(&self) -> Option<CameraPose> {
        self.l2_pose
    }

    pub fn shelf_id(&self) -> Option<u64> {
        self.shelf_id
    }

    pub fn book_id(&self) -> Option<u64> {
        self.book_id
    }

    pub fn book_pull_progress(&self) -> f32 {
        self.pull_progress
    }

    pub fn book_open_progress(&self) -> f32 {
        self.open_progress
    }

    pub fn flight_progress(&self) -> Option<f32> {
        self.flight.as_ref().map(CameraFlight::progress)
    }

    pub fn is_animating(&self) -> bool {
        self.flight.is_some() || self.pull_active || self.open_active
    }

    /// Updates the remembered L1 overview camera while no camera flight is
    /// active (for example after user pan/zoom in `OverviewL1`).
    pub fn set_overview_pose(&mut self, pose: CameraPose) {
        if !pose.is_finite() {
            return;
        }
        self.overview_pose = pose;
        if self.state == SceneState::OverviewL1 {
            self.camera = pose;
        }
    }

    /// Starts the cinematic L1 -> L2 flight to a category shelf group.
    /// Also supports switching directly to another shelf from `ShelfViewL2`,
    /// and cancelling a pulled-out book (detail card) to fly to its shelf.
    pub fn fly_to_shelf(
        &mut self,
        topology: &LibraryTopology,
        shelf_id: u64,
        viewport_aspect: f32,
    ) -> Result<(), TransitionError> {
        if !matches!(
            self.state,
            SceneState::OverviewL1
                | SceneState::ShelfViewL2
                | SceneState::FlyingToShelf
                | SceneState::BookPulledOut
        ) {
            return Err(TransitionError::InvalidState {
                state: self.state,
                action: "fly to shelf",
            });
        }
        let target =
            shelf_view_pose_by_id(topology, shelf_id, viewport_aspect)
                .ok_or(TransitionError::UnknownShelf(shelf_id))?;
        if !target.is_finite() {
            return Err(TransitionError::UnknownShelf(shelf_id));
        }
        if self.state == SceneState::OverviewL1 {
            self.overview_pose = self.camera;
        }
        self.flight = Some(CameraFlight::new(
            self.camera,
            target,
            FLY_TO_SHELF_DURATION,
            FlightGoal::ShelfViewL2,
        ));
        self.state = SceneState::FlyingToShelf;
        self.direction = TransitionDirection::Forward;
        self.shelf_id = Some(shelf_id);
        self.book_id = None;
        self.l2_pose = Some(target);
        self.pull_progress = 0.0;
        self.pull_active = false;
        self.open_progress = 0.0;
        self.open_active = false;
        Ok(())
    }

    /// Jumps directly to the frontal L2 shelf view without the camera flight
    /// so category/search navigation opens the bookshelf instantly.
    pub fn jump_to_shelf(
        &mut self,
        topology: &LibraryTopology,
        shelf_id: u64,
        viewport_aspect: f32,
    ) -> Result<(), TransitionError> {
        if !matches!(
            self.state,
            SceneState::OverviewL1
                | SceneState::ShelfViewL2
                | SceneState::FlyingToShelf
                | SceneState::BookPulledOut
        ) {
            return Err(TransitionError::InvalidState {
                state: self.state,
                action: "jump to shelf",
            });
        }
        let target = shelf_view_pose_by_id(topology, shelf_id, viewport_aspect)
            .ok_or(TransitionError::UnknownShelf(shelf_id))?;
        if !target.is_finite() {
            return Err(TransitionError::UnknownShelf(shelf_id));
        }
        if self.state == SceneState::OverviewL1 {
            self.overview_pose = self.camera;
        }
        self.flight = None;
        self.camera = target;
        self.state = SceneState::ShelfViewL2;
        self.direction = TransitionDirection::Forward;
        self.shelf_id = Some(shelf_id);
        self.book_id = None;
        self.l2_pose = Some(target);
        self.pull_progress = 0.0;
        self.pull_active = false;
        self.open_progress = 0.0;
        self.open_active = false;
        Ok(())
    }

    /// Flies back from the selected shelf to the remembered L1 overview pose.
    pub fn return_to_overview(&mut self) -> Result<(), TransitionError> {
        if self.state != SceneState::ShelfViewL2 {
            return Err(TransitionError::InvalidState {
                state: self.state,
                action: "return to overview",
            });
        }
        self.flight = Some(CameraFlight::new(
            self.camera,
            self.overview_pose,
            RETURN_TO_OVERVIEW_DURATION,
            FlightGoal::OverviewL1,
        ));
        self.state = SceneState::FlyingToShelf;
        self.direction = TransitionDirection::Reverse;
        self.book_id = None;
        self.pull_progress = 0.0;
        self.pull_active = false;
        self.open_progress = 0.0;
        self.open_active = false;
        Ok(())
    }

    /// Selects a book spine in L2 and starts the 250 ms pull-out animation.
    pub fn pull_book(&mut self, book_id: u64) -> Result<(), TransitionError> {
        if self.state != SceneState::ShelfViewL2 {
            return Err(TransitionError::InvalidState {
                state: self.state,
                action: "pull book",
            });
        }
        self.book_id = Some(book_id);
        self.state = SceneState::BookPulledOut;
        self.direction = TransitionDirection::Forward;
        self.pull_progress = 0.0;
        self.pull_active = true;
        self.open_progress = 0.0;
        self.open_active = false;
        Ok(())
    }

    /// Builds the V2.0 external open-book event without entering L3.
    pub fn request_open_book(
        book_id: u64,
        file_path: impl Into<String>,
        progress: f32,
    ) -> vplib_common::SceneAction {
        vplib_common::SceneAction::request_open_book(book_id, file_path, progress)
    }

    /// Legacy V1.x internal L3 transition kept only for old host compatibility.
    /// V2.0 hosts must use [`Self::request_open_book`] instead.
    pub fn open_book(&mut self) -> Result<(), TransitionError> {
        let ready = self.state == SceneState::BookPulledOut
            && self.direction == TransitionDirection::Forward
            && !self.pull_active
            && self.pull_progress >= 1.0 - 1.0e-4
            && self.book_id.is_some()
            && self.l2_pose.is_some();
        if !ready {
            return Err(TransitionError::InvalidState {
                state: self.state,
                action: "open book",
            });
        }
        self.open_progress = 0.0;
        self.open_active = true;
        self.direction = TransitionDirection::Forward;
        self.state = SceneState::OpeningBook;
        Ok(())
    }

    /// Closes the open book from `ReadingL3` back towards L2.
    pub fn close_book(&mut self) -> Result<(), TransitionError> {
        if self.state != SceneState::ReadingL3 || self.l2_pose.is_none() {
            return Err(TransitionError::InvalidState {
                state: self.state,
                action: "close book",
            });
        }
        self.open_progress = 1.0;
        self.open_active = true;
        self.direction = TransitionDirection::Reverse;
        self.state = SceneState::OpeningBook;
        Ok(())
    }

    /// Handles the platform back action for the current logical state.
    pub fn request_back(&mut self) -> Result<(), TransitionError> {
        match self.state {
            SceneState::OverviewL1 => Err(TransitionError::InvalidState {
                state: self.state,
                action: "go back",
            }),
            SceneState::FlyingToShelf => {
                if self.direction == TransitionDirection::Reverse {
                    return Err(TransitionError::InvalidState {
                        state: self.state,
                        action: "go back",
                    });
                }
                self.flight = Some(CameraFlight::new(
                    self.camera,
                    self.overview_pose,
                    RETURN_TO_OVERVIEW_DURATION,
                    FlightGoal::OverviewL1,
                ));
                self.direction = TransitionDirection::Reverse;
                self.book_id = None;
                Ok(())
            }
            SceneState::ShelfViewL2 => self.return_to_overview(),
            SceneState::BookPulledOut => {
                if self.direction == TransitionDirection::Reverse && self.pull_active {
                    return Err(TransitionError::InvalidState {
                        state: self.state,
                        action: "go back",
                    });
                }
                self.direction = TransitionDirection::Reverse;
                self.pull_active = true;
                Ok(())
            }
            SceneState::OpeningBook => match self.direction {
                TransitionDirection::Forward => {
                    self.direction = TransitionDirection::Reverse;
                    self.open_active = true;
                    Ok(())
                }
                TransitionDirection::Reverse => Err(TransitionError::InvalidState {
                    state: self.state,
                    action: "go back",
                }),
            },
            SceneState::ReadingL3 => self.close_book(),
        }
    }

    fn book_open_camera(&self) -> CameraPose {
        let Some(l2_pose) = self.l2_pose else {
            return self.camera;
        };
        let reading_pose = reading_pose_from_l2(l2_pose);
        CameraPose::interpolate(l2_pose, reading_pose, self.open_progress)
    }

    /// Advances camera flights and book animations by `dt_seconds`.
    pub fn update(&mut self, dt_seconds: f32) {
        if !dt_seconds.is_finite() || dt_seconds <= 0.0 {
            return;
        }

        if let Some(mut flight) = self.flight.take() {
            flight.elapsed += dt_seconds;
            if flight.elapsed >= flight.duration {
                let goal = flight.goal;
                self.camera = flight.end;
                match goal {
                    FlightGoal::ShelfViewL2 => {
                        self.state = SceneState::ShelfViewL2;
                        self.direction = TransitionDirection::Forward;
                    }
                    FlightGoal::OverviewL1 => {
                        self.state = SceneState::OverviewL1;
                        self.direction = TransitionDirection::Forward;
                        self.shelf_id = None;
                        self.book_id = None;
                        self.l2_pose = None;
                        self.pull_progress = 0.0;
                        self.open_progress = 0.0;
                    }
                }
            } else {
                self.camera = flight.pose();
                self.flight = Some(flight);
            }
            return;
        }

        if self.open_active {
            let step = dt_seconds / OPEN_BOOK_DURATION.max(1.0e-3);
            match self.direction {
                TransitionDirection::Forward => {
                    self.open_progress = (self.open_progress + step).min(1.0);
                }
                TransitionDirection::Reverse => {
                    self.open_progress = (self.open_progress - step).max(0.0);
                }
            }
            self.camera = self.book_open_camera();
            let finished = match self.direction {
                TransitionDirection::Forward => self.open_progress >= 1.0,
                TransitionDirection::Reverse => self.open_progress <= 0.0,
            };
            if finished {
                self.open_active = false;
                match self.direction {
                    TransitionDirection::Forward => {
                        self.open_progress = 1.0;
                        self.state = SceneState::ReadingL3;
                        self.direction = TransitionDirection::Forward;
                        if let Some(l2_pose) = self.l2_pose {
                            self.camera = reading_pose_from_l2(l2_pose);
                        }
                    }
                    TransitionDirection::Reverse => {
                        self.open_progress = 0.0;
                        self.state = SceneState::BookPulledOut;
                        self.direction = TransitionDirection::Reverse;
                        if let Some(l2_pose) = self.l2_pose {
                            self.camera = l2_pose;
                        }
                        self.pull_progress = 1.0;
                        self.pull_active = true;
                    }
                }
            }
            return;
        }

        if self.pull_active {
            let step = dt_seconds / BOOK_PULL_DURATION.max(1.0e-3);
            match self.direction {
                TransitionDirection::Forward => {
                    self.pull_progress = (self.pull_progress + step).min(1.0);
                }
                TransitionDirection::Reverse => {
                    self.pull_progress = (self.pull_progress - step).max(0.0);
                }
            }
            let finished = match self.direction {
                TransitionDirection::Forward => self.pull_progress >= 1.0,
                TransitionDirection::Reverse => self.pull_progress <= 0.0,
            };
            if finished {
                match self.direction {
                    TransitionDirection::Forward => {
                        self.pull_progress = 1.0;
                        self.pull_active = false;
                        self.state = SceneState::BookPulledOut;
                    }
                    TransitionDirection::Reverse => {
                        self.pull_progress = 0.0;
                        self.pull_active = false;
                        self.state = SceneState::ShelfViewL2;
                        self.direction = TransitionDirection::Forward;
                        self.book_id = None;
                        if let Some(l2_pose) = self.l2_pose {
                            self.camera = l2_pose;
                        }
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::topology::LibraryTopology;

    fn assert_pose_close(actual: CameraPose, expected: CameraPose, label: &str) {
        assert!(
            actual.eye.distance(expected.eye) < 1.0e-3,
            "{label}: eye drift {} ({:?} vs {:?})",
            actual.eye.distance(expected.eye),
            actual.eye,
            expected.eye
        );
        assert!(
            actual.target.distance(expected.target) < 1.0e-3,
            "{label}: target drift {} ({:?} vs {:?})",
            actual.target.distance(expected.target),
            actual.target,
            expected.target
        );
        assert!(
            actual.up.distance(expected.up) < 1.0e-3,
            "{label}: up drift {}",
            actual.up.distance(expected.up)
        );
        assert!(
            (actual.fov_y_degrees - expected.fov_y_degrees).abs() < 1.0e-3,
            "{label}: fov drift {}",
            actual.fov_y_degrees - expected.fov_y_degrees
        );
    }

    fn drive_to_reading(topology: &LibraryTopology) -> (SceneTransition, CameraPose, CameraPose) {
        let camera = L1Camera::new(topology.bounds);
        let overview = CameraPose::from_l1_camera(&camera);
        let mut scene = SceneTransition::from_l1_camera(&camera);
        let shelf_id = topology.shelf_for_category(1).unwrap().id;
        let expected_l2 = shelf_view_pose(topology.shelf_group(shelf_id).unwrap(), 0.49);
        scene.fly_to_shelf(topology, shelf_id, 0.49).unwrap();
        scene.update(FLY_TO_SHELF_DURATION);
        assert_eq!(scene.state(), SceneState::ShelfViewL2);
        scene.pull_book(77).unwrap();
        scene.update(BOOK_PULL_DURATION);
        scene.open_book().unwrap();
        scene.update(OPEN_BOOK_DURATION);
        assert_eq!(scene.state(), SceneState::ReadingL3);
        (scene, overview, expected_l2)
    }

    #[test]
    fn cubic_bezier_ease_is_monotonic_with_exact_endpoints() {
        assert_eq!(cubic_bezier_ease(0.0), 0.0);
        assert_eq!(cubic_bezier_ease(1.0), 1.0);
        assert_eq!(cubic_bezier_ease(-1.0), 0.0);
        assert_eq!(cubic_bezier_ease(2.0), 1.0);
        let mut previous = 0.0;
        for step in 1..=100 {
            let value = cubic_bezier_ease(step as f32 / 100.0);
            assert!((0.0..=1.0).contains(&value));
            assert!(value >= previous - 1.0e-4, "ease went backwards at {step}");
            previous = value;
        }
    }

    #[test]
    fn all_21_shelves_have_finite_frontal_l2_poses_framing_the_shelf() {
        let topology = LibraryTopology::generate_l1();
        for group in &topology.shelf_groups {
            for aspect in [0.49_f32, 1.0_f32, 2.04_f32] {
                let pose = shelf_view_pose(group, aspect);
                assert!(pose.is_finite(), "shelf {} pose is invalid", group.id);
                let center = group.aabb.center();
                let front = shelf_front_direction(group.zone);
                let offset = pose.eye - center;
                assert!(
                    offset.x * front.x + offset.z * front.z >= 3.9,
                    "shelf {} eye is not in front of the shelf",
                    group.id
                );
                assert!(
                    topology.bounds.contains_point(pose.eye),
                    "shelf {} L2 eye {:?} is outside hall",
                    group.id,
                    pose.eye
                );
                assert!((pose.target.x - center.x).abs() < 1.0e-4);
                assert!((pose.target.z - center.z).abs() < 1.0e-4);
                assert!((pose.target.y - L2_CAMERA_TARGET_HEIGHT).abs() < 1.0e-4);

                let vp = pose.view_projection(aspect);
                for x in [group.aabb.min.x, group.aabb.max.x] {
                    for y in [group.aabb.min.y, group.aabb.max.y] {
                        for z in [group.aabb.min.z, group.aabb.max.z] {
                            let ndc = vp.project_point3(Vec3::new(x, y, z));
                            assert!(
                                ndc.x.abs() <= 1.0 && ndc.y.abs() <= 1.0,
                                "shelf {} corner clipped at aspect {aspect}: {ndc:?}",
                                group.id
                            );
                            assert!((0.0..=1.0).contains(&ndc.z));
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn full_forward_chain_reaches_l3_with_t1_pose_alignment() {
        let topology = LibraryTopology::generate_l1();
        let camera = L1Camera::new(topology.bounds);
        let overview = CameraPose::from_l1_camera(&camera);
        let mut scene = SceneTransition::from_l1_camera(&camera);
        assert_eq!(scene.state(), SceneState::OverviewL1);
        assert_pose_close(scene.camera_pose(), overview, "initial overview");

        let group = topology.shelf_for_category(1).unwrap();
        let expected_l2 = shelf_view_pose(group, 0.49);
        scene.fly_to_shelf(&topology, group.id, 0.49).unwrap();
        assert_eq!(scene.state(), SceneState::FlyingToShelf);
        assert_eq!(scene.direction(), TransitionDirection::Forward);
        assert_eq!(scene.shelf_id(), Some(group.id));

        scene.update(FLY_TO_SHELF_DURATION * 0.5);
        assert_eq!(scene.state(), SceneState::FlyingToShelf);
        let mid = scene.camera_pose();
        assert!(mid.is_finite());
        assert!(mid.eye.distance(overview.eye) > 1.0);
        assert!(mid.eye.distance(expected_l2.eye) > 1.0);
        assert!(scene.flight_progress().unwrap() > 0.4);

        scene.update(FLY_TO_SHELF_DURATION);
        assert_eq!(scene.state(), SceneState::ShelfViewL2);
        assert!(!scene.is_animating());
        assert_pose_close(scene.camera_pose(), expected_l2, "L2 arrival");

        scene.pull_book(7701).unwrap();
        assert_eq!(scene.state(), SceneState::BookPulledOut);
        assert_eq!(scene.book_id(), Some(7701));
        scene.update(BOOK_PULL_DURATION * 0.5);
        assert!((scene.book_pull_progress() - 0.5).abs() < 1.0e-4);
        assert!(scene.is_animating());
        scene.update(BOOK_PULL_DURATION);
        assert_eq!(scene.book_pull_progress(), 1.0);
        assert!(!scene.is_animating());
        assert_eq!(scene.state(), SceneState::BookPulledOut);

        scene.open_book().unwrap();
        assert_eq!(scene.state(), SceneState::OpeningBook);
        assert_eq!(scene.direction(), TransitionDirection::Forward);
        scene.update(OPEN_BOOK_DURATION * 0.5);
        assert_eq!(scene.state(), SceneState::OpeningBook);
        let midway = scene.book_open_progress();
        assert!(midway > 0.4 && midway < 0.6);
        assert!(scene.camera_pose().eye.distance(expected_l2.eye) > 0.05);

        scene.update(OPEN_BOOK_DURATION);
        assert_eq!(scene.state(), SceneState::ReadingL3);
        assert_eq!(scene.book_open_progress(), 1.0);
        assert!(!scene.is_animating());
        let expected_l3 = reading_pose_from_l2(expected_l2);
        let arrived = scene.camera_pose();
        assert!(arrived.eye.distance(expected_l3.eye) < 1.0e-3);
        assert_pose_close(arrived, expected_l3, "L3 arrival");
    }

    #[test]
    fn reverse_chain_collapses_book_back_to_l2_then_overview() {
        let topology = LibraryTopology::generate_l1();
        let (mut scene, overview, expected_l2) = drive_to_reading(&topology);
        let reading = reading_pose_from_l2(expected_l2);
        assert_pose_close(scene.camera_pose(), reading, "starting L3");

        scene.request_back().unwrap();
        assert_eq!(scene.state(), SceneState::OpeningBook);
        assert_eq!(scene.direction(), TransitionDirection::Reverse);
        scene.update(OPEN_BOOK_DURATION * 0.5);
        assert_eq!(scene.state(), SceneState::OpeningBook);
        let half = scene.book_open_progress();
        assert!(half > 0.4 && half < 0.6);
        scene.update(OPEN_BOOK_DURATION);
        assert_eq!(scene.state(), SceneState::BookPulledOut);
        assert_eq!(scene.direction(), TransitionDirection::Reverse);
        assert_eq!(scene.book_open_progress(), 0.0);
        assert_eq!(scene.book_pull_progress(), 1.0);
        assert!(scene.is_animating());
        assert_pose_close(scene.camera_pose(), expected_l2, "pages closed at L2");

        scene.update(BOOK_PULL_DURATION);
        assert_eq!(scene.state(), SceneState::ShelfViewL2);
        assert_eq!(scene.direction(), TransitionDirection::Forward);
        assert_eq!(scene.book_pull_progress(), 0.0);
        assert_eq!(scene.book_id(), None);
        assert!(!scene.is_animating());
        assert_pose_close(scene.camera_pose(), expected_l2, "book reshelved");

        scene.return_to_overview().unwrap();
        assert_eq!(scene.state(), SceneState::FlyingToShelf);
        assert_eq!(scene.direction(), TransitionDirection::Reverse);
        scene.update(RETURN_TO_OVERVIEW_DURATION);
        assert_eq!(scene.state(), SceneState::OverviewL1);
        assert_eq!(scene.shelf_id(), None);
        assert_eq!(scene.l2_pose(), None);
        assert!(!scene.is_animating());
        assert!(scene.camera_pose().eye.distance(overview.eye) < 1.0e-3);
        assert_pose_close(scene.camera_pose(), overview, "overview return");
    }

    #[test]
    fn shelf_switching_and_back_during_flight_are_legal() {
        let topology = LibraryTopology::generate_l1();
        let camera = L1Camera::new(topology.bounds);
        let overview = CameraPose::from_l1_camera(&camera);
        let mut scene = SceneTransition::from_l1_camera(&camera);
        let first = topology.shelf_for_category(1).unwrap();
        let second = topology.shelf_for_category(13).unwrap();
        let first_pose = shelf_view_pose(first, 0.49);
        let second_pose = shelf_view_pose(second, 0.49);

        scene.fly_to_shelf(&topology, first.id, 0.49).unwrap();
        scene.update(FLY_TO_SHELF_DURATION * 0.4);
        scene.request_back().unwrap();
        assert_eq!(scene.state(), SceneState::FlyingToShelf);
        assert_eq!(scene.direction(), TransitionDirection::Reverse);
        scene.update(RETURN_TO_OVERVIEW_DURATION);
        assert_eq!(scene.state(), SceneState::OverviewL1);
        assert_pose_close(scene.camera_pose(), overview, "cancelled flight");

        scene.fly_to_shelf(&topology, first.id, 0.49).unwrap();
        scene.update(FLY_TO_SHELF_DURATION);
        assert_pose_close(scene.camera_pose(), first_pose, "first shelf");
        scene.fly_to_shelf(&topology, second.id, 0.49).unwrap();
        assert_eq!(scene.state(), SceneState::FlyingToShelf);
        assert_eq!(scene.shelf_id(), Some(second.id));
        scene.update(FLY_TO_SHELF_DURATION);
        assert_eq!(scene.state(), SceneState::ShelfViewL2);
        assert_pose_close(scene.camera_pose(), second_pose, "second shelf");
    }

    #[test]
    fn back_from_pulled_book_reshelves_and_invalid_actions_do_not_mutate_state() {
        let topology = LibraryTopology::generate_l1();
        let camera = L1Camera::new(topology.bounds);
        let mut scene = SceneTransition::from_l1_camera(&camera);
        let initial = scene.camera_pose();

        assert_eq!(
            scene.return_to_overview(),
            Err(TransitionError::InvalidState {
                state: SceneState::OverviewL1,
                action: "return to overview"
            })
        );
        assert_eq!(
            scene.pull_book(1),
            Err(TransitionError::InvalidState {
                state: SceneState::OverviewL1,
                action: "pull book"
            })
        );
        assert_eq!(
            scene.open_book(),
            Err(TransitionError::InvalidState {
                state: SceneState::OverviewL1,
                action: "open book"
            })
        );
        assert_eq!(
            scene.close_book(),
            Err(TransitionError::InvalidState {
                state: SceneState::OverviewL1,
                action: "close book"
            })
        );
        assert_eq!(
            scene.fly_to_shelf(&topology, 999_999, 0.49),
            Err(TransitionError::UnknownShelf(999_999))
        );
        assert_eq!(scene.state(), SceneState::OverviewL1);
        assert_eq!(scene.camera_pose(), initial);

        let shelf = topology.shelf_for_category(1).unwrap().id;
        scene.fly_to_shelf(&topology, shelf, 0.49).unwrap();
        scene.update(FLY_TO_SHELF_DURATION);
        assert_eq!(
            scene.open_book(),
            Err(TransitionError::InvalidState {
                state: SceneState::ShelfViewL2,
                action: "open book"
            })
        );
        scene.pull_book(9).unwrap();
        scene.update(BOOK_PULL_DURATION * 0.4);
        assert_eq!(
            scene.open_book(),
            Err(TransitionError::InvalidState {
                state: SceneState::BookPulledOut,
                action: "open book"
            })
        );
        scene.update(BOOK_PULL_DURATION);
        scene.request_back().unwrap();
        assert_eq!(scene.direction(), TransitionDirection::Reverse);
        assert!(scene.pull_active);
        scene.update(BOOK_PULL_DURATION);
        assert_eq!(scene.state(), SceneState::ShelfViewL2);
        assert_eq!(scene.book_id(), None);

        // A search hit / category jump while the detail card is open cancels
        // the pull and starts the shelf flight instead of erroring.
        scene.pull_book(9).unwrap();
        scene.update(BOOK_PULL_DURATION);
        assert_eq!(scene.state(), SceneState::BookPulledOut);
        let other_shelf = topology.shelf_for_category(13).unwrap();
        scene.fly_to_shelf(&topology, other_shelf.id, 0.49).unwrap();
        assert_eq!(scene.state(), SceneState::FlyingToShelf);
        assert_eq!(scene.direction(), TransitionDirection::Forward);
        assert_eq!(scene.book_id(), None);
        assert_eq!(scene.shelf_id(), Some(other_shelf.id));
        assert!(!scene.pull_active);
        scene.update(FLY_TO_SHELF_DURATION);
        assert_eq!(scene.state(), SceneState::ShelfViewL2);
        assert_pose_close(
            scene.camera_pose(),
            shelf_view_pose(other_shelf, 0.49),
            "flight from pulled book",
        );

        let before_invalid_dt = scene.camera_pose();
        scene.update(0.0);
        scene.update(-1.0);
        scene.update(f32::NAN);
        assert_eq!(scene.camera_pose(), before_invalid_dt);
    }
}


