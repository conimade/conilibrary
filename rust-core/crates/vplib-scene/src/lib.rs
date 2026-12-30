#![allow(unused_crate_dependencies)]

//! Spatial scene topology, cameras and transition state machine.

pub mod aabb;
pub mod l1_camera;
pub mod l2_shelf;
pub mod topology;
pub mod transition;

pub use aabb::{Aabb, Ray};
pub use l1_camera::{
    L1Camera, DEFAULT_PITCH_DEGREES, DEFAULT_VIEW_DISTANCE, FOCUS_MARGIN, INERTIA_DAMPING,
    MAX_VIEW_DISTANCE, MIN_VIEW_DISTANCE, OVERVIEW_FILL_FRACTION,
};
pub use l2_shelf::{
    BookPullAnimation, BookPullPose, BookSelectedCallback, HorizontalDirection, L2ShelfDeck,
    L2ShelfError, ShelfBayGeometry, ShelfBayLayout, ShelfLayoutConfig, ShelfSlotLayout,
    ShelfSwitch, SpineBook, SpinePick, SpineSpan, DEFAULT_PIXELS_PER_MM, L2_SHELF_BOARD_MM,
    L2_SHELF_COLUMNS, L2_SHELF_HEIGHT_MM, L2_SHELF_TIERS, L2_SHELF_WIDTH_MM,
    SPINE_MAX_WIDTH_MM, SPINE_MIN_WIDTH_MM, SPINE_PULL_DURATION_SECONDS,
    SPINE_PULL_OUT_FRACTION, SPINE_PULL_TILT_DEGREES, SWIPE_DISTANCE_FRACTION,
    SWIPE_HORIZONTAL_DOMINANCE, SWIPE_MIN_DISTANCE_PX,
};
pub use topology::{
    category_spec, CategorySpec, HitTarget, Landmark, LandmarkKind, LayoutHit, LibraryTopology,
    PinnedRing, ShelfGroup, Zone, CATEGORIES, CATEGORY_COUNT, LANDMARK_ENTRANCE,
    LANDMARK_PINNED_RING, LANDMARK_READING_AREA, LANDMARK_SERVICE_DESK, LIBRARY_MAX, LIBRARY_MIN,
    SHELF_DEPTH, SHELF_HEIGHT, SHELF_WIDTH, ZONE_COUNT,
};
pub use vplib_common::SceneAction;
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
