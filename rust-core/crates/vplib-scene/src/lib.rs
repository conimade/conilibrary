#![allow(unused_crate_dependencies)]

//! Spatial scene topology, cameras and transition state machine.

pub mod aabb;
pub mod l1_camera;
pub mod topology;
pub mod transition;

pub use aabb::{Aabb, Ray};
pub use l1_camera::{
    L1Camera, DEFAULT_PITCH_DEGREES, DEFAULT_VIEW_DISTANCE, FOCUS_MARGIN, INERTIA_DAMPING,
    MAX_VIEW_DISTANCE, MIN_VIEW_DISTANCE, OVERVIEW_FILL_FRACTION,
};
pub use topology::{
    category_spec, CategorySpec, HitTarget, Landmark, LandmarkKind, LayoutHit, LibraryTopology,
    PinnedRing, ShelfGroup, Zone, CATEGORIES, CATEGORY_COUNT, LANDMARK_ENTRANCE,
    LANDMARK_PINNED_RING, LANDMARK_READING_AREA, LANDMARK_SERVICE_DESK, LIBRARY_MAX, LIBRARY_MIN,
    SHELF_DEPTH, SHELF_HEIGHT, SHELF_WIDTH, ZONE_COUNT,
};
pub use transition::{
    cubic_bezier_ease, reading_pose_from_l2, shelf_front_direction, shelf_view_pose,
    shelf_view_pose_by_id, CameraPose, SceneState, SceneTransition, TransitionDirection,
    TransitionError, BOOK_PULL_DURATION, FLY_TO_SHELF_DURATION, L2_CAMERA_EYE_HEIGHT,
    L2_CAMERA_TARGET_HEIGHT, L2_FILL_FRACTION, OPEN_BOOK_DURATION, READING_DOLLY_FRACTION,
    RETURN_TO_OVERVIEW_DURATION,
};

pub fn crate_ready() -> bool {
    true
}
