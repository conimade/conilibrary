//! Android JNI bridge for the 3D library surface.
//!
//! The critical invariant is the `surfaceDestroyed` handshake: Android may destroy
//! the `ANativeWindow` as soon as `SurfaceHolder.Callback.surfaceDestroyed` returns,
//! so that callback must block until the Rust render thread has dropped its
//! `wgpu::Surface`. The lifecycle below implements this handshake with a
//! `Mutex` + `Condvar`. Touch events are queued for the render thread.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};

#[cfg(target_os = "android")]
use vplib_scene::HitTarget;
#[cfg(target_os = "android")]
use vplib_renderer::{
    FrameOutcome, LoopControl, QualityTier, RenderCommand, RenderDelegate, RenderLoopConfig,
    RenderLoopHandle, RenderMode, RendererContext,
};

/// Lightweight Android Logcat logger for the `log` facade used by the
/// renderer and JNI bridge.
#[cfg(target_os = "android")]
mod android_log {
    use std::ffi::CString;
    use std::os::raw::{c_char, c_int};
    use std::sync::Once;

    #[link(name = "log")]
    extern "C" {
        fn __android_log_write(prio: c_int, tag: *const c_char, text: *const c_char) -> c_int;
    }

    struct AndroidLogger;

    impl log::Log for AndroidLogger {
        fn enabled(&self, metadata: &log::Metadata<'_>) -> bool {
            metadata.level() <= log::max_level()
        }

        fn log(&self, record: &log::Record<'_>) {
            if !self.enabled(record.metadata()) {
                return;
            }
            let priority: c_int = match record.level() {
                log::Level::Error => 6,
                log::Level::Warn => 5,
                log::Level::Info => 4,
                log::Level::Debug => 3,
                log::Level::Trace => 2,
            };
            // Static NUL-terminated tag: no panic path in the logger.
            let tag = b"VplibRender\0";
            let line = format!("{}: {}", record.target(), record.args()).replace('\0', " ");
            if let Ok(message) = CString::new(line) {
                // SAFETY: pointers are valid NUL-terminated strings for this call.
                unsafe {
                    __android_log_write(priority, tag.as_ptr() as *const c_char, message.as_ptr());
                }
            }
        }

        fn flush(&self) {}
    }

    static LOGGER: AndroidLogger = AndroidLogger;
    static INIT: Once = Once::new();

    pub fn init() {
        INIT.call_once(|| {
            let _ = log::set_logger(&LOGGER);
            log::set_max_level(log::LevelFilter::Info);
        });
    }
}

#[cfg(target_os = "android")]
use jni::objects::{GlobalRef, JObject, JValue};
#[cfg(target_os = "android")]
use jni::JavaVM;
#[cfg(target_os = "android")]
use jni::sys::{jfloat, jint, jlong};
#[cfg(target_os = "android")]
use jni::JNIEnv;
#[cfg(target_os = "android")]
use ndk::native_window::NativeWindow;

/// Maximum time `surfaceDestroyed` waits for a stuck render thread before
/// logging an error and returning (prevents an ANR deadlock).
pub const DEFAULT_SURFACE_RELEASE_TIMEOUT: Duration = Duration::from_secs(3);

/// Bound on queued input events when the render thread is not draining yet.
pub const MAX_INPUT_EVENTS: usize = 256;

#[cfg(target_os = "android")]
type PlatformWindow = NativeWindow;
#[cfg(not(target_os = "android"))]
type PlatformWindow = u64;

#[derive(Debug, Default)]
struct SurfaceState {
    pending_window: Option<PlatformWindow>,
    surface_in_use: bool,
    destroying: bool,
    generation: u64,
    attached_count: u64,
    destroy_wait_count: u64,
    release_timeout_count: u64,
}

/// Snapshot of surface lifecycle counters, useful for tests and diagnostics.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SurfaceStats {
    pub attached_count: u64,
    pub generation: u64,
    pub destroy_wait_count: u64,
    pub release_timeout_count: u64,
    pub surface_in_use: bool,
    pub has_pending_window: bool,
}

/// Coordinates `ANativeWindow` ownership between the Android UI thread and the
/// Rust render thread.
pub struct SurfaceLifecycle {
    state: Mutex<SurfaceState>,
    condvar: Condvar,
}

impl Default for SurfaceLifecycle {
    fn default() -> Self {
        Self::new()
    }
}

impl SurfaceLifecycle {
    pub fn new() -> Self {
        Self {
            state: Mutex::new(SurfaceState::default()),
            condvar: Condvar::new(),
        }
    }

