//! Shared Windows wgpu surface/device host.
//!
//! Backend priority: DX12 first, then VULKAN, then GL. The active adapter must
//! be able to present to the winit window's surface. High-DPI scale changes and
//! `Resized` events rebuild the swapchain through [`GpuHost::resize`].

use std::future::Future;
use std::pin::pin;
use std::sync::Arc;
use std::task::{Context, Poll, Waker};

use thiserror::Error;
use winit::window::Window;

/// Backend preference order for the Windows desktop host.
pub const BACKEND_PRIORITY: [wgpu::Backends; 3] = [
    wgpu::Backends::DX12,
    wgpu::Backends::VULKAN,
    wgpu::Backends::GL,
];

/// Warm wood background shown behind the 3D library and egui toolbar.
#[allow(dead_code)]
pub const WARM_WOOD_BACKGROUND: [f32; 4] = [0.24, 0.145, 0.08, 1.0];

#[derive(Debug, Error)]
pub enum GpuHostError {
    #[error("failed to create window surface: {0}")]
    Surface(#[from] wgpu::CreateSurfaceError),
    #[error("no compatible wgpu adapter for backends {0:?}")]
    NoAdapter(wgpu::Backends),
    #[error("no surface format supported by adapter")]
    NoSurfaceFormat,
    #[error("wgpu device request failed: {0}")]
    Device(#[from] wgpu::RequestDeviceError),
}

/// Owns the winit window's wgpu surface, adapter, device and queue.
pub struct GpuHost {
    surface: wgpu::Surface<'static>,
    #[allow(dead_code)]
    adapter: wgpu::Adapter,
    device: wgpu::Device,
    queue: wgpu::Queue,
    config: wgpu::SurfaceConfiguration,
    backend: wgpu::Backend,
    adapter_name: String,
}

impl GpuHost {
    /// Creates the shared GPU context, falling back DX12 -> VULKAN -> GL.
    pub fn new(window: Arc<Window>) -> Result<Self, GpuHostError> {
        let mut last_error = None;
        for backends in BACKEND_PRIORITY {
            match Self::try_new(window.clone(), backends) {
                Ok(host) => return Ok(host),
                Err(error) => last_error = Some(error),
            }
        }
        Err(last_error.unwrap_or(GpuHostError::NoAdapter(wgpu::Backends::empty())))
    }

    fn try_new(window: Arc<Window>, backends: wgpu::Backends) -> Result<Self, GpuHostError> {
        let t0 = std::time::Instant::now();
        let descriptor = wgpu::InstanceDescriptor {
            backends,
            flags: wgpu::InstanceFlags::default(),
            backend_options: wgpu::BackendOptions::default(),
        };
        let instance = wgpu::Instance::new(&descriptor);
        let surface = instance.create_surface(window.clone())?;
        let t1 = t0.elapsed();
        let adapter = block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::HighPerformance,
            force_fallback_adapter: false,
            compatible_surface: Some(&surface),
        }))
        .ok_or(GpuHostError::NoAdapter(backends))?;
        let t2 = t0.elapsed();

        let adapter_info = adapter.get_info();
        let device_descriptor = wgpu::DeviceDescriptor {
            label: Some("conilibrary-desktop-device"),
            required_features: wgpu::Features::empty(),
            required_limits: wgpu::Limits::downlevel_defaults().using_resolution(adapter.limits()),
            memory_hints: wgpu::MemoryHints::Performance,
        };
        let (device, queue) = block_on(adapter.request_device(&device_descriptor, None))?;
        let t3 = t0.elapsed();

        let capabilities = surface.get_capabilities(&adapter);
        let format = choose_surface_format(&capabilities.formats)?;
        let present_mode = choose_present_mode(&capabilities.present_modes);
        let alpha_mode = capabilities
            .alpha_modes
            .first()
            .copied()
            .unwrap_or(wgpu::CompositeAlphaMode::Opaque);
        let size = window.inner_size();
        let (width, height) = clamp_surface_size(size.width, size.height);
        let config = wgpu::SurfaceConfiguration {
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            format,
            width,
            height,
            present_mode,
            desired_maximum_frame_latency: 2,
            alpha_mode,
            view_formats: Vec::new(),
        };
        surface.configure(&device, &config);
        eprintln!(
            "[ConiReader] wgpu stages {:?}: init={:?} adapter={:?} device={:?} total={:?}",
            backends,
            t1,
            t2 - t1,
            t3 - t2,
            t0.elapsed()
        );

