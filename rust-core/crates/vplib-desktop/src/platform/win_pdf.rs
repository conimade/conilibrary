//! Windows native PDF rasterization bridge (`Windows.Data.Pdf`).
//!
//! Opens PDF documents through WinRT's `PdfDocument` API and renders single
//! pages — or both leaves of a dual-page spread concurrently — on background
//! threads into tightly packed RGBA8 [`PdfPageFrame`] buffers. Frames can be
//! uploaded directly to `wgpu::Texture` through the shared
//! `vplib_reader::pdf_bridge` pipeline for the reader's page-curl renderer.
//!
//! No PDF bytes or rendered pages are cached or persisted by this module.

use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};
use std::thread::{self, JoinHandle};

use thiserror::Error;
use vplib_reader::pdf_bridge::{PdfBridgeError, PdfPageFrame, PdfPixelFormat};
use wgpu::{Device, Queue, Texture};
use windows::core::HSTRING;
use windows::Data::Pdf::{PdfDocument, PdfPage, PdfPageRenderOptions};
use windows::Foundation::Size;
use windows::Graphics::Imaging::{
    BitmapAlphaMode, BitmapDecoder, BitmapEncoder, BitmapPixelFormat, BitmapTransform,
    ColorManagementMode, ExifOrientationMode,
};
use windows::Storage::StorageFile;
use windows::Storage::Streams::{DataWriter, InMemoryRandomAccessStream};

/// Default raster box width for a PDF page (high-DPI desktop pipeline).
pub const DEFAULT_PDF_RASTER_MAX_WIDTH: u32 = 1600;
/// Default raster box height for a PDF page (high-DPI desktop pipeline).
pub const DEFAULT_PDF_RASTER_MAX_HEIGHT: u32 = 2400;
/// Hard upper bound for either output dimension (limits per-page GPU memory).
pub const MAX_PDF_RASTER_DIMENSION: u32 = 8192;
/// Maximum upscale factor relative to the PDF page's DIP size.
pub const MAX_PDF_RASTER_SCALE: f32 = 4.0;

/// Side length in pixels of the tiny page rendered by the renderer keepalive.
const KEEPALIVE_RASTER_SIZE: u32 = 64;

/// Errors returned by the Windows PDF rasterization bridge.
#[derive(Debug, Error)]
pub enum WinPdfError {
    #[error("failed to resolve PDF path {path}: {source}")]
    Path {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("WinRT PDF call failed ({context}): {source}")]
    WinRt {
        context: &'static str,
        #[source]
        source: windows::core::Error,
    },
    #[error("PDF page index {page_index} is out of range (document has {page_count} pages)")]
    PageOutOfRange { page_index: u32, page_count: u32 },
    #[error("invalid PDF page size {width}x{height} DIP")]
    InvalidPageSize { width: f32, height: f32 },
    #[error("PDF page pixel decode failed: {0}")]
    Bridge(#[from] PdfBridgeError),
    #[error("failed to spawn {worker} worker thread: {source}")]
    Spawn {
        worker: &'static str,
        #[source]
        source: std::io::Error,
    },
    #[error("PDF {worker} worker thread panicked")]
    WorkerPanic { worker: &'static str },
}

fn winrt<T>(context: &'static str, result: windows::core::Result<T>) -> Result<T, WinPdfError> {
    result.map_err(|source| WinPdfError::WinRt { context, source })
}

/// Physical pixel box used when rasterizing a PDF page. The page aspect ratio
/// is always preserved; both dimensions are clamped to
/// `1..=MAX_PDF_RASTER_DIMENSION`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct PdfRasterOptions {
    pub max_width: u32,
    pub max_height: u32,
}

impl Default for PdfRasterOptions {
    fn default() -> Self {
        Self {
            max_width: DEFAULT_PDF_RASTER_MAX_WIDTH,
            max_height: DEFAULT_PDF_RASTER_MAX_HEIGHT,
        }
    }
}

impl PdfRasterOptions {
    pub const fn new(max_width: u32, max_height: u32) -> Self {
        Self {
            max_width,
            max_height,
        }
    }

    /// Alias matching the "fit inside box" semantics.
    pub const fn fit(max_width: u32, max_height: u32) -> Self {
        Self::new(max_width, max_height)
    }

    fn normalized(self) -> (u32, u32) {
        (
            self.max_width.clamp(1, MAX_PDF_RASTER_DIMENSION),
            self.max_height.clamp(1, MAX_PDF_RASTER_DIMENSION),
        )
    }
}

/// Page size reported by Windows.Data.Pdf, in device-independent pixels (DIP).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PdfPageSize {
    pub width: f32,
    pub height: f32,
}

impl PdfPageSize {
    pub const fn new(width: f32, height: f32) -> Self {
        Self { width, height }
    }

