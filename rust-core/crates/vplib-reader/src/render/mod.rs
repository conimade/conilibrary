//! Progressive reader rendering backends (CPU fallback + async GPU driver).

pub mod cpu_fallback;
pub mod driver;

pub use cpu_fallback::{
    CpuFrameStats, CpuPixelFormat, CpuSoftwareRenderer, CPU_TARGET_FRAME_BUDGET_MS,
};
pub use driver::{
    create_instance_and_surface, initialize_gpu_context, spawn_gpu_init, FirstFrameFlag,
    GpuInitInput, ProgressiveRenderDriver, ReaderGpuPipelines, ReaderPageState,
    ReaderPageStateSnapshot, ReaderRenderBackend, ReadyGpuContext, WgpuReaderRenderer,
};
