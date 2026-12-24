//! Bridge for Android native `PdfRenderer` single-page rasterized textures.
//!
//! Android renders one PDF page at a time into an ARGB_8888 bitmap. Kotlin
//! copies the bitmap pixel bytes and passes them through JNI; this module
//! validates the stride/format, converts the pixels to tightly packed RGBA8
//! and uploads a GPU texture without touching any persistent user data.

use thiserror::Error;
use wgpu::{
    Device, Extent3d, Queue, TexelCopyBufferLayout, TexelCopyTextureInfo, Texture,
    TextureDescriptor, TextureDimension, TextureFormat, TextureUsages,
};

/// Pixel format code for tightly packed RGBA8888 bytes (Android little-endian
/// `Bitmap.Config.ARGB_8888` copied via `copyPixelsToBuffer`).
pub const PDF_PIXEL_FORMAT_RGBA8888: i32 = 0;
/// Pixel format code for BGRA8888 bytes.
pub const PDF_PIXEL_FORMAT_BGRA8888: i32 = 1;

/// Pixel byte order received from the platform PDF rasterizer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PdfPixelFormat {
    Rgba8888,
    Bgra8888,
}

impl PdfPixelFormat {
    pub fn from_code(code: i32) -> Result<Self, PdfBridgeError> {
        match code {
            PDF_PIXEL_FORMAT_RGBA8888 => Ok(Self::Rgba8888),
            PDF_PIXEL_FORMAT_BGRA8888 => Ok(Self::Bgra8888),
            other => Err(PdfBridgeError::UnsupportedFormat(other)),
        }
    }

    pub fn code(self) -> i32 {
        match self {
            Self::Rgba8888 => PDF_PIXEL_FORMAT_RGBA8888,
            Self::Bgra8888 => PDF_PIXEL_FORMAT_BGRA8888,
        }
    }
}

/// Errors reported while validating or ingesting a rasterized PDF page.
#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum PdfBridgeError {
    #[error("invalid PDF page dimensions: {width}x{height}")]
    InvalidDimensions { width: i32, height: i32 },
    #[error("PDF page row stride {stride} is smaller than required row bytes {row_bytes}")]
    RowStrideTooSmall { stride: usize, row_bytes: usize },
    #[error("PDF page pixel buffer too small: need {needed} bytes, got {actual}")]
    BufferTooSmall { needed: usize, actual: usize },
    #[error("unsupported PDF pixel format code {0}")]
    UnsupportedFormat(i32),
    #[error("RGBA upload buffer length {actual} does not match expected {expected}")]
    InvalidRgbaLength { expected: usize, actual: usize },
    #[error("JNI pixel transfer failed: {0}")]
    Jni(String),
}

/// One validated, tightly packed RGBA8 PDF page frame.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PdfPageFrame {
    pub page_index: u32,
    pub width: u32,
    pub height: u32,
    /// Tightly packed RGBA8 pixels, top-left origin, row-major.
    pub rgba: Vec<u8>,
}

impl PdfPageFrame {
    /// Validates raw platform pixels and converts them into tightly packed
    /// RGBA8 bytes. `row_stride == 0` means tightly packed rows.
    pub fn from_raw(
        page_index: u32,
        bytes: &[u8],
        width: u32,
        height: u32,
        row_stride: usize,
        format: PdfPixelFormat,
    ) -> Result<Self, PdfBridgeError> {
        if width == 0 || height == 0 {
            return Err(PdfBridgeError::InvalidDimensions {
                width: width as i32,
                height: height as i32,
            });
        }
        let row_bytes = (width as usize)
            .checked_mul(4)
            .ok_or(PdfBridgeError::InvalidDimensions {
                width: width as i32,
                height: height as i32,
            })?;
        let stride = if row_stride == 0 { row_bytes } else { row_stride };
        if stride < row_bytes {
            return Err(PdfBridgeError::RowStrideTooSmall { stride, row_bytes });
        }
        let needed = stride
            .checked_mul(height as usize)
            .ok_or(PdfBridgeError::BufferTooSmall {
                needed: usize::MAX,
                actual: bytes.len(),
            })?;
        if bytes.len() < needed {
            return Err(PdfBridgeError::BufferTooSmall {
                needed,
                actual: bytes.len(),
            });
        }

        let mut rgba = Vec::with_capacity(row_bytes * height as usize);
        for row in 0..height as usize {
            let source = &bytes[row * stride..row * stride + row_bytes];
            match format {
                PdfPixelFormat::Rgba8888 => rgba.extend_from_slice(source),
                PdfPixelFormat::Bgra8888 => {
                    for pixel in source.chunks_exact(4) {
                        rgba.push(pixel[2]);
                        rgba.push(pixel[1]);
                        rgba.push(pixel[0]);
                        rgba.push(pixel[3]);
                    }
                }
            }
        }
        Ok(Self {
            page_index,
            width,
            height,
            rgba,
        })
    }

