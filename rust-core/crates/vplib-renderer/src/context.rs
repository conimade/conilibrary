//! `wgpu` device, surface and pipeline-mode context for the 3D library.
//!
//! The renderer prefers Vulkan and automatically falls back to OpenGL ES 3.2
//! when Vulkan is unavailable or fails to initialize. Each swapchain always
//! has a matching depth buffer so later 3D scene passes can enable depth
//! testing without rebuilding the surface.

use std::fmt;
use std::future::Future;
use std::pin::pin;
use std::sync::Arc;
use std::task::{Context as TaskContext, Poll, Wake, Waker};
use std::time::Instant;

use glam::Vec2;
use vplib_scene::{HitTarget, L1Camera, LayoutHit, LibraryTopology};

use crate::l1_pass::{screen_point_to_ray, L1Pass};
use crate::quality::{
    effective_sample_count, AdaptiveQuality, QualityChange, QualityProfile, QualityTier,
};

const DEPTH_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Depth32Float;

/// Warm wood base colour used for the L1 3D library clear frame (sRGB bytes).
pub const LIBRARY_WARM_WOOD_SRGB: [u8; 3] = [166, 112, 71];

/// Parchment base colour used while the L3 reader pipeline is active.
pub const READER_PARCHMENT_SRGB: [u8; 3] = [243, 231, 211];

/// Platform window consumed by a wgpu surface.
#[cfg(target_os = "android")]
pub type SurfaceWindow = ndk::native_window::NativeWindow;

/// Placeholder surface window on non-Android targets where tests do not create
/// real swapchains.
#[cfg(not(target_os = "android"))]
#[derive(Debug)]
pub struct SurfaceWindow;

/// High-level rendering pipeline selection.
///
/// T07 only switches the clear presets; the actual L1 / L3 pipelines attach to
/// these slots in T10 and T23.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum RenderMode {
    #[default]
    Library3D,
    ReaderL3,
}

impl RenderMode {
    pub fn label(self) -> &'static str {
        match self {
            Self::Library3D => "Library3D",
            Self::ReaderL3 => "ReaderL3",
        }
    }

    fn srgb_bytes(self) -> [u8; 3] {
        match self {
            Self::Library3D => LIBRARY_WARM_WOOD_SRGB,
            Self::ReaderL3 => READER_PARCHMENT_SRGB,
        }
    }

    /// Clear colour converted for the swapchain format (linear for sRGB
    /// targets, raw normalized values for UNORM targets).
    pub fn clear_color(self, target_is_srgb: bool) -> wgpu::Color {
        color_from_srgb(self.srgb_bytes(), target_is_srgb)
    }
}

impl fmt::Display for RenderMode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.label())
    }
}

/// One backend attempt in the preference order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BackendAttempt {
    pub backends: wgpu::Backends,
    pub gles3_minor: wgpu::Gles3MinorVersion,
}

/// Locks the optimal single graphics backend for the current platform.
///
/// Windows uses DX12 (skipping Vulkan/OpenGL driver enumeration), Android uses
/// native Vulkan, and other platforms fall back to the portable PRIMARY set.
pub fn select_optimal_backends() -> wgpu::Backends {
    #[cfg(target_os = "windows")]
    {
        wgpu::Backends::DX12
    }
    #[cfg(target_os = "android")]
    {
        wgpu::Backends::VULKAN
    }
    #[cfg(not(any(target_os = "windows", target_os = "android")))]
    {
        wgpu::Backends::PRIMARY
    }
}

/// Backend attempts: the platform-locked target first, then `PRIMARY` once as
/// the safe compatibility fallback for old drivers or virtual machines.
pub fn backend_attempts() -> [BackendAttempt; 2] {
    let primary = select_optimal_backends();
    let fallback = wgpu::Backends::PRIMARY;
    [
        BackendAttempt {
            backends: primary,
            gles3_minor: wgpu::Gles3MinorVersion::Automatic,
        },
        BackendAttempt {
            backends: fallback,
            gles3_minor: wgpu::Gles3MinorVersion::Automatic,
        },
    ]
}

/// Runs backend initialization attempts in order. The first failure logs a
/// warning and retries once with the fallback plan; no path panics.
fn try_backend_attempts<T, F>(plan: &[BackendAttempt], mut init: F) -> Result<T, RenderError>
where
    F: FnMut(BackendAttempt) -> Result<T, RenderError>,
{
    let mut last_error = None;
    for (index, attempt) in plan.iter().enumerate() {
        match init(*attempt) {
            Ok(value) => return Ok(value),
            Err(error) => {
                if index + 1 < plan.len() {
                    log::warn!(
                        "wgpu backend {:?} unavailable ({}); retrying with fallback {:?}",
                        attempt.backends,
                        error,
                        plan[index + 1].backends
                    );
                } else {
                    log::error!("wgpu backend {:?} initialization failed: {}", attempt.backends, error);
                }
                last_error = Some(error);
            }
        }
    }
    Err(last_error.unwrap_or(RenderError::NoAdapter(wgpu::Backends::empty())))
}

/// Errors raised while bringing up the wgpu device or surface.
#[derive(Debug)]
pub enum RenderError {
    NoAdapter(wgpu::Backends),
    RequestDevice(wgpu::RequestDeviceError),
    CreateSurface(wgpu::CreateSurfaceError),
    UnsupportedSurface,
    UnsupportedPlatform,
}

