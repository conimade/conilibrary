//! Dynamic Chinese spine texture atlas with background rasterization and LRU cache (T14).
//!
//! Visible shelf jobs are rasterized on a small Rust worker pool (default 2
//! threads) using fontdue and a system CJK font. Completed glyph masks are
//! packed into a single 2048x2048 RGBA texture using a shelf-packing allocator.
//! Each cache entry owns a whole shelf group; when the number of resident
//! shelves exceeds the configured cache capacity, the least-recently-used
//! invisible shelf block is evicted and its pixel region is cleared and reused.

use std::collections::{HashMap, HashSet, VecDeque};
use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use fontdue::{Font, FontSettings};

pub mod spine_streamer;
pub use spine_streamer::{
    SpineAtlasStreamer, SpineDirtyRect, SpineStreamRequest, UploadStats, DEFAULT_STREAM_WORKERS,
    MAX_UPLOAD_BYTES_PER_FRAME, STREAM_BATCH_SIZE,
};

/// Fixed 2048x2048 spine texture atlas edge length.
pub const SPINE_ATLAS_SIZE: u32 = 2048;
/// Number of bytes per atlas pixel (RGBA8).
pub const SPINE_ATLAS_CHANNELS: usize = 4;
/// Total fixed atlas allocation in bytes (2048 * 2048 * 4 = 16 MiB).
pub const SPINE_ATLAS_BYTES: usize = SPINE_ATLAS_SIZE as usize
    * SPINE_ATLAS_SIZE as usize
    * SPINE_ATLAS_CHANNELS;
/// Visible shelves plus one neighbor cached on each side by default.
pub const DEFAULT_ATLAS_CACHE_SHELVES: usize = 3;
/// Default background rasterizer worker pool size.
pub const DEFAULT_RASTER_WORKERS: usize = 2;

/// Side length of one square spine glyph cell as a fraction of spine width W.
pub const SPINE_CELL_WIDTH_FACTOR: f32 = 0.72;
/// Vertical overlap between adjacent square cells as a fraction of the cell
/// side length. The next cell centre sits `S * (1 - overlap)` below the current
/// one, so consecutive cells share the junction by `overlap * S` and the visible
/// gap disappears.
pub const SPINE_CELL_OVERLAP_FACTOR: f32 = 0.15;
/// Rasterized glyph font size as a fraction of the square cell side length.
pub const SPINE_GLYPH_SCALE: f32 = 0.85;
/// Smallest readable glyph font size before the title is truncated with `…`.
pub const SPINE_MIN_FONT_PX: f32 = 6.0;
/// Extra readability margin kept above [`SPINE_MIN_FONT_PX`] before truncating.
pub const SPINE_MIN_FONT_MARGIN_PX: f32 = 1.0;
/// Vertical spine label texture height in pixels (aspect follows the book).
pub const SPINE_LABEL_TEXTURE_HEIGHT_PX: u32 = 256;
/// Draw light square cell borders into the coverage mask for layout debugging.
pub const SPINE_DEBUG_CELL_BORDERS: bool = false;

/// Bundled default CJK font file name shipped under `common/assets/fonts/`
/// and Android APK `assets/`.
pub const BUNDLED_CHINESE_FONT_FILE: &str = "WenJinMinchoP0-Regular.ttf";

/// Font paths searched in order for a system Chinese font.
pub const SYSTEM_CHINESE_FONT_PATHS: &[&str] = &[
    "/system/fonts/NotoSansCJK-Regular.ttc",
    "/system/fonts/NotoSansSC-Regular.otf",
    "/system/fonts/NotoSansCJKsc-Regular.otf",
    "/system/fonts/SourceHanSansSC-Regular.otf",
    "/system/fonts/DroidSansFallbackFull.ttf",
    "C:\\Windows\\Fonts\\msyh.ttc",
    "C:\\Windows\\Fonts\\msyhbd.ttc",
    "C:\\Windows\\Fonts\\simhei.ttf",
    "C:\\Windows\\Fonts\\simsun.ttc",
    "/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc",
    "/usr/share/fonts/truetype/noto/NotoSansCJK-Regular.ttc",
    "/usr/share/fonts/truetype/wqy/wqy-zenhei.ttc",
    "/System/Library/Fonts/PingFang.ttc",
    "/System/Library/Fonts/STHeiti Medium.ttc",
];

/// Errors returned by font loading, atlas packing or the worker service.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AtlasError {
    InvalidConfig(&'static str),
    InvalidLabel {
        book_id: u64,
        reason: &'static str,
    },
    AtlasFull {
        shelf_id: u64,
        book_id: u64,
        width: u32,
        height: u32,
    },
    NoSystemFont(Vec<PathBuf>),
    FontLoad {
        source: String,
        message: String,
    },
    WorkerStart(String),
}

impl fmt::Display for AtlasError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidConfig(reason) => write!(f, "invalid atlas config: {reason}"),
            Self::InvalidLabel { book_id, reason } => {
                write!(f, "invalid rasterized label for book {book_id}: {reason}")
            }
            Self::AtlasFull {
                shelf_id,
                book_id,
                width,
                height,
            } => write!(
                f,
                "atlas is full while packing shelf {shelf_id} book {book_id} ({width}x{height})"
            ),
            Self::NoSystemFont(searched) => {
                write!(f, "no usable system Chinese font found (searched {} paths)", searched.len())
            }
            Self::FontLoad { source, message } => {
                write!(f, "failed to load font {source}: {message}")
            }
            Self::WorkerStart(message) => {
                write!(f, "failed to start atlas rasterizer worker: {message}")
            }
        }
    }
}

impl std::error::Error for AtlasError {}

/// Atlas allocation and background worker configuration.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SpineAtlasConfig {
    pub atlas_size: u32,
    pub max_cached_shelves: usize,
    pub worker_threads: usize,
}

impl Default for SpineAtlasConfig {
    fn default() -> Self {
        Self {
            atlas_size: SPINE_ATLAS_SIZE,
            max_cached_shelves: DEFAULT_ATLAS_CACHE_SHELVES,
            worker_threads: DEFAULT_RASTER_WORKERS,
        }
    }
}

impl SpineAtlasConfig {
    pub fn validate(&self) -> Result<(), AtlasError> {
        if !(16..=8192).contains(&self.atlas_size) {
            return Err(AtlasError::InvalidConfig(
                "atlas_size must be between 16 and 8192",
            ));
        }
        if self.max_cached_shelves == 0 {
            return Err(AtlasError::InvalidConfig(
                "max_cached_shelves must be at least 1",
            ));
        }
        if self.worker_threads == 0 {
            return Err(AtlasError::InvalidConfig(
                "worker_threads must be at least 1",
            ));
        }
        Ok(())
    }
}

/// Rasterization style for a spine label containing title and author lines.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SpineTextStyle {
    pub title_px: f32,
    pub author_px: f32,
    pub max_width: u32,
    pub line_gap: u32,
    pub padding: u32,
}

impl Default for SpineTextStyle {
    fn default() -> Self {
        Self {
            title_px: 26.0,
            author_px: 18.0,
            max_width: 192,
            line_gap: 4,
            padding: 2,
        }
    }
}

/// Request data for rasterizing one book spine label.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SpineLabelSpec {
    pub book_id: u64,
    pub title: String,
    pub author: String,
    /// Physical spine thickness (book width) in millimetres.
    pub spine_width_mm: u32,
    /// Physical spine height in millimetres.
    pub spine_height_mm: u32,
}

impl SpineLabelSpec {
    pub fn new(book_id: u64, title: impl Into<String>, author: impl Into<String>) -> Self {
        Self {
            book_id,
            title: title.into(),
            author: author.into(),
            spine_width_mm: 32,
            spine_height_mm: 210,
        }
    }

    /// Sets the physical spine face size used to keep square cells square.
    pub fn with_spine_dimensions(mut self, width_mm: u32, height_mm: u32) -> Self {
        self.spine_width_mm = width_mm.max(1);
        self.spine_height_mm = height_mm.max(1);
        self
    }

    /// Physical spine aspect ratio W / H (thickness over height).
    pub fn spine_aspect(&self) -> f32 {
        self.spine_width_mm.max(1) as f32 / self.spine_height_mm.max(1) as f32
    }
}

