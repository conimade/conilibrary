//! Progressive render driver: instant CPU fallback -> async wgpu hot swap.
//!
//! The UI thread creates the window, lays out the first page, and renders it
//! with [`CpuSoftwareRenderer`] immediately. A lightweight `wgpu::Instance` and
//! `Surface` are created on the UI thread, then handed to a background worker
//! which performs adapter/device creation, `glyphon` + `page_curl.wgsl` pipeline
//! compilation. The resulting [`ReadyGpuContext`] is sent back and swapped in
//! on the UI thread while the shared [`ReaderPageState`] keeps the current
//! page, scroll offset and selection intact.

use std::future::Future;
use std::pin::pin;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver};
use std::sync::{Arc, Mutex, MutexGuard};
use std::task::{Context as TaskContext, Poll, Wake, Waker};
use std::thread;

use glyphon::{Cache as GlyphonCache, TextAtlas, TextRenderer, Viewport};
use wgpu::{Adapter, Device, Instance, MultisampleState, Queue, Surface, SurfaceConfiguration};

use super::cpu_fallback::{CpuFrameStats, CpuPixelFormat, CpuSoftwareRenderer};
use crate::render_pass::{PAGE_CURL_WGSL, QUAD_WGSL};

/// Reader page/selection state shared by both rendering backends.
///
/// Uses interior mutability so the UI thread and background workers can share
/// an `Arc<ReaderPageState>` without ever losing the current reading position
/// during the `CpuFallback -> GpuActive` transition.
#[derive(Debug)]
pub struct ReaderPageState {
    inner: Mutex<ReaderPageStateSnapshot>,
}

/// Snapshot of the reader position preserved across backend swaps.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct ReaderPageStateSnapshot {
    pub book_id: Option<i64>,
    pub chapter_index: usize,
    pub page_index: usize,
    pub char_offset: u64,
    pub scroll_y: f32,
    /// Selection anchor/end in character offsets, if any.
    pub selection: Option<(u64, u64)>,
}

impl Default for ReaderPageState {
    fn default() -> Self {
        Self::new()
    }
}

impl ReaderPageState {
    pub fn new() -> Self {
        Self {
            inner: Mutex::new(ReaderPageStateSnapshot::default()),
        }
    }

    fn lock(&self) -> MutexGuard<'_, ReaderPageStateSnapshot> {
        match self.inner.lock() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        }
    }

    pub fn snapshot(&self) -> ReaderPageStateSnapshot {
        self.lock().clone()
    }

    /// Records the current book/chapter/page anchor.
    pub fn set_position(
        &self,
        book_id: Option<i64>,
        chapter_index: usize,
        page_index: usize,
        char_offset: u64,
    ) {
        let mut guard = self.lock();
        guard.book_id = book_id;
        guard.chapter_index = chapter_index;
        guard.page_index = page_index;
        guard.char_offset = char_offset;
    }

    pub fn set_scroll_y(&self, scroll_y: f32) {
        if scroll_y.is_finite() {
            self.lock().scroll_y = scroll_y.max(0.0);
        }
    }

    pub fn set_selection(&self, selection: Option<(u64, u64)>) {
        self.lock().selection = selection.filter(|(start, end)| end > start);
    }

    pub fn clear_selection(&self) {
        self.lock().selection = None;
    }
}

/// Compiled GPU pipeline collection produced on the background worker.
pub struct ReaderGpuPipelines {
    pub page_curl_shader: wgpu::ShaderModule,
    pub quad_shader: wgpu::ShaderModule,
    pub glyphon_cache: GlyphonCache,
    pub text_atlas: TextAtlas,
    pub text_renderer: TextRenderer,
    pub viewport: Viewport,
}

