#![allow(unused_crate_dependencies)]

//! Spatial scene topology, cameras and transition state machine.

pub mod aabb;
pub mod l1_camera;
pub mod topology;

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

pub fn crate_ready() -> bool {
    true
}
