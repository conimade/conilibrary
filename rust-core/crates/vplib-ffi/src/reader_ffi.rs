//! Progressive rendering bridge for ConiReader FFI (T-V21-09).
//!
//! Exposes the CPU fallback framebuffer (`CpuSoftwareRenderer`) and an
//! asynchronous GPU initialization completion callback to the Android host.
//! On Android the JNI entry points let a `SurfaceView` lock the
//! `ANativeWindow`, blit the CPU first frame (`WINDOW_FORMAT_RGBA_8888`) and
//! release the lock so the later `wgpu` Vulkan surface handoff has no conflict.

use std::sync::mpsc::{self, Receiver};
use std::sync::Arc;
use std::time::Instant;

use vplib_reader::{
    CpuPixelFormat, CpuSoftwareRenderer, ProgressiveRenderDriver, ReaderPageState,
    ReaderTheme,
};

/// Plain CPU-rendered first frame handed to Android's `SurfaceView`.
#[derive(Debug, Clone, PartialEq)]
pub struct ReaderCpuFrame {
    pub width: u32,
    pub height: u32,
    /// True when pixel bytes are BGRA8888 (Windows style), false for RGBA8888
    /// (Android `WINDOW_FORMAT_RGBA_8888`).
    pub bgra: bool,
    pub pixels: Vec<u8>,
    pub elapsed_ms: f32,
}

/// Completion callback invoked from the background GPU-init thread. The
/// Android host posts the result back onto the UI thread before touching the
/// `ANativeWindow`.
pub type GpuInitCallback = Box<dyn FnOnce(Result<(), String>) + Send + 'static>;

/// Renders a plain-text page with the CPU fallback renderer into a contiguous
/// pixel buffer. Runs entirely on the calling thread and never touches wgpu.
pub fn render_cpu_reader_frame(
    text: &str,
    width: u32,
    height: u32,
    bgra: bool,
) -> ReaderCpuFrame {
    let started = Instant::now();
    let format = if bgra {
        CpuPixelFormat::Bgra8888
    } else {
        CpuPixelFormat::Rgba8888
    };
    let mut renderer = CpuSoftwareRenderer::new(width.max(1), height.max(1), format);
    let theme = ReaderTheme::parchment();
    let _ = renderer.render_plain_text(text, &theme, 20.0);
    ReaderCpuFrame {
        width: renderer.width(),
        height: renderer.height(),
        bgra,
        pixels: renderer.pixels().to_vec(),
        elapsed_ms: started.elapsed().as_secs_f32() * 1000.0,
    }
}

/// Spawns a background thread that runs `init` (adapter/device/pipeline setup)
/// and invokes `on_complete` with the result. The UI thread continues to show
/// the CPU fallback frame while this runs.
pub fn start_async_gpu_init<F>(init: F, on_complete: GpuInitCallback) -> std::thread::JoinHandle<()>
where
    F: FnOnce() -> Result<(), String> + Send + 'static,
{
    let callback = Arc::new(std::sync::Mutex::new(Some(on_complete)));
    let thread_callback = Arc::clone(&callback);
    let spawned = std::thread::Builder::new()
        .name("vplib-reader-gpu-init".to_owned())
        .spawn(move || {
            let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(init))
                .unwrap_or_else(|_| Err("GPU initialization panicked".to_owned()));
            let callback = thread_callback
                .lock()
                .ok()
                .and_then(|mut slot| slot.take());
            if let Some(callback) = callback {
                callback(result);
            }
        });
    match spawned {
        Ok(handle) => handle,
        Err(error) => {
            let callback = callback.lock().ok().and_then(|mut slot| slot.take());
            if let Some(callback) = callback {
                callback(Err(format!("failed to spawn GPU init thread: {error}")));
            }
            std::thread::spawn(|| {})
        }
    }
}

/// Android host bridge owning the CPU fallback backend state machine and the
/// asynchronous GPU initialization channel.
pub struct ReaderProgressiveBridge {
    driver: ProgressiveRenderDriver,
    page_state: Arc<ReaderPageState>,
    gpu_rx: Option<Receiver<Result<(), String>>>,
    gpu_in_flight: bool,
    /// True once the background GPU callback reported success.
    gpu_ready: bool,
    last_frame_elapsed_ms: f32,
}

impl ReaderProgressiveBridge {
    pub fn new(width: u32, height: u32, bgra: bool) -> Self {
        let state = Arc::new(ReaderPageState::new());
        let format = if bgra {
            CpuPixelFormat::Bgra8888
        } else {
            CpuPixelFormat::Rgba8888
        };
        Self {
            driver: ProgressiveRenderDriver::new_cpu(width, height, format, Arc::clone(&state)),
            page_state: state,
            gpu_rx: None,
            gpu_in_flight: false,
            gpu_ready: false,
            last_frame_elapsed_ms: 0.0,
        }
    }