impl ReaderGpuPipelines {
    /// Compiles the `page_curl.wgsl` / `quad.wgsl` shader modules and builds
    /// the glyphon text pipeline for `format`.
    pub fn compile(
        device: &Device,
        queue: &Queue,
        format: wgpu::TextureFormat,
    ) -> Result<Self, String> {
        let page_curl_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("vplib-reader-page-curl-shader"),
            source: wgpu::ShaderSource::Wgsl(PAGE_CURL_WGSL.into()),
        });
        let quad_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("vplib-reader-quad-shader"),
            source: wgpu::ShaderSource::Wgsl(QUAD_WGSL.into()),
        });
        let glyphon_cache = GlyphonCache::new(device);
        let mut text_atlas = TextAtlas::new(device, queue, &glyphon_cache, format);
        let viewport = Viewport::new(device, &glyphon_cache);
        let text_renderer =
            TextRenderer::new(&mut text_atlas, device, MultisampleState::default(), None);
        Ok(Self {
            page_curl_shader,
            quad_shader,
            glyphon_cache,
            text_atlas,
            text_renderer,
            viewport,
        })
    }

    pub fn viewport(&self) -> &Viewport {
        &self.viewport
    }

    pub fn viewport_mut(&mut self) -> &mut Viewport {
        &mut self.viewport
    }

    pub fn text_atlas(&self) -> &TextAtlas {
        &self.text_atlas
    }

    pub fn text_atlas_mut(&mut self) -> &mut TextAtlas {
        &mut self.text_atlas
    }

    pub fn text_renderer(&self) -> &TextRenderer {
        &self.text_renderer
    }

    pub fn text_renderer_mut(&mut self) -> &mut TextRenderer {
        &mut self.text_renderer
    }
}

/// Send-able payload handed from the background worker back to the UI thread.
pub struct ReadyGpuContext {
    pub instance: Instance,
    pub adapter: Adapter,
    pub device: Arc<Device>,
    pub queue: Arc<Queue>,
    pub surface: Surface<'static>,
    pub surface_config: SurfaceConfiguration,
    pub pipelines: ReaderGpuPipelines,
}

impl ReadyGpuContext {
    /// Reconfigures the swapchain after a resize (clamped to at least 1x1).
    pub fn resize(&mut self, width: u32, height: u32) {
        let width = width.max(1);
        let height = height.max(1);
        if self.surface_config.width == width && self.surface_config.height == height {
            return;
        }
        self.surface_config.width = width;
        self.surface_config.height = height;
        self.surface.configure(&self.device, &self.surface_config);
    }
}

/// Active GPU reader renderer owning the ready context.
pub struct WgpuReaderRenderer {
    context: ReadyGpuContext,
    frames_presented: u64,
    page_curl_active: bool,
}

impl WgpuReaderRenderer {
    pub fn new(context: ReadyGpuContext) -> Self {
        Self {
            context,
            frames_presented: 0,
            page_curl_active: true,
        }
    }

    pub fn context(&self) -> &ReadyGpuContext {
        &self.context
    }

    pub fn context_mut(&mut self) -> &mut ReadyGpuContext {
        &mut self.context
    }

    /// Marks that the first GPU frame has been rendered and presented.
    pub fn mark_first_frame_presented(&mut self) {
        self.frames_presented = self.frames_presented.saturating_add(1);
    }

    pub fn frames_presented(&self) -> u64 {
        self.frames_presented
    }

    /// True once the hardware path (including `page_curl.wgsl`) is active.
    pub fn page_curl_active(&self) -> bool {
        self.page_curl_active
    }

    pub fn set_page_curl_active(&mut self, active: bool) {
        self.page_curl_active = active;
    }
}

/// Render backend state machine owned by the UI thread.
pub enum ReaderRenderBackend {
    /// Stage one: instant CPU fallback using cosmic-text + SwashCache.
    CpuFallback {
        cpu_renderer: CpuSoftwareRenderer,
        /// Set once the background GPU initialization task has been dispatched.
        gpu_init_in_flight: bool,
    },
    /// Stage two: background wgpu context is ready and hot-swapped in.
    GpuActive { gpu_renderer: WgpuReaderRenderer },
}

impl ReaderRenderBackend {
    pub fn is_cpu_fallback(&self) -> bool {
        matches!(self, Self::CpuFallback { .. })
    }

    pub fn is_gpu_active(&self) -> bool {
        matches!(self, Self::GpuActive { .. })
    }