    fn lock_state(&self) -> MutexGuard<'_, SurfaceState> {
        self.state.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// Called on the Android UI thread from `surfaceCreated`.
    ///
    /// Replaces any pending window that the render thread has not picked up yet.
    pub fn attach_window(&self, window: PlatformWindow) {
        let mut state = self.lock_state();
        if state.destroying {
            log::warn!("surface attach arrived while previous surface is still being destroyed");
            return;
        }
        if state.pending_window.is_some() {
            log::warn!("replacing unconsumed ANativeWindow from a previous surfaceCreated");
        }
        state.pending_window = Some(window);
        state.attached_count = state.attached_count.wrapping_add(1);
        self.condvar.notify_all();
    }

    /// Called by the render thread when it starts using a newly attached
    /// surface. The render thread must call `release_surface` after dropping
    /// its `wgpu::Surface` for that window.
    pub fn take_pending_window(&self) -> Option<PlatformWindow> {
        let mut state = self.lock_state();
        if state.destroying {
            return None;
        }
        let window = state.pending_window.take()?;
        state.surface_in_use = true;
        state.generation = state.generation.wrapping_add(1);
        Some(window)
    }

    /// Called by the render thread after it has dropped the `wgpu::Surface`
    /// (and any other resources derived from the `ANativeWindow`) created from
    /// `take_pending_window`.
    pub fn release_surface(&self) {
        let mut state = self.lock_state();
        state.surface_in_use = false;
        self.condvar.notify_all();
    }

    /// Called on the Android UI thread from `surfaceDestroyed`.
    ///
    /// Drops any pending (unconsumed) window, then blocks on the condvar until
    /// the render thread releases an in-use surface. Returns `true` if the
    /// surface is safe to destroy, `false` if the timeout elapsed first.
    pub fn destroy_surface(&self) -> bool {
        self.destroy_surface_timeout(DEFAULT_SURFACE_RELEASE_TIMEOUT)
    }

    /// Testable variant of `destroy_surface` with an explicit timeout.
    pub fn destroy_surface_timeout(&self, timeout: Duration) -> bool {
        let mut state = self.lock_state();
        state.destroying = true;
        // Release an unconsumed window immediately so its reference count drops.
        state.pending_window = None;

        if state.surface_in_use {
            state.destroy_wait_count = state.destroy_wait_count.wrapping_add(1);
            let deadline = Instant::now() + timeout;
            loop {
                if !state.surface_in_use {
                    break;
                }
                let now = Instant::now();
                if now >= deadline {
                    break;
                }
                let remaining = deadline.saturating_duration_since(now);
                let (guard, wait_result) = self
                    .condvar
                    .wait_timeout(state, remaining)
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                state = guard;
                if wait_result.timed_out() && state.surface_in_use {
                    break;
                }
            }
            if state.surface_in_use {
                state.release_timeout_count = state.release_timeout_count.wrapping_add(1);
                log::error!(
                    "timed out after {:?} waiting for render thread to release ANativeWindow",
                    timeout
                );
            }
        }

        let released = !state.surface_in_use;
        state.destroying = false;
        self.condvar.notify_all();
        released
    }

    /// Returns true while `surfaceDestroyed` is waiting for the render thread
    /// to release its surface.
    pub fn is_destroying(&self) -> bool {
        self.lock_state().destroying
    }

    pub fn stats(&self) -> SurfaceStats {
        let state = self.lock_state();
        SurfaceStats {
            attached_count: state.attached_count,
            generation: state.generation,
            destroy_wait_count: state.destroy_wait_count,
            release_timeout_count: state.release_timeout_count,
            surface_in_use: state.surface_in_use,
            has_pending_window: state.pending_window.is_some(),
        }
    }
}

/// Input events forwarded from Kotlin touch/gesture callbacks to Rust.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum InputEvent {
    SingleTap { x: f32, y: f32 },
    LongPress { x: f32, y: f32 },
    DragBegin { x: f32, y: f32, time_ms: i64 },
    Drag { x: f32, y: f32, time_ms: i64 },
    DragEnd { time_ms: i64 },
    DragCancel,
    Pinch { scale: f32, focus_x: f32, focus_y: f32 },
    Viewport { width: u32, height: u32 },
    /// Compose overlays (L2 shelf, L3 reader) report interactions so the
    /// shared wgpu render loop wakes from idle throttling and stays at 60fps.
    Activity,
}