/// One shelf group's visible label requests.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShelfAtlasJob {
    pub shelf_id: u64,
    pub labels: Vec<SpineLabelSpec>,
}

impl ShelfAtlasJob {
    pub fn new(shelf_id: u64, labels: Vec<SpineLabelSpec>) -> Self {
        Self { shelf_id, labels }
    }
}

/// Placement of one rendered text line relative to its label top-left.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TextLinePlacement {
    pub text: String,
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}

/// CPU coverage mask for one book label produced by a rasterizer worker.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RasterizedLabel {
    pub book_id: u64,
    pub width: u32,
    pub height: u32,
    /// Row-major grayscale coverage (0..=255), length = width * height.
    pub coverage: Vec<u8>,
    pub lines: Vec<TextLinePlacement>,
}

impl RasterizedLabel {
    pub fn validate(&self, max_size: u32) -> Result<(), &'static str> {
        if self.width == 0 || self.height == 0 {
            return Err("label dimensions must be non-zero");
        }
        if self.width > max_size || self.height > max_size {
            return Err("label dimensions exceed atlas size");
        }
        let expected = self
            .width
            .checked_mul(self.height)
            .and_then(|pixels| usize::try_from(pixels).ok())
            .ok_or("label dimensions overflow")?;
        if self.coverage.len() != expected {
            return Err("label coverage length does not match dimensions");
        }
        for line in &self.lines {
            let right = line
                .x
                .checked_add(line.width)
                .ok_or("line placement overflows")?;
            let bottom = line
                .y
                .checked_add(line.height)
                .ok_or("line placement overflows")?;
            if right > self.width || bottom > self.height {
                return Err("line placement exceeds label bounds");
            }
        }
        Ok(())
    }
}

/// Structural rasterizer interface used by the background worker pool.
pub trait SpineRasterizer: Send + Sync {
    fn rasterize_label(&self, spec: &SpineLabelSpec, style: &SpineTextStyle)
        -> RasterizedLabel;
}

/// Candidate locations of the bundled WenJin Mincho plane-0 font, following
/// the same common-assets priority order used by the desktop apps.
fn bundled_chinese_font_candidates() -> Vec<PathBuf> {
    let relative = Path::new("fonts").join(BUNDLED_CHINESE_FONT_FILE);
    let mut candidates = Vec::new();
    let mut push_unique = |path: PathBuf| {
        if path.is_file() && !candidates.contains(&path) {
            candidates.push(path);
        }
    };
    if let Some(common_dir) = std::env::var_os("VPLIB_COMMON_DIR") {
        let common_dir = PathBuf::from(common_dir);
        if !common_dir.as_os_str().is_empty() {
            push_unique(common_dir.join("assets").join(&relative));
            push_unique(common_dir.join(&relative));
        }
    }
    if let Some(exe_dir) = std::env::current_exe()
        .ok()
        .and_then(|path| path.parent().map(Path::to_path_buf))
    {
        if let Some(install_root) = exe_dir.parent() {
            push_unique(install_root.join("common").join("assets").join(&relative));
        }
        push_unique(exe_dir.join("..").join("common").join("assets").join(&relative));
    }
    if let Ok(cwd) = std::env::current_dir() {
        push_unique(cwd.join("assets").join(&relative));
        // Repository/development layout: `<repo>/fonts/WenJinMinchoP0-Regular.ttf`.
        push_unique(cwd.join(&relative));
    }
    candidates
}

/// Loaded system Chinese font wrapper around fontdue::Font.
pub struct SpineFont {
    font: Font,
}

impl fmt::Debug for SpineFont {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SpineFont")
            .field("has_chinese_glyphs", &self.has_cjk_glyphs())
            .finish()
    }
}

impl SpineFont {
    /// Searches Android/Linux/Windows/macOS system fonts (and optional
    /// VPLIB_SPINE_FONT) for a font containing common Chinese glyphs.
    pub fn load_system_chinese_font() -> Result<Self, AtlasError> {
        let mut candidates = Vec::new();
        if let Some(override_path) = std::env::var_os("VPLIB_SPINE_FONT") {
            if !override_path.is_empty() {
                candidates.push(PathBuf::from(override_path));
            }
        }
        candidates.extend(bundled_chinese_font_candidates());
        candidates.extend(SYSTEM_CHINESE_FONT_PATHS.iter().map(PathBuf::from));
        let mut searched = Vec::with_capacity(candidates.len());
        for path in candidates {
            searched.push(path.clone());
            let Ok(font) = Self::load_from_path(&path) else {
                continue;
            };
            if font.has_cjk_glyphs() {
                return Ok(font);
            }
        }
        Err(AtlasError::NoSystemFont(searched))
    }

    pub fn load_from_path(path: &Path) -> Result<Self, AtlasError> {
        let data = std::fs::read(path).map_err(|err| AtlasError::FontLoad {
            source: path.display().to_string(),
            message: err.to_string(),
        })?;
        Self::from_bytes(data).map_err(|err| match err {
            AtlasError::FontLoad { message, .. } => AtlasError::FontLoad {
                source: path.display().to_string(),
                message,
            },
            other => other,
        })
    }

    pub fn from_bytes(data: Vec<u8>) -> Result<Self, AtlasError> {
        let settings = FontSettings {
            collection_index: 0,
            scale: 64.0,
            load_substitutions: false,
        };
        let font = Font::from_bytes(data, settings).map_err(|err| AtlasError::FontLoad {
            source: "<memory>".to_string(),
            message: err.to_string(),
        })?;
        Ok(Self { font })
    }

    pub fn has_glyph(&self, character: char) -> bool {
        self.font.has_glyph(character)
    }

    pub fn has_cjk_glyphs(&self) -> bool {
        ['中', '文', '图', '书']
            .iter()
            .all(|character| self.font.has_glyph(*character))
    }

    pub fn metrics(&self, character: char, px: f32) -> fontdue::Metrics {
        self.font.metrics(character, px)
    }

    pub fn rasterize_char(&self, character: char, px: f32) -> (fontdue::Metrics, Vec<u8>) {
        self.font.rasterize(character, px)
    }
}

/// Plans the vertical "one glyph per square cell" grid for a spine title.
///
/// No font advance or line-height metrics are used: every character gets a
/// square cell of side `S = texture_width * 0.72`. Consecutive cells overlap
/// vertically by `SPINE_CELL_OVERLAP_FACTOR` (15%), so the centre-to-centre
/// step is `S * 0.85` and the gap between glyphs vanishes. When the stacked
/// cells do not fit the usable height, `S` shrinks proportionally down to
/// [`SPINE_MIN_FONT_PX`]; only then are trailing characters replaced by `…` in
/// the last cell. Truncation is triggered when the shrunk glyph would fall
/// within [`SPINE_MIN_FONT_MARGIN_PX`] of the minimum readable size.
struct VerticalCellPlan {
    cell_side: f32,
    pitch: f32,
    first_center_y: f32,
    chars: Vec<char>,
}

fn plan_vertical_cells(
    chars: &[char],
    texture_width: u32,
    texture_height: u32,
    padding: u32,
) -> Option<VerticalCellPlan> {
    if chars.is_empty() {
        return None;
    }
    let width = texture_width.max(1) as f32;
    let height = texture_height.max(1) as f32;
    let pad = (padding as f32).min(height * 0.25);
    let usable = (height - 2.0 * pad).max(1.0);
    let cell_side0 = (width * SPINE_CELL_WIDTH_FACTOR).max(1.0);
    let overlap = SPINE_CELL_OVERLAP_FACTOR;
    let pitch_factor = 1.0 - overlap;
    let span_factor = |count: f32| {
        if count <= 1.0 {
            1.0
        } else {
            1.0 + (count - 1.0) * pitch_factor
        }
    };
    let count = chars.len() as f32;
    let needed = cell_side0 * span_factor(count);
    let (cell_side, visible): (f32, Vec<char>) = if needed <= usable {
        (cell_side0, chars.to_vec())
    } else {
        let shrunk = usable / span_factor(count);
        if shrunk * SPINE_GLYPH_SCALE >= SPINE_MIN_FONT_PX + SPINE_MIN_FONT_MARGIN_PX {
            (shrunk, chars.to_vec())
        } else {
            let min_side = SPINE_MIN_FONT_PX / SPINE_GLYPH_SCALE;
            let max_cells = (1.0 + (usable / min_side - 1.0) / pitch_factor)
                .floor()
                .max(1.0) as usize;
            let max_cells = max_cells.min(chars.len().saturating_sub(1)).max(1);
            if max_cells <= 1 {
                (min_side, vec!['…'])
            } else {
                let mut truncated: Vec<char> = chars.iter().take(max_cells - 1).copied().collect();
                truncated.push('…');
                (min_side, truncated)
            }
        }
    };
    let pitch = cell_side * pitch_factor;
    let total = cell_side * span_factor(visible.len() as f32);
    let top = ((height - total) * 0.5).max(0.0);
    let first_center_y = top + cell_side * 0.5;
    Some(VerticalCellPlan {
        cell_side,
        pitch,
        first_center_y,
        chars: visible,
    })
}