    /// Convenience entry point matching the JNI argument types coming from
    /// Android's `PdfRenderer` bitmap copy.
    pub fn from_android_bitmap_bytes(
        bytes: &[u8],
        width: i32,
        height: i32,
        row_stride: i32,
        pixel_format_code: i32,
    ) -> Result<Self, PdfBridgeError> {
        if width <= 0 || height <= 0 {
            return Err(PdfBridgeError::InvalidDimensions { width, height });
        }
        let format = PdfPixelFormat::from_code(pixel_format_code)?;
        let stride = if row_stride <= 0 {
            0
        } else {
            row_stride as usize
        };
        Self::from_raw(0, bytes, width as u32, height as u32, stride, format)
    }

    pub fn set_page_index(&mut self, page_index: u32) {
        self.page_index = page_index;
    }

    pub fn expected_rgba_len(&self) -> usize {
        self.width as usize * self.height as usize * 4
    }

    /// Creates a fresh sRGB RGBA texture for this PDF page.
    pub fn create_texture(&self, device: &Device) -> Texture {
        device.create_texture(&TextureDescriptor {
            label: Some("vplib-pdf-page-texture"),
            size: Extent3d {
                width: self.width,
                height: self.height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: TextureDimension::D2,
            format: TextureFormat::Rgba8UnormSrgb,
            usage: TextureUsages::TEXTURE_BINDING | TextureUsages::COPY_DST,
            view_formats: &[],
        })
    }

    /// Uploads the validated RGBA8 pixels into a page texture of matching size.
    pub fn write_texture(&self, queue: &Queue, texture: &Texture) -> Result<(), PdfBridgeError> {
        let expected = self.expected_rgba_len();
        if self.rgba.len() != expected {
            return Err(PdfBridgeError::InvalidRgbaLength {
                expected,
                actual: self.rgba.len(),
            });
        }
        queue.write_texture(
            TexelCopyTextureInfo {
                texture,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            &self.rgba,
            TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(self.width * 4),
                rows_per_image: Some(self.height),
            },
            Extent3d {
                width: self.width,
                height: self.height,
                depth_or_array_layers: 1,
            },
        );
        Ok(())
    }

    /// Allocates a texture and uploads this page in one step.
    pub fn upload_texture(&self, device: &Device, queue: &Queue) -> Result<Texture, PdfBridgeError> {
        let texture = self.create_texture(device);
        self.write_texture(queue, &texture)?;
        Ok(texture)
    }
}

/// Small single-page texture cache used by the JNI PDF bridge. Only the
/// currently displayed rasterized page is retained; no PDF data is persisted.
#[derive(Debug, Default)]
pub struct PdfPageTextureCache {
    frame: Option<PdfPageFrame>,
    texture: Option<Texture>,
    texture_size: [u32; 2],
}

impl PdfPageTextureCache {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn frame(&self) -> Option<&PdfPageFrame> {
        self.frame.as_ref()
    }

    pub fn texture(&self) -> Option<&Texture> {
        self.texture.as_ref()
    }

    pub fn clear(&mut self) {
        self.frame = None;
        self.texture = None;
        self.texture_size = [0, 0];
    }

    /// Ingests a validated CPU frame; the GPU upload happens lazily on demand.
    pub fn ingest_frame(&mut self, mut frame: PdfPageFrame) {
        if self.frame.as_ref().map(|f| f.page_index) != Some(frame.page_index) {
            // keep the caller-provided page index as-is
        }
        let expected = frame.expected_rgba_len();
        if frame.rgba.len() != expected {
            frame.rgba.resize(expected, 0);
        }
        if self.texture_size != [frame.width, frame.height] {
            self.texture = None;
            self.texture_size = [frame.width, frame.height];
        }
        self.frame = Some(frame);
    }

    /// Ingests raw Android bitmap bytes (JNI payload).
    pub fn ingest_bitmap_bytes(
        &mut self,
        page_index: u32,
        bytes: &[u8],
        width: i32,
        height: i32,
        row_stride: i32,
        pixel_format_code: i32,
    ) -> Result<(), PdfBridgeError> {
        let mut frame = PdfPageFrame::from_android_bitmap_bytes(
            bytes,
            width,
            height,
            row_stride,
            pixel_format_code,
        )?;
        frame.set_page_index(page_index);
        self.ingest_frame(frame);
        Ok(())
    }