/// Forwards a raw scene hit from the render thread back to the hosting Kotlin
/// [LibrarySurfaceView], which translates it into UI navigation events.
#[cfg(target_os = "android")]
struct SceneEventTarget {
    vm: JavaVM,
    listener: GlobalRef,
}

#[cfg(target_os = "android")]
#[derive(Default)]
struct SceneEventSink {
    target: Mutex<Option<SceneEventTarget>>,
}

#[cfg(target_os = "android")]
impl SceneEventSink {
    fn attach(&self, vm: JavaVM, listener: GlobalRef) {
        *self
            .target
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(SceneEventTarget { vm, listener });
    }

    fn deliver(&self, hit: vplib_scene::LayoutHit) {
        let target = self
            .target
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let attached = target.as_ref().map(|target| {
            (
                target.vm.attach_current_thread_as_daemon(),
                target.listener.clone(),
            )
        });
        let Some((env_result, listener)) = attached else {
            return;
        };
        let mut env = match env_result {
            Ok(env) => env,
            Err(err) => {
                log::warn!("failed to attach render thread for scene event delivery: {err}");
                return;
            }
        };
        let result = match hit.target {
            HitTarget::Landmark(landmark_id) => match env.new_string(landmark_id) {
                Ok(value) => env.call_method(
                    listener.as_obj(),
                    "onNativeLandmarkClicked",
                    "(Ljava/lang/String;)V",
                    &[JValue::Object(&value)],
                ),
                Err(err) => Err(err),
            },
            HitTarget::Shelf(shelf_id) => {
                log::info!("selected Shelf(id={shelf_id})");
                env.call_method(
                    listener.as_obj(),
                    "onNativeShelfSelected",
                    "(J)V",
                    &[JValue::Long(shelf_id as jlong)],
                )
            }
        };
        if let Err(err) = result {
            log::warn!("failed to deliver scene hit to Kotlin: {err}");
        }
    }
}

/// Per-view JNI state behind the opaque `jlong` handle returned by `nativeCreate`.
pub struct SurfaceBridge {
    lifecycle: Arc<SurfaceLifecycle>,
    events: Arc<Mutex<VecDeque<InputEvent>>>,
    dropped_events: Arc<AtomicU64>,
    #[cfg(target_os = "android")]
    render_loop: Mutex<Option<RenderLoopHandle>>,
    #[cfg(target_os = "android")]
    scene_events: Arc<SceneEventSink>,
}

impl Default for SurfaceBridge {
    fn default() -> Self {
        Self::new()
    }
}

impl SurfaceBridge {
    pub fn new() -> Self {
        Self {
            lifecycle: Arc::new(SurfaceLifecycle::new()),
            events: Arc::new(Mutex::new(VecDeque::with_capacity(MAX_INPUT_EVENTS))),
            dropped_events: Arc::new(AtomicU64::new(0)),
            #[cfg(target_os = "android")]
            render_loop: Mutex::new(None),
            #[cfg(target_os = "android")]
            scene_events: Arc::new(SceneEventSink::default()),
        }
    }

    /// Starts the dedicated wgpu render thread for this view. Called from
    /// `nativeCreate` on Android.
    #[cfg(target_os = "android")]
    pub fn start_renderer(&self) {
        let delegate = AndroidRenderDelegate::new(
            Arc::clone(&self.lifecycle),
            Arc::clone(&self.events),
            Arc::clone(&self.scene_events),
        );
        let handle = RenderLoopHandle::spawn(delegate, RenderLoopConfig::default());
        *self
            .render_loop
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(handle);
        log::info!("render thread started for LibrarySurfaceView");
    }

    /// Stops the render thread gracefully so it detaches its wgpu surface
    /// before the JNI handle is freed.
    #[cfg(target_os = "android")]
    pub fn stop_renderer(&self) {
        let handle = self
            .render_loop
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .take();
        if let Some(handle) = handle {
            let stopped = handle.shutdown(Duration::from_secs(2));
            if stopped {
                log::info!("render thread stopped cleanly");
            } else {
                log::error!("render thread did not stop before nativeDestroy timeout");
            }
        }
    }

    pub fn lifecycle(&self) -> &Arc<SurfaceLifecycle> {
        &self.lifecycle
    }

    pub fn push_event(&self, event: InputEvent) {
        let mut events = self
            .events
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if events.len() >= MAX_INPUT_EVENTS {
            events.pop_front();
            self.dropped_events.fetch_add(1, Ordering::Relaxed);
        }
        events.push_back(event);
    }

    /// Drains queued input events in arrival order for the render thread.
    pub fn drain_events(&self) -> Vec<InputEvent> {
        let mut events = self
            .events
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        events.drain(..).collect()
    }

