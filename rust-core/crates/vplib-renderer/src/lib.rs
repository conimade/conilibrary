#![allow(unused_crate_dependencies)]

//! wgpu-based 3D rendering engine for Virtual Personal Library.

pub mod context;
pub mod l1_pass;
pub mod loop_runner;

pub use context::{
    backend_attempts, backend_label, choose_present_mode, choose_surface_format, BackendAttempt,
    FrameOutcome, GpuContext, RenderError, RenderMode, RendererContext, SurfaceWindow,
    LIBRARY_WARM_WOOD_SRGB, READER_PARCHMENT_SRGB,
};
pub use l1_pass::{
    build_highlight_geometry, build_l1_geometry, screen_point_to_ray, world_point_to_screen,
    L1Pass, L1Vertex, HIGHLIGHT_GOLD_SRGB, HIGHLIGHT_MAX_VERTICES,
};
pub use loop_runner::{
    LoopControl, RenderCommand, RenderDelegate, RenderLoopConfig, RenderLoopHandle,
};

pub fn crate_ready() -> bool {
    true
}