    pub fn is_valid(&self) -> bool {
        self.width.is_finite()
            && self.height.is_finite()
            && self.width > 0.0
            && self.height > 0.0
    }

    pub fn aspect_ratio(&self) -> f32 {
        if self.is_valid() {
            self.width / self.height
        } else {
            0.0
        }
    }

    /// Computes the aspect-preserving raster size for `options`.
    pub fn target_pixels(&self, options: PdfRasterOptions) -> Result<[u32; 2], WinPdfError> {
        if !self.is_valid() {
            return Err(WinPdfError::InvalidPageSize {
                width: self.width,
                height: self.height,
            });
        }
        let (max_width, max_height) = options.normalized();
        let box_scale = (max_width as f32 / self.width).min(max_height as f32 / self.height);
        let scale = box_scale.min(MAX_PDF_RASTER_SCALE);
        let width = (self.width * scale).round().clamp(1.0, max_width as f32) as u32;
        let height = (self.height * scale).round().clamp(1.0, max_height as f32) as u32;
        Ok([width, height])
    }
}

/// Resolved left/right frames of a dual-page spread. Either side can be absent
/// (for example the final unpaired even page).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct PdfSpreadRaster {
    pub left: Option<PdfPageFrame>,
    pub right: Option<PdfPageFrame>,
}

impl PdfSpreadRaster {
    pub fn is_empty(&self) -> bool {
        self.left.is_none() && self.right.is_none()
    }

    pub fn frame_count(&self) -> usize {
        usize::from(self.left.is_some()) + usize::from(self.right.is_some())
    }

    pub fn frames(&self) -> impl Iterator<Item = &PdfPageFrame> {
        self.left.iter().chain(self.right.iter())
    }

    pub fn into_frames(self) -> Vec<PdfPageFrame> {
        self.left.into_iter().chain(self.right).collect()
    }
}

/// Uploaded GPU textures for one dual-page spread.
pub struct PdfSpreadTextures {
    pub left: Option<Texture>,
    pub right: Option<Texture>,
}

impl PdfSpreadTextures {
    pub fn uploaded_count(&self) -> usize {
        usize::from(self.left.is_some()) + usize::from(self.right.is_some())
    }
}

/// Process-lifetime keepalive for the WinRT PDF rendering engine.
///
/// Releasing the last rendered `Windows.Data.Pdf` document drops the final
/// COM reference to the renderer's shared graphics state. On Windows builds
/// whose final executable also links `wgpu` (and therefore the graphics
/// runtime import table), that teardown races with process exit and faults
/// inside Windows' graphics driver stack. Keeping one tiny, internally
/// generated and rendered PDF document alive for the lifetime of the process
/// avoids that exit crash while holding only a few KiB of renderer state.
static RENDERER_KEEPALIVE: OnceLock<Option<PdfDocument>> = OnceLock::new();

/// Returns `true` once the internal renderer keepalive document has been
/// created successfully.
pub fn renderer_keepalive_active() -> bool {
    RENDERER_KEEPALIVE.get().is_some_and(Option::is_some)
}

/// Creates and renders the tiny in-memory PDF used by the keepalive, returning
/// its loaded `PdfDocument` handle.
fn create_renderer_keepalive() -> Result<PdfDocument, WinPdfError> {
    let pdf_bytes = keepalive_pdf_bytes();
    let input_stream = StreamGuard(winrt(
        "InMemoryRandomAccessStream::new",
        InMemoryRandomAccessStream::new(),
    )?);
    let writer = winrt(
        "DataWriter::CreateDataWriter",
        DataWriter::CreateDataWriter(&input_stream.0),
    )?;
    let result = (|| {
        winrt("DataWriter::WriteBytes", writer.WriteBytes(&pdf_bytes))?;
        let store = winrt("DataWriter::StoreAsync", writer.StoreAsync())?;
        let _ = winrt("DataWriter::StoreAsync", store.get())?;
        let _ = writer.DetachStream();
        Ok::<(), WinPdfError>(())
    })();
    let _ = writer.Close();
    drop(writer);
    result?;
    winrt("IRandomAccessStream::Seek", input_stream.0.Seek(0))?;

    let load = winrt(
        "PdfDocument::LoadFromStreamAsync",
        PdfDocument::LoadFromStreamAsync(&input_stream.0),
    )?;
    let document = winrt("PdfDocument::LoadFromStreamAsync", load.get())?;

    let page = winrt("PdfDocument::GetPage", document.GetPage(0))?;
    let render_result = (|| {
        let output_stream = InMemoryRandomAccessStream::new().map_err(|source| {
            WinPdfError::WinRt {
                context: "InMemoryRandomAccessStream::new",
                source,
            }
        })?;
        let options = winrt("PdfPageRenderOptions::new", PdfPageRenderOptions::new())?;
        winrt(
            "PdfPageRenderOptions::SetDestinationWidth",
            options.SetDestinationWidth(KEEPALIVE_RASTER_SIZE),
        )?;
        winrt(
            "PdfPageRenderOptions::SetDestinationHeight",
            options.SetDestinationHeight(KEEPALIVE_RASTER_SIZE),
        )?;
        let png_encoder = winrt("BitmapEncoder::PngEncoderId", BitmapEncoder::PngEncoderId())?;
        winrt(
            "PdfPageRenderOptions::SetBitmapEncoderId",
            options.SetBitmapEncoderId(png_encoder),
        )?;
        let action = winrt(
            "PdfPage::RenderWithOptionsToStreamAsync",
            page.RenderWithOptionsToStreamAsync(&output_stream, &options),
        )?;
        let waited = winrt("PdfPage::RenderWithOptionsToStreamAsync", action.get());
        drop(action);
        drop(options);
        let _ = output_stream.Close();
        waited
    })();
    let _ = page.Close();
    drop(page);
    render_result?;
    Ok(document)
}