    pub fn dropped_event_count(&self) -> u64 {
        self.dropped_events.load(Ordering::Relaxed)
    }
}

/// Render thread delegate that bridges the Android surface lifecycle and
/// queued touch events into the wgpu renderer.
#[cfg(target_os = "android")]
struct AndroidRenderDelegate {
    lifecycle: Arc<SurfaceLifecycle>,
    events: Arc<Mutex<VecDeque<InputEvent>>>,
    scene_events: Arc<SceneEventSink>,
    context: Option<RendererContext>,
    owns_surface: bool,
    mode: RenderMode,
    width: u32,
    height: u32,
    surface_frames: u64,
    quality_tier: QualityTier,
}

#[cfg(target_os = "android")]
impl AndroidRenderDelegate {
    fn new(
        lifecycle: Arc<SurfaceLifecycle>,
        events: Arc<Mutex<VecDeque<InputEvent>>>,
        scene_events: Arc<SceneEventSink>,
    ) -> Self {
        Self {
            lifecycle,
            events,
            scene_events,
            context: None,
            owns_surface: false,
            mode: RenderMode::Library3D,
            width: 0,
            height: 0,
            surface_frames: 0,
            quality_tier: QualityTier::default(),
        }
    }

    fn drain_input(&mut self) {
        let incoming: Vec<InputEvent> = {
            let mut queue = self
                .events
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            queue.drain(..).collect()
        };
        let had_input = !incoming.is_empty();
        for event in incoming {
            match event {
                InputEvent::Viewport { width, height } => self.apply_viewport(width, height),
                InputEvent::SingleTap { x, y } => {
                    let hit = self.context.as_mut().and_then(|context| {
                        if context.mode() == RenderMode::Library3D {
                            context.handle_tap(x, y)
                        } else {
                            None
                        }
                    });
                    if let Some(hit) = hit {
                        self.scene_events.deliver(hit);
                    }
                }
                InputEvent::DragBegin { x, y, time_ms } => {
                    if let Some(context) = self.context.as_mut() {
                        if context.mode() == RenderMode::Library3D {
                            context.handle_drag_begin(x, y, time_ms);
                        }
                    }
                }
                InputEvent::Drag { x, y, time_ms } => {
                    if let Some(context) = self.context.as_mut() {
                        if context.mode() == RenderMode::Library3D {
                            context.handle_drag(x, y, time_ms);
                        }
                    }
                }
                InputEvent::DragEnd { time_ms } => {
                    if let Some(context) = self.context.as_mut() {
                        if context.mode() == RenderMode::Library3D {
                            context.handle_drag_end(time_ms);
                        }
                    }
                }
                InputEvent::DragCancel => {
                    if let Some(context) = self.context.as_mut() {
                        if context.mode() == RenderMode::Library3D {
                            context.handle_drag_cancel();
                        }
                    }
                }
                InputEvent::Pinch {
                    scale,
                    focus_x,
                    focus_y,
                } => {
                    if let Some(context) = self.context.as_mut() {
                        if context.mode() == RenderMode::Library3D {
                            context.handle_pinch(scale, focus_x, focus_y);
                        }
                    }
                }
                InputEvent::LongPress { .. } => {}
                InputEvent::Activity => {}
            }
        }
        if had_input {
            if let Some(context) = self.context.as_mut() {
                context.notify_activity();
            }
        }
    }

    fn apply_viewport(&mut self, width: u32, height: u32) {
        if width == 0 || height == 0 {
            return;
        }
        self.width = width;
        self.height = height;
        if let Some(context) = self.context.as_mut() {
            if let Err(err) = context.resize(width, height) {
                log::warn!("wgpu resize failed: {err}");
            }
        }
    }

    fn ensure_context(&mut self) -> bool {
        if self.context.is_some() {
            return true;
        }
        match RendererContext::new() {
            Ok(mut context) => {
                context.set_mode(self.mode);
                let change = context.set_quality_tier(self.quality_tier);
                log::info!(
                    "wgpu renderer initialized: backend={} adapter={} quality={} (changed={})",
                    context.backend_name(),
                    context.gpu().adapter_info().name,
                    change.current.slug(),
                    change.changed
                );
                self.context = Some(context);
                true
            }
            Err(err) => {
                log::error!("failed to initialize wgpu renderer: {err}");
                false
            }
        }
    }