    pub fn gpu_init_in_flight(&self) -> bool {
        matches!(
            self,
            Self::CpuFallback {
                gpu_init_in_flight: true,
                ..
            }
        )
    }
}

/// Inputs created cheaply on the UI thread and moved to the GPU worker.
pub struct GpuInitInput {
    pub instance: Instance,
    pub surface: Surface<'static>,
    pub width: u32,
    pub height: u32,
}

/// Creates a `wgpu::Instance` and an `'static` surface for a window target on
/// the UI thread. The window must outlive the returned surface (it is owned by
/// the host for the whole application lifetime).
pub fn create_instance_and_surface(
    window: impl Into<wgpu::SurfaceTarget<'static>>,
) -> Result<(Instance, Surface<'static>), String> {
    let instance = Instance::new(&wgpu::InstanceDescriptor {
        backends: wgpu::Backends::PRIMARY,
        flags: wgpu::InstanceFlags::default(),
        backend_options: wgpu::BackendOptions::default(),
    });
    let surface = instance
        .create_surface(window)
        .map_err(|err| format!("create wgpu surface failed: {err}"))?;
    Ok((instance, surface))
}

/// Asynchronous GPU initialization returning a channel receiver for the
/// ready payload. Runs adapter/device/pipeline setup off the UI thread.
pub fn spawn_gpu_init(input: GpuInitInput) -> Receiver<Result<ReadyGpuContext, String>> {
    let (tx, rx) = mpsc::channel();
    let _ = thread::Builder::new()
        .name("vplib-reader-gpu-init".to_owned())
        .spawn(move || {
            let result = initialize_gpu_context(input);
            let _ = tx.send(result);
        });
    rx
}

/// Synchronous worker body used by [`spawn_gpu_init`].
pub fn initialize_gpu_context(input: GpuInitInput) -> Result<ReadyGpuContext, String> {
    let GpuInitInput {
        instance,
        surface,
        width,
        height,
    } = input;
    block_on(async {
        let adapter = instance
            .request_adapter(&wgpu::RequestAdapterOptions {
                power_preference: wgpu::PowerPreference::HighPerformance,
                force_fallback_adapter: false,
                compatible_surface: Some(&surface),
            })
            .await
            .ok_or_else(|| "no compatible GPU adapter for reader surface".to_owned())?;
        let adapter_info = adapter.get_info();
        let (device, queue) = adapter
            .request_device(
                &wgpu::DeviceDescriptor {
                    label: Some("conilibrary-reader-device"),
                    required_features: wgpu::Features::empty(),
                    required_limits: wgpu::Limits::downlevel_defaults()
                        .using_resolution(adapter.limits()),
                    memory_hints: wgpu::MemoryHints::Performance,
                },
                None,
            )
            .await
            .map_err(|err| format!("request_device failed: {err}"))?;
        let device = Arc::new(device);
        let queue = Arc::new(queue);
        let capabilities = surface.get_capabilities(&adapter);
        let format = capabilities
            .formats
            .iter()
            .copied()
            .find(wgpu::TextureFormat::is_srgb)
            .or_else(|| capabilities.formats.first().copied())
            .ok_or_else(|| "surface reports no supported formats".to_owned())?;
        let present_mode = if capabilities
            .present_modes
            .contains(&wgpu::PresentMode::Fifo)
        {
            wgpu::PresentMode::Fifo
        } else {
            capabilities
                .present_modes
                .first()
                .copied()
                .unwrap_or(wgpu::PresentMode::Fifo)
        };
        let alpha_mode = capabilities
            .alpha_modes
            .first()
            .copied()
            .unwrap_or(wgpu::CompositeAlphaMode::Opaque);
        let surface_config = SurfaceConfiguration {
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            format,
            width: width.max(1),
            height: height.max(1),
            present_mode,
            desired_maximum_frame_latency: 2,
            alpha_mode,
            view_formats: Vec::new(),
        };
        surface.configure(&device, &surface_config);
        let pipelines = ReaderGpuPipelines::compile(&device, &queue, format)?;
        log::info!(
            "reader wgpu context ready: backend={:?} adapter={} format={:?}",
            adapter_info.backend,
            adapter_info.name,
            format
        );
        Ok(ReadyGpuContext {
            instance,
            adapter,
            device,
            queue,
            surface,
            surface_config,
            pipelines,
        })
    })
}