/// Ensures the process-lifetime renderer keepalive document exists. Safe to
/// call from multiple rendering threads; initialization happens once.
fn ensure_renderer_keepalive() {
    let _ = RENDERER_KEEPALIVE.get_or_init(|| create_renderer_keepalive().ok());
}

/// Builds a minimal one-page PDF (1 KiB class) used for the renderer keepalive.
fn keepalive_pdf_bytes() -> Vec<u8> {
    let content = "q 0.82 0.12 0.12 rg 16 16 40 40 re f Q\n";
    let objects: [Vec<u8>; 4] = [
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
        b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 72 72] /Resources << >> /Contents 4 0 R >>"
            .to_vec(),
        format!(
            "<< /Length {} >>\nstream\n{}\nendstream",
            content.len(),
            content
        )
        .into_bytes(),
    ];
    let mut pdf = b"%PDF-1.4\n".to_vec();
    let mut offsets = Vec::with_capacity(objects.len());
    for (index, object) in objects.iter().enumerate() {
        offsets.push(pdf.len());
        pdf.extend_from_slice(format!("{} 0 obj\n", index + 1).as_bytes());
        pdf.extend_from_slice(object);
        pdf.extend_from_slice(b"\nendobj\n");
    }
    let xref_offset = pdf.len();
    pdf.extend_from_slice(format!("xref\n0 {}\n", objects.len() + 1).as_bytes());
    pdf.extend_from_slice(b"0000000000 65535 f \n");
    for offset in &offsets {
        pdf.extend_from_slice(format!("{:010} 00000 n \n", offset).as_bytes());
    }
    pdf.extend_from_slice(
        format!(
            "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{}\n%%EOF\n",
            objects.len() + 1,
            xref_offset
        )
        .as_bytes(),
    );
    pdf
}

/// Opens a PDF file and rasterizes its pages through WinRT `PdfDocument`.
#[derive(Debug, Clone)]
pub struct WinPdfDocument {
    document: PdfDocument,
    page_count: u32,
    path: PathBuf,
}

impl WinPdfDocument {
    /// Opens a PDF document by path. Call from a background thread when used
    /// by the desktop UI to keep the winit event loop unblocked.
    pub fn open(path: impl AsRef<Path>) -> Result<Self, WinPdfError> {
        let input_path = path.as_ref();
        let resolved = normalize_winrt_path(input_path)?;
        let path_hstring = HSTRING::from(resolved.as_os_str().to_string_lossy().as_ref());
        let file_operation = winrt(
            "StorageFile::GetFileFromPathAsync",
            StorageFile::GetFileFromPathAsync(&path_hstring),
        )?;
        let file = winrt("StorageFile::GetFileFromPathAsync", file_operation.get())?;
        let load_operation = winrt(
            "PdfDocument::LoadFromFileAsync",
            PdfDocument::LoadFromFileAsync(&file),
        )?;
        let document = winrt("PdfDocument::LoadFromFileAsync", load_operation.get())?;
        let page_count = winrt("PdfDocument::PageCount", document.PageCount())?;
        Ok(Self {
            document,
            page_count,
            path: resolved,
        })
    }

    /// Number of pages in the opened document.
    pub fn page_count(&self) -> u32 {
        self.page_count
    }

    /// Resolved file path used to open the WinRT document.
    pub fn path(&self) -> &Path {
        &self.path
    }

    fn validate_page(&self, page_index: u32) -> Result<(), WinPdfError> {
        if page_index >= self.page_count {
            Err(WinPdfError::PageOutOfRange {
                page_index,
                page_count: self.page_count,
            })
        } else {
            Ok(())
        }
    }