    fn attach_window(&mut self, window: PlatformWindow) {
        self.owns_surface = true;
        self.surface_frames = 0;

        let window_width = u32::try_from(window.width()).unwrap_or(1).max(1);
        let window_height = u32::try_from(window.height()).unwrap_or(1).max(1);
        let width = if self.width > 0 { self.width } else { window_width };
        let height = if self.height > 0 { self.height } else { window_height };

        if !self.ensure_context() {
            self.release_owned_surface("wgpu initialization failed");
            return;
        }
        if self.lifecycle.is_destroying() {
            self.release_owned_surface("destroy requested before surface attach");
            return;
        }
        let Some(context) = self.context.as_mut() else {
            self.release_owned_surface("renderer context missing");
            return;
        };
        match context.attach_surface(window, width, height) {
            Ok(()) => {
                log::info!(
                    "render surface ready {}x{} on {} ({})",
                    width,
                    height,
                    context.backend_name(),
                    context
                        .surface_format()
                        .map(|format| format!("{format:?}"))
                        .unwrap_or_else(|| "unknown".to_string())
                );
            }
            Err(err) => {
                log::error!("failed to attach wgpu surface: {err}");
                self.release_owned_surface("surface attach failed");
            }
        }
    }

    fn release_owned_surface(&mut self, reason: &str) {
        if let Some(context) = self.context.as_mut() {
            context.detach_surface();
        }
        self.lifecycle.release_surface();
        self.owns_surface = false;
        self.surface_frames = 0;
        log::info!("render surface released: {reason}");
    }

    fn record_frame(
        &mut self,
        outcome: FrameOutcome,
        mode: RenderMode,
        backend: &'static str,
        size: Option<(u32, u32)>,
    ) {
        match outcome {
            FrameOutcome::Presented => {
                if self.surface_frames == 0 {
                    let dimensions = size
                        .map(|(width, height)| format!("{width}x{height}"))
                        .unwrap_or_else(|| "unknown".to_string());
                    log::info!(
                        "presented first frame ({mode} mode, {dimensions}) on {backend}"
                    );
                }
                self.surface_frames = self.surface_frames.saturating_add(1);
            }
            FrameOutcome::Reconfigured | FrameOutcome::Timeout | FrameOutcome::NoSurface => {}
            FrameOutcome::OutOfMemory | FrameOutcome::Other => {
                log::error!("wgpu frame presentation failed: {outcome:?}");
            }
        }
    }
}

#[cfg(target_os = "android")]
impl RenderDelegate for AndroidRenderDelegate {
    fn on_command(&mut self, command: RenderCommand) {
        match command {
            RenderCommand::SetMode(mode) => {
                self.mode = mode;
                if let Some(context) = self.context.as_mut() {
                    context.set_mode(mode);
                }
            }
            RenderCommand::Resize { width, height } => self.apply_viewport(width, height),
            RenderCommand::RequestRedraw => {}
            RenderCommand::SetQuality(tier) => {
                self.quality_tier = tier;
                if let Some(context) = self.context.as_mut() {
                    let change = context.set_quality_tier(tier);
                    log::info!(
                        "render quality command: {} -> {} (changed={})",
                        change.previous.slug(),
                        change.current.slug(),
                        change.changed
                    );
                }
            }
        }
    }

    fn on_frame(&mut self) -> LoopControl {
        self.drain_input();

        if self.owns_surface && self.lifecycle.is_destroying() {
            self.release_owned_surface("surfaceDestroyed");
        }

        if !self.owns_surface {
            if let Some(window) = self.lifecycle.take_pending_window() {
                self.attach_window(window);
            }
        }

        if self.owns_surface && !self.lifecycle.is_destroying() {
            let frame_info = self.context.as_mut().map(|context| {
                let outcome = context.render_frame();
                (
                    outcome,
                    context.mode(),
                    context.backend_name(),
                    context.configured_size(),
                )
            });
            if let Some((outcome, mode, backend, size)) = frame_info {
                self.record_frame(outcome, mode, backend, size);
            }
        }

        LoopControl::Continue
    }

    fn target_fps(&self) -> Option<u32> {
        if self.owns_surface {
            self.context
                .as_ref()
                .map(|context| context.quality_target_fps())
        } else {
            None
        }
    }

    fn on_exit(&mut self) {
        if self.owns_surface {
            self.release_owned_surface("render loop exit");
        }
        log::info!("render thread exited");
    }
}