/// Choose a font pixel size whose median glyph ink height equals `pitch`.
/// fontdue reports the tight ink box rather than the font em, so sizing from
/// the em alone would leave gaps between glyphs even when cells overlap.
fn glyph_font_px_for_ink(
    font: &SpineFont,
    chars: &[char],
    base_px: f32,
    pitch: f32,
    max_px: f32,
) -> f32 {
    let mut heights: Vec<usize> = chars
        .iter()
        .map(|&character| font.rasterize_char(character, base_px).0.height)
        .collect();
    heights.sort_unstable();
    let median = heights.get(heights.len() / 2).copied().unwrap_or(0);
    if median == 0 {
        return base_px;
    }
    base_px * (pitch / median as f32)
}

/// fontdue-backed rasterizer producing vertical square-cell spine labels.
///
/// The label texture keeps the physical spine aspect ratio `W : H`, so the
/// square cells stay square when the texture is mapped onto the 3D spine face.
pub struct FontdueRasterizer {
    font: SpineFont,
}

impl FontdueRasterizer {
    pub fn new(font: SpineFont) -> Self {
        Self { font }
    }

    /// Texture size preserving the physical spine aspect ratio `W : H`.
    fn spine_texture_size(spec: &SpineLabelSpec, style: &SpineTextStyle) -> (u32, u32) {
        let max_width = style.max_width.clamp(8, SPINE_ATLAS_SIZE);
        let aspect = spec.spine_aspect().clamp(0.05, 4.0);
        let mut height = SPINE_LABEL_TEXTURE_HEIGHT_PX.clamp(16, SPINE_ATLAS_SIZE);
        let mut width = ((height as f32 * aspect).round() as u32).max(8);
        if width > max_width {
            width = max_width;
            height = ((width as f32 / aspect).round() as u32)
                .clamp(16, SPINE_ATLAS_SIZE);
            width = ((height as f32 * aspect).round() as u32).clamp(8, max_width);
        }
        (width, height)
    }
}

impl SpineRasterizer for FontdueRasterizer {
    fn rasterize_label(
        &self,
        spec: &SpineLabelSpec,
        style: &SpineTextStyle,
    ) -> RasterizedLabel {
        let padding = style.padding.min(64);
        let (width, height) = Self::spine_texture_size(spec, style);
        let chars: Vec<char> = spec
            .title
            .chars()
            .take_while(|character| *character != '\n' && *character != '\r')
            .filter(|character| !character.is_whitespace())
            .collect();
        let Some(plan) = plan_vertical_cells(&chars, width, height, padding) else {
            return RasterizedLabel {
                book_id: spec.book_id,
                width,
                height,
                coverage: vec![0; (width as usize) * (height as usize)],
                lines: Vec::new(),
            };
        };

        let mut coverage = vec![0_u8; (width as usize) * (height as usize)];
        let base_px = (plan.cell_side * SPINE_GLYPH_SCALE).clamp(1.0, 512.0);
        let max_px = (plan.cell_side * 1.5).max(base_px);
        let font_px = glyph_font_px_for_ink(&self.font, &plan.chars, base_px, plan.pitch, max_px);
        let center_x = width as f32 * 0.5;
        for (index, &character) in plan.chars.iter().enumerate() {
            let center_y = plan.first_center_y + index as f32 * plan.pitch;
            let (metrics, bitmap) = self.font.rasterize_char(character, font_px);
            let glyph_w = metrics.width as i32;
            let glyph_h = metrics.height as i32;
            if glyph_w <= 0 || glyph_h <= 0 || bitmap.len() != (glyph_w * glyph_h) as usize {
                continue;
            }
            // Ignore metrics.xmin/ymin/baseline: align the ink bitmap's geometric
            // centre with the centre of the square cell.
            let dst_x0 = (center_x - glyph_w as f32 * 0.5).round() as i32;
            let dst_y0 = (center_y - glyph_h as f32 * 0.5).round() as i32;
            for gy in 0..glyph_h {
                let dy = dst_y0 + gy;
                if dy < 0 || dy >= height as i32 {
                    continue;
                }
                for gx in 0..glyph_w {
                    let dx = dst_x0 + gx;
                    if dx < 0 || dx >= width as i32 {
                        continue;
                    }
                    let source = bitmap[(gy as usize) * (glyph_w as usize) + gx as usize];
                    let pixel = (dy as usize) * (width as usize) + dx as usize;
                    coverage[pixel] = coverage[pixel].max(source);
                }
            }
        }

        if SPINE_DEBUG_CELL_BORDERS {
            for index in 0..plan.chars.len() {
                let center_y =
                    plan.first_center_y + index as f32 * plan.pitch;
                let left = (center_x - plan.cell_side * 0.5).round() as i32;
                let right = (center_x + plan.cell_side * 0.5).round() as i32;
                let top = (center_y - plan.cell_side * 0.5).round() as i32;
                let bottom = (center_y + plan.cell_side * 0.5).round() as i32;
                for y in top..=bottom {
                    if y < 0 || y >= height as i32 {
                        continue;
                    }
                    for x in left..=right {
                        if x < 0 || x >= width as i32 {
                            continue;
                        }
                        let on_border =
                            x == left || x == right || y == top || y == bottom;
                        if on_border {
                            let pixel = (y as usize) * (width as usize) + x as usize;
                            coverage[pixel] = coverage[pixel].max(64);
                        }
                    }
                }
            }
        }

        let rendered: String = plan.chars.iter().collect();
        RasterizedLabel {
            book_id: spec.book_id,
            width,
            height,
            coverage,
            lines: vec![TextLinePlacement {
                text: rendered,
                x: 0,
                y: 0,
                width,
                height,
            }],
        }
    }
}

/// Packed rectangle inside the 2048x2048 atlas.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AtlasRect {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}

impl AtlasRect {
    pub fn right(&self) -> u32 {
        self.x.saturating_add(self.width)
    }

    pub fn bottom(&self) -> u32 {
        self.y.saturating_add(self.height)
    }

    pub fn area(&self) -> u64 {
        u64::from(self.width) * u64::from(self.height)
    }

    pub fn uv_rect(&self, atlas_size: u32) -> [f32; 4] {
        let size = atlas_size.max(1) as f32;
        [
            self.x as f32 / size,
            self.y as f32 / size,
            self.right() as f32 / size,
            self.bottom() as f32 / size,
        ]
    }

    /// UV rect of the largest centred sub-rect with aspect `target_aspect = W/H`.
    ///
    /// Mapping this rect onto the 3D spine face keeps texture texels uniform,
    /// so square glyph cells stay square on screen even if the atlas slot aspect
    /// differs from the physical spine thickness/height ratio.
    pub fn aspect_fitted_uv_rect(&self, atlas_size: u32, target_aspect: f32) -> [f32; 4] {
        let base = self.uv_rect(atlas_size);
        let label_aspect = self.width.max(1) as f32 / self.height.max(1) as f32;
        let target = if target_aspect.is_finite() && target_aspect > 0.0 {
            target_aspect
        } else {
            return base;
        };
        if (label_aspect - target).abs() <= 1.0e-4 {
            return base;
        }
        let (u0, v0, u1, v1) = (base[0], base[1], base[2], base[3]);
        let (w, h) = (u1 - u0, v1 - v0);
        let (fit_w, fit_h) = if target > label_aspect {
            (w, w / target)
        } else {
            (h * target, h)
        };
        let (cx, cy) = ((u0 + u1) * 0.5, (v0 + v1) * 0.5);
        [
            (cx - fit_w * 0.5).max(0.0),
            (cy - fit_h * 0.5).max(0.0),
            (cx + fit_w * 0.5).min(1.0),
            (cy + fit_h * 0.5).min(1.0),
        ]
    }
}