        Ok(Self {
            surface,
            adapter,
            device,
            queue,
            config,
            backend: adapter_info.backend,
            adapter_name: adapter_info.name,
        })
    }

    /// Rebuilds the swapchain for new physical pixel dimensions.
    pub fn resize(&mut self, width: u32, height: u32) {
        let (width, height) = clamp_surface_size(width, height);
        if self.config.width == width && self.config.height == height {
            return;
        }
        self.config.width = width;
        self.config.height = height;
        self.surface.configure(&self.device, &self.config);
    }

    /// Reconfigures the existing surface after `Lost` / `Outdated`.
    pub fn reconfigure(&mut self) {
        self.surface.configure(&self.device, &self.config);
    }

    pub fn surface(&self) -> &wgpu::Surface<'static> {
        &self.surface
    }

    pub fn device(&self) -> &wgpu::Device {
        &self.device
    }

    pub fn queue(&self) -> &wgpu::Queue {
        &self.queue
    }

    pub fn config(&self) -> &wgpu::SurfaceConfiguration {
        &self.config
    }

    pub fn surface_format(&self) -> wgpu::TextureFormat {
        self.config.format
    }

    pub fn backend(&self) -> wgpu::Backend {
        self.backend
    }

    pub fn adapter_name(&self) -> &str {
        &self.adapter_name
    }

    #[allow(dead_code)]
    pub fn adapter(&self) -> &wgpu::Adapter {
        &self.adapter
    }
}

/// Ensures a swapchain extent is never zero (minimized windows report 0x0).
pub fn clamp_surface_size(width: u32, height: u32) -> (u32, u32) {
    (width.max(1), height.max(1))
}

/// Prefers a Bgra8 sRGB surface format (Windows Desktop native swapchain
/// format) then any sRGB format, falling back to the first supported format so
/// the warm-wood clear color and egui overlay render with correct gamma.
pub fn choose_surface_format(formats: &[wgpu::TextureFormat]) -> Result<wgpu::TextureFormat, GpuHostError> {
    const PREFERRED: [wgpu::TextureFormat; 2] = [
        wgpu::TextureFormat::Bgra8UnormSrgb,
        wgpu::TextureFormat::Rgba8UnormSrgb,
    ];
    for preferred in PREFERRED {
        if formats.contains(&preferred) {
            return Ok(preferred);
        }
    }
    formats
        .iter()
        .copied()
        .find(|format| format.is_srgb())
        .or_else(|| formats.first().copied())
        .ok_or(GpuHostError::NoSurfaceFormat)
}

/// Prefers vsync (Fifo) for tear-free dragging and resizing.
pub fn choose_present_mode(modes: &[wgpu::PresentMode]) -> wgpu::PresentMode {
    if modes.is_empty() || modes.contains(&wgpu::PresentMode::Fifo) {
        wgpu::PresentMode::Fifo
    } else {
        modes[0]
    }
}

/// Minimal thread-parking executor for wgpu's adapter/device futures.
fn block_on<F: Future>(future: F) -> F::Output {
    struct ThreadWaker(std::thread::Thread);
    impl std::task::Wake for ThreadWaker {
        fn wake(self: Arc<Self>) {
            self.0.unpark();
        }
        fn wake_by_ref(self: &Arc<Self>) {
            self.0.unpark();
        }
    }

    let waker = Waker::from(Arc::new(ThreadWaker(std::thread::current())));
    let mut context = Context::from_waker(&waker);
    let mut future = pin!(future);
    loop {
        match future.as_mut().poll(&mut context) {
            Poll::Ready(output) => return output,
            Poll::Pending => std::thread::park(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn backend_priority_prefers_dx12_then_vulkan_then_gl() {
        assert_eq!(BACKEND_PRIORITY[0], wgpu::Backends::DX12);
        assert_eq!(BACKEND_PRIORITY[1], wgpu::Backends::VULKAN);
        assert_eq!(BACKEND_PRIORITY[2], wgpu::Backends::GL);
    }

    #[test]
    fn surface_format_prefers_srgb_and_handles_empty() {
        let formats = [
            wgpu::TextureFormat::Bgra8Unorm,
            wgpu::TextureFormat::Rgba8UnormSrgb,
            wgpu::TextureFormat::Bgra8UnormSrgb,
        ];
        assert_eq!(
            choose_surface_format(&formats).unwrap(),
            wgpu::TextureFormat::Bgra8UnormSrgb
        );
        assert_eq!(
            choose_surface_format(&[wgpu::TextureFormat::Bgra8Unorm]).unwrap(),
            wgpu::TextureFormat::Bgra8Unorm
        );
        assert!(choose_surface_format(&[]).is_err());
    }

    #[test]
    fn present_mode_prefers_fifo_vsync() {
        assert_eq!(choose_present_mode(&[]), wgpu::PresentMode::Fifo);
        assert_eq!(
            choose_present_mode(&[wgpu::PresentMode::Immediate, wgpu::PresentMode::Fifo]),
            wgpu::PresentMode::Fifo
        );
        assert_eq!(
            choose_present_mode(&[wgpu::PresentMode::Mailbox]),
            wgpu::PresentMode::Mailbox
        );
    }

    #[test]
    fn surface_size_clamps_minimized_zero_and_twenty_resizes_stay_valid() {
        assert_eq!(clamp_surface_size(0, 0), (1, 1));
        assert_eq!(clamp_surface_size(1360, 910), (1360, 910));
        let mut width = 1360;
        let mut height = 910;
        for round in 0..20 {
            let next = match round % 4 {
                0 => (0, 0),
                1 => (960, 640),
                2 => (2040, 1365),
                _ => (1360, 910),
            };
            (width, height) = clamp_surface_size(next.0, next.1);
            assert!(width >= 1 && height >= 1);
        }
        assert_eq!((width, height), (1360, 910));
    }
}