    /// Uploads the retained frame to a GPU texture, reusing the texture when
    /// the page size is unchanged.
    pub fn upload(&mut self, device: &Device, queue: &Queue) -> Result<&Texture, PdfBridgeError> {
        let frame = self
            .frame
            .as_ref()
            .ok_or(PdfBridgeError::InvalidDimensions {
                width: 0,
                height: 0,
            })?;
        let needs_create = self.texture.is_none() || self.texture_size != [frame.width, frame.height];
        if needs_create {
            self.texture = Some(frame.create_texture(device));
            self.texture_size = [frame.width, frame.height];
        }
        if let Some(texture) = self.texture.as_ref() {
            frame.write_texture(queue, texture)?;
        }
        Ok(self.texture.as_ref().expect("texture was created above"))
    }
}

/// Reads an Android `byte[]` through JNI and ingests it as a single PDF page
/// frame. Intended to be called from the thin JNI layer in `vplib-ffi`.
#[cfg(target_os = "android")]
pub fn ingest_pdf_page_jni(
    env: &mut jni::JNIEnv<'_>,
    pixels: &jni::objects::JByteArray<'_>,
    width: jni::sys::jint,
    height: jni::sys::jint,
    row_stride: jni::sys::jint,
    pixel_format_code: jni::sys::jint,
) -> Result<PdfPageFrame, PdfBridgeError> {
    let bytes = env
        .convert_byte_array(pixels)
        .map_err(|err| PdfBridgeError::Jni(err.to_string()))?;
    PdfPageFrame::from_android_bitmap_bytes(&bytes, width, height, row_stride, pixel_format_code)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn converts_rgba_rows_with_padding() {
        // 2x2 image with 2 bytes of stride padding per row.
        let mut raw = Vec::new();
        raw.extend_from_slice(&[1, 2, 3, 255, 4, 5, 6, 255, 99, 99]);
        raw.extend_from_slice(&[7, 8, 9, 255, 10, 11, 12, 255, 88, 88]);
        let frame = PdfPageFrame::from_raw(
            3,
            &raw,
            2,
            2,
            10,
            PdfPixelFormat::Rgba8888,
        )
        .unwrap();
        assert_eq!(frame.page_index, 3);
        assert_eq!(frame.width, 2);
        assert_eq!(frame.height, 2);
        assert_eq!(
            frame.rgba,
            vec![1, 2, 3, 255, 4, 5, 6, 255, 7, 8, 9, 255, 10, 11, 12, 255]
        );
    }

    #[test]
    fn converts_bgra_to_rgba() {
        let raw = [10u8, 20, 30, 255, 40, 50, 60, 128];
        let frame = PdfPageFrame::from_raw(
            0,
            &raw,
            2,
            1,
            0,
            PdfPixelFormat::Bgra8888,
        )
        .unwrap();
        assert_eq!(frame.rgba, vec![30, 20, 10, 255, 60, 50, 40, 128]);
    }

    #[test]
    fn rejects_invalid_dimensions_stride_and_buffers() {
        assert!(matches!(
            PdfPageFrame::from_android_bitmap_bytes(&[], 0, 10, 0, 0),
            Err(PdfBridgeError::InvalidDimensions { .. })
        ));
        assert!(matches!(
            PdfPageFrame::from_raw(0, &[0; 8], 2, 1, 4, PdfPixelFormat::Rgba8888),
            Err(PdfBridgeError::RowStrideTooSmall { .. })
        ));
        assert!(matches!(
            PdfPageFrame::from_raw(0, &[0; 4], 2, 1, 0, PdfPixelFormat::Rgba8888),
            Err(PdfBridgeError::BufferTooSmall { .. })
        ));
        assert!(matches!(
            PdfPageFrame::from_android_bitmap_bytes(&[0; 8], 1, 1, 0, 7),
            Err(PdfBridgeError::UnsupportedFormat(7))
        ));
        assert_eq!(PdfPixelFormat::from_code(0).unwrap().code(), 0);
        assert_eq!(PdfPixelFormat::from_code(1).unwrap().code(), 1);
    }

    #[test]
    fn cache_ingests_single_page_without_persistence() {
        let mut cache = PdfPageTextureCache::new();
        let pixels = [1u8, 2, 3, 255, 4, 5, 6, 255];
        cache
            .ingest_bitmap_bytes(5, &pixels, 2, 1, 8, PDF_PIXEL_FORMAT_RGBA8888)
            .unwrap();
        let frame = cache.frame().unwrap();
        assert_eq!(frame.page_index, 5);
        assert_eq!(frame.rgba, pixels);
        cache.clear();
        assert!(cache.frame().is_none());
        assert!(cache.texture().is_none());
    }
}
