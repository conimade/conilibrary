#![allow(unused_crate_dependencies)]

//! wgpu-based 3D rendering engine for Virtual Personal Library.

pub mod context;
pub mod loop_runner;

pub use context::{
    backend_attempts, backend_label, choose_present_mode, choose_surface_format, BackendAttempt,
    FrameOutcome, GpuContext, RenderError, RenderMode, RendererContext, SurfaceWindow,
    LIBRARY_WARM_WOOD_SRGB, READER_PARCHMENT_SRGB,
};
pub use loop_runner::{
    LoopControl, RenderCommand, RenderDelegate, RenderLoopConfig, RenderLoopHandle,
};

pub fn crate_ready() -> bool {
    true
}