#[cfg(target_os = "android")]
fn bridge_from_handle<'a>(handle: jlong) -> Option<&'a SurfaceBridge> {
    if handle == 0 {
        None
    } else {
        // SAFETY: handle was produced by `nativeCreate` and is only freed by
        // `nativeDestroy`; Kotlin always calls lifecycle methods before destroy.
        Some(unsafe { &*(handle as usize as *const SurfaceBridge) })
    }
}

#[cfg(target_os = "android")]
#[no_mangle]
pub extern "system" fn Java_com_vplib_ui_library3d_LibrarySurfaceView_nativeCreate(
    env: JNIEnv,
    this: JObject,
) -> jlong {
    android_log::init();
    let bridge = Box::new(SurfaceBridge::new());
    match (env.get_java_vm(), env.new_global_ref(this)) {
        (Ok(vm), Ok(listener)) => bridge.scene_events.attach(vm, listener),
        (Err(err), _) => log::warn!("failed to obtain JavaVM for scene events: {err}"),
        (_, Err(err)) => log::warn!("failed to pin LibrarySurfaceView for scene events: {err}"),
    }
    bridge.start_renderer();
    Box::into_raw(bridge) as usize as jlong
}

#[cfg(target_os = "android")]
#[no_mangle]
pub extern "system" fn Java_com_vplib_ui_library3d_LibrarySurfaceView_nativeDestroy(
    _env: JNIEnv,
    _this: JObject,
    handle: jlong,
) {
    if handle == 0 {
        return;
    }
    // SAFETY: handle is the pointer returned by `nativeCreate` and is destroyed once.
    let bridge = unsafe { Box::from_raw(handle as usize as *mut SurfaceBridge) };
    bridge.stop_renderer();
    let _ = bridge.lifecycle.destroy_surface();
}

#[cfg(target_os = "android")]
#[no_mangle]
pub extern "system" fn Java_com_vplib_ui_library3d_LibrarySurfaceView_nativeSurfaceCreated(
    env: JNIEnv,
    _this: JObject,
    handle: jlong,
    surface: JObject,
) {
    let Some(bridge) = bridge_from_handle(handle) else {
        log::error!("nativeSurfaceCreated called with null handle");
        return;
    };
    let raw_env = env.get_raw();
    // SAFETY: `surface` is a valid local reference to android.view.Surface for
    // the duration of this JNI call; from_surface acquires its own ANativeWindow ref.
    let window = unsafe { NativeWindow::from_surface(raw_env, surface.as_raw()) };
    match window {
        Some(window) => bridge.lifecycle.attach_window(window),
        None => log::error!("ANativeWindow_fromSurface returned null; surface was already invalid"),
    }
}

#[cfg(target_os = "android")]
#[no_mangle]
pub extern "system" fn Java_com_vplib_ui_library3d_LibrarySurfaceView_nativeSurfaceDestroyed(
    _env: JNIEnv,
    _this: JObject,
    handle: jlong,
) {
    let Some(bridge) = bridge_from_handle(handle) else {
        return;
    };
    let released = bridge.lifecycle.destroy_surface();
    if !released {
        log::warn!("surfaceDestroyed returning after timeout; render thread did not release surface");
    }
}

#[cfg(target_os = "android")]
#[no_mangle]
pub extern "system" fn Java_com_vplib_ui_library3d_LibrarySurfaceView_nativeOnSizeChanged(
    _env: JNIEnv,
    _this: JObject,
    handle: jlong,
    width: jint,
    height: jint,
) {
    if let Some(bridge) = bridge_from_handle(handle) {
        bridge.push_event(InputEvent::Viewport {
            width: u32::try_from(width).unwrap_or(0),
            height: u32::try_from(height).unwrap_or(0),
        });
    }
}

#[cfg(target_os = "android")]
#[no_mangle]
pub extern "system" fn Java_com_vplib_ui_library3d_LibrarySurfaceView_nativeOnSingleTap(
    _env: JNIEnv,
    _this: JObject,
    handle: jlong,
    x: jfloat,
    y: jfloat,
) {
    if let Some(bridge) = bridge_from_handle(handle) {
        bridge.push_event(InputEvent::SingleTap { x, y });
    }
}

#[cfg(target_os = "android")]
#[no_mangle]
pub extern "system" fn Java_com_vplib_ui_library3d_LibrarySurfaceView_nativeOnLongPress(
    _env: JNIEnv,
    _this: JObject,
    handle: jlong,
    x: jfloat,
    y: jfloat,
) {
    if let Some(bridge) = bridge_from_handle(handle) {
        bridge.push_event(InputEvent::LongPress { x, y });
    }
}