/// One book label placed inside the shared texture atlas.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SpineAtlasEntry {
    pub shelf_id: u64,
    pub book_id: u64,
    pub rect: AtlasRect,
    pub lines: Vec<TextLinePlacement>,
}

impl SpineAtlasEntry {
    pub fn uv_rect(&self, atlas_size: u32) -> [f32; 4] {
        self.rect.uv_rect(atlas_size)
    }

    /// Aspect-preserving UV rect for a physical spine face of `width_mm` by
    /// `height_mm`. Use this when mapping the label onto the 3D spine mesh.
    pub fn uv_rect_for_spine(
        &self,
        atlas_size: u32,
        width_mm: u32,
        height_mm: u32,
    ) -> [f32; 4] {
        let aspect = width_mm.max(1) as f32 / height_mm.max(1) as f32;
        self.rect.aspect_fitted_uv_rect(atlas_size, aspect)
    }

    pub fn title(&self) -> Option<&str> {
        self.lines.first().map(|line| line.text.as_str())
    }

    pub fn author(&self) -> Option<&str> {
        self.lines.get(1).map(|line| line.text.as_str())
    }
}

#[derive(Debug, Clone, Copy)]
struct FreeSegment {
    x: u32,
    width: u32,
}

#[derive(Debug, Clone)]
struct PackRow {
    y: u32,
    height: u32,
    free: Vec<FreeSegment>,
    allocated: usize,
}

/// Shelf-packed 2048x2048 RGBA texture atlas with LRU shelf group caching.
#[derive(Debug, Clone)]
pub struct SpineAtlas {
    size: u32,
    max_cached_shelves: usize,
    pixels: Vec<u8>,
    rows: Vec<PackRow>,
    next_y: u32,
    entries: HashMap<u64, Vec<SpineAtlasEntry>>,
    lru: VecDeque<u64>,
    used_pixels: u64,
    evictions: u64,
    revision: u64,
}

impl SpineAtlas {
    pub fn new() -> Self {
        Self::with_config(SPINE_ATLAS_SIZE, DEFAULT_ATLAS_CACHE_SHELVES)
            .expect("default atlas config is valid")
    }

    pub fn with_config(size: u32, max_cached_shelves: usize) -> Result<Self, AtlasError> {
        let config = SpineAtlasConfig {
            atlas_size: size,
            max_cached_shelves,
            worker_threads: 1,
        };
        config.validate()?;
        let byte_len = (size as usize)
            .checked_mul(size as usize)
            .and_then(|px| px.checked_mul(SPINE_ATLAS_CHANNELS))
            .ok_or(AtlasError::InvalidConfig("atlas byte size overflow"))?;
        Ok(Self {
            size,
            max_cached_shelves,
            pixels: vec![0; byte_len],
            rows: Vec::new(),
            next_y: 0,
            entries: HashMap::new(),
            lru: VecDeque::new(),
            used_pixels: 0,
            evictions: 0,
            revision: 0,
        })
    }

    pub fn size(&self) -> u32 {
        self.size
    }

    pub fn max_cached_shelves(&self) -> usize {
        self.max_cached_shelves
    }

    /// Raw RGBA8 atlas pixels (row-major, size * size * 4 bytes).
    pub fn pixels(&self) -> &[u8] {
        &self.pixels
    }

    pub fn pixel_len(&self) -> usize {
        self.pixels.len()
    }

    pub fn used_pixels(&self) -> u64 {
        self.used_pixels
    }

    pub fn resident_shelf_count(&self) -> usize {
        self.entries.len()
    }

    pub fn resident_shelf_ids(&self) -> Vec<u64> {
        self.lru.iter().copied().collect()
    }

    pub fn evictions(&self) -> u64 {
        self.evictions
    }

    pub fn revision(&self) -> u64 {
        self.revision
    }

    pub fn contains_shelf(&self, shelf_id: u64) -> bool {
        self.entries.contains_key(&shelf_id)
    }

    pub fn entries(&self, shelf_id: u64) -> Option<&[SpineAtlasEntry]> {
        self.entries.get(&shelf_id).map(Vec::as_slice)
    }

    pub fn entry_for_book(&self, shelf_id: u64, book_id: u64) -> Option<&SpineAtlasEntry> {
        self.entries
            .get(&shelf_id)?
            .iter()
            .find(|entry| entry.book_id == book_id)
    }

    pub fn pixel_at(&self, x: u32, y: u32) -> Option<[u8; 4]> {
        if x >= self.size || y >= self.size {
            return None;
        }
        let index = ((y as usize) * (self.size as usize) + x as usize) * SPINE_ATLAS_CHANNELS;
        Some([
            self.pixels[index],
            self.pixels[index + 1],
            self.pixels[index + 2],
            self.pixels[index + 3],
        ])
    }

    /// Marks an already resident shelf as recently used.
    pub fn touch_shelf(&mut self, shelf_id: u64) -> bool {
        let Some(position) = self.lru.iter().position(|&id| id == shelf_id) else {
            return false;
        };
        self.lru.remove(position);
        self.lru.push_back(shelf_id);
        true
    }

    /// Packs all labels for a shelf as one LRU-tracked block. If space is
    /// tight, additional least-recently-used shelves are evicted first.
    pub fn insert_shelf(
        &mut self,
        shelf_id: u64,
        labels: Vec<RasterizedLabel>,
    ) -> Result<usize, AtlasError> {
        let mut seen_books = HashSet::with_capacity(labels.len());
        for label in &labels {
            label
                .validate(self.size)
                .map_err(|reason| AtlasError::InvalidLabel {
                    book_id: label.book_id,
                    reason,
                })?;
            if !seen_books.insert(label.book_id) {
                return Err(AtlasError::InvalidLabel {
                    book_id: label.book_id,
                    reason: "duplicate book id within shelf job",
                });
            }
        }

        if let Some(position) = self.lru.iter().position(|&id| id == shelf_id) {
            self.lru.remove(position);
        }
        self.remove_shelf_data(shelf_id);
        while self.lru.len() >= self.max_cached_shelves {
            if self.evict_lru_one().is_none() {
                break;
            }
        }

        loop {
            let mut rects = Vec::with_capacity(labels.len());
            let mut failure = None;
            for label in &labels {
                match self.allocate_rect(label.width, label.height) {
                    Some(rect) => rects.push(rect),
                    None => {
                        failure = Some((label.book_id, label.width, label.height));
                        break;
                    }
                }
            }
            if let Some((book_id, width, height)) = failure {
                for rect in rects {
                    self.free_rect(rect);
                }
                if self.evict_lru_one().is_some() {
                    continue;
                }
                return Err(AtlasError::AtlasFull {
                    shelf_id,
                    book_id,
                    width,
                    height,
                });
            }

            let mut entries = Vec::with_capacity(labels.len());
            for (label, &rect) in labels.iter().zip(rects.iter()) {
                self.write_label_pixels(rect, &label.coverage);
                entries.push(SpineAtlasEntry {
                    shelf_id,
                    book_id: label.book_id,
                    rect,
                    lines: label.lines.clone(),
                });
            }
            self.entries.insert(shelf_id, entries);
            self.lru.push_back(shelf_id);
            self.revision = self.revision.wrapping_add(1);
            return Ok(labels.len());
        }
    }

    /// Evicts one least-recently-used shelf block and clears its pixels.
    pub fn evict_lru(&mut self) -> Option<u64> {
        let evicted = self.evict_lru_one();
        if evicted.is_some() {
            self.revision = self.revision.wrapping_add(1);
        }
        evicted
    }

    fn evict_lru_one(&mut self) -> Option<u64> {
        while let Some(shelf_id) = self.lru.pop_front() {
            if self.remove_shelf_data(shelf_id) {
                self.evictions += 1;
                return Some(shelf_id);
            }
        }
        None
    }

    pub fn evict_shelf(&mut self, shelf_id: u64) -> bool {
        if let Some(position) = self.lru.iter().position(|&id| id == shelf_id) {
            self.lru.remove(position);
        }
        if self.remove_shelf_data(shelf_id) {
            self.evictions += 1;
            self.revision = self.revision.wrapping_add(1);
            true
        } else {
            false
        }
    }