    fn open_page(&self, page_index: u32) -> Result<PageGuard, WinPdfError> {
        self.validate_page(page_index)?;
        let page = winrt("PdfDocument::GetPage", self.document.GetPage(page_index))?;
        Ok(PageGuard(page))
    }

    /// Returns the DIP page size.
    pub fn page_size(&self, page_index: u32) -> Result<PdfPageSize, WinPdfError> {
        let page = self.open_page(page_index)?;
        let size = winrt("PdfPage::Size", page.0.Size())?;
        Ok(page_size_from_winrt(size))
    }

    /// Rasterizes one PDF page to tightly packed RGBA8 bytes. The render is
    /// performed by WinRT's hardware-accelerated PDF renderer into an
    /// in-memory stream and then decoded to straight-alpha sRGB RGBA8.
    pub fn render_page(
        &self,
        page_index: u32,
        options: PdfRasterOptions,
    ) -> Result<PdfPageFrame, WinPdfError> {
        ensure_renderer_keepalive();
        let page = self.open_page(page_index)?;
        let size = winrt("PdfPage::Size", page.0.Size())?;
        let page_size = page_size_from_winrt(size);
        let [destination_width, destination_height] = page_size.target_pixels(options)?;

        let stream = StreamGuard(winrt(
            "InMemoryRandomAccessStream::new",
            InMemoryRandomAccessStream::new(),
        )?);
        let render_options = winrt("PdfPageRenderOptions::new", PdfPageRenderOptions::new())?;
        winrt(
            "PdfPageRenderOptions::SetDestinationWidth",
            render_options.SetDestinationWidth(destination_width),
        )?;
        winrt(
            "PdfPageRenderOptions::SetDestinationHeight",
            render_options.SetDestinationHeight(destination_height),
        )?;
        let png_encoder = winrt("BitmapEncoder::PngEncoderId", BitmapEncoder::PngEncoderId())?;
        winrt(
            "PdfPageRenderOptions::SetBitmapEncoderId",
            render_options.SetBitmapEncoderId(png_encoder),
        )?;

        let render_action = winrt(
            "PdfPage::RenderWithOptionsToStreamAsync",
            page.0
                .RenderWithOptionsToStreamAsync(&stream.0, &render_options),
        )?;
        winrt(
            "PdfPage::RenderWithOptionsToStreamAsync",
            render_action.get(),
        )?;
        drop(page);
        winrt("IRandomAccessStream::Seek", stream.0.Seek(0))?;

        let decoder_operation = winrt(
            "BitmapDecoder::CreateAsync",
            BitmapDecoder::CreateAsync(&stream.0),
        )?;
        let decoder = winrt("BitmapDecoder::CreateAsync", decoder_operation.get())?;
        let width = winrt("BitmapDecoder::PixelWidth", decoder.PixelWidth())?;
        let height = winrt("BitmapDecoder::PixelHeight", decoder.PixelHeight())?;
        let transform = winrt("BitmapTransform::new", BitmapTransform::new())?;
        let pixels_operation = winrt(
            "BitmapDecoder::GetPixelDataTransformedAsync",
            decoder.GetPixelDataTransformedAsync(
                BitmapPixelFormat::Rgba8,
                BitmapAlphaMode::Straight,
                &transform,
                ExifOrientationMode::IgnoreExifOrientation,
                ColorManagementMode::ColorManageToSRgb,
            ),
        )?;
        let provider = winrt(
            "BitmapDecoder::GetPixelDataTransformedAsync",
            pixels_operation.get(),
        )?;
        let pixels = winrt("PixelDataProvider::DetachPixelData", provider.DetachPixelData())?;
        let frame = PdfPageFrame::from_raw(
            page_index,
            pixels.as_slice(),
            width,
            height,
            0,
            PdfPixelFormat::Rgba8888,
        )?;
        Ok(frame)
    }

    /// Renders both leaves of a dual-page spread concurrently. When only one
    /// side is present (for example the last even page) it is rendered alone.
    pub fn render_spread(
        &self,
        left_page: Option<u32>,
        right_page: Option<u32>,
        options: PdfRasterOptions,
    ) -> Result<PdfSpreadRaster, WinPdfError> {
        if let Some(index) = left_page {
            self.validate_page(index)?;
        }
        if let Some(index) = right_page {
            self.validate_page(index)?;
        }
        match (left_page, right_page) {
            (None, None) => Ok(PdfSpreadRaster::default()),
            (Some(index), None) => Ok(PdfSpreadRaster {
                left: Some(self.render_page(index, options)?),
                right: None,
            }),
            (None, Some(index)) => Ok(PdfSpreadRaster {
                left: None,
                right: Some(self.render_page(index, options)?),
            }),
            (Some(left_index), Some(right_index)) => {
                // Warm up the renderer keepalive before spawning the pair so
                // the two page renders overlap immediately.
                ensure_renderer_keepalive();
                let (left, right) = run_parallel_pair(
                    || self.render_page(left_index, options),
                    || self.render_page(right_index, options),
                )?;
                Ok(PdfSpreadRaster {
                    left: Some(left),
                    right: Some(right),
                })
            }
        }
    }