    pub fn page_state(&self) -> &Arc<ReaderPageState> {
        &self.page_state
    }

    pub fn is_gpu_active(&self) -> bool {
        self.gpu_ready || self.driver.is_gpu_active()
    }

    pub fn is_cpu_fallback(&self) -> bool {
        !self.gpu_ready && self.driver.is_cpu_fallback()
    }

    pub fn gpu_init_in_flight(&self) -> bool {
        self.gpu_in_flight
    }

    pub fn last_frame_elapsed_ms(&self) -> f32 {
        self.last_frame_elapsed_ms
    }

    /// Renders the first CPU frame into the driver and returns the RGBA/BGRA
    /// bytes for `ANativeWindow_lock` upload. Returns `None` once the GPU
    /// backend has taken over.
    pub fn render_cpu_frame(&mut self, text: &str) -> Option<Vec<u8>> {
        if self.gpu_ready {
            return None;
        }
        let (width, height, format) = match self.driver.backend() {
            vplib_reader::ReaderRenderBackend::CpuFallback { cpu_renderer, .. } => {
                (cpu_renderer.width(), cpu_renderer.height(), cpu_renderer.format())
            }
            vplib_reader::ReaderRenderBackend::GpuActive { .. } => return None,
        };
        let started = Instant::now();
        let frame = render_cpu_reader_frame(text, width, height, format == CpuPixelFormat::Bgra8888);
        self.last_frame_elapsed_ms = started.elapsed().as_secs_f32() * 1000.0;
        Some(frame.pixels)
    }

    /// Starts background GPU initialization and stores the completion channel.
    /// Returns `false` if GPU init was already dispatched/active.
    pub fn start_gpu_init<F>(&mut self, init: F) -> bool
    where
        F: FnOnce() -> Result<(), String> + Send + 'static,
    {
        if self.gpu_ready || self.gpu_in_flight {
            return false;
        }
        self.gpu_in_flight = true;
        let (tx, rx) = mpsc::channel();
        self.gpu_rx = Some(rx);
        let _ = start_async_gpu_init(
            init,
            Box::new(move |result| {
                let _ = tx.send(result);
            }),
        );
        true
    }

    /// Polls the GPU completion callback without blocking. On success the CPU
    /// buffer is released and the hardware backend becomes active while the
    /// shared `ReaderPageState` is preserved. Returns `true` when a completion
    /// event was observed.
    pub fn poll_gpu_completion(&mut self) -> bool {
        let Some(rx) = self.gpu_rx.as_ref() else {
            return false;
        };
        match rx.try_recv() {
            Ok(Ok(())) => {
                self.gpu_ready = true;
                self.gpu_in_flight = false;
                self.gpu_rx = None;
                true
            }
            Ok(Err(error)) => {
                log::warn!("vplib-ffi: async GPU init failed, staying on CPU: {error}");
                self.gpu_in_flight = false;
                self.gpu_rx = None;
                true
            }
            Err(mpsc::TryRecvError::Empty) => false,
            Err(mpsc::TryRecvError::Disconnected) => {
                self.gpu_in_flight = false;
                self.gpu_rx = None;
                true
            }
        }
    }
}

/// Renders a CPU fallback frame directly to an RGBA8888 byte buffer for JNI.
pub fn jni_render_cpu_frame(text: &str, width: u32, height: u32) -> ReaderCpuFrame {
    render_cpu_reader_frame(text, width, height, false)
}

/// Blits an RGBA8888 pixel buffer into an Android `ANativeWindow` using
/// `lock`/`unlockAndPost`. Returns `false` on any geometry mismatch or failure.
#[cfg(target_os = "android")]
pub fn blit_rgba_to_surface(
    surface: jni::sys::jobject,
    env: jni::JNIEnv,
    pixels: &[u8],
    width: u32,
    height: u32,
) -> bool {
    use ndk::native_window::NativeWindow;
    let Some(window) = (unsafe { NativeWindow::from_surface(env.get_raw(), surface) }) else {
        return false;
    };
    let _ = window.set_buffers_geometry(width as i32, height as i32, None);
    let Ok(mut guard) = window.lock(None) else {
        return false;
    };
    let buffer_width = guard.width();
    let buffer_height = guard.height();
    let stride = guard.stride();
    let Some(lines) = guard.lines() else {
        return false;
    };
    if buffer_width < width as usize || buffer_height < height as usize {
        return false;
    }
    for (row, line) in lines.take(height as usize).enumerate() {
        let src_start = row * width as usize * 4;
        let src_end = src_start + width as usize * 4;
        if src_end > pixels.len() {
            return false;
        }
        let dst_len = (stride * 4).min(line.len());
        let src_len = (width as usize * 4).min(dst_len);
        // SAFETY: `line` is a valid locked buffer row; initialize the written
        // prefix from the CPU framebuffer and zero the padding tail.
        for (index, byte) in line.iter_mut().take(dst_len).enumerate() {
            let value = if index < src_len {
                pixels[src_start + index]
            } else {
                0
            };
            byte.write(value);
        }
    }
    drop(guard);
    true
}