    /// Removes every resident shelf and resets the packer to an empty atlas.
    pub fn clear(&mut self) {
        self.rows.clear();
        self.next_y = 0;
        self.entries.clear();
        self.lru.clear();
        self.used_pixels = 0;
        self.pixels.fill(0);
        self.revision = self.revision.wrapping_add(1);
    }

    fn remove_shelf_data(&mut self, shelf_id: u64) -> bool {
        let Some(entries) = self.entries.remove(&shelf_id) else {
            return false;
        };
        for entry in entries {
            self.free_rect(entry.rect);
        }
        true
    }

    fn allocate_rect(&mut self, width: u32, height: u32) -> Option<AtlasRect> {
        if width == 0 || height == 0 || width > self.size || height > self.size {
            return None;
        }
        let mut allocated = None;
        for row in &mut self.rows {
            if row.height < height {
                continue;
            }
            if let Some(segment_index) = row.free.iter().position(|seg| seg.width >= width) {
                let segment = row.free[segment_index];
                let rect = AtlasRect {
                    x: segment.x,
                    y: row.y,
                    width,
                    height,
                };
                if segment.width == width {
                    row.free.remove(segment_index);
                } else {
                    row.free[segment_index].x += width;
                    row.free[segment_index].width -= width;
                }
                row.allocated += 1;
                allocated = Some(rect);
                break;
            }
        }
        if let Some(rect) = allocated {
            self.used_pixels += rect.area();
            return Some(rect);
        }

        let next_y = self.next_y.checked_add(height)?;
        if next_y > self.size {
            return None;
        }
        let free = if width < self.size {
            vec![FreeSegment {
                x: width,
                width: self.size - width,
            }]
        } else {
            Vec::new()
        };
        let rect = AtlasRect {
            x: 0,
            y: self.next_y,
            width,
            height,
        };
        self.rows.push(PackRow {
            y: self.next_y,
            height,
            free,
            allocated: 1,
        });
        self.next_y = next_y;
        self.used_pixels += rect.area();
        Some(rect)
    }

    fn free_rect(&mut self, rect: AtlasRect) {
        if rect.width == 0 || rect.height == 0 {
            return;
        }
        if let Some(row) = self.rows.iter_mut().find(|row| row.y == rect.y) {
            row.allocated = row.allocated.saturating_sub(1);
            let insertion = row
                .free
                .iter()
                .position(|segment| segment.x > rect.x)
                .unwrap_or(row.free.len());
            row.free.insert(
                insertion,
                FreeSegment {
                    x: rect.x,
                    width: rect.width,
                },
            );
            let mut index = 0;
            while index + 1 < row.free.len() {
                let current_end = row.free[index].x.saturating_add(row.free[index].width);
                if current_end >= row.free[index + 1].x {
                    let next = row.free.remove(index + 1);
                    let merged_end = next.x.saturating_add(next.width);
                    if merged_end > current_end {
                        row.free[index].width = merged_end - row.free[index].x;
                    }
                } else {
                    index += 1;
                }
            }
        }
        self.used_pixels = self.used_pixels.saturating_sub(rect.area());
        self.clear_rect_pixels(rect);

        loop {
            let can_pop = self.rows.last().is_some_and(|row| {
                row.allocated == 0
                    && row.free.len() == 1
                    && row.free[0].x == 0
                    && row.free[0].width == self.size
                    && row.y.saturating_add(row.height) == self.next_y
            });
            if can_pop {
                if let Some(row) = self.rows.pop() {
                    self.next_y = row.y;
                }
            } else {
                break;
            }
        }
        if self.rows.is_empty() {
            self.next_y = 0;
        }
    }

    fn clear_rect_pixels(&mut self, rect: AtlasRect) {
        let width = self.size as usize;
        let left = rect.x.min(self.size);
        let right = rect.right().min(self.size);
        let top = rect.y.min(self.size);
        let bottom = rect.bottom().min(self.size);
        if left >= right || top >= bottom {
            return;
        }
        for y in top..bottom {
            let start = ((y as usize) * width + left as usize) * SPINE_ATLAS_CHANNELS;
            let end = ((y as usize) * width + right as usize) * SPINE_ATLAS_CHANNELS;
            self.pixels[start..end].fill(0);
        }
    }

    fn write_label_pixels(&mut self, rect: AtlasRect, coverage: &[u8]) {
        let width = self.size as usize;
        for row in 0..rect.height {
            let src_start = (row as usize) * (rect.width as usize);
            let dst_start =
                (((rect.y + row) as usize) * width + rect.x as usize) * SPINE_ATLAS_CHANNELS;
            for column in 0..rect.width {
                let alpha = coverage[src_start + column as usize];
                let index = dst_start + (column as usize) * SPINE_ATLAS_CHANNELS;
                self.pixels[index] = 255;
                self.pixels[index + 1] = 255;
                self.pixels[index + 2] = 255;
                self.pixels[index + 3] = alpha;
            }
        }
    }
}

impl Default for SpineAtlas {
    fn default() -> Self {
        Self::new()
    }
}

enum WorkerCommand {
    Job {
        cohort: u64,
        job: ShelfAtlasJob,
        style: SpineTextStyle,
    },
    Shutdown,
}

struct WorkerResult {
    shelf_id: u64,
    cohort: u64,
    labels: Vec<RasterizedLabel>,
}

/// Background rasterizer pool feeding a single LRU-cached shelf atlas.
pub struct SpineAtlasService {
    atlas: SpineAtlas,
    job_tx: Sender<WorkerCommand>,
    result_rx: Receiver<WorkerResult>,
    handles: Vec<JoinHandle<()>>,
    pending: HashMap<u64, u64>,
    visible: HashSet<u64>,
    style: SpineTextStyle,
    cohort: u64,
    errors: Vec<AtlasError>,
}

impl SpineAtlasService {
    pub fn new(
        rasterizer: Arc<dyn SpineRasterizer>,
        config: SpineAtlasConfig,
        style: SpineTextStyle,
    ) -> Result<Self, AtlasError> {
        config.validate()?;
        let atlas = SpineAtlas::with_config(config.atlas_size, config.max_cached_shelves)?;
        let (job_tx, job_rx) = mpsc::channel::<WorkerCommand>();
        let job_rx = Arc::new(Mutex::new(job_rx));
        let (result_tx, result_rx) = mpsc::channel::<WorkerResult>();
        let mut handles = Vec::with_capacity(config.worker_threads);

        for index in 0..config.worker_threads {
            let worker_rx = Arc::clone(&job_rx);
            let worker_tx = result_tx.clone();
            let worker_rasterizer = Arc::clone(&rasterizer);
            let spawn_result = thread::Builder::new()
                .name(format!("vplib-spine-atlas-{index}"))
                .spawn(move || loop {
                    let command = {
                        let guard = match worker_rx.lock() {
                            Ok(guard) => guard,
                            Err(poisoned) => poisoned.into_inner(),
                        };
                        guard.recv()
                    };
                    match command {
                        Ok(WorkerCommand::Job {
                            cohort,
                            job,
                            style,
                        }) => {
                            let labels = job
                                .labels
                                .iter()
                                .map(|spec| worker_rasterizer.rasterize_label(spec, &style))
                                .collect();
                            let _ = worker_tx.send(WorkerResult {
                                shelf_id: job.shelf_id,
                                cohort,
                                labels,
                            });
                        }
                        Ok(WorkerCommand::Shutdown) | Err(_) => break,
                    }
                });
            match spawn_result {
                Ok(handle) => handles.push(handle),
                Err(err) => {
                    for _ in 0..handles.len() {
                        let _ = job_tx.send(WorkerCommand::Shutdown);
                    }
                    for handle in handles {
                        let _ = handle.join();
                    }
                    return Err(AtlasError::WorkerStart(err.to_string()));
                }
            }
        }
        drop(result_tx);

        Ok(Self {
            atlas,
            job_tx,
            result_rx,
            handles,
            pending: HashMap::new(),
            visible: HashSet::new(),
            style,
            cohort: 0,
            errors: Vec::new(),
        })
    }

    pub fn with_default_config(
        rasterizer: Arc<dyn SpineRasterizer>,
    ) -> Result<Self, AtlasError> {
        Self::new(
            rasterizer,
            SpineAtlasConfig::default(),
            SpineTextStyle::default(),
        )
    }