    /// Spawns a background thread that rasterizes one page.
    pub fn render_page_on_background(
        self: &Arc<Self>,
        page_index: u32,
        options: PdfRasterOptions,
    ) -> Result<JoinHandle<Result<PdfPageFrame, WinPdfError>>, WinPdfError> {
        let document = Arc::clone(self);
        thread::Builder::new()
            .name("conilibrary-pdf-page".to_owned())
            .spawn(move || document.render_page(page_index, options))
            .map_err(|source| WinPdfError::Spawn {
                worker: "pdf-page",
                source,
            })
    }

    /// Spawns a background thread that renders both spread leaves (the two
    /// pages themselves are rasterized concurrently inside that worker).
    pub fn render_spread_on_background(
        self: &Arc<Self>,
        left_page: Option<u32>,
        right_page: Option<u32>,
        options: PdfRasterOptions,
    ) -> Result<JoinHandle<Result<PdfSpreadRaster, WinPdfError>>, WinPdfError> {
        let document = Arc::clone(self);
        thread::Builder::new()
            .name("conilibrary-pdf-spread".to_owned())
            .spawn(move || document.render_spread(left_page, right_page, options))
            .map_err(|source| WinPdfError::Spawn {
                worker: "pdf-spread",
                source,
            })
    }
}

struct PageGuard(PdfPage);

impl Drop for PageGuard {
    fn drop(&mut self) {
        let _ = self.0.Close();
    }
}

struct StreamGuard(InMemoryRandomAccessStream);

impl Drop for StreamGuard {
    fn drop(&mut self) {
        let _ = self.0.Close();
    }
}

fn page_size_from_winrt(size: Size) -> PdfPageSize {
    PdfPageSize::new(size.Width, size.Height)
}

/// Uploads a rendered page frame to a fresh sRGB RGBA8 `wgpu::Texture` using
/// the shared `vplib-reader` bridge.
pub fn upload_pdf_page_texture(
    frame: &PdfPageFrame,
    device: &Device,
    queue: &Queue,
) -> Result<Texture, WinPdfError> {
    Ok(frame.upload_texture(device, queue)?)
}

/// Uploads both leaves of a rendered spread (whichever sides are present).
pub fn upload_pdf_spread_textures(
    raster: &PdfSpreadRaster,
    device: &Device,
    queue: &Queue,
) -> Result<PdfSpreadTextures, WinPdfError> {
    let left = raster
        .left
        .as_ref()
        .map(|frame| upload_pdf_page_texture(frame, device, queue))
        .transpose()?;
    let right = raster
        .right
        .as_ref()
        .map(|frame| upload_pdf_page_texture(frame, device, queue))
        .transpose()?;
    Ok(PdfSpreadTextures { left, right })
}

/// Runs two fallible render closures on concurrent scoped threads, joining
/// both even when the first one fails.
fn run_parallel_pair<L, R, TL, TR>(left: L, right: R) -> Result<(TL, TR), WinPdfError>
where
    L: FnOnce() -> Result<TL, WinPdfError> + Send,
    TL: Send,
    R: FnOnce() -> Result<TR, WinPdfError> + Send,
    TR: Send,
{
    thread::scope(|scope| {
        let left_handle = scope.spawn(left);
        let right_handle = scope.spawn(right);
        let left_result = left_handle
            .join()
            .map_err(|_| WinPdfError::WorkerPanic { worker: "pdf-left" })?;
        let right_result = right_handle
            .join()
            .map_err(|_| WinPdfError::WorkerPanic { worker: "pdf-right" })?;
        Ok((left_result?, right_result?))
    })
}

/// Strips the `\\?\` verbatim prefix added by `std::fs::canonicalize` so
/// WinRT `StorageFile` accepts the path.
fn strip_verbatim_prefix(path: &Path) -> PathBuf {
    let text = path.to_string_lossy();
    if let Some(rest) = text.strip_prefix(r"\\?\UNC\") {
        PathBuf::from(format!(r"\\{rest}"))
    } else if let Some(rest) = text.strip_prefix(r"\\?\") {
        PathBuf::from(rest)
    } else {
        path.to_path_buf()
    }
}