impl fmt::Display for RenderError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoAdapter(backends) => write!(f, "no GPU adapter for backends {backends:?}"),
            Self::RequestDevice(err) => write!(f, "failed to request wgpu device: {err}"),
            Self::CreateSurface(err) => write!(f, "failed to create wgpu surface: {err}"),
            Self::UnsupportedSurface => f.write_str("adapter does not support the Android surface"),
            Self::UnsupportedPlatform => f.write_str("surface creation is only implemented on Android"),
        }
    }
}

impl std::error::Error for RenderError {}

impl From<wgpu::CreateSurfaceError> for RenderError {
    fn from(err: wgpu::CreateSurfaceError) -> Self {
        Self::CreateSurface(err)
    }
}

impl From<wgpu::RequestDeviceError> for RenderError {
    fn from(err: wgpu::RequestDeviceError) -> Self {
        Self::RequestDevice(err)
    }
}

/// Outcome of attempting to present one clear frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FrameOutcome {
    NoSurface,
    Presented,
    Reconfigured,
    Timeout,
    OutOfMemory,
    Other,
}

/// Minimal block_on for wgpu's native setup futures.
fn block_on<F: Future>(future: F) -> F::Output {
    struct ThreadWaker(std::thread::Thread);
    impl Wake for ThreadWaker {
        fn wake(self: Arc<Self>) {
            self.0.unpark();
        }

        fn wake_by_ref(self: &Arc<Self>) {
            self.0.unpark();
        }
    }

    let waker = Waker::from(Arc::new(ThreadWaker(std::thread::current())));
    let mut task_cx = TaskContext::from_waker(&waker);
    let mut future = pin!(future);
    loop {
        match future.as_mut().poll(&mut task_cx) {
            Poll::Ready(output) => return output,
            Poll::Pending => std::thread::park(),
        }
    }
}

/// GPU backend, adapter and logical device shared by every surface and render
/// mode in the process.
pub struct GpuContext {
    instance: wgpu::Instance,
    adapter: wgpu::Adapter,
    device: wgpu::Device,
    queue: wgpu::Queue,
    adapter_info: wgpu::AdapterInfo,
    used_gles_fallback: bool,
}

impl GpuContext {
    /// Initializes the platform-locked backend, falling back once to
    /// `wgpu::Backends::PRIMARY` when adapter/device creation fails.
    pub fn new() -> Result<Self, RenderError> {
        try_backend_attempts(&backend_attempts(), Self::try_init)
    }

    fn try_init(attempt: BackendAttempt) -> Result<Self, RenderError> {
        let descriptor = wgpu::InstanceDescriptor {
            backends: attempt.backends,
            flags: wgpu::InstanceFlags::default(),
            backend_options: wgpu::BackendOptions {
                gl: wgpu::GlBackendOptions {
                    gles_minor_version: attempt.gles3_minor,
                },
                ..Default::default()
            },
        };
        let instance = wgpu::Instance::new(&descriptor);
        let adapter = block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::HighPerformance,
            force_fallback_adapter: false,
            compatible_surface: None,
        }))
        .ok_or(RenderError::NoAdapter(attempt.backends))?;

        let adapter_info = adapter.get_info();
        // 2x MSAA is only advertised when adapter-specific texture format
        // features are enabled; request it when available so the Balanced
        // quality tier's 2x attachment/pipeline is valid on mobile GPUs.
        let mut required_features = wgpu::Features::empty();
        if adapter
            .features()
            .contains(wgpu::Features::TEXTURE_ADAPTER_SPECIFIC_FORMAT_FEATURES)
        {
            required_features |= wgpu::Features::TEXTURE_ADAPTER_SPECIFIC_FORMAT_FEATURES;
        }
        let device_descriptor = wgpu::DeviceDescriptor {
            label: Some("vplib-render-device"),
            required_features,
            required_limits: wgpu::Limits::downlevel_defaults()
                .using_resolution(adapter.limits()),
            memory_hints: wgpu::MemoryHints::Performance,
        };
        let (device, queue) = block_on(adapter.request_device(&device_descriptor, None))?;

        // Report uncaptured wgpu validation/device errors via logcat instead of
        // panicking inside the JNI render thread. A panic here kills the surface
        // lifecycle worker and makes every later surfaceDestroyed handshake time out.
        device.on_uncaptured_error(Box::new(|err| {
            log::error!("wgpu uncaptured error: {err}");
        }));

        let active_backend = backend_label(adapter_info.backend);
        log::info!(
            "wgpu GPU backend active: {} ({:?}) | adapter={} | device_type={:?} | driver={} {}",
            active_backend,
            adapter_info.backend,
            adapter_info.name,
            adapter_info.device_type,
            adapter_info.driver,
            adapter_info.driver_info,
        );

        let used_gles_fallback = attempt.backends == wgpu::Backends::GL;
        if used_gles_fallback {
            log::warn!("Vulkan unavailable; running on GLES 3.2 fallback ({active_backend})");
        }

        Ok(Self {
            instance,
            adapter,
            device,
            queue,
            adapter_info,
            used_gles_fallback,
        })
    }

    pub fn instance(&self) -> &wgpu::Instance {
        &self.instance
    }

    pub fn adapter(&self) -> &wgpu::Adapter {
        &self.adapter
    }

    pub fn device(&self) -> &wgpu::Device {
        &self.device
    }

    pub fn queue(&self) -> &wgpu::Queue {
        &self.queue
    }

    pub fn adapter_info(&self) -> &wgpu::AdapterInfo {
        &self.adapter_info
    }

    pub fn backend_name(&self) -> &'static str {
        backend_label(self.adapter_info.backend)
    }

    pub fn used_gles_fallback(&self) -> bool {
        self.used_gles_fallback
    }
}