#[cfg(target_os = "android")]
#[no_mangle]
pub extern "system" fn Java_com_vplib_ui_library3d_LibrarySurfaceView_nativeOnDragBegin(
    _env: JNIEnv,
    _this: JObject,
    handle: jlong,
    x: jfloat,
    y: jfloat,
    time_ms: jlong,
) {
    if let Some(bridge) = bridge_from_handle(handle) {
        bridge.push_event(InputEvent::DragBegin { x, y, time_ms });
    }
}

#[cfg(target_os = "android")]
#[no_mangle]
pub extern "system" fn Java_com_vplib_ui_library3d_LibrarySurfaceView_nativeOnDrag(
    _env: JNIEnv,
    _this: JObject,
    handle: jlong,
    x: jfloat,
    y: jfloat,
    time_ms: jlong,
) {
    if let Some(bridge) = bridge_from_handle(handle) {
        bridge.push_event(InputEvent::Drag { x, y, time_ms });
    }
}

#[cfg(target_os = "android")]
#[no_mangle]
pub extern "system" fn Java_com_vplib_ui_library3d_LibrarySurfaceView_nativeOnDragEnd(
    _env: JNIEnv,
    _this: JObject,
    handle: jlong,
    time_ms: jlong,
) {
    if let Some(bridge) = bridge_from_handle(handle) {
        bridge.push_event(InputEvent::DragEnd { time_ms });
    }
}

#[cfg(target_os = "android")]
#[no_mangle]
pub extern "system" fn Java_com_vplib_ui_library3d_LibrarySurfaceView_nativeOnDragCancel(
    _env: JNIEnv,
    _this: JObject,
    handle: jlong,
) {
    if let Some(bridge) = bridge_from_handle(handle) {
        bridge.push_event(InputEvent::DragCancel);
    }
}

#[cfg(target_os = "android")]
#[no_mangle]
pub extern "system" fn Java_com_vplib_ui_library3d_LibrarySurfaceView_nativeOnPinch(
    _env: JNIEnv,
    _this: JObject,
    handle: jlong,
    scale: jfloat,
    focus_x: jfloat,
    focus_y: jfloat,
) {
    if let Some(bridge) = bridge_from_handle(handle) {
        bridge.push_event(InputEvent::Pinch {
            scale,
            focus_x,
            focus_y,
        });
    }
}