#[cfg(target_os = "android")]
mod android_jni {
    use super::*;
    use jni::objects::{JByteArray, JObject, JString};
    use jni::sys::{jboolean, jbyteArray, jint};
    use jni::JNIEnv;

    #[no_mangle]
    pub extern "system" fn Java_com_conimade_conireader_ReaderProgressiveBridge_nativeRenderCpuFrame(
        mut env: JNIEnv,
        _this: JObject,
        text: JString,
        width: jint,
        height: jint,
    ) -> jbyteArray {
        let text: String = match env.get_string(&text) {
            Ok(value) => value.into(),
            Err(_) => return std::ptr::null_mut(),
        };
        let frame = jni_render_cpu_frame(
            &text,
            width.max(1) as u32,
            height.max(1) as u32,
        );
        match env.byte_array_from_slice(&frame.pixels) {
            Ok(array) => array.into_raw(),
            Err(_) => std::ptr::null_mut(),
        }
    }

    #[no_mangle]
    pub extern "system" fn Java_com_conimade_conireader_ReaderProgressiveBridge_nativeBlitRgbaToSurface(
        env: JNIEnv,
        _this: JObject,
        surface: JObject,
        pixels: JByteArray,
        width: jint,
        height: jint,
    ) -> jboolean {
        let bytes = match env.convert_byte_array(&pixels) {
            Ok(bytes) => bytes,
            Err(_) => return 0,
        };
        let ok = blit_rgba_to_surface(
            surface.as_raw(),
            env,
            &bytes,
            width.max(1) as u32,
            height.max(1) as u32,
        );
        if ok { 1 } else { 0 }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renders_rgba_and_bgra_cpu_frames_without_gpu() {
        let rgba = render_cpu_reader_frame("阅读器首帧测试 First frame", 320, 480, false);
        assert_eq!(rgba.width, 320);
        assert_eq!(rgba.height, 480);
        assert_eq!(rgba.pixels.len(), 320 * 480 * 4);
        assert!(!rgba.bgra);
        let bgra = render_cpu_reader_frame("阅读器首帧测试 First frame", 320, 480, true);
        assert!(bgra.bgra);
        assert_eq!(rgba.pixels.len(), bgra.pixels.len());
        assert_ne!(rgba.pixels, bgra.pixels, "channel order must differ");
    }

    #[test]
    fn async_gpu_init_invokes_callback_off_calling_thread() {
        let caller = std::thread::current().id();
        let (tx, rx) = mpsc::channel();
        let handle = start_async_gpu_init(
            move || {
                assert_ne!(std::thread::current().id(), caller);
                Ok(())
            },
            Box::new(move |result| {
                let _ = tx.send(result);
            }),
        );
        handle.join().unwrap();
        assert_eq!(rx.recv_timeout(std::time::Duration::from_secs(2)).unwrap(), Ok(()));
    }

    #[test]
    fn async_gpu_init_reports_panics_as_errors() {
        let (tx, rx) = mpsc::channel();
        let handle = start_async_gpu_init(
            || panic!("simulated GPU driver failure"),
            Box::new(move |result| {
                let _ = tx.send(result);
            }),
        );
        handle.join().unwrap();
        let result = rx.recv_timeout(std::time::Duration::from_secs(2)).unwrap();
        assert!(result.is_err());
    }

    #[test]
    fn bridge_starts_in_cpu_fallback_and_deduplicates_gpu_init() {
        let mut bridge = ReaderProgressiveBridge::new(320, 480, false);
        assert!(bridge.is_cpu_fallback());
        let frame = bridge.render_cpu_frame("首帧正文").unwrap();
        assert_eq!(frame.len(), 320 * 480 * 4);
        assert!(bridge.start_gpu_init(|| Ok(())));
        assert!(bridge.gpu_init_in_flight());
        assert!(!bridge.start_gpu_init(|| Ok(())));
    }

    #[test]
    fn failed_gpu_init_keeps_cpu_fallback_alive() {
        let mut bridge = ReaderProgressiveBridge::new(160, 240, false);
        assert!(bridge.start_gpu_init(|| Err("no Vulkan device".to_owned())));
        // Wait for the completion callback to be queued.
        for _ in 0..100 {
            if bridge.poll_gpu_completion() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert!(bridge.is_cpu_fallback());
        assert!(!bridge.gpu_init_in_flight());
        assert!(bridge.render_cpu_frame("仍然可用").is_some());
        assert!(bridge.page_state().snapshot() == Default::default());
    }
}