/// Human readable GPU backend name printed to Logcat.
pub fn backend_label(backend: wgpu::Backend) -> &'static str {
    match backend {
        wgpu::Backend::Vulkan => "Vulkan",
        wgpu::Backend::Gl => "GLES 3.2 (OpenGL ES)",
        wgpu::Backend::Dx12 => "DX12",
        wgpu::Backend::Metal => "Metal",
        wgpu::Backend::BrowserWebGpu => "WebGPU",
        _ => "Unknown",
    }
}

fn srgb_to_linear(channel: u8) -> f64 {
    let value = f64::from(channel) / 255.0;
    if value <= 0.04045 {
        value / 12.92
    } else {
        ((value + 0.055) / 1.055).powf(2.4)
    }
}

fn color_from_srgb(rgb: [u8; 3], target_is_srgb: bool) -> wgpu::Color {
    if target_is_srgb {
        wgpu::Color {
            r: srgb_to_linear(rgb[0]),
            g: srgb_to_linear(rgb[1]),
            b: srgb_to_linear(rgb[2]),
            a: 1.0,
        }
    } else {
        wgpu::Color {
            r: f64::from(rgb[0]) / 255.0,
            g: f64::from(rgb[1]) / 255.0,
            b: f64::from(rgb[2]) / 255.0,
            a: 1.0,
        }
    }
}

/// Prefer an sRGB swapchain format, otherwise accept the first supported one.
pub fn choose_surface_format(formats: &[wgpu::TextureFormat]) -> Option<wgpu::TextureFormat> {
    formats
        .iter()
        .copied()
        .find(wgpu::TextureFormat::is_srgb)
        .or_else(|| formats.first().copied())
}

/// Prefer FIFO (vsync) presentation; it is the only universally guaranteed mode.
pub fn choose_present_mode(modes: &[wgpu::PresentMode]) -> wgpu::PresentMode {
    if modes.is_empty() || modes.contains(&wgpu::PresentMode::Fifo) {
        wgpu::PresentMode::Fifo
    } else {
        modes[0]
    }
}

struct SurfaceState {
    // Drop order matters: wgpu::Surface must be dropped before the owning
    // ANativeWindow is released.
    surface: wgpu::Surface<'static>,
    config: wgpu::SurfaceConfiguration,
    logical_width: u32,
    logical_height: u32,
    sample_count: u32,
    msaa_texture: Option<wgpu::Texture>,
    msaa_view: Option<wgpu::TextureView>,
    depth_texture: wgpu::Texture,
    depth_view: wgpu::TextureView,
    _window: SurfaceWindow,
}

/// Device context plus at most one active swapchain and its depth buffer.
pub struct RendererContext {
    gpu: GpuContext,
    surface: Option<SurfaceState>,
    mode: RenderMode,
    frames_rendered: u64,
    surface_generation: u64,
    topology: LibraryTopology,
    camera: L1Camera,
    viewport_width: u32,
    viewport_height: u32,
    last_aspect: Option<f32>,
    selected: Option<HitTarget>,
    l1_pass: Option<L1Pass>,
    l1_format: Option<wgpu::TextureFormat>,
    l1_samples: u32,
    quality: AdaptiveQuality,
    last_frame: Instant,
    drag_pointer: Option<Vec2>,
    drag_last_time_ms: Option<i64>,
    drag_velocity: Vec2,
}

impl RendererContext {
    pub fn new() -> Result<Self, RenderError> {
        let topology = LibraryTopology::generate_l1();
        let camera = L1Camera::new(topology.bounds);
        Ok(Self {
            gpu: GpuContext::new()?,
            surface: None,
            mode: RenderMode::Library3D,
            frames_rendered: 0,
            surface_generation: 0,
            topology,
            camera,
            viewport_width: 1,
            viewport_height: 1,
            last_aspect: None,
            selected: None,
            l1_pass: None,
            l1_format: None,
            l1_samples: 0,
            quality: AdaptiveQuality::default(),
            last_frame: Instant::now(),
            drag_pointer: None,
            drag_last_time_ms: None,
            drag_velocity: Vec2::ZERO,
        })
    }

    pub fn gpu(&self) -> &GpuContext {
        &self.gpu
    }