fn normalize_winrt_path(path: &Path) -> Result<PathBuf, WinPdfError> {
    let absolute = if path.is_absolute() {
        path.to_path_buf()
    } else {
        let current_dir = std::env::current_dir().map_err(|source| WinPdfError::Path {
            path: path.to_path_buf(),
            source,
        })?;
        current_dir.join(path)
    };
    let canonical = std::fs::canonicalize(&absolute).map_err(|source| WinPdfError::Path {
        path: absolute,
        source,
    })?;
    Ok(strip_verbatim_prefix(&canonical))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use std::time::{Duration, Instant};

    /// Generates a small valid multi-page PDF with vector colour blocks and
    /// Helvetica text so WinRT renders meaningful non-blank pages.
    fn minimal_text_pdf(page_count: usize) -> Vec<u8> {
        assert!(page_count >= 1);
        let font_object = 3 + page_count * 2;
        let mut kids = String::new();
        for page in 0..page_count {
            if !kids.is_empty() {
                kids.push(' ');
            }
            kids.push_str(&format!("{} 0 R", 3 + page * 2));
        }
        let mut objects: Vec<Vec<u8>> = vec![
            b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
            format!(
                "<< /Type /Pages /Kids [{}] /Count {} >>",
                kids, page_count
            )
            .into_bytes(),
        ];
        for page in 0..page_count {
            let (red, green, blue) = if page % 2 == 0 {
                (0.82, 0.12, 0.12)
            } else {
                (0.12, 0.18, 0.82)
            };
            let content = format!(
                "q {red} {green} {blue} rg 24 32 120 56 re f Q\n\
                 BT /F1 24 Tf 0 0 0 rg 36 360 Td (ConiLibrary PDF page {}) Tj ET\n",
                page + 1
            );
            let page_object = format!(
                "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 300 400] \
                 /Resources << /Font << /F1 {} 0 R >> >> /Contents {} 0 R >>",
                font_object,
                4 + page * 2
            );
            let content_object = format!(
                "<< /Length {} >>\nstream\n{}\nendstream",
                content.len(),
                content
            );
            objects.push(page_object.into_bytes());
            objects.push(content_object.into_bytes());
        }
        objects.push(b"<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>".to_vec());

        let mut pdf = b"%PDF-1.4\n%\xE2\xE3\xCF\xD3\n".to_vec();
        let mut offsets = Vec::with_capacity(objects.len());
        for (index, object) in objects.iter().enumerate() {
            offsets.push(pdf.len());
            pdf.extend_from_slice(format!("{} 0 obj\n", index + 1).as_bytes());
            pdf.extend_from_slice(object);
            pdf.extend_from_slice(b"\nendobj\n");
        }
        let xref_offset = pdf.len();
        pdf.extend_from_slice(format!("xref\n0 {}\n", objects.len() + 1).as_bytes());
        pdf.extend_from_slice(b"0000000000 65535 f \n");
        for offset in &offsets {
            pdf.extend_from_slice(format!("{:010} 00000 n \n", offset).as_bytes());
        }
        pdf.extend_from_slice(
            format!(
                "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{}\n%%EOF\n",
                objects.len() + 1,
                xref_offset
            )
            .as_bytes(),
        );
        pdf
    }

    fn write_pdf_fixture(dir: &tempfile::TempDir, name: &str, pages: usize) -> PathBuf {
        let path = dir.path().join(name);
        fs::write(&path, minimal_text_pdf(pages)).unwrap();
        path
    }

    #[test]
    fn raster_options_fit_page_aspect_and_clamp_dimensions() {
        let page = PdfPageSize::new(300.0, 400.0);
        let [width, height] = page.target_pixels(PdfRasterOptions::new(320, 480)).unwrap();
        assert!(width > 0 && width <= 320);
        assert!(height > 0 && height <= 480);
        assert!((width as f32 / height as f32 - 0.75).abs() < 0.02);

        assert_eq!(
            page.target_pixels(PdfRasterOptions::default()).unwrap(),
            [1200, 1600]
        );
        assert_eq!(
            page.target_pixels(PdfRasterOptions::new(1, 1)).unwrap(),
            [1, 1]
        );
        assert_eq!(
            page.target_pixels(PdfRasterOptions::new(u32::MAX, u32::MAX))
                .unwrap(),
            [1200, 1600]
        );
        assert_eq!(
            page.target_pixels(PdfRasterOptions::new(MAX_PDF_RASTER_DIMENSION, 1))
                .unwrap(),
            [1, 1]
        );
        assert_eq!(page.aspect_ratio(), 0.75);
        assert!(PdfPageSize::new(f32::NAN, 400.0)
            .target_pixels(PdfRasterOptions::default())
            .is_err());
        assert!(PdfPageSize::new(0.0, 400.0)
            .target_pixels(PdfRasterOptions::default())
            .is_err());
        assert!(PdfPageSize::new(300.0, f32::INFINITY)
            .target_pixels(PdfRasterOptions::default())
            .is_err());
    }

    #[test]
    fn keepalive_pdf_has_minimal_pdf_structure() {
        let pdf = keepalive_pdf_bytes();
        assert!(pdf.starts_with(b"%PDF-1.4\n"));
        assert!(pdf.ends_with(b"%%EOF\n"));
        assert!(pdf.len() < 1024, "keepalive PDF should stay tiny");
        let text = String::from_utf8(pdf).unwrap();
        assert!(text.contains("/Count 1"));
        assert!(text.contains("xref\n0 5\n"));
        assert!(text.contains("/Root 1 0 R"));
    }

    #[test]
    fn concurrent_pair_helper_runs_both_closures_simultaneously() {
        let active = Arc::new(AtomicUsize::new(0));
        let overlapped = Arc::new(AtomicBool::new(false));
        let observe = || {
            let active = Arc::clone(&active);
            let overlapped = Arc::clone(&overlapped);
            move || {
                if active.fetch_add(1, Ordering::SeqCst) + 1 >= 2 {
                    overlapped.store(true, Ordering::SeqCst);
                }
                let deadline = Instant::now() + Duration::from_millis(750);
                while !overlapped.load(Ordering::SeqCst) && Instant::now() < deadline {
                    std::thread::yield_now();
                }
                active.fetch_sub(1, Ordering::SeqCst);
                Ok(overlapped.load(Ordering::SeqCst))
            }
        };
        let (left, right) = run_parallel_pair(observe(), observe()).unwrap();
        assert!(left && right, "both render closures must overlap in time");
    }

    #[test]
    fn parallel_pair_joins_both_sides_when_one_fails() {
        let right_ran = Arc::new(AtomicUsize::new(0));
        let right_counter = Arc::clone(&right_ran);
        let result = run_parallel_pair(
            || Err::<u32, _>(WinPdfError::WorkerPanic { worker: "left" }),
            move || {
                right_counter.fetch_add(1, Ordering::SeqCst);
                Ok::<u32, WinPdfError>(2)
            },
        );
        assert!(matches!(
            result,
            Err(WinPdfError::WorkerPanic { worker: "left" })
        ));
        assert_eq!(right_ran.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn windows_pdf_renders_multipage_text_and_graphics_to_rgba() {
        let temp = tempfile::tempdir().unwrap();
        let pdf_path = write_pdf_fixture(&temp, "two_pages.pdf", 2);
        let document = WinPdfDocument::open(&pdf_path).unwrap();
        assert_eq!(document.page_count(), 2);
        assert_eq!(
            document.path(),
            strip_verbatim_prefix(&pdf_path.canonicalize().unwrap())
        );

        let first_size = document.page_size(0).unwrap();
        assert!(first_size.width > 0.0 && first_size.height > 0.0);
        assert!((first_size.aspect_ratio() - 0.75).abs() < 0.02);
        let second_size = document.page_size(1).unwrap();
        assert!((second_size.width - first_size.width).abs() < 0.5);
        assert!((second_size.height - first_size.height).abs() < 0.5);

        let options = PdfRasterOptions::new(320, 480);
        let first = document.render_page(0, options).unwrap();
        assert!(renderer_keepalive_active());
        assert_eq!(first.page_index, 0);
        assert!(first.width > 0 && first.height > 0);
        assert_eq!(
            first.rgba.len(),
            first.width as usize * first.height as usize * 4
        );
        assert!(
            first.rgba.chunks_exact(4).any(|pixel| pixel[0] > 140
                && pixel[0] > pixel[1].saturating_add(40)
                && pixel[0] > pixel[2].saturating_add(40)
                && pixel[3] > 200),
            "page 1 must contain the red vector graphics block"
        );

        let second = document.render_page(1, options).unwrap();
        assert_eq!(second.page_index, 1);
        assert_eq!(
            second.rgba.len(),
            second.width as usize * second.height as usize * 4
        );
        assert!(
            second.rgba.chunks_exact(4).any(|pixel| pixel[2] > 140
                && pixel[2] > pixel[0].saturating_add(40)
                && pixel[2] > pixel[1].saturating_add(40)
                && pixel[3] > 200),
            "page 2 must contain the blue vector graphics block"
        );

        assert!(matches!(
            document.page_size(2),
            Err(WinPdfError::PageOutOfRange { .. })
        ));
        assert!(matches!(
            document.render_page(2, options),
            Err(WinPdfError::PageOutOfRange { .. })
        ));
    }

    #[test]
    fn windows_pdf_rejects_missing_and_invalid_files() {
        let temp = tempfile::tempdir().unwrap();
        let missing = temp.path().join("missing.pdf");
        assert!(matches!(
            WinPdfDocument::open(&missing),
            Err(WinPdfError::Path { .. })
        ));

        let invalid_path = temp.path().join("invalid.pdf");
        fs::write(&invalid_path, b"definitely not a pdf").unwrap();
        assert!(WinPdfDocument::open(&invalid_path).is_err());
    }

    #[test]
    fn dual_page_spread_renders_both_leaves_concurrently_on_background() {
        let temp = tempfile::tempdir().unwrap();
        let pdf_path = write_pdf_fixture(&temp, "spread.pdf", 3);
        let document = Arc::new(WinPdfDocument::open(&pdf_path).unwrap());
        assert_eq!(document.page_count(), 3);
        let options = PdfRasterOptions::new(320, 400);

        let spread = document.render_spread(Some(0), Some(1), options).unwrap();
        assert_eq!(spread.frame_count(), 2);
        let left = spread.left.as_ref().unwrap();
        let right = spread.right.as_ref().unwrap();
        assert_eq!(left.page_index, 0);
        assert_eq!(right.page_index, 1);
        assert_eq!(left.width, right.width);
        assert_eq!(left.height, right.height);
        assert!(!left.rgba.is_empty() && !right.rgba.is_empty());

        let handle = document
            .render_spread_on_background(Some(0), Some(1), options)
            .unwrap();
        let background = handle.join().expect("background worker").unwrap();
        assert_eq!(background.frame_count(), 2);
        assert_eq!(background.left.as_ref().unwrap().width, left.width);
        assert_eq!(background.right.as_ref().unwrap().height, right.height);

        let single_handle = document.render_page_on_background(2, options).unwrap();
        let single = single_handle.join().expect("single worker").unwrap();
        assert_eq!(single.page_index, 2);

        let last_even = document.render_spread(Some(2), None, options).unwrap();
        assert!(last_even.left.is_some());
        assert!(last_even.right.is_none());
        assert_eq!(last_even.into_frames().len(), 1);

        let right_only = document.render_spread(None, Some(0), options).unwrap();
        assert!(right_only.left.is_none());
        assert!(right_only.right.is_some());

        let empty = document.render_spread(None, None, options).unwrap();
        assert!(empty.is_empty());

        assert!(matches!(
            document.render_spread(Some(0), Some(9), options),
            Err(WinPdfError::PageOutOfRange { .. })
        ));
    }

    fn test_gpu() -> Option<(wgpu::Device, wgpu::Queue)> {
        let descriptor = wgpu::InstanceDescriptor {
            backends: wgpu::Backends::DX12 | wgpu::Backends::VULKAN | wgpu::Backends::GL,
            flags: wgpu::InstanceFlags::default(),
            backend_options: wgpu::BackendOptions::default(),
        };
        let instance = wgpu::Instance::new(&descriptor);
        let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::HighPerformance,
            force_fallback_adapter: false,
            compatible_surface: None,
        }))?;
        let device_descriptor = wgpu::DeviceDescriptor {
            label: Some("vplib-win-pdf-test-device"),
            required_features: wgpu::Features::empty(),
            required_limits: wgpu::Limits::downlevel_defaults().using_resolution(adapter.limits()),
            memory_hints: wgpu::MemoryHints::Performance,
        };
        pollster::block_on(adapter.request_device(&device_descriptor, None)).ok()
    }

    #[test]
    fn windows_pdf_uploads_rendered_leaves_to_wgpu_textures() {
        let temp = tempfile::tempdir().unwrap();
        let pdf_path = write_pdf_fixture(&temp, "texture.pdf", 2);
        let document = WinPdfDocument::open(&pdf_path).unwrap();
        let options = PdfRasterOptions::new(256, 320);
        let frame = document.render_page(0, options).unwrap();

        // Headless CI without any adapter still validates the RGBA frame.
        let Some((device, queue)) = test_gpu() else {
            assert_eq!(
                frame.rgba.len(),
                frame.width as usize * frame.height as usize * 4
            );
            return;
        };

        let texture = upload_pdf_page_texture(&frame, &device, &queue).unwrap();
        assert_eq!(texture.width(), frame.width);
        assert_eq!(texture.height(), frame.height);
        assert_eq!(texture.format(), wgpu::TextureFormat::Rgba8UnormSrgb);
        assert_eq!(texture.depth_or_array_layers(), 1);

        let spread = document.render_spread(Some(0), Some(1), options).unwrap();
        let textures = upload_pdf_spread_textures(&spread, &device, &queue).unwrap();
        assert_eq!(textures.uploaded_count(), 2);
        let left_texture = textures.left.as_ref().unwrap();
        let right_texture = textures.right.as_ref().unwrap();
        assert_eq!(left_texture.width(), spread.left.as_ref().unwrap().width);
        assert_eq!(
            right_texture.height(),
            spread.right.as_ref().unwrap().height
        );
    }
}