fn block_on<F: Future>(future: F) -> F::Output {
    struct ThreadWaker(thread::Thread);
    impl Wake for ThreadWaker {
        fn wake(self: Arc<Self>) {
            self.0.unpark();
        }

        fn wake_by_ref(self: &Arc<Self>) {
            self.0.unpark();
        }
    }
    let waker = Waker::from(Arc::new(ThreadWaker(thread::current())));
    let mut cx = TaskContext::from_waker(&waker);
    let mut future = pin!(future);
    loop {
        match future.as_mut().poll(&mut cx) {
            Poll::Ready(output) => return output,
            Poll::Pending => thread::park(),
        }
    }
}

/// UI-thread driver coordinating CPU fallback, async GPU init and hot swap.
pub struct ProgressiveRenderDriver {
    backend: ReaderRenderBackend,
    page_state: Arc<ReaderPageState>,
    gpu_init_attempted: bool,
    gpu_init_failures: u32,
    swapped: bool,
}

impl ProgressiveRenderDriver {
    /// Starts in the instant CPU fallback state with `page_state` shared.
    /// Never touches the GPU on the calling thread.
    pub fn new_cpu(
        width: u32,
        height: u32,
        format: CpuPixelFormat,
        page_state: Arc<ReaderPageState>,
    ) -> Self {
        Self {
            backend: ReaderRenderBackend::CpuFallback {
                cpu_renderer: CpuSoftwareRenderer::new(width, height, format),
                gpu_init_in_flight: false,
            },
            page_state,
            gpu_init_attempted: false,
            gpu_init_failures: 0,
            swapped: false,
        }
    }

    pub fn backend(&self) -> &ReaderRenderBackend {
        &self.backend
    }

    pub fn backend_mut(&mut self) -> &mut ReaderRenderBackend {
        &mut self.backend
    }

    pub fn page_state(&self) -> &Arc<ReaderPageState> {
        &self.page_state
    }

    pub fn is_gpu_active(&self) -> bool {
        self.backend.is_gpu_active()
    }

    pub fn is_cpu_fallback(&self) -> bool {
        self.backend.is_cpu_fallback()
    }

    pub fn gpu_init_in_flight(&self) -> bool {
        self.backend.gpu_init_in_flight()
    }

    pub fn gpu_init_attempted(&self) -> bool {
        self.gpu_init_attempted
    }

    pub fn gpu_init_failures(&self) -> u32 {
        self.gpu_init_failures
    }

    pub fn swapped(&self) -> bool {
        self.swapped
    }

    /// Marks GPU initialization as dispatched; returns `false` if the GPU is
    /// already active or an init task is already in flight.
    pub fn begin_gpu_init(&mut self) -> bool {
        match &mut self.backend {
            ReaderRenderBackend::GpuActive { .. } => false,
            ReaderRenderBackend::CpuFallback {
                gpu_init_in_flight,
                ..
            } => {
                if *gpu_init_in_flight {
                    return false;
                }
                *gpu_init_in_flight = true;
                self.gpu_init_attempted = true;
                true
            }
        }
    }

    pub fn set_cpu_renderer_size(&mut self, width: u32, height: u32) {
        if let ReaderRenderBackend::CpuFallback { cpu_renderer, .. } = &mut self.backend {
            cpu_renderer.resize(width, height);
        }
    }

    /// Renders one CPU fallback page. Returns `None` once GPU is active.
    pub fn render_cpu_plan(
        &mut self,
        plan: &crate::render_pass::PageRenderPlan,
    ) -> Option<CpuFrameStats> {
        match &mut self.backend {
            ReaderRenderBackend::CpuFallback { cpu_renderer, .. } => {
                Some(cpu_renderer.render_plan(plan))
            }
            ReaderRenderBackend::GpuActive { .. } => None,
        }
    }