    pub fn backend_name(&self) -> &'static str {
        self.gpu.backend_name()
    }

    pub fn mode(&self) -> RenderMode {
        self.mode
    }

    /// Switches between the 3D library and L3 reader pipeline slots.
    pub fn set_mode(&mut self, mode: RenderMode) {
        self.notify_activity();
        if self.mode != mode {
            log::info!("render mode switched: {} -> {}", self.mode, mode);
            self.mode = mode;
        }
    }

    /// Active quality tier (extremely high / balanced / power saver).
    pub fn quality_tier(&self) -> QualityTier {
        self.quality.tier()
    }

    /// Concrete profile for the active tier.
    pub fn quality_profile(&self) -> QualityProfile {
        self.quality.profile()
    }

    /// Target FPS for the next frame: 60 while active, 10 while idle.
    pub fn quality_target_fps(&self) -> u32 {
        self.quality.target_fps(Instant::now())
    }

    /// True when no camera/page gesture has happened for the idle timeout.
    pub fn quality_is_idle(&self) -> bool {
        self.quality.is_idle(Instant::now())
    }

    /// Records discrete interaction (tap, pinch, resize, mode change, page
    /// flip) and wakes the render loop from any idle throttle.
    pub fn notify_activity(&mut self) {
        let _ = self.quality.notify_activity(Instant::now());
    }

    /// Keeps the renderer at the active frame rate while the camera moves.
    pub fn set_camera_dragging(&mut self, dragging: bool) {
        self.quality.set_camera_moving(dragging, Instant::now());
    }

    /// Keeps the renderer at the active frame rate while the reader page is
    /// being dragged or its flip animation is running.
    pub fn set_page_dragging(&mut self, dragging: bool) {
        self.quality.set_page_dragging(dragging, Instant::now());
    }

    /// Signals one reader page-flip animation tick.
    pub fn notify_page_flip(&mut self) {
        let _ = self.quality.notify_page_flip(Instant::now());
    }

    pub fn topology(&self) -> &LibraryTopology {
        &self.topology
    }

    pub fn camera(&self) -> &L1Camera {
        &self.camera
    }

    pub fn selected_l1(&self) -> Option<HitTarget> {
        self.selected
    }

    fn set_viewport_size(&mut self, width: u32, height: u32) {
        let width = width.max(1);
        let height = height.max(1);
        self.viewport_width = width;
        self.viewport_height = height;
        let aspect = width as f32 / height as f32;
        let aspect_changed = match self.last_aspect {
            Some(previous) => (previous - aspect).abs() > 1.0e-3,
            None => true,
        };
        if aspect_changed {
            self.camera.fit_overview(&self.topology.bounds, aspect);
            self.last_aspect = Some(aspect);
            log::info!(
                "L1 overview fitted: viewport={}x{} aspect={:.3} distance={:.1}",
                width,
                height,
                aspect,
                self.camera.distance()
            );
        }
    }

    fn current_viewport(&self) -> (f32, f32) {
        // Touch coordinates arrive in logical view pixels, so raycasting and
        // camera gestures always use the logical viewport, never the possibly
        // downscaled (0.75x) swapchain extent.
        (self.viewport_width as f32, self.viewport_height as f32)
    }

    fn refresh_l1_highlight(&mut self) {
        if let Some(pass) = self.l1_pass.as_mut() {
            pass.set_highlight(&self.gpu.queue, &self.topology, self.selected);
        }
    }

    /// Picks the nearest L1 shelf group or landmark under a viewport tap and
    /// updates the gold selection outline. Returns the hit for callers/tests.
    pub fn handle_tap(&mut self, screen_x: f32, screen_y: f32) -> Option<LayoutHit> {
        self.notify_activity();
        let (width, height) = self.current_viewport();
        let Some(ray) = screen_point_to_ray(&self.camera, width, height, screen_x, screen_y)
        else {
            log::warn!(
                "L1 tap ignored: invalid viewport {}x{} or coordinates ({screen_x}, {screen_y})",
                width,
                height
            );
            return None;
        };
        let hit = self.topology.raycast(&ray);
        self.selected = hit.map(|result| result.target);
        self.refresh_l1_highlight();
        match hit {
            Some(result) => log::info!(
                "L1 tap at ({:.1}, {:.1}) selected {:?} at distance {:.2}",
                screen_x,
                screen_y,
                result.target,
                result.distance
            ),
            None => log::info!(
                "L1 tap at ({:.1}, {:.1}) missed all targets; highlight cleared",
                screen_x,
                screen_y
            ),
        }
        hit
    }

    /// Starts a single-finger pan at a logical viewport pixel. Stops inertia
    /// and keeps the camera locked to the pointer until release.
    pub fn handle_drag_begin(&mut self, x: f32, y: f32, time_ms: i64) {
        self.notify_activity();
        if !x.is_finite() || !y.is_finite() {
            self.drag_pointer = None;
            return;
        }
        self.camera.begin_drag();
        self.drag_pointer = Some(Vec2::new(x, y));
        self.drag_last_time_ms = Some(time_ms);
        self.drag_velocity = Vec2::ZERO;
    }

    /// Moves the camera so the ground point under the finger stays under the
    /// finger. Uses exact ray/ground-plane intersection instead of a linear
    /// pixel-to-world approximation, so the map tracks the finger at any zoom
    /// level and screen position. The fling velocity is sampled in the
    /// background and only applied after release.
    pub fn handle_drag(&mut self, x: f32, y: f32, time_ms: i64) {
        self.notify_activity();
        if !x.is_finite() || !y.is_finite() {
            return;
        }
        if !self.camera.is_dragging() {
            self.handle_drag_begin(x, y, time_ms);
            return;
        }
        let current = Vec2::new(x, y);
        let Some(previous) = self.drag_pointer.replace(current) else {
            self.drag_last_time_ms = Some(time_ms);
            return;
        };
        let previous_time = self.drag_last_time_ms.replace(time_ms);
        let (width, height) = self.current_viewport();
        let delta = self
            .camera
            .ground_point_at(previous.x, previous.y, width, height)
            .zip(self.camera.ground_point_at(current.x, current.y, width, height))
            .map(|(from, to)| from - to);
        let Some(delta) = delta.filter(|delta| delta.is_finite()) else {
            return;
        };
        self.camera.pan_world_immediate(delta.x, delta.y);

        let gap_seconds = previous_time
            .map(|previous_ms| (time_ms.saturating_sub(previous_ms)) as f32 / 1000.0)
            .filter(|gap| gap.is_finite() && *gap > 0.0);
        let dt = gap_seconds
            .map(|gap| gap.clamp(1.0 / 240.0, 0.1))
            .unwrap_or(1.0 / 60.0);
        let raw_velocity = delta / dt;
        if gap_seconds.map(|gap| gap > 0.08).unwrap_or(true) {
            self.drag_velocity = raw_velocity;
        } else {
            self.drag_velocity = self.drag_velocity * 0.35 + raw_velocity * 0.65;
        }
    }

    /// Ends a single-finger pan. A recent moving finger launches damped
    /// inertia; a stale or stationary gesture settles immediately.
    pub fn handle_drag_end(&mut self, time_ms: i64) {
        self.notify_activity();
        let stale = self
            .drag_last_time_ms
            .map(|last| time_ms.saturating_sub(last) > 80)
            .unwrap_or(true);
        self.drag_pointer = None;
        self.drag_last_time_ms = None;
        let velocity = self.drag_velocity;
        self.drag_velocity = Vec2::ZERO;
        if stale {
            self.camera.cancel_drag();
        } else {
            self.camera.set_velocity(velocity);
            self.camera.end_drag();
        }
    }

    /// Cancels an in-progress drag without launching inertia (e.g. when a
    /// second finger starts a pinch).
    pub fn handle_drag_cancel(&mut self) {
        self.notify_activity();
        self.drag_pointer = None;
        self.drag_last_time_ms = None;
        self.drag_velocity = Vec2::ZERO;
        self.camera.cancel_drag();
    }

    pub fn handle_pinch(&mut self, scale: f32, focus_x: f32, focus_y: f32) {
        self.notify_activity();
        // A pinch takes over from any single-finger pan; never let the pan's
        // release launch a stray fling.
        self.handle_drag_cancel();
        let (width, height) = self.current_viewport();
        self.camera.pinch(scale, focus_x, focus_y, width, height);
    }

    pub fn reset_camera(&mut self) {
        self.notify_activity();
        self.drag_pointer = None;
        self.drag_last_time_ms = None;
        self.drag_velocity = Vec2::ZERO;
        self.camera.reset_north();
        if let Some(aspect) = self.last_aspect {
            self.camera.fit_overview(&self.topology.bounds, aspect);
        }
    }

    pub fn is_surface_attached(&self) -> bool {
        self.surface.is_some()
    }

    pub fn surface_generation(&self) -> u64 {
        self.surface_generation
    }

    pub fn frames_rendered(&self) -> u64 {
        self.frames_rendered
    }

    pub fn configured_size(&self) -> Option<(u32, u32)> {
        self.surface
            .as_ref()
            .map(|state| (state.config.width, state.config.height))
    }

    pub fn surface_format(&self) -> Option<wgpu::TextureFormat> {
        self.surface.as_ref().map(|state| state.config.format)
    }

    /// Logical view size in platform pixels (before any quality render scale).
    pub fn logical_viewport_size(&self) -> (u32, u32) {
        (self.viewport_width, self.viewport_height)
    }

    /// Creates the swapchain and matching depth buffer from a platform window.
    pub fn attach_surface(
        &mut self,
        window: SurfaceWindow,
        width: u32,
        height: u32,
    ) -> Result<(), RenderError> {
        if self.surface.is_some() {
            log::warn!("attach_surface called while a previous surface is still attached");
            self.detach_surface();
        }

        let width = width.max(1);
        let height = height.max(1);
        self.notify_activity();
        self.set_viewport_size(width, height);
        let surface = create_wgpu_surface(&self.gpu.instance, &window)?;
        let capabilities = surface.get_capabilities(&self.gpu.adapter);
        let format = choose_surface_format(&capabilities.formats)
            .ok_or(RenderError::UnsupportedSurface)?;
        let present_mode = choose_present_mode(&capabilities.present_modes);
        let alpha_mode = capabilities
            .alpha_modes
            .first()
            .copied()
            .unwrap_or(wgpu::CompositeAlphaMode::Opaque);

        let profile = self.quality.profile();
        let (render_width, render_height) = profile.render_extent(width, height);
        let sample_count = supported_msaa_samples(
            &self.gpu.device,
            &self.gpu.adapter,
            format,
            DEPTH_FORMAT,
            profile.msaa_samples,
        );

        let config = wgpu::SurfaceConfiguration {
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            format,
            width: render_width,
            height: render_height,
            present_mode,
            desired_maximum_frame_latency: 2,
            alpha_mode,
            view_formats: Vec::new(),
        };
        surface.configure(&self.gpu.device, &config);
        let (msaa_texture, msaa_view) =
            create_msaa_color(&self.gpu.device, format, render_width, render_height, sample_count);
        let (depth_texture, depth_view) =
            create_depth_buffer(&self.gpu.device, render_width, render_height, sample_count);

        if self.l1_format != Some(format)
            || self.l1_pass.is_none()
            || self.l1_samples != sample_count
        {
            let pass = L1Pass::new_with_samples(
                &self.gpu.device,
                &self.gpu.queue,
                format,
                &self.topology,
                sample_count,
            );
            self.l1_pass = Some(pass);
            self.l1_format = Some(format);
            self.l1_samples = sample_count;
        }
        self.refresh_l1_highlight();

        self.surface = Some(SurfaceState {
            surface,
            config,
            logical_width: width,
            logical_height: height,
            sample_count,
            msaa_texture,
            msaa_view,
            depth_texture,
            depth_view,
            _window: window,
        });
        self.surface_generation = self.surface_generation.wrapping_add(1);
        log::info!(
            "wgpu surface attached (#{}) logical={}x{} render={}x{} msaa={} format={:?} present={:?} backend={}",
            self.surface_generation,
            width,
            height,
            render_width,
            render_height,
            sample_count,
            format,
            present_mode,
            self.backend_name(),
        );
        Ok(())
    }

    /// Reconfigures the swapchain and recreates the depth buffer after a
    /// viewport size change (for example screen rotation).
    pub fn resize(&mut self, width: u32, height: u32) -> Result<(), RenderError> {
        let width = width.max(1);
        let height = height.max(1);
        self.notify_activity();
        self.set_viewport_size(width, height);
        let Some(format) = self.surface.as_ref().map(|state| state.config.format) else {
            return Ok(());
        };
        let profile = self.quality.profile();
        let (render_width, render_height) = profile.render_extent(width, height);
        let desired_samples = supported_msaa_samples(
            &self.gpu.device,
            &self.gpu.adapter,
            format,
            DEPTH_FORMAT,
            profile.msaa_samples,
        );
        let mut reconfigured = false;
        let samples_changed = {
            let state = self.surface.as_mut().expect("surface checked above");
            state.logical_width = width;
            state.logical_height = height;
            let extent_changed =
                state.config.width != render_width || state.config.height != render_height;
            let samples_changed = state.sample_count != desired_samples;
            if extent_changed {
                state.config.width = render_width;
                state.config.height = render_height;
                state.surface.configure(&self.gpu.device, &state.config);
                reconfigured = true;
            }
            if extent_changed || samples_changed {
                state.sample_count = desired_samples;
                let (msaa_texture, msaa_view) = create_msaa_color(
                    &self.gpu.device,
                    format,
                    render_width,
                    render_height,
                    desired_samples,
                );
                state.msaa_texture = msaa_texture;
                state.msaa_view = msaa_view;
                let (depth_texture, depth_view) = create_depth_buffer(
                    &self.gpu.device,
                    render_width,
                    render_height,
                    desired_samples,
                );
                state.depth_texture = depth_texture;
                state.depth_view = depth_view;
            }
            samples_changed
        };

        if samples_changed
            || self.l1_format != Some(format)
            || self.l1_pass.is_none()
            || self.l1_samples != desired_samples
        {
            let pass = L1Pass::new_with_samples(
                &self.gpu.device,
                &self.gpu.queue,
                format,
                &self.topology,
                desired_samples,
            );
            self.l1_pass = Some(pass);
            self.l1_format = Some(format);
            self.l1_samples = desired_samples;
            self.refresh_l1_highlight();
        }
        if reconfigured {
            log::info!(
                "wgpu swapchain resized: logical={}x{} render={}x{} msaa={} format={:?}",
                width,
                height,
                render_width,
                render_height,
                desired_samples,
                format
            );
        }
        Ok(())
    }

    /// Switches quality tiers in place. The swapchain is never detached, so
    /// the next frame presents immediately without a black screen.
    pub fn set_quality_tier(&mut self, tier: QualityTier) -> QualityChange {
        let change = self.quality.set_tier(tier);
        if !change.changed {
            return change;
        }
        let profile = self.quality.profile();
        log::info!(
            "quality tier switched: {} -> {} (scale={:.2} msaa={} atlas={})",
            change.previous.slug(),
            change.current.slug(),
            profile.render_scale,
            profile.msaa_samples,
            profile.atlas_size
        );
        let Some(format) = self.surface.as_ref().map(|state| state.config.format) else {
            return change;
        };
        let (logical_width, logical_height) = self
            .surface
            .as_ref()
            .map(|state| (state.logical_width, state.logical_height))
            .unwrap_or((1, 1));
        let (render_width, render_height) = profile.render_extent(logical_width, logical_height);
        let desired_samples = supported_msaa_samples(
            &self.gpu.device,
            &self.gpu.adapter,
            format,
            DEPTH_FORMAT,
            profile.msaa_samples,
        );
        let (extent_changed, samples_changed) = {
            let state = self.surface.as_mut().expect("surface checked above");
            let extent_changed =
                state.config.width != render_width || state.config.height != render_height;
            let samples_changed = state.sample_count != desired_samples;
            if extent_changed {
                state.config.width = render_width;
                state.config.height = render_height;
                state.surface.configure(&self.gpu.device, &state.config);
            }
            if extent_changed || samples_changed {
                state.sample_count = desired_samples;
                let (msaa_texture, msaa_view) = create_msaa_color(
                    &self.gpu.device,
                    format,
                    render_width,
                    render_height,
                    desired_samples,
                );
                state.msaa_texture = msaa_texture;
                state.msaa_view = msaa_view;
                let (depth_texture, depth_view) = create_depth_buffer(
                    &self.gpu.device,
                    render_width,
                    render_height,
                    desired_samples,
                );
                state.depth_texture = depth_texture;
                state.depth_view = depth_view;
            }
            (extent_changed, samples_changed)
        };
        if samples_changed
            || self.l1_format != Some(format)
            || self.l1_pass.is_none()
            || self.l1_samples != desired_samples
        {
            let pass = L1Pass::new_with_samples(
                &self.gpu.device,
                &self.gpu.queue,
                format,
                &self.topology,
                desired_samples,
            );
            self.l1_pass = Some(pass);
            self.l1_format = Some(format);
            self.l1_samples = desired_samples;
            self.refresh_l1_highlight();
        }
        if extent_changed || samples_changed {
            log::info!(
                "wgpu surface reconfigured in place: render={}x{} msaa={} format={:?}",
                render_width,
                render_height,
                desired_samples,
                format
            );
        }
        change
    }

    /// Drops the swapchain before the Android surface is destroyed.
    pub fn detach_surface(&mut self) {
        if let Some(state) = self.surface.take() {
            let size = (state.config.width, state.config.height);
            let format = state.config.format;
            // Explicitly drop the wgpu surface before the ANativeWindow owner.
            drop(state);
            log::info!(
                "wgpu surface detached ({}x{} format={:?})",
                size.0,
                size.1,
                format
            );
        }
    }

    /// Records and presents one frame with the depth buffer bound. In
    /// `Library3D` mode the L1 overview pass renders on top of the clear frame.
    pub fn render_frame(&mut self) -> FrameOutcome {
        let now = Instant::now();
        let dt = now
            .saturating_duration_since(self.last_frame)
            .as_secs_f32();
        self.last_frame = now;
        if dt.is_finite() && dt > 0.0 {
            self.camera.update(dt.min(0.1));
        }

        let Self {
            gpu,
            surface,
            mode,
            frames_rendered,
            camera,
            l1_pass,
            ..
        } = self;
        let Some(state) = surface.as_mut() else {
            return FrameOutcome::NoSurface;
        };

        let aspect = state.config.width as f32 / state.config.height.max(1) as f32;
        if let Some(pass) = l1_pass.as_mut() {
            pass.poll_streaming(&gpu.device, &gpu.queue);
            pass.update_view_projection(&gpu.queue, camera.view_projection(aspect));
        }

        let output = match state.surface.get_current_texture() {
            Ok(frame) => frame,
            Err(wgpu::SurfaceError::Lost) => {
                log::warn!("wgpu surface lost; reconfiguring swapchain");
                state.surface.configure(&gpu.device, &state.config);
                return FrameOutcome::Reconfigured;
            }
            Err(wgpu::SurfaceError::Outdated) => {
                log::warn!("wgpu surface outdated; reconfiguring swapchain");
                state.surface.configure(&gpu.device, &state.config);
                return FrameOutcome::Reconfigured;
            }
            Err(wgpu::SurfaceError::Timeout) => {
                log::warn!("wgpu surface acquire timed out");
                return FrameOutcome::Timeout;
            }
            Err(wgpu::SurfaceError::OutOfMemory) => {
                log::error!("wgpu surface out of memory");
                return FrameOutcome::OutOfMemory;
            }
            Err(wgpu::SurfaceError::Other) => {
                log::error!("wgpu surface acquire failed with an unknown error");
                return FrameOutcome::Other;
            }
        };

        let view = output
            .texture
            .create_view(&wgpu::TextureViewDescriptor::default());
        let clear_color = mode.clear_color(state.config.format.is_srgb());
        let l1_for_pass = if *mode == RenderMode::Library3D {
            l1_pass.as_ref()
        } else {
            None
        };
        let (color_view, resolve_target, color_store_op): (
            &wgpu::TextureView,
            Option<&wgpu::TextureView>,
            wgpu::StoreOp,
        ) = if state.sample_count > 1 {
            let msaa_view = state
                .msaa_view
                .as_ref()
                .expect("multisampled surface must own an MSAA color view");
            (msaa_view, Some(&view), wgpu::StoreOp::Discard)
        } else {
            (&view, None, wgpu::StoreOp::Store)
        };
        let mut encoder = gpu
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("vplib-frame-encoder"),
            });
        {
            let mut render_pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some(match mode {
                    RenderMode::Library3D => "vplib-library3d-l1-pass",
                    RenderMode::ReaderL3 => "vplib-reader-l3-clear-pass",
                }),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: color_view,
                    resolve_target,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(clear_color),
                        store: color_store_op,
                    },
                })],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: &state.depth_view,
                    depth_ops: Some(wgpu::Operations {
                        load: wgpu::LoadOp::Clear(1.0),
                        store: wgpu::StoreOp::Discard,
                    }),
                    stencil_ops: None,
                }),
                timestamp_writes: None,
                occlusion_query_set: None,
            });
            if let Some(pass) = l1_for_pass {
                pass.render(&mut render_pass);
            }
        }
        gpu.queue.submit(Some(encoder.finish()));
        output.present();
        *frames_rendered = frames_rendered.wrapping_add(1);
        FrameOutcome::Presented
    }
}