#[cfg(target_os = "android")]
#[no_mangle]
pub extern "system" fn Java_com_vplib_ui_library3d_LibrarySurfaceView_nativeOnUserActivity(
    _env: JNIEnv,
    _this: JObject,
    handle: jlong,
) {
    if let Some(bridge) = bridge_from_handle(handle) {
        bridge.push_event(InputEvent::Activity);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;
    use std::thread;

    #[test]
    fn destroy_without_render_worker_completes_immediately_and_drops_pending() {
        let lifecycle = SurfaceLifecycle::new();
        lifecycle.attach_window(0x1000);

        let started = Instant::now();
        let released = lifecycle.destroy_surface_timeout(Duration::from_secs(1));
        let elapsed = started.elapsed();

        assert!(released);
        assert!(elapsed < Duration::from_millis(200), "elapsed = {elapsed:?}");
        assert!(lifecycle.take_pending_window().is_none());
        let stats = lifecycle.stats();
        assert_eq!(stats.attached_count, 1);
        assert_eq!(stats.generation, 0);
        assert!(!stats.surface_in_use);
        assert!(!stats.has_pending_window);
        assert_eq!(stats.destroy_wait_count, 0);
    }

    #[test]
    fn destroy_waits_for_render_thread_release() {
        let lifecycle = Arc::new(SurfaceLifecycle::new());
        lifecycle.attach_window(0x2000);
        let window = lifecycle.take_pending_window();
        assert_eq!(window, Some(0x2000));
        assert!(lifecycle.stats().surface_in_use);

        let (tx, rx) = mpsc::channel();
        let thread_lifecycle = Arc::clone(&lifecycle);
        let handle = thread::spawn(move || {
            let released = thread_lifecycle.destroy_surface_timeout(Duration::from_secs(2));
            tx.send(released).unwrap();
        });

        // The destroy call must remain blocked while the render thread owns the surface.
        assert!(rx.recv_timeout(Duration::from_millis(150)).is_err());
        assert!(lifecycle.stats().destroy_wait_count >= 1);

        // Releasing the surface from the "render thread" wakes surfaceDestroyed.
        lifecycle.release_surface();
        assert_eq!(rx.recv_timeout(Duration::from_secs(1)), Ok(true));
        handle.join().unwrap();
        assert!(!lifecycle.stats().surface_in_use);
        assert_eq!(lifecycle.stats().release_timeout_count, 0);
    }

    #[test]
    fn destroy_times_out_when_render_thread_never_releases() {
        let lifecycle = SurfaceLifecycle::new();
        lifecycle.attach_window(0x3000);
        assert_eq!(lifecycle.take_pending_window(), Some(0x3000));

        assert!(!lifecycle.destroy_surface_timeout(Duration::from_millis(40)));
        let stats = lifecycle.stats();
        assert_eq!(stats.release_timeout_count, 1);
        assert!(stats.surface_in_use);

        // A late release lets the next destroy succeed.
        lifecycle.release_surface();
        assert!(lifecycle.destroy_surface_timeout(Duration::from_millis(40)));
        assert!(!lifecycle.stats().surface_in_use);
    }

    #[test]
    fn fifteen_attach_release_cycles_mirror_screen_rotation_stress() {
        let lifecycle = Arc::new(SurfaceLifecycle::new());
        for cycle in 0..15u64 {
            lifecycle.attach_window(0x4000 + cycle);
            let window = lifecycle.take_pending_window();
            assert_eq!(window, Some(0x4000 + cycle));

            let destroy_lifecycle = Arc::clone(&lifecycle);
            let release_lifecycle = Arc::clone(&lifecycle);
            let destroy_thread = thread::spawn(move || {
                destroy_lifecycle.destroy_surface_timeout(Duration::from_secs(1))
            });
            let release_thread = thread::spawn(move || {
                thread::sleep(Duration::from_millis(5));
                release_lifecycle.release_surface();
            });
            assert!(destroy_thread.join().unwrap());
            release_thread.join().unwrap();
        }
        let stats = lifecycle.stats();
        assert_eq!(stats.attached_count, 15);
        assert_eq!(stats.generation, 15);
        assert_eq!(stats.release_timeout_count, 0);
        assert!(!stats.surface_in_use);
    }

    #[test]
    fn bridge_forwards_gesture_events_in_order() {
        let bridge = SurfaceBridge::new();
        bridge.push_event(InputEvent::Viewport { width: 1080, height: 2400 });
        bridge.push_event(InputEvent::DragBegin {
            x: 90.0,
            y: 204.0,
            time_ms: 1000,
        });
        bridge.push_event(InputEvent::Drag {
            x: 100.0,
            y: 200.0,
            time_ms: 1016,
        });
        bridge.push_event(InputEvent::DragEnd { time_ms: 1032 });
        bridge.push_event(InputEvent::DragCancel);
        bridge.push_event(InputEvent::Pinch { scale: 1.25, focus_x: 540.0, focus_y: 1200.0 });
        bridge.push_event(InputEvent::LongPress { x: 50.0, y: 60.0 });
        bridge.push_event(InputEvent::SingleTap { x: 70.0, y: 80.0 });

        let events = bridge.drain_events();
        assert_eq!(
            events,
            vec![
                InputEvent::Viewport { width: 1080, height: 2400 },
                InputEvent::DragBegin {
                    x: 90.0,
                    y: 204.0,
                    time_ms: 1000,
                },
                InputEvent::Drag {
                    x: 100.0,
                    y: 200.0,
                    time_ms: 1016,
                },
                InputEvent::DragEnd { time_ms: 1032 },
                InputEvent::DragCancel,
                InputEvent::Pinch { scale: 1.25, focus_x: 540.0, focus_y: 1200.0 },
                InputEvent::LongPress { x: 50.0, y: 60.0 },
                InputEvent::SingleTap { x: 70.0, y: 80.0 },
            ]
        );
        assert!(bridge.drain_events().is_empty());
    }

    #[test]
    fn bridge_bounds_queue_and_counts_dropped_events() {
        let bridge = SurfaceBridge::new();
        for i in 0..(MAX_INPUT_EVENTS + 10) {
            bridge.push_event(InputEvent::SingleTap {
                x: i as f32,
                y: 0.0,
            });
        }
        assert_eq!(bridge.dropped_event_count(), 10);
        let events = bridge.drain_events();
        assert_eq!(events.len(), MAX_INPUT_EVENTS);
        assert_eq!(events[0], InputEvent::SingleTap { x: 10.0, y: 0.0 });
        assert_eq!(
            events[MAX_INPUT_EVENTS - 1],
            InputEvent::SingleTap {
                x: (MAX_INPUT_EVENTS + 9) as f32,
                y: 0.0
            }
        );
    }
}