    /// Applies the background GPU result on the UI thread. On success the
    /// backend becomes `GpuActive` and the CPU buffer is released; the shared
    /// page state (page index, char offset, scroll, selection) is untouched.
    ///
    /// The host should call this only after (or while) presenting the first GPU
    /// frame; returning `true` means the swap occurred.
    pub fn apply_gpu_result(&mut self, result: Result<ReadyGpuContext, String>) -> bool {
        match result {
            Ok(context) => {
                if !self.backend.is_cpu_fallback() {
                    return false;
                }
                let preserved = self.page_state.snapshot();
                let gpu_renderer = WgpuReaderRenderer::new(context);
                self.backend = ReaderRenderBackend::GpuActive { gpu_renderer };
                // Keep the shared state object intact; snapshot equality is
                // guaranteed because we never replace `page_state`.
                debug_assert_eq!(self.page_state.snapshot(), preserved);
                self.swapped = true;
                true
            }
            Err(error) => {
                log::warn!("reader GPU initialization failed; staying on CPU fallback: {error}");
                if let ReaderRenderBackend::CpuFallback {
                    gpu_init_in_flight,
                    ..
                } = &mut self.backend
                {
                    *gpu_init_in_flight = false;
                }
                self.gpu_init_failures = self.gpu_init_failures.saturating_add(1);
                false
            }
        }
    }

    /// Polls a background initialization channel without blocking.
    pub fn poll_gpu_ready(
        &mut self,
        receiver: &Receiver<Result<ReadyGpuContext, String>>,
    ) -> bool {
        match receiver.try_recv() {
            Ok(result) => self.apply_gpu_result(result),
            Err(mpsc::TryRecvError::Empty) => false,
            Err(mpsc::TryRecvError::Disconnected) => {
                if self.gpu_init_in_flight() {
                    self.apply_gpu_result(Err("GPU init worker exited unexpectedly".to_owned()))
                } else {
                    false
                }
            }
        }
    }
}

/// Compile-time assertion that the cross-thread handoff payload is `Send`.
fn _assert_ready_gpu_context_send() {
    fn assert_send<T: Send>() {}
    let _ = assert_send::<ReadyGpuContext>;
    let _ = assert_send::<GpuInitInput>;
}

/// Tracks one-time first-frame presentation in a lock-free way for hosts that
/// signal from callback threads.
#[derive(Debug, Default)]
pub struct FirstFrameFlag(AtomicBool);

impl FirstFrameFlag {
    pub fn mark(&self) -> bool {
        !self.0.swap(true, Ordering::AcqRel)
    }