fn create_depth_buffer(
    device: &wgpu::Device,
    width: u32,
    height: u32,
    sample_count: u32,
) -> (wgpu::Texture, wgpu::TextureView) {
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("vplib-depth-buffer"),
        size: wgpu::Extent3d {
            width: width.max(1),
            height: height.max(1),
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: sample_count.max(1),
        dimension: wgpu::TextureDimension::D2,
        format: DEPTH_FORMAT,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
        view_formats: &[],
    });
    let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
    (texture, view)
}

fn create_msaa_color(
    device: &wgpu::Device,
    format: wgpu::TextureFormat,
    width: u32,
    height: u32,
    sample_count: u32,
) -> (Option<wgpu::Texture>, Option<wgpu::TextureView>) {
    if sample_count <= 1 {
        return (None, None);
    }
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("vplib-msaa-color"),
        size: wgpu::Extent3d {
            width: width.max(1),
            height: height.max(1),
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
        view_formats: &[],
    });
    let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
    (Some(texture), Some(view))
}

/// Picks the highest MSAA sample count up to `requested` supported by both the
/// swapchain color format (with resolve support) and the depth format.
fn supported_msaa_samples(
    device: &wgpu::Device,
    adapter: &wgpu::Adapter,
    color_format: wgpu::TextureFormat,
    depth_format: wgpu::TextureFormat,
    requested: u32,
) -> u32 {
    let color = adapter.get_texture_format_features(color_format);
    let depth = adapter.get_texture_format_features(depth_format);
    let adapter_specific = device
        .features()
        .contains(wgpu::Features::TEXTURE_ADAPTER_SPECIFIC_FORMAT_FEATURES);
    effective_sample_count(requested, |count| {
        if count <= 1 {
            return true;
        }
        // WebGPU only guarantees 1x and 4x; counts such as 2x require the
        // adapter-specific format feature to be enabled on the device.
        if count != 4 && !adapter_specific {
            return false;
        }
        color.flags.sample_count_supported(count)
            && color
                .flags
                .contains(wgpu::TextureFormatFeatureFlags::MULTISAMPLE_RESOLVE)
            && depth.flags.sample_count_supported(count)
    })
}