    /// Creates a service backed by the system Chinese font.
    pub fn new_fontdue(
        config: SpineAtlasConfig,
        style: SpineTextStyle,
    ) -> Result<Self, AtlasError> {
        let font = SpineFont::load_system_chinese_font()?;
        let rasterizer = Arc::new(FontdueRasterizer::new(font));
        Self::new(rasterizer, config, style)
    }

    pub fn atlas(&self) -> &SpineAtlas {
        &self.atlas
    }

    pub fn style(&self) -> SpineTextStyle {
        self.style
    }

    pub fn pending_jobs(&self) -> usize {
        self.pending.len()
    }

    pub fn errors(&self) -> &[AtlasError] {
        &self.errors
    }

    pub fn take_errors(&mut self) -> Vec<AtlasError> {
        std::mem::take(&mut self.errors)
    }

    /// Replaces the current visible shelf set. Cached shelves are touched in
    /// LRU order; missing shelves are rasterized off the calling thread.
    pub fn request_visible_shelves(&mut self, jobs: Vec<ShelfAtlasJob>) {
        self.visible.clear();
        let mut submitted = HashSet::with_capacity(jobs.len());
        for job in jobs {
            let shelf_id = job.shelf_id;
            if !submitted.insert(shelf_id) {
                continue;
            }
            self.visible.insert(shelf_id);
            if self.atlas.touch_shelf(shelf_id) {
                continue;
            }
            if self.pending.get(&shelf_id) == Some(&self.cohort) {
                continue;
            }
            let command = WorkerCommand::Job {
                cohort: self.cohort,
                job,
                style: self.style,
            };
            if self.job_tx.send(command).is_err() {
                self.errors.push(AtlasError::WorkerStart(
                    "atlas worker channel is closed".to_string(),
                ));
                continue;
            }
            self.pending.insert(shelf_id, self.cohort);
        }
    }

    /// Commits completed worker results that still match the visible set.
    pub fn poll_completed(&mut self) -> Vec<u64> {
        let mut committed = Vec::new();
        loop {
            let result = match self.result_rx.try_recv() {
                Ok(result) => result,
                Err(mpsc::TryRecvError::Empty) | Err(mpsc::TryRecvError::Disconnected) => break,
            };
            if self.pending.get(&result.shelf_id) != Some(&result.cohort) {
                continue;
            }
            self.pending.remove(&result.shelf_id);
            if !self.visible.contains(&result.shelf_id) {
                continue;
            }
            match self
                .atlas
                .insert_shelf(result.shelf_id, result.labels)
            {
                Ok(_) => committed.push(result.shelf_id),
                Err(err) => self.errors.push(err),
            }
        }
        committed
    }

    /// Polls until all submitted jobs complete or the timeout elapses.
    pub fn wait_until_idle(&mut self, timeout: Duration) -> bool {
        let start = Instant::now();
        loop {
            let _ = self.poll_completed();
            if self.pending.is_empty() {
                return true;
            }
            if start.elapsed() >= timeout {
                return false;
            }
            thread::sleep(Duration::from_millis(1));
        }
    }

    /// Discards cached shelves and ignores in-flight results from older requests.
    pub fn clear(&mut self) {
        self.cohort = self.cohort.wrapping_add(1);
        self.pending.clear();
        self.visible.clear();
        self.errors.clear();
        self.atlas.clear();
    }
}