    pub fn is_set(&self) -> bool {
        self.0.load(Ordering::Acquire)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::render_pass::{PageContent, ReaderTheme};
    use std::time::Duration;

    fn sample_plan() -> crate::render_pass::PageRenderPlan {
        let theme = ReaderTheme::parchment();
        let config = crate::layout::LayoutConfig::new(320.0, 480.0, 18.0).with_padding(24.0, 24.0);
        let mut sanitizer = crate::sanitizer::Sanitizer::new();
        let blocks: Vec<_> = (0..12)
            .filter_map(|i| sanitizer.push_paragraph(&format!("第 {i} 段：山居秋暝，空山新雨后，天气晚来秋。")))
            .collect();
        let measurer = crate::layout::TextMeasurer::shared();
        let pages = crate::layout::paginate_chapter(0, &blocks, &config, &measurer, None);
        let content = PageContent::new(pages.into_iter().next().unwrap());
        crate::render_pass::build_page_plan(&content, &theme, [320.0, 480.0])
    }

    #[test]
    fn state_machine_starts_cpu_fallback_and_never_duplicates_init() {
        let state = Arc::new(ReaderPageState::new());
        let mut driver =
            ProgressiveRenderDriver::new_cpu(320, 480, CpuPixelFormat::Rgba8888, Arc::clone(&state));
        assert!(driver.is_cpu_fallback());
        assert!(!driver.gpu_init_in_flight());
        assert!(driver.begin_gpu_init());
        assert!(driver.gpu_init_in_flight());
        assert!(!driver.begin_gpu_init(), "second dispatch must be rejected");
        assert!(driver.gpu_init_attempted());
        let stats = driver.render_cpu_plan(&sample_plan()).unwrap();
        assert!(stats.glyphs_drawn > 0);
    }

    #[test]
    fn failed_gpu_init_keeps_cpu_fallback_and_allows_retry() {
        let state = Arc::new(ReaderPageState::new());
        let mut driver =
            ProgressiveRenderDriver::new_cpu(320, 480, CpuPixelFormat::Rgba8888, state);
        assert!(driver.begin_gpu_init());
        assert!(!driver.apply_gpu_result(Err("simulated empty adapter".to_owned())));
        assert!(driver.is_cpu_fallback());
        assert!(!driver.gpu_init_in_flight());
        assert_eq!(driver.gpu_init_failures(), 1);
        assert!(driver.begin_gpu_init(), "fallback may retry after failure");
    }

    #[test]
    fn disconnected_worker_channel_falls_back_cleanly() {
        let state = Arc::new(ReaderPageState::new());
        let mut driver =
            ProgressiveRenderDriver::new_cpu(320, 480, CpuPixelFormat::Rgba8888, state);
        assert!(driver.begin_gpu_init());
        let (tx, rx) = mpsc::channel::<Result<ReadyGpuContext, String>>();
        drop(tx);
        assert!(!driver.poll_gpu_ready(&rx));
        assert!(driver.is_cpu_fallback());
        assert!(!driver.gpu_init_in_flight());
        assert_eq!(driver.gpu_init_failures(), 1);
    }

    #[test]
    fn page_state_is_shared_and_concurrency_safe_across_threads() {
        let state = Arc::new(ReaderPageState::new());
        state.set_position(Some(7), 3, 12, 4096);
        state.set_scroll_y(123.5);
        state.set_selection(Some((10, 42)));
        let driver_state = Arc::clone(&state);
        let driver = ProgressiveRenderDriver::new_cpu(
            320,
            480,
            CpuPixelFormat::Bgra8888,
            driver_state,
        );
        let snapshot = driver.page_state().snapshot();
        assert_eq!(snapshot.book_id, Some(7));
        assert_eq!(snapshot.chapter_index, 3);
        assert_eq!(snapshot.page_index, 12);
        assert_eq!(snapshot.char_offset, 4096);
        assert_eq!(snapshot.scroll_y, 123.5);
        assert_eq!(snapshot.selection, Some((10, 42)));

        let mut handles = Vec::new();
        for worker in 0..8u64 {
            let state = Arc::clone(&state);
            handles.push(thread::spawn(move || {
                for step in 0..200u64 {
                    state.set_position(Some(worker as i64), step as usize, step as usize, step);
                    state.set_scroll_y(step as f32);
                    state.set_selection(Some((step, step + worker + 1)));
                    let snap = state.snapshot();
                    assert!(snap.chapter_index < 200);
                    assert!(snap.scroll_y.is_finite());
                }
            }));
        }
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        for handle in handles {
            handle.join().expect("worker must not panic or deadlock");
        }
        assert!(std::time::Instant::now() < deadline);
        let final_snap = state.snapshot();
        assert!(final_snap.book_id.is_some());
    }

    #[test]
    fn disconnected_poll_without_inflight_is_noop() {
        let state = Arc::new(ReaderPageState::new());
        let mut driver =
            ProgressiveRenderDriver::new_cpu(320, 480, CpuPixelFormat::Rgba8888, state);
        let (tx, rx) = mpsc::channel::<Result<ReadyGpuContext, String>>();
        drop(tx);
        assert!(!driver.poll_gpu_ready(&rx));
        assert_eq!(driver.gpu_init_failures(), 0);
    }

    #[test]
    fn first_frame_flag_is_one_shot() {
        let flag = FirstFrameFlag::default();
        assert!(!flag.is_set());
        assert!(flag.mark());
        assert!(!flag.mark());
        assert!(flag.is_set());
    }
}