#[cfg(target_os = "android")]
fn create_wgpu_surface(
    instance: &wgpu::Instance,
    window: &SurfaceWindow,
) -> Result<wgpu::Surface<'static>, RenderError> {
    use wgpu::rwh::{AndroidDisplayHandle, AndroidNdkWindowHandle, RawDisplayHandle, RawWindowHandle};

    let window_handle =
        AndroidNdkWindowHandle::new(std::ptr::NonNull::new(window.ptr().as_ptr().cast()).expect(
            "ANativeWindow pointer from ndk::NativeWindow must be non-null",
        ));
    let target = wgpu::SurfaceTargetUnsafe::RawHandle {
        raw_display_handle: RawDisplayHandle::Android(AndroidDisplayHandle::new()),
        raw_window_handle: RawWindowHandle::AndroidNdk(window_handle),
    };
    // SAFETY: window stays owned by the returned SurfaceState until after the
    // wgpu::Surface has been dropped.
    let surface = unsafe { instance.create_surface_unsafe(target) }?;
    Ok(surface)
}

#[cfg(not(target_os = "android"))]
fn create_wgpu_surface(
    _instance: &wgpu::Instance,
    _window: &SurfaceWindow,
) -> Result<wgpu::Surface<'static>, RenderError> {
    Err(RenderError::UnsupportedPlatform)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn backend_attempts_lock_platform_backend_then_primary_fallback() {
        let attempts = backend_attempts();
        #[cfg(target_os = "windows")]
        assert_eq!(attempts[0].backends, wgpu::Backends::DX12);
        #[cfg(target_os = "android")]
        assert_eq!(attempts[0].backends, wgpu::Backends::VULKAN);
        #[cfg(not(any(target_os = "windows", target_os = "android")))]
        assert_eq!(attempts[0].backends, wgpu::Backends::PRIMARY);
        assert_eq!(attempts[0].backends, select_optimal_backends());
        assert_eq!(attempts[1].backends, wgpu::Backends::PRIMARY);
    }

    #[test]
    fn empty_primary_adapter_falls_back_to_primary_once() {
        let plan = backend_attempts();
        let mut seen = Vec::new();
        let result: Result<&'static str, RenderError> = try_backend_attempts(&plan, |attempt| {
            seen.push(attempt.backends);
            if seen.len() == 1 {
                Err(RenderError::NoAdapter(attempt.backends))
            } else {
                Ok("fallback-adapter")
            }
        });
        assert_eq!(result.unwrap(), "fallback-adapter");
        assert_eq!(seen, vec![plan[0].backends, wgpu::Backends::PRIMARY]);

        let mut calls = 0;
        let failed: Result<(), RenderError> = try_backend_attempts(&plan, |attempt| {
            calls += 1;
            Err(RenderError::NoAdapter(attempt.backends))
        });
        assert_eq!(calls, 2);
        assert!(matches!(failed, Err(RenderError::NoAdapter(b)) if b == wgpu::Backends::PRIMARY));
    }

    #[test]
    fn format_selection_prefers_srgb_and_present_mode_prefers_fifo() {
        let formats = [
            wgpu::TextureFormat::Bgra8Unorm,
            wgpu::TextureFormat::Rgba8UnormSrgb,
            wgpu::TextureFormat::Bgra8UnormSrgb,
        ];
        assert_eq!(
            choose_surface_format(&formats),
            Some(wgpu::TextureFormat::Rgba8UnormSrgb)
        );
        let linear_only = [wgpu::TextureFormat::Bgra8Unorm];
        assert_eq!(
            choose_surface_format(&linear_only),
            Some(wgpu::TextureFormat::Bgra8Unorm)
        );
        assert_eq!(choose_surface_format(&[]), None);

        assert_eq!(
            choose_present_mode(&[wgpu::PresentMode::Immediate, wgpu::PresentMode::Fifo]),
            wgpu::PresentMode::Fifo
        );
        assert_eq!(
            choose_present_mode(&[wgpu::PresentMode::Mailbox]),
            wgpu::PresentMode::Mailbox
        );
        assert_eq!(choose_present_mode(&[]), wgpu::PresentMode::Fifo);
    }

    #[test]
    fn warm_wood_and_reader_colors_differ_and_encode_for_srgb_targets() {
        let wood_srgb = RenderMode::Library3D.clear_color(true);
        let wood_linear = RenderMode::Library3D.clear_color(false);
        // sRGB target stores linear values, which must be darker than raw bytes / 255.
        assert!(wood_srgb.r < wood_linear.r);
        assert!(wood_linear.r > wood_linear.g && wood_linear.g > wood_linear.b);
        assert_eq!(wood_srgb.a, 1.0);

        let reader = RenderMode::ReaderL3.clear_color(false);
        let wood = RenderMode::Library3D.clear_color(false);
        assert!(reader.r > wood.r && reader.g > wood.g && reader.b > wood.b);
        assert_eq!(RenderMode::default(), RenderMode::Library3D);
        assert_eq!(RenderMode::ReaderL3.label(), "ReaderL3");
    }

    #[test]
    fn block_on_resolves_ready_future() {
        let value = block_on(async { 40 + 2 });
        assert_eq!(value, 42);
    }
}
