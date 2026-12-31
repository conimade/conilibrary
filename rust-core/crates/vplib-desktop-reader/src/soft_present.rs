//! Stage-one CPU-first presentation for the Windows reader via `softbuffer`.
//!
//! `CpuSoftwareRenderer` renders a complete parchment frame (background, text
//! and basic selection/chrome) which is copied straight into the softbuffer
//! back buffer and presented immediately. The buffer is dropped only after the
//! first hardware wgpu frame has been presented so the DXGI swapchain takes
//! over without a black or white flash.

use std::num::NonZeroU32;
use std::sync::Arc;

use winit::window::Window;

pub struct SoftPresenter {
    context: softbuffer::Context<Arc<Window>>,
    surface: softbuffer::Surface<Arc<Window>, Arc<Window>>,
    width: u32,
    height: u32,
}

impl SoftPresenter {
    /// Creates a softbuffer surface for `window` (never blocks on GPU init).
    pub fn new(window: Arc<Window>) -> Result<Self, String> {
        let size = window.inner_size();
        let width = size.width.max(1);
        let height = size.height.max(1);
        let context = softbuffer::Context::new(window.clone())
            .map_err(|err| format!("softbuffer context failed: {err}"))?;
        let mut surface = softbuffer::Surface::new(&context, window.clone())
            .map_err(|err| format!("softbuffer surface failed: {err}"))?;
        surface
            .resize(
                NonZeroU32::new(width).ok_or_else(|| "zero width".to_owned())?,
                NonZeroU32::new(height).ok_or_else(|| "zero height".to_owned())?,
            )
            .map_err(|err| format!("softbuffer resize failed: {err}"))?;
        Ok(Self {
            context,
            surface,
            width,
            height,
        })
    }

    pub fn width(&self) -> u32 {
        self.width
    }

    pub fn height(&self) -> u32 {
        self.height
    }

    /// Resizes the software back buffer on window resizes while active.
    pub fn resize(&mut self, width: u32, height: u32) {
        let width = width.max(1);
        let height = height.max(1);
        if self.width == width && self.height == height {
            return;
        }
        if let (Some(w), Some(h)) = (NonZeroU32::new(width), NonZeroU32::new(height)) {
            if self.surface.resize(w, h).is_ok() {
                self.width = width;
                self.height = height;
            }
        }
    }

    /// Copies an RGBA8888/BGRA8888 byte buffer into the softbuffer back buffer
    /// and presents it. Byte order is little-endian XRGB, matching the reader's
    /// Bgra8888 CPU framebuffer.
    pub fn present_rgba_bytes(&mut self, pixels: &[u8], width: u32, height: u32) -> Result<(), String> {
        let width = width.max(1);
        let height = height.max(1);
        self.resize(width, height);
        let mut buffer = self
            .surface
            .buffer_mut()
            .map_err(|err| format!("softbuffer acquire failed: {err}"))?;
        let pixel_count = width as usize * height as usize;
        let source = pixels.len() / 4;
        let copy_count = pixel_count.min(buffer.len()).min(source);
        for (dst, chunk) in buffer.iter_mut().take(copy_count).zip(pixels.chunks_exact(4)) {
            let r = u32::from(chunk[2]);
            let g = u32::from(chunk[1]);
            let b = u32::from(chunk[0]);
            *dst = (r << 16) | (g << 8) | b;
        }
        buffer
            .present()
            .map_err(|err| format!("softbuffer present failed: {err}"))?;
        let _ = &self.context;
        Ok(())
    }
}