impl Drop for SpineAtlasService {
    fn drop(&mut self) {
        for _ in 0..self.handles.len() {
            let _ = self.job_tx.send(WorkerCommand::Shutdown);
        }
        for handle in self.handles.drain(..) {
            let _ = handle.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::thread::ThreadId;

    struct MockRasterizer {
        thread_ids: Mutex<HashSet<ThreadId>>,
    }

    impl MockRasterizer {
        fn new() -> Arc<Self> {
            Arc::new(Self {
                thread_ids: Mutex::new(HashSet::new()),
            })
        }

        fn thread_ids(&self) -> Vec<ThreadId> {
            self.thread_ids.lock().unwrap().iter().copied().collect()
        }
    }

    impl SpineRasterizer for MockRasterizer {
        fn rasterize_label(
            &self,
            spec: &SpineLabelSpec,
            style: &SpineTextStyle,
        ) -> RasterizedLabel {
            self.thread_ids
                .lock()
                .unwrap()
                .insert(thread::current().id());
            mock_label_for(spec, style)
        }
    }

    fn mock_label_for(spec: &SpineLabelSpec, style: &SpineTextStyle) -> RasterizedLabel {
        let padding = style.padding.min(16);
        let width = 96 + (spec.book_id % 8) as u32 * 12;
        let height = 48;
        let inner_width = width.saturating_sub(padding * 2);
        let mut coverage = vec![0_u8; (width as usize) * (height as usize)];
        for y in 0..height {
            for x in 0..width {
                let value = ((spec.book_id as usize)
                    .wrapping_mul(31)
                    .wrapping_add((y as usize).wrapping_mul(17))
                    .wrapping_add((x as usize).wrapping_mul(13)))
                    % 251;
                coverage[(y as usize) * (width as usize) + x as usize] = value as u8;
            }
        }
        let lines = vec![
            TextLinePlacement {
                text: spec.title.clone(),
                x: padding,
                y: padding,
                width: inner_width,
                height: 20,
            },
            TextLinePlacement {
                text: spec.author.clone(),
                x: padding,
                y: padding + 24,
                width: inner_width,
                height: 16,
            },
        ];
        RasterizedLabel {
            book_id: spec.book_id,
            width,
            height,
            coverage,
            lines,
        }
    }

    fn sample_label(book_id: u64, style: &SpineTextStyle) -> RasterizedLabel {
        mock_label_for(
            &SpineLabelSpec::new(
                book_id,
                format!("中文书名第{book_id}册"),
                format!("作者{book_id}"),
            ),
            style,
        )
    }

    fn make_job(shelf_id: u64, books_per_shelf: usize) -> ShelfAtlasJob {
        let labels = (0..books_per_shelf)
            .map(|index| {
                SpineLabelSpec::new(
                    shelf_id * 1000 + index as u64,
                    format!("第{shelf_id}组书架中文书名{index}"),
                    format!("分类作者{index}"),
                )
            })
            .collect();
        ShelfAtlasJob::new(shelf_id, labels)
    }

    fn assert_label_pixels(atlas: &SpineAtlas, entry: &SpineAtlasEntry, label: &RasterizedLabel) {
        assert_eq!(entry.rect.width, label.width);
        assert_eq!(entry.rect.height, label.height);
        for row in 0..label.height {
            for column in 0..label.width {
                let alpha =
                    label.coverage[(row as usize) * (label.width as usize) + column as usize];
                let pixel = atlas
                    .pixel_at(entry.rect.x + column, entry.rect.y + row)
                    .expect("entry rect inside atlas");
                assert_eq!(pixel, [255, 255, 255, alpha]);
            }
        }
    }

    fn rects_overlap(a: AtlasRect, b: AtlasRect) -> bool {
        a.x < b.right() && b.x < a.right() && a.y < b.bottom() && b.y < a.bottom()
    }

    fn assert_resident_layout_is_valid(atlas: &SpineAtlas) {
        let mut rects = Vec::new();
        let mut area_sum = 0_u64;
        for shelf_id in atlas.resident_shelf_ids() {
            let entries = atlas.entries(shelf_id).expect("resident shelf has entries");
            for entry in entries {
                let rect = entry.rect;
                assert!(rect.x < atlas.size() && rect.y < atlas.size());
                assert!(rect.width > 0 && rect.height > 0);
                assert!(rect.right() <= atlas.size());
                assert!(rect.bottom() <= atlas.size());
                for line in &entry.lines {
                    assert!(line.x + line.width <= rect.width);
                    assert!(line.y + line.height <= rect.height);
                }
                area_sum += rect.area();
                for previous in &rects {
                    assert!(
                        !rects_overlap(rect, *previous),
                        "overlapping atlas rects {rect:?} and {previous:?}"
                    );
                }
                rects.push(rect);
            }
        }
        assert_eq!(area_sum, atlas.used_pixels());
    }

    #[test]
    fn lru_cache_evicts_oldest_shelf_and_clears_pixels() {
        let style = SpineTextStyle::default();
        let mut atlas = SpineAtlas::new();
        assert_eq!(atlas.pixel_len(), SPINE_ATLAS_BYTES);
        assert_eq!(atlas.max_cached_shelves(), 3);
        assert_eq!(atlas.used_pixels(), 0);
        assert_eq!(atlas.evict_lru(), None);

        atlas
            .insert_shelf(
                10,
                vec![sample_label(101, &style), sample_label(102, &style)],
            )
            .unwrap();
        atlas
            .insert_shelf(
                20,
                vec![sample_label(201, &style), sample_label(202, &style)],
            )
            .unwrap();
        atlas
            .insert_shelf(
                30,
                vec![sample_label(301, &style), sample_label(302, &style)],
            )
            .unwrap();
        assert_eq!(atlas.resident_shelf_ids(), vec![10, 20, 30]);
        assert_eq!(atlas.resident_shelf_count(), 3);
        assert_resident_layout_is_valid(&atlas);

        let shelf_20_rects: Vec<AtlasRect> = atlas
            .entries(20)
            .unwrap()
            .iter()
            .map(|entry| entry.rect)
            .collect();
        assert!(atlas.evict_shelf(20));
        assert!(!atlas.contains_shelf(20));
        assert_eq!(atlas.resident_shelf_ids(), vec![10, 30]);
        for rect in shelf_20_rects {
            for y in rect.y..rect.bottom() {
                for x in rect.x..rect.right() {
                    assert_eq!(atlas.pixel_at(x, y), Some([0, 0, 0, 0]));
                }
            }
        }
        assert_resident_layout_is_valid(&atlas);

        atlas
            .insert_shelf(
                40,
                vec![sample_label(401, &style), sample_label(402, &style)],
            )
            .unwrap();
        assert_eq!(atlas.resident_shelf_ids(), vec![10, 30, 40]);
        assert!(atlas.touch_shelf(10));
        assert_eq!(atlas.resident_shelf_ids(), vec![30, 40, 10]);
        atlas
            .insert_shelf(
                50,
                vec![sample_label(501, &style), sample_label(502, &style)],
            )
            .unwrap();
        assert!(!atlas.contains_shelf(30));
        assert_eq!(atlas.resident_shelf_ids(), vec![40, 10, 50]);
        assert_eq!(atlas.evictions(), 2);
        assert_resident_layout_is_valid(&atlas);

        atlas.clear();
        assert_eq!(atlas.resident_shelf_count(), 0);
        assert_eq!(atlas.resident_shelf_ids(), Vec::<u64>::new());
        assert_eq!(atlas.used_pixels(), 0);
        assert_eq!(atlas.pixel_len(), SPINE_ATLAS_BYTES);
        assert!(atlas.pixels().iter().all(|byte| *byte == 0));
        assert_eq!(atlas.evict_lru(), None);
    }

    #[test]
    fn background_pool_switches_thirty_chinese_shelves_without_leaks_or_overlap() {
        let style = SpineTextStyle::default();
        let config = SpineAtlasConfig::default();
        let mock = MockRasterizer::new();
        let main_thread = thread::current().id();
        let mut service = SpineAtlasService::new(Arc::clone(&mock) as Arc<dyn SpineRasterizer>, config, style)
            .expect("service starts");
        let mut resident_ids = Vec::new();

        for shelf_id in 1..=30_u64 {
            let job = make_job(shelf_id, 30);
            let expected_specs = job.labels.clone();
            service.request_visible_shelves(vec![job]);
            assert!(
                service.wait_until_idle(Duration::from_secs(10)),
                "shelf {shelf_id} rasterization timed out"
            );
            let atlas = service.atlas();
            assert_eq!(atlas.size(), SPINE_ATLAS_SIZE);
            assert_eq!(atlas.pixel_len(), SPINE_ATLAS_BYTES);
            assert!(atlas.contains_shelf(shelf_id));
            assert_eq!(atlas.resident_shelf_count(), (shelf_id as usize).min(3));
            assert_resident_layout_is_valid(atlas);
            assert!(atlas.used_pixels() <= u64::from(SPINE_ATLAS_SIZE) * u64::from(SPINE_ATLAS_SIZE));

            let entries = atlas.entries(shelf_id).expect("current shelf resident");
            assert_eq!(entries.len(), 30);
            for spec in &expected_specs {
                let entry = atlas
                    .entry_for_book(shelf_id, spec.book_id)
                    .expect("book entry present");
                let expected = mock_label_for(spec, &style);
                assert_eq!(entry.title(), Some(spec.title.as_str()));
                assert_eq!(entry.author(), Some(spec.author.as_str()));
                assert_eq!(entry.lines, expected.lines);
                assert_label_pixels(atlas, entry, &expected);
            }
            resident_ids = atlas.resident_shelf_ids();
            assert_eq!(resident_ids.len(), (shelf_id as usize).min(3));
            if shelf_id > 3 {
                assert!(!atlas.contains_shelf(shelf_id - 3));
            }
        }
        assert_eq!(resident_ids, vec![28, 29, 30]);
        assert_eq!(service.atlas().evictions(), 27);
        assert!(service.errors().is_empty());
        let worker_threads = mock.thread_ids();
        assert!(!worker_threads.is_empty());
        assert!(!worker_threads.contains(&main_thread));
        assert!(worker_threads.len() <= 2);

        service.clear();
        assert_eq!(service.pending_jobs(), 0);
        assert_eq!(service.atlas().resident_shelf_count(), 0);
        assert_eq!(service.atlas().used_pixels(), 0);
        assert_eq!(service.atlas().pixel_len(), SPINE_ATLAS_BYTES);
        assert!(service.atlas().pixels().iter().all(|byte| *byte == 0));

        service.request_visible_shelves(vec![make_job(77, 30)]);
        assert!(service.wait_until_idle(Duration::from_secs(10)));
        assert!(service.atlas().contains_shelf(77));
        assert_eq!(service.atlas().entries(77).unwrap().len(), 30);
        assert_resident_layout_is_valid(service.atlas());
    }

    #[test]
    fn vertical_square_cell_plan_matches_ratios_and_truncates_at_min_font() {
        let chars: Vec<char> = "中文书名".chars().collect();
        let plan = plan_vertical_cells(&chars, 40, 256, 2).expect("plan");
        assert!((plan.cell_side - 40.0 * SPINE_CELL_WIDTH_FACTOR).abs() < 1.0e-4);
        assert!((plan.pitch - plan.cell_side * (1.0 - SPINE_CELL_OVERLAP_FACTOR)).abs() < 1.0e-4);
        assert_eq!(plan.chars, chars);
        let pitch = plan.pitch;
        assert!((pitch - plan.cell_side * 0.85).abs() < 1.0e-3);
        // Grid is vertically centred inside the 256px texture.
        let total = plan.cell_side + 3.0 * pitch;
        let top = plan.first_center_y - plan.cell_side * 0.5;
        assert!(((top + total * 0.5) - 128.0).abs() < 0.01);

        // A medium title shrinks the square cells proportionally instead of
        // truncating while the font stays readable.
        let medium: Vec<char> = "一二三四五六七八九十十一十二".chars().collect();
        let shrunk = plan_vertical_cells(&medium, 40, 256, 2).expect("shrunk plan");
        assert_eq!(shrunk.chars.len(), medium.len());
        assert!(shrunk.cell_side < 40.0 * SPINE_CELL_WIDTH_FACTOR);
        assert!(shrunk.cell_side * SPINE_GLYPH_SCALE >= SPINE_MIN_FONT_PX - 1.0e-3);

        // Only when even the minimum readable font cannot fit are trailing
        // characters replaced by an ellipsis in the last cell.
        let long: Vec<char> = "超长中文书名避头尾排版测试第一卷第二册第三部第四集第五篇第六卷第七册第八".chars().collect();
        let truncated = plan_vertical_cells(&long, 40, 256, 2).expect("truncated plan");
        assert!(truncated.chars.len() < long.len());
        assert_eq!(truncated.chars.last(), Some(&'…'));
        assert!(
            (truncated.cell_side * SPINE_GLYPH_SCALE - SPINE_MIN_FONT_PX).abs() < 1.0e-3
        );
    }

    #[test]
    fn glyph_font_scales_to_fill_pitch_without_gaps() {
        let Ok(font) = SpineFont::load_system_chinese_font() else {
            return;
        };
        assert!(font.has_cjk_glyphs());
        let chars: Vec<char> = "中文测试".chars().collect();
        let base_px = 32.0_f32;
        let pitch = 40.0_f32;
        let px = super::glyph_font_px_for_ink(&font, &chars, base_px, pitch, 100.0);
        assert!(px > base_px * 1.05, "expected ink-driven bump, got {px}");
        let (metrics, _) = font.rasterize_char('中', px);
        assert!(
            (metrics.height as f32 - pitch).abs() < pitch * 0.15,
            "ink height {} should approach pitch {pitch}",
            metrics.height
        );
    }

    #[test]
    fn fontdue_rasterizes_real_chinese_title_and_author_within_bounds() {
        let Ok(font) = SpineFont::load_system_chinese_font() else {
            return;
        };
        assert!(font.has_cjk_glyphs());
        assert!(font.has_glyph('图'));
        let rasterizer = FontdueRasterizer::new(font);
        let style = SpineTextStyle {
            title_px: 28.0,
            author_px: 18.0,
            max_width: 320,
            line_gap: 4,
            padding: 2,
        };
        let spec = SpineLabelSpec::new(7, "虚拟3D个人图书馆", "测试作者")
            .with_spine_dimensions(32, 210);
        let label = rasterizer.rasterize_label(&spec, &style);
        assert_eq!(label.validate(SPINE_ATLAS_SIZE), Ok(()));
        assert_eq!(label.lines.len(), 1);
        assert_eq!(label.lines[0].text, "虚拟3D个人图书馆");
        assert_eq!(label.lines[0].x, 0);
        assert_eq!(label.lines[0].width, label.width);
        assert_eq!(label.lines[0].height, label.height);
        // Label texture keeps the physical spine aspect W:H (32:210).
        let label_aspect = label.width as f32 / label.height as f32;
        let spine_aspect = 32.0 / 210.0;
        assert!(
            (label_aspect - spine_aspect).abs() < 0.01,
            "label aspect {label_aspect} should match spine aspect {spine_aspect}"
        );
        assert!(label.width <= style.max_width);
        assert!(label.coverage.iter().any(|coverage| *coverage > 0));
        let repeated = rasterizer.rasterize_label(&spec, &style);
        assert_eq!(label, repeated);

        // First cell: the glyph ink must sit centred in the square cell.
        let plan = plan_vertical_cells(&"虚拟3D个人图书馆".chars().collect::<Vec<_>>(), label.width, label.height, style.padding)
            .expect("plan");
        let mut min_y = u32::MAX;
        let mut max_y = 0_u32;
        for y in 0..label.height {
            for x in 0..label.width {
                if label.coverage[(y as usize) * (label.width as usize) + x as usize] > 0 {
                    min_y = min_y.min(y);
                    max_y = max_y.max(y);
                }
            }
        }
        assert!(min_y != u32::MAX);
        // The first cell is vertically centred on `first_center_y`.
        assert!(plan.first_center_y <= label.height as f32);
        assert!(min_y < plan.first_center_y.round() as u32 + 8);
        assert!(max_y < label.height);

        let long_title = "超长中文书名避头尾排版测试第一卷第二册第三部第四集第五篇第六卷第七册第八";
        let long = rasterizer.rasterize_label(
            &SpineLabelSpec::new(8, long_title, "长作者名测试").with_spine_dimensions(32, 210),
            &style,
        );
        assert_eq!(long.validate(SPINE_ATLAS_SIZE), Ok(()));
        assert!(long.lines[0].text.chars().count() < long_title.chars().count());
        assert!(long.lines[0].text.ends_with('…'));

        let blank = rasterizer.rasterize_label(&SpineLabelSpec::new(9, "", ""), &style);
        assert_eq!(blank.validate(SPINE_ATLAS_SIZE), Ok(()));
        assert!(blank.lines.is_empty());
        assert!(blank.coverage.iter().all(|coverage| *coverage == 0));
    }

    #[test]
    fn aspect_fitted_uv_rect_keeps_uniform_texels() {
        let rect = AtlasRect {
            x: 100,
            y: 200,
            width: 40,
            height: 300,
        };
        // Matching aspect returns the full rect.
        let matched = rect.aspect_fitted_uv_rect(2048, 40.0 / 300.0);
        assert_eq!(matched, rect.uv_rect(2048));
        // A wider target crops height symmetrically while keeping the same centre.
        let wider = rect.aspect_fitted_uv_rect(2048, 40.0 / 150.0);
        let full = rect.uv_rect(2048);
        let center_x = (full[0] + full[2]) * 0.5;
        let center_y = (full[1] + full[3]) * 0.5;
        assert!(((wider[0] + wider[2]) * 0.5 - center_x).abs() < 1.0e-6);
        assert!(((wider[1] + wider[3]) * 0.5 - center_y).abs() < 1.0e-6);
        let uv_aspect = (wider[2] - wider[0]) / (wider[3] - wider[1]);
        assert!((uv_aspect - 40.0 / 150.0).abs() < 1.0e-3);
        // A narrower target crops width symmetrically.
        let narrower = rect.aspect_fitted_uv_rect(2048, 40.0 / 600.0);
        let uv_aspect = (narrower[2] - narrower[0]) / (narrower[3] - narrower[1]);
        assert!((uv_aspect - 40.0 / 600.0).abs() < 1.0e-3);
    }

    #[test]
    fn invalid_inputs_and_atlas_full_fail_cleanly() {
        assert_eq!(
            SpineAtlasConfig {
                atlas_size: 8,
                max_cached_shelves: 3,
                worker_threads: 2,
            }
            .validate(),
            Err(AtlasError::InvalidConfig(
                "atlas_size must be between 16 and 8192"
            ))
        );
        assert_eq!(
            SpineAtlasConfig {
                atlas_size: 64,
                max_cached_shelves: 0,
                worker_threads: 1,
            }
            .validate(),
            Err(AtlasError::InvalidConfig(
                "max_cached_shelves must be at least 1"
            ))
        );
        assert_eq!(
            SpineAtlasConfig {
                atlas_size: 64,
                max_cached_shelves: 1,
                worker_threads: 0,
            }
            .validate(),
            Err(AtlasError::InvalidConfig(
                "worker_threads must be at least 1"
            ))
        );
        assert!(matches!(
            SpineFont::from_bytes(vec![0, 1, 2, 3]),
            Err(AtlasError::FontLoad { .. })
        ));

        let style = SpineTextStyle::default();
        let mut atlas = SpineAtlas::with_config(16, 1).unwrap();
        let mut bad = sample_label(1, &style);
        bad.coverage.pop();
        assert!(matches!(
            atlas.insert_shelf(1, vec![bad]),
            Err(AtlasError::InvalidLabel { book_id: 1, .. })
        ));
        let mut bad_line = sample_label(2, &style);
        bad_line.lines[0].x = bad_line.width;
        assert!(matches!(
            atlas.insert_shelf(2, vec![bad_line]),
            Err(AtlasError::InvalidLabel { book_id: 2, .. })
        ));
        assert_eq!(atlas.resident_shelf_count(), 0);
        assert_eq!(atlas.used_pixels(), 0);

        let full_label = |book_id: u64| RasterizedLabel {
            book_id,
            width: 16,
            height: 16,
            coverage: vec![128; 256],
            lines: Vec::new(),
        };
        let full = atlas.insert_shelf(3, vec![full_label(31), full_label(32)]);
        assert!(matches!(
            full,
            Err(AtlasError::AtlasFull {
                shelf_id: 3,
                book_id: 32,
                width: 16,
                height: 16
            })
        ));
        assert_eq!(atlas.resident_shelf_count(), 0);
        assert_eq!(atlas.used_pixels(), 0);
        assert!(atlas.pixels().iter().all(|byte| *byte == 0));

        assert_eq!(atlas.insert_shelf(4, vec![full_label(41)]), Ok(1));
        assert!(atlas.contains_shelf(4));
        assert_eq!(atlas.insert_shelf(5, vec![full_label(51)]), Ok(1));
        assert!(!atlas.contains_shelf(4));
        assert!(atlas.contains_shelf(5));
        assert_eq!(atlas.evictions(), 1);
    }
}



