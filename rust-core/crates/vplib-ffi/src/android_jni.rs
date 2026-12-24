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
use jni::objects::JObject;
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
    Drag { dx: f32, dy: f32, x: f32, y: f32 },
    Pinch { scale: f32, focus_x: f32, focus_y: f32 },
    Viewport { width: u32, height: u32 },
}

/// Per-view JNI state behind the opaque `jlong` handle returned by `nativeCreate`.
pub struct SurfaceBridge {
    lifecycle: Arc<SurfaceLifecycle>,
    events: Mutex<VecDeque<InputEvent>>,
    dropped_events: AtomicU64,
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
            events: Mutex::new(VecDeque::with_capacity(MAX_INPUT_EVENTS)),
            dropped_events: AtomicU64::new(0),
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
    _env: JNIEnv,
    _this: JObject,
) -> jlong {
    Box::into_raw(Box::new(SurfaceBridge::new())) as usize as jlong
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
pub extern "system" fn Java_com_vplib_ui_library3d_LibrarySurfaceView_nativeOnDrag(
    _env: JNIEnv,
    _this: JObject,
    handle: jlong,
    dx: jfloat,
    dy: jfloat,
    x: jfloat,
    y: jfloat,
) {
    if let Some(bridge) = bridge_from_handle(handle) {
        bridge.push_event(InputEvent::Drag { dx, dy, x, y });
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
        bridge.push_event(InputEvent::Drag { dx: 12.0, dy: -4.0, x: 100.0, y: 200.0 });
        bridge.push_event(InputEvent::Pinch { scale: 1.25, focus_x: 540.0, focus_y: 1200.0 });
        bridge.push_event(InputEvent::LongPress { x: 50.0, y: 60.0 });
        bridge.push_event(InputEvent::SingleTap { x: 70.0, y: 80.0 });

        let events = bridge.drain_events();
        assert_eq!(
            events,
            vec![
                InputEvent::Viewport { width: 1080, height: 2400 },
                InputEvent::Drag { dx: 12.0, dy: -4.0, x: 100.0, y: 200.0 },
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
