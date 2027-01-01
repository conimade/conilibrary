//! L3 desktop reading HUD (T43).
//!
//! Drives the `vplib-reader` paginator and adaptive single/dual-page layout
//! from the `egui` overlay while every annotation stays anchored to
//! `(chapter_index, start_char_offset, end_char_offset)`.
//!
//! * Page turning: arrow keys, `Space`, `PageUp`/`PageDown` and mouse wheel.
//! * Text selection: left-button press + drag through `SelectionController`,
//!   opening the floating toolbar (copy / highlight / wavy underline / note /
//!   bookmark).
//! * Persistence: annotations are upserted into SQLite `notes` with the
//!   Android-compatible `style_type` values `HIGHLIGHT`, `UNDERLINE`, `NOTE`
//!   and bookmarks into `bookmarks`; both append `sync_log` entries. Exiting
//!   L3 persists progress/status through `WorkspaceController`, refreshing the
//!   catalog, shelf deck and pinned "常用书架" ordering.
//! * Reflow: switching single/dual-page mode or font size re-paginates through
//!   `AdaptiveSpreadLayout` and re-resolves every annotation from its character
//!   offsets, so highlight/wavy-underline geometry stays aligned with glyphs.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use egui::{
    Align2, Color32, Context, FontData, FontDefinitions, FontFamily, FontId, Id, Pos2, Stroke, Vec2,
};
use serde::{Deserialize, Serialize};
use thiserror::Error;

use vplib_reader::{
    build_page_plan, code_block_at as query_code_block_at, code_block_badge_label,
    compose_spread_plan, expand_wavy_stroke, load_book_cached, resolve_chapter_resource,
    AdaptiveSpreadLayout, ChapterContent, CodeBlockHit, GlyphHitBoxIndex, HighlightRange,
    PageContent, PageLayout, PageRenderPlan, PageSpreadMode, Paginator, PaginatorBook,
    ReaderChrome, ReaderTextSelection, ReaderTheme, ReadingAnchor, Rect, RgbaColor,
    SelectionController, SelectionHandle, SelectionRange, SelectionState, SelectionVisual,
    SpreadSide, SpreadViewport, TextAlign, TextMeasurer, TextRole, WavyUnderlineRange,
    spread_pair_for_page,
};

use crate::db::{BookmarkEntity, Database, DbError, NoteEntity};
use crate::importer::{managed_book_path, EbookFormat};

/// Android-compatible `notes.style_type` values.
pub const NOTE_STYLE_HIGHLIGHT: &str = "HIGHLIGHT";
pub const NOTE_STYLE_UNDERLINE: &str = "UNDERLINE";
pub const NOTE_STYLE_NOTE: &str = "NOTE";

/// Default reading font size (sp).
pub const DEFAULT_READER_FONT_SIZE: f32 = 18.0;
const MIN_READER_FONT_SIZE: f32 = 10.0;
const MAX_READER_FONT_SIZE: f32 = 48.0;

/// Reader page-canvas zoom limits (1.0 = normal paginated page; mirrors
/// Android `ReaderContentScreen`). The text layout never changes while
/// zooming; the whole page is only scaled and panned like a sheet of paper.
pub const MIN_READER_ZOOM: f32 = 1.0;
pub const MAX_READER_ZOOM: f32 = 4.0;
const READER_ZOOM_EPSILON: f32 = 0.01;
/// Maximum delay between two clicks that form a double-click.
const READER_DOUBLE_CLICK_INTERVAL_MS: u64 = 350;
/// Maximum pointer travel between the two clicks of a double-click.
const READER_DOUBLE_CLICK_DISTANCE: f32 = 12.0;

/// Persisted desktop reader settings file name (atomic JSON store).
pub const READER_SETTINGS_FILE: &str = "reader_settings.json";

/// Reader page-canvas wheel zoom sensitivity (matches the library host values).
const WHEEL_ZOOM_PER_LINE: f32 = 1.12;
const PIXEL_WHEEL_ZOOM_SENSITIVITY: f32 = 0.0025;

/// Resolves the derived reader parse-cache directory:
/// `%LOCALAPPDATA%\ConiLibrary\cache\reader\` (never under `books/`).
pub fn default_reader_cache_dir() -> PathBuf {
    if let Some(local) = std::env::var_os("LOCALAPPDATA") {
        return PathBuf::from(local)
            .join(crate::db::APP_DATA_DIR)
            .join("cache")
            .join("reader");
    }
    crate::db::default_db_path()
        .parent()
        .unwrap_or_else(|| Path::new("."))
        .join("cache")
        .join("reader")
}
pub const DEFAULT_CODE_BLOCK_WRAP: bool = true;
pub const DEFAULT_SHOW_CODE_LINE_NUMBERS: bool = false;
/// Default top/bottom blank lines kept clear of page text.
pub const DEFAULT_READER_BLANK_LINES: u32 = 1;
const MAX_READER_BLANK_LINES: u32 = vplib_reader::MAX_BLANK_LINES;
/// UI label for the bundled WenJin Mincho reading font (the default choice).
pub const BUNDLED_READER_FONT_LABEL: &str = "文津宋体（内置）";
/// egui family name used exclusively for reader page prose so the HUD chrome
/// keeps its default font while the user-selected reading font applies only
/// to book text.
pub const READER_PAGE_FONT_FAMILY: &str = "conireader-page-font";

/// Reader typography/interaction toggles persisted across sessions.
///
/// Missing fields in older JSON files fall back to the struct defaults
/// (`code_block_wrap = true`, `show_code_line_numbers = false`,
/// `font_family = None` / bundled WenJin) without rewriting or discarding the
/// existing fields, so migration is lossless.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ReaderSettings {
    pub code_block_wrap: bool,
    pub show_code_line_numbers: bool,
    /// Installed system font family selected for book body text; `None`
    /// selects the bundled WenJin Mincho default.
    pub font_family: Option<String>,
    /// Reading font size (sp); shared globally across all books.
    pub font_size: f32,
    /// Blank lines reserved at the top/bottom of each page content box.
    pub top_blank_lines: u32,
    pub bottom_blank_lines: u32,
}

impl Default for ReaderSettings {
    fn default() -> Self {
        Self {
            code_block_wrap: DEFAULT_CODE_BLOCK_WRAP,
            show_code_line_numbers: DEFAULT_SHOW_CODE_LINE_NUMBERS,
            font_family: None,
            font_size: DEFAULT_READER_FONT_SIZE,
            top_blank_lines: DEFAULT_READER_BLANK_LINES,
            bottom_blank_lines: DEFAULT_READER_BLANK_LINES,
        }
    }
}

impl ReaderSettings {
    pub fn sanitized(mut self) -> Self {
        self.font_family = self
            .font_family
            .map(|family| family.trim().to_owned())
            .filter(|family| !family.is_empty());
        self.font_size = if self.font_size.is_finite() {
            self.font_size
                .clamp(MIN_READER_FONT_SIZE, MAX_READER_FONT_SIZE)
        } else {
            DEFAULT_READER_FONT_SIZE
        };
        self.top_blank_lines = self.top_blank_lines.min(MAX_READER_BLANK_LINES);
        self.bottom_blank_lines = self.bottom_blank_lines.min(MAX_READER_BLANK_LINES);
        self
    }
}

fn resolve_reader_font(family: &str) -> Option<crate::platform::win_fonts::SystemCjkFont> {
    let family = family.trim();
    if family.is_empty() {
        return None;
    }
    if family.starts_with(crate::platform::imported_fonts::IMPORT_PREFIX) {
        return crate::platform::imported_fonts::resolve_imported_font(family);
    }
    crate::platform::win_fonts::SystemFontCatalog::load().select_family(family)
}

/// One selectable entry in the reader settings font picker.
#[derive(Debug, Clone, PartialEq, Eq)]
struct FontChoice {
    id: String,
    label: String,
}

fn font_display_label(id: &str) -> String {
    if id.starts_with(crate::platform::imported_fonts::IMPORT_PREFIX) {
        crate::platform::imported_fonts::display_label_for_id(id)
    } else {
        id.to_owned()
    }
}

/// Installs a lightweight system CJK font for the startup/recent-reading UI.
/// This avoids loading the ~57 MB bundled reader fonts until a book page is
/// actually opened, cutting cold-start time and eliminating the white window.
pub fn install_startup_ui_fonts(ctx: &Context) {
    let mut definitions = FontDefinitions::default();
    if let Some(font) = crate::load_fast_system_cjk_font(Instant::now())
        .or_else(crate::platform::win_fonts::load_system_cjk_font)
    {
        let mut data = FontData::from_owned(font.data);
        data.index = font.face_index;
        let name = "conireader-startup-ui-cjk".to_owned();
        definitions
            .font_data
            .insert(name.clone(), Arc::new(data));
        for family in [FontFamily::Proportional, FontFamily::Monospace] {
            definitions
                .families
                .entry(family)
                .or_default()
                .push(name.clone());
        }
    }
    ctx.set_fonts(definitions);
}

/// Installs bundled WenJin Mincho for egui chrome plus an optional installed
/// system family as the dominant face of the dedicated reader page font
/// family. Missing/corrupt selections fall back to bundled WenJin.
pub fn install_reader_fonts(ctx: &Context, selected_reader_font: Option<&str>) {
    let bundled = vplib_reader::load_bundled_cjk_fonts(vplib_reader::default_asset_locator());
    let mut definitions = FontDefinitions::default();
    let mut bundled_names = Vec::new();
    if !bundled.is_empty() {
        let names = [
            "conireader-wenjin-p0",
            "conireader-wenjin-p2",
            "conireader-wenjin-p3",
        ];
        for (index, data) in bundled.into_iter().enumerate().take(names.len()) {
            let name = names[index];
            definitions
                .font_data
                .insert(name.to_owned(), Arc::new(FontData::from_owned(data)));
            bundled_names.push(name.to_owned());
        }
        let proportional = definitions
            .families
            .entry(FontFamily::Proportional)
            .or_default();
        for name in bundled_names.iter().rev() {
            proportional.insert(0, name.clone());
        }
        definitions
            .families
            .entry(FontFamily::Monospace)
            .or_default()
            .extend(bundled_names.iter().cloned());
    } else if let Some(font) = crate::load_fast_system_cjk_font(Instant::now())
        .or_else(crate::platform::win_fonts::load_system_cjk_font)
    {
        let mut data = FontData::from_owned(font.data);
        data.index = font.face_index;
        definitions
            .font_data
            .insert("conireader-cjk".to_owned(), Arc::new(data));
        for font_family in [FontFamily::Proportional, FontFamily::Monospace] {
            definitions
                .families
                .entry(font_family)
                .or_default()
                .push("conireader-cjk".to_owned());
        }
        bundled_names.push("conireader-cjk".to_owned());
    }

    let mut selected_name = None;
    if let Some(font) = selected_reader_font.and_then(resolve_reader_font) {
        let mut data = FontData::from_owned(font.data);
        data.index = font.face_index;
        let name = "conireader-selected-reading-font".to_owned();
        definitions
            .font_data
            .insert(name.clone(), Arc::new(data));
        selected_name = Some(name);
    }

    let mut page_fonts = Vec::new();
    if let Some(name) = selected_name {
        page_fonts.push(name);
    }
    page_fonts.extend(bundled_names);
    if page_fonts.is_empty() {
        if let Some(proportional) = definitions
            .families
            .get(&FontFamily::Proportional)
            .cloned()
        {
            page_fonts = proportional;
        }
    }
    definitions.families.insert(
        FontFamily::Name(READER_PAGE_FONT_FAMILY.into()),
        page_fonts,
    );
    ctx.set_fonts(definitions);
}

/// Errors produced while persisting reader settings.
#[derive(Debug, Error)]
pub enum ReaderSettingsStoreError {
    #[error("failed to serialize reader settings: {0}")]
    Serialize(#[from] serde_json::Error),
    #[error("failed to atomically write reader settings: {0}")]
    Atomic(#[from] vplib_sync::atomic_fs::AtomicFsError),
}

/// Atomic JSON settings store using the shared crash-safe writer
/// (`.tmp -> verify/fsync -> .bak -> rename`), never overwriting in place.
#[derive(Debug, Clone)]
pub struct ReaderSettingsStore {
    path: PathBuf,
}

impl ReaderSettingsStore {
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Self { path: path.into() }
    }

    /// Default `%APPDATA%\ConiLibrary\reader_settings.json` path with
    /// XDG/home fallbacks matching `window_state`.
    pub fn default_path() -> PathBuf {
        let file_name = READER_SETTINGS_FILE;
        if let Some(appdata) = std::env::var_os("APPDATA") {
            return PathBuf::from(appdata)
                .join(crate::window_state::APP_DATA_DIR)
                .join(file_name);
        }
        if let Some(xdg) = std::env::var_os("XDG_CONFIG_HOME") {
            return PathBuf::from(xdg)
                .join(crate::window_state::APP_DATA_DIR)
                .join(file_name);
        }
        if let Some(home) = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE"))
        {
            return PathBuf::from(home)
                .join(".config")
                .join(crate::window_state::APP_DATA_DIR)
                .join(file_name);
        }
        std::env::temp_dir()
            .join(crate::window_state::APP_DATA_DIR)
            .join(file_name)
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Loads saved settings. Missing, corrupt or partial files fall back to
    /// safe defaults per missing field without deleting the old file.
    pub fn load(&self) -> ReaderSettings {
        fs::read_to_string(&self.path)
            .ok()
            .and_then(|text| serde_json::from_str::<ReaderSettings>(&text).ok())
            .map(ReaderSettings::sanitized)
            .unwrap_or_default()
    }

    pub fn save(&self, settings: &ReaderSettings) -> Result<(), ReaderSettingsStoreError> {
        let bytes = serde_json::to_vec_pretty(settings)?;
        vplib_sync::atomic_fs::atomic_write(&self.path, &bytes)?;
        Ok(())
    }
}

/// Errors surfaced while opening a book or persisting annotations.
#[derive(Debug, Error)]
pub enum ReaderError {
    #[error("数据库错误：{0}")]
    Database(#[from] DbError),
    #[error("文件读写错误：{0}")]
    Io(#[from] std::io::Error),
    #[error("{0}")]
    Message(String),
}

/// Snapshot used when leaving L3 to persist the reading position.
#[derive(Debug, Clone, PartialEq)]
pub struct ReaderSessionSummary {
    pub book_id: i64,
    pub chapter_index: usize,
    pub char_offset: u64,
    pub progress: f64,
}

#[derive(Debug)]
struct ActiveSelection {
    side: SpreadSide,
    chapter_index: usize,
    page_index: usize,
    controller: SelectionController,
}

#[derive(Debug, Clone)]
struct NoteEditor {
    selection: ReaderTextSelection,
    draft: String,
}

#[derive(Debug, Clone, Copy)]
struct CodePanDrag {
    side: SpreadSide,
    start_pointer_x: f32,
    start_pan_x: f32,
}

/// Active left-button drag that pans the zoomed reader page canvas.
#[derive(Debug, Clone, Copy)]
struct PagePanDrag {
    start_x: f32,
    start_y: f32,
    start_pan: Vec2,
}

pub struct ReaderSession {
    book_id: i64,
    title: String,
    book: Arc<PaginatorBook>,
    paginator: Paginator,
    layout: AdaptiveSpreadLayout,
    theme: ReaderTheme,
    notes: Vec<NoteEntity>,
    bookmarks: Vec<BookmarkEntity>,
    selection: Option<ActiveSelection>,
    editing_note: Option<NoteEditor>,
    notice: Option<String>,
    /// Horizontal cumulative pan offset for overflowing non-wrapped code rows.
    code_pan_x: f32,
    /// Active horizontal drag on an overflowing code row (never selection).
    code_pan_drag: Option<CodePanDrag>,
    /// Encoded image resources from the EPUB archive keyed by
    /// `image_texture_key(chapter_index, src)`; decoded lazily on first paint.
    image_sources: std::collections::HashMap<String, Vec<u8>>,
}

/// Stable key for an image referenced by a chapter's raw `<img src>`.
fn image_texture_key(chapter_index: usize, src: &str) -> String {
    format!("{chapter_index}:{src}")
}

impl ReaderSession {
    fn chapter_pages(&self, chapter_index: usize) -> Option<Arc<Vec<PageLayout>>> {
        self.paginator
            .pages_for_chapter(chapter_index)
            .or_else(|| self.paginator.wait_for_chapter(chapter_index))
    }

    fn current_chapter(&self) -> usize {
        self.paginator.current_anchor().chapter_index
    }

    fn current_page_index(&self) -> usize {
        let raw = self.paginator.current_page_index().unwrap_or(0);
        if self.layout.is_dual() {
            raw & !1
        } else {
            raw
        }
    }

    fn visible_pages(&self) -> Vec<(SpreadSide, PageLayout)> {
        let chapter = self.current_chapter();
        let Some(pages) = self.chapter_pages(chapter) else {
            return Vec::new();
        };
        if self.layout.is_dual() {
            let (left, right) = spread_pair_for_page(self.current_page_index());
            let mut visible = Vec::new();
            if let Some(page) = pages.get(left) {
                visible.push((
                    SpreadSide::Left,
                    page.with_code_pan(self.code_pan_x),
                ));
            }
            if let Some(page) = pages.get(right) {
                visible.push((
                    SpreadSide::Right,
                    page.with_code_pan(self.code_pan_x),
                ));
            }
            visible
        } else {
            pages
                .get(self.current_page_index())
                .map(|page| {
                    vec![(
                        SpreadSide::Left,
                        page.with_code_pan(self.code_pan_x),
                    )]
                })
                .unwrap_or_default()
        }
    }

    fn current_page_indices(&self) -> Vec<usize> {
        let pages = self.chapter_pages(self.current_chapter());
        let Some(pages) = pages else {
            return Vec::new();
        };
        let current = self.current_page_index();
        if self.layout.is_dual() {
            let (left, right) = spread_pair_for_page(current);
            [Some(left), Some(right)]
                .into_iter()
                .flatten()
                .filter(|index| *index < pages.len())
                .collect()
        } else if current < pages.len() {
            vec![current]
        } else {
            Vec::new()
        }
    }

    /// Maximum horizontal overflow across visible pages (unpanned layouts).
    fn current_code_overflow_extent(&self) -> f32 {
        let Some(pages) = self.chapter_pages(self.current_chapter()) else {
            return 0.0;
        };
        self.current_page_indices()
            .into_iter()
            .filter_map(|index| pages.get(index))
            .map(PageLayout::code_overflow_extent)
            .fold(0.0f32, f32::max)
    }

    fn page_progress(
        &self,
        chapter_index: usize,
        page_index: usize,
        chapter_page_count: usize,
    ) -> f64 {
        let chapter_count = self.book.chapter_count().max(1);
        let within = if chapter_page_count == 0 {
            0.0
        } else {
            ((page_index + 1).min(chapter_page_count) as f64) / (chapter_page_count as f64)
        };
        (((chapter_index as f64) + within) / (chapter_count as f64)).clamp(0.0, 1.0)
    }

    fn current_progress(&self) -> f64 {
        let chapter = self.current_chapter();
        let Some(pages) = self.paginator.pages_for_chapter(chapter) else {
            return 0.0;
        };
        let page_count = pages.len();
        if page_count == 0 {
            return 0.0;
        }
        let anchor_page = self.current_page_index();
        let progress_page = if self.layout.is_dual() {
            let (left, right) = spread_pair_for_page(anchor_page);
            if right < page_count { right } else { left.min(page_count - 1) }
        } else {
            anchor_page.min(page_count - 1)
        };
        self.page_progress(chapter, progress_page, page_count)
    }

    fn page_content(
        &self,
        chapter_index: usize,
        page: &PageLayout,
        chapter_page_count: usize,
    ) -> PageContent {
        let progress = self.page_progress(chapter_index, page.page_index, chapter_page_count);
        let footer = format!(
            "第 {} / {} 页 · {:.0}%",
            page.page_index + 1,
            chapter_page_count.max(1),
            progress * 100.0
        );
        // Reading pages intentionally omit the top title bar; only the centered
        // page-number footer remains.
        let chrome = ReaderChrome::new("", footer).with_progress(progress as f32);
        let layout = if self.code_pan_x > 0.0 {
            page.with_code_pan(self.code_pan_x)
        } else {
            page.clone()
        };
        let mut content = PageContent::new(layout).with_chrome(chrome);
        for note in &self.notes {
            if note.is_deleted || note.book_id != self.book_id {
                continue;
            }
            if note.chapter_index != chapter_index as i32 {
                continue;
            }
            let start = note.start_char_offset.max(0) as u64;
            let end = note.end_char_offset.max(0) as u64;
            if end <= start {
                continue;
            }
            match note.style_type.to_ascii_uppercase().as_str() {
                "HIGHLIGHT" => content.add_highlight(HighlightRange::new(start, end)),
                "UNDERLINE" | "WAVY" | "WAVY_UNDERLINE" => {
                    content.add_underline(WavyUnderlineRange::new(start, end));
                }
                "NOTE" => content.add_highlight(
                    HighlightRange::new(start, end)
                        .with_color(self.theme.accent.with_alpha(0x38)),
                ),
                _ => {}
            }
        }
        content
    }

    fn is_bookmarked_at(&self, chapter_index: usize, char_offset: u64) -> bool {
        let chapter_i32 = chapter_index.min(i32::MAX as usize) as i32;
        let offset_i32 = char_offset.min(i32::MAX as u64) as i32;
        self.bookmarks.iter().any(|bookmark| {
            !bookmark.is_deleted
                && bookmark.book_id == self.book_id
                && bookmark.chapter_index == chapter_i32
                && bookmark.char_offset == offset_i32
        })
    }
}

/// Owned desktop L3 reader HUD state.
pub struct ReaderHud {
    viewport: [f32; 2],
    session: Option<ReaderSession>,
    last_open_book_id: Option<i64>,
    error: Option<String>,
    status: Option<String>,
    exit_requested: bool,
    ui_regions: Vec<[f32; 4]>,
    /// Clipboard text queued by a code-block copy request; flushed with
    /// `egui::Context::copy_text` on the next draw.
    pending_clipboard: Option<String>,
    /// Reader code display toggles (wrapping vs horizontal pan, line numbers).
    settings: ReaderSettings,
    /// Optional atomic JSON store; when attached every toggle persists there.
    settings_store: Option<ReaderSettingsStore>,
    /// Last reading font family registered into egui; `None` forces one
    /// registration on the first frame.
    reader_ui_font_installed: Option<Option<String>>,
    /// Lazily scanned Windows font families plus imported fonts shown by the
    /// settings picker.
    available_fonts: Option<Vec<FontChoice>>,
    /// Explicit derived-cache directory for EPUB/TXT parse results.
    reader_cache_dir: PathBuf,
    /// GPU textures for decoded EPUB images keyed like `ReaderSession::image_sources`.
    image_textures: std::collections::HashMap<String, egui::TextureHandle>,
    /// Tiled paper texture overlay for the active appearance config. The cache
    /// key includes the texture id and quantized intensity so changing either
    /// forces a rebuild while sibling color edits reuse the uploaded texture.
    paper_texture: Option<(String, egui::TextureHandle)>,
    /// Pointer press origin and drag flag used to distinguish page-turn clicks
    /// from text-selection drags in L3.
    press_origin: Option<[f32; 2]>,
    press_moved: bool,
    /// True after tapping the central 30% band; reveals the top toolbar and
    /// the table-of-contents panel. Hidden by default so the toolbar never
    /// covers the reading page.
    menu_visible: bool,
    /// True while the TOC panel is showing the reading-settings page.
    settings_visible: bool,
    /// Active sub-page of the multi-page reading-settings panel.
    settings_page: ReaderSettingsPage,
    /// V2.2 three-way decoupled appearance config (persisted to SQLite).
    appearance_config: vplib_common::config::ReaderAppearanceConfig,
    appearance_panel_state: crate::ui::appearance_panel::AppearancePanelState,
    /// Page-canvas zoom (1.0 = normal page) and pan offset in logical
    /// viewport pixels: screen = content * zoom + pan.
    zoom: f32,
    pan: Vec2,
    pan_drag: Option<PagePanDrag>,
    /// Last click while zoomed, used to detect a quick double-click reset.
    last_zoom_click: Option<(f32, f32, Instant)>,
}

impl Default for ReaderHud {
    fn default() -> Self {
        Self::new()
    }
}

/// Owned, `Send` inputs for background book parsing/pagination.
pub struct ReaderOpenContext {
    book_id: i64,
    book: crate::db::BookEntity,
    notes: Vec<NoteEntity>,
    bookmarks: Vec<BookmarkEntity>,
    books_dir: PathBuf,
    reader_cache_dir: PathBuf,
    viewport: [f32; 2],
    settings: ReaderSettings,
    appearance: vplib_common::config::ReaderAppearanceConfig,
}

/// Parses and paginates a book from a [`ReaderOpenContext`]. This is pure CPU
/// and file I/O and is safe to run on a worker thread.
pub fn build_reader_session(context: ReaderOpenContext) -> Result<ReaderSession, ReaderError> {
    let ReaderOpenContext {
        book_id,
        book,
        notes,
        bookmarks,
        books_dir,
        reader_cache_dir,
        viewport,
        settings,
        appearance,
    } = context;
    let (path, format) = find_managed_book(&books_dir, &book.content_hash).ok_or_else(|| {
        ReaderError::Message(format!(
            "书库托管文件中未找到《{}》的正文（哈希 {}）",
            book.title, book.content_hash
        ))
    })?;
    if format == EbookFormat::Pdf {
        return Err(ReaderError::Message(
            "PDF 阅读视图正在 WinRT 栅格化桥接中，暂不支持文本批注排版".to_owned(),
        ));
    }
    let loaded = load_book_cached(&path, &book.content_hash, &reader_cache_dir).map_err(|error| {
        ReaderError::Message(match format {
            EbookFormat::Epub => format!("EPUB 解析失败：{error}"),
            _ => format!("正文解析失败：{error}"),
        })
    })?;
    let mut image_sources = std::collections::HashMap::new();
    let mut chapters = Vec::with_capacity(loaded.chapters.len());
    for (chapter_index, chapter) in loaded.chapters.iter().enumerate() {
        let mut chapter_image_sizes = std::collections::HashMap::new();
        for block in &chapter.blocks {
            let vplib_reader::SemanticBlock::Image { src, .. } = block else {
                continue;
            };
            let archive_path = resolve_chapter_resource(&chapter.href, src);
            if let Some(dimensions) = loaded.image_sizes.get(&archive_path) {
                chapter_image_sizes.insert(src.clone(), *dimensions);
            }
            let key = image_texture_key(chapter_index, src);
            if image_sources.contains_key(&key) {
                continue;
            }
            if let Some(resource) = loaded.resources.get(&archive_path) {
                image_sources.insert(key, resource.clone());
            }
        }
        chapters.push(ChapterContent {
            title: chapter.title.clone(),
            blocks: chapter.blocks.clone(),
            start_char_offset: chapter.start_char_offset,
            end_char_offset: chapter.end_char_offset,
            image_sizes: chapter_image_sizes,
        });
    }
    let paginator_book = PaginatorBook::new(chapters);
    if paginator_book.chapter_count() == 0 {
        return Err(ReaderError::Message(format!(
            "《{}》没有可排版的正文内容",
            book.title
        )));
    }
    let mut chapter_index = (book.chapter_index.max(0) as usize)
        .min(paginator_book.chapter_count().saturating_sub(1));
    // Many EPUBs start with an empty cover/titlepage spine item. Opening
    // there shows a blank page that looks like the reader failed, so skip
    // contentless chapters (preferring forward) before paginating.
    if !chapter_has_readable_content(&paginator_book.chapters[chapter_index]) {
        let forward = (chapter_index + 1..paginator_book.chapter_count())
            .find(|index| chapter_has_readable_content(&paginator_book.chapters[*index]));
        let backward = (0..chapter_index)
            .rev()
            .find(|index| chapter_has_readable_content(&paginator_book.chapters[*index]));
        if let Some(target) = forward.or(backward) {
            chapter_index = target;
        }
    }
    let char_offset = if chapter_index == book.chapter_index.max(0) as usize {
        book.char_offset.max(0) as u64
    } else {
        paginator_book.chapters[chapter_index].start_char_offset
    };
    let layout = AdaptiveSpreadLayout::new(viewport[0], viewport[1], settings.font_size)
        .with_blank_lines(
            settings.top_blank_lines,
            settings.bottom_blank_lines,
        );
    let book_arc = Arc::new(paginator_book);
    let measurer = settings
        .font_family
        .as_deref()
        .and_then(resolve_reader_font)
        .map(|font| TextMeasurer::with_custom_font(font.family, font.data))
        .unwrap_or_else(TextMeasurer::shared);
    let paginator = Paginator::open_with_measurer(
        book_arc.clone(),
        layout.layout_config().clone(),
        ReadingAnchor::new(chapter_index, char_offset),
        measurer,
    );
    Ok(ReaderSession {
        book_id,
        title: book.title,
        book: book_arc,
        paginator,
        layout,
        theme: ReaderTheme::from_appearance(&appearance),
        notes,
        bookmarks,
        selection: None,
        editing_note: None,
        notice: None,
        code_pan_x: 0.0,
        code_pan_drag: None,
        image_sources,
    })
}

impl ReaderHud {
    pub fn new() -> Self {
        Self {
            viewport: [1360.0, 910.0],
            session: None,
            last_open_book_id: None,
            error: None,
            status: None,
            exit_requested: false,
            ui_regions: Vec::new(),
            pending_clipboard: None,
            settings: ReaderSettings::default(),
            settings_store: None,
            reader_ui_font_installed: None,
            available_fonts: None,
            reader_cache_dir: default_reader_cache_dir(),
            image_textures: std::collections::HashMap::new(),
            paper_texture: None,
            press_origin: None,
            press_moved: false,
            menu_visible: false,
            settings_visible: false,
            settings_page: ReaderSettingsPage::Typography,
            appearance_config: vplib_common::config::ReaderAppearanceConfig::default(),
            appearance_panel_state: crate::ui::appearance_panel::AppearancePanelState::new(),
            zoom: MIN_READER_ZOOM,
            pan: Vec2::ZERO,
            pan_drag: None,
            last_zoom_click: None,
        }
    }

    /// Creates a HUD that reads/writes parse caches under `cache_dir`.
    pub fn with_reader_cache_dir(mut self, cache_dir: impl Into<PathBuf>) -> Self {
        self.reader_cache_dir = cache_dir.into();
        self
    }

    /// Updates the derived parse-cache directory.
    pub fn set_reader_cache_dir(&mut self, cache_dir: impl Into<PathBuf>) {
        self.reader_cache_dir = cache_dir.into();
    }

    /// Current derived parse-cache directory.
    pub fn reader_cache_dir(&self) -> &Path {
        &self.reader_cache_dir
    }

    /// Creates a HUD that loads and persists reader settings in `store`.
    pub fn with_settings_store(mut self, store: ReaderSettingsStore) -> Self {
        self.settings = store.load();
        self.settings_store = Some(store);
        self
    }

    /// Attaches a settings store, loading its saved toggles and reflowing an
    /// active session without touching the reading anchor.
    pub fn attach_settings_store(&mut self, store: ReaderSettingsStore) {
        self.settings = store.load();
        self.settings_store = Some(store);
        self.apply_reader_settings();
    }

    /// Current persisted reader display settings.
    pub fn settings(&self) -> ReaderSettings {
        self.settings.clone()
    }

    /// Current selected reading font family (`None` = bundled WenJin).
    pub fn font_family(&self) -> Option<&str> {
        self.settings.font_family.as_deref()
    }

    /// Records that the host already installed `family` into the egui context
    /// so the first draw does not register the same fonts twice.
    pub fn mark_reader_fonts_installed(&mut self, family: Option<&str>) {
        self.reader_ui_font_installed = Some(family.map(str::to_owned));
    }

    /// Selects a reading font family (empty/`None` restores bundled WenJin),
    /// reloading the paginator at the exact current anchor when a book is
    /// open, then persists the choice in `reader_settings.json`.
    pub fn set_font_family(&mut self, family: Option<&str>) {
        let requested = family
            .map(str::trim)
            .filter(|family| !family.is_empty())
            .map(str::to_owned);
        let resolved = requested.as_deref().and_then(resolve_reader_font);
        let effective = match (&requested, &resolved) {
            (Some(_), Some(font)) => Some(font.family.clone()),
            (Some(missing), None) => {
                self.status = Some(format!(
                    "未找到字体“{}”，已回退为{BUNDLED_READER_FONT_LABEL}",
                    font_display_label(missing)
                ));
                None
            }
            (None, _) => None,
        };
        let changed = self.settings.font_family != effective;
        self.settings.font_family = effective.clone();
        if !changed {
            return;
        }
        self.reader_ui_font_installed = None;
        self.reset_zoom_view();
        if let Some(session) = self.session.as_mut() {
            let measurer = resolved
                .map(|font| TextMeasurer::with_custom_font(font.family, font.data))
                .unwrap_or_else(TextMeasurer::shared);
            let anchor = session.paginator.current_anchor();
            let config = session.layout.layout_config().clone();
            let paginator = Paginator::open_with_measurer(
                session.book.clone(),
                config,
                anchor,
                measurer,
            );
            session.paginator = paginator;
            session.selection = None;
            session.code_pan_x = 0.0;
            session.code_pan_drag = None;
            let label = effective
                .as_deref()
                .map(font_display_label)
                .unwrap_or_else(|| BUNDLED_READER_FONT_LABEL.to_owned());
            session.notice = Some(format!("阅读字体：{label}"));
        }
        if changed {
            self.persist_reader_settings();
        }
    }

    fn ensure_available_fonts(&mut self) {
        if self.available_fonts.is_none() {
            self.refresh_available_fonts();
        }
    }

    fn import_font_files_from_dialog(&mut self) {
        let paths = rfd::FileDialog::new()
            .set_title("选择字体文件（可多选）")
            .add_filter("字体文件", &["ttf", "otf", "ttc", "otc"])
            .pick_files()
            .unwrap_or_default();
        if paths.is_empty() {
            return;
        }
        self.import_font_paths(&paths);
    }

    fn import_font_folder_from_dialog(&mut self) {
        let Some(folder) = rfd::FileDialog::new()
            .set_title("选择字体文件夹（包含子文件夹）")
            .pick_folder()
        else {
            return;
        };
        self.import_font_paths(&[folder]);
    }

    fn import_font_paths(&mut self, paths: &[PathBuf]) {
        let batch = crate::platform::imported_fonts::import_font_paths(paths);
        self.refresh_available_fonts();
        if let Some(first) = batch.imported.first() {
            self.set_font_family(Some(&first.id));
        }
        let imported_count = batch.imported.len();
        let failure_count = batch.failures.len();
        self.status = Some(match (imported_count, failure_count, batch.failures.first()) {
            (0, 0, _) => "所选位置未找到支持的字体文件（.ttf / .otf / .ttc / .otc）".to_owned(),
            (0, _, Some(failure)) => format!("导入字体失败：{}", failure.message),
            (n, 0, _) => format!("已批量导入 {n} 个字体，当前：{}", batch.imported[0].label),
            (n, m, Some(failure)) => format!(
                "已导入 {n} 个字体，{m} 个失败（{}：{}）",
                failure
                    .path
                    .file_name()
                    .and_then(|name| name.to_str())
                    .unwrap_or("未知文件"),
                failure.message
            ),
            (n, m, None) => format!("已导入 {n} 个字体，{m} 个失败"),
        });
    }

    fn refresh_available_fonts(&mut self) {
        let mut choices: Vec<FontChoice> =
            crate::platform::win_fonts::SystemFontCatalog::load()
                .available_families()
                .into_iter()
                .map(|family| FontChoice {
                    label: family.clone(),
                    id: family,
                })
                .collect();
        let imported = crate::platform::imported_fonts::list_imported_fonts();
        choices.extend(imported.into_iter().map(|font| FontChoice {
            id: font.id,
            label: font.label,
        }));
        self.available_fonts = Some(choices);
    }

    /// Toggles character-level code wrapping vs single-line horizontal pan.
    pub fn set_code_block_wrap(&mut self, wrap: bool) {
        if self.settings.code_block_wrap == wrap {
            return;
        }
        self.settings.code_block_wrap = wrap;
        self.reset_code_pan();
        self.apply_reader_settings();
        self.persist_reader_settings();
    }

    pub fn toggle_code_block_wrap(&mut self) {
        let next = !self.settings.code_block_wrap;
        self.set_code_block_wrap(next);
    }

    /// Toggles non-selectable right-aligned code line numbers.
    pub fn set_code_line_numbers(&mut self, show: bool) {
        if self.settings.show_code_line_numbers == show {
            return;
        }
        self.settings.show_code_line_numbers = show;
        self.apply_reader_settings();
        self.persist_reader_settings();
    }

    pub fn toggle_code_line_numbers(&mut self) {
        let next = !self.settings.show_code_line_numbers;
        self.set_code_line_numbers(next);
    }

    /// Updates the user-configurable top/bottom blank lines and reflows an
    /// active session at the current reading anchor.
    pub fn set_blank_lines(&mut self, top: u32, bottom: u32) {
        let top = top.min(MAX_READER_BLANK_LINES);
        let bottom = bottom.min(MAX_READER_BLANK_LINES);
        if self.settings.top_blank_lines == top && self.settings.bottom_blank_lines == bottom {
            return;
        }
        self.settings.top_blank_lines = top;
        self.settings.bottom_blank_lines = bottom;
        self.apply_reader_settings();
        self.persist_reader_settings();
    }

    fn current_blank_lines(&self) -> (u32, u32) {
        (self.settings.top_blank_lines, self.settings.bottom_blank_lines)
    }

    fn persist_reader_settings(&mut self) {
        if let Some(store) = self.settings_store.as_ref() {
            let _ = store.save(&self.settings);
        }
    }

    fn apply_reader_settings(&mut self) {
        let wrap = self.settings.code_block_wrap;
        let show_numbers = self.settings.show_code_line_numbers;
        let font_size = self.settings.font_size;
        let top_blank = self.settings.top_blank_lines;
        let bottom_blank = self.settings.bottom_blank_lines;
        self.reset_code_pan();
        let Some(session) = self.session.as_mut() else {
            return;
        };
        let size_changed = (session.layout.font_size() - font_size).abs() > 0.01
            && session
                .layout
                .set_font_size(&session.paginator, font_size)
                .is_some();
        let code_changed = session
            .layout
            .set_code_layout(&session.paginator, wrap, show_numbers)
            .is_some();
        let blank_changed = session
            .layout
            .set_blank_lines(&session.paginator, top_blank, bottom_blank)
            .is_some();
        if size_changed || code_changed || blank_changed {
            session.selection = None;
        }
        if code_changed {
            session.notice = Some(format!(
                "代码显示：{}，行号{}",
                if wrap { "折行" } else { "横向滚动" },
                if show_numbers { "开" } else { "关" }
            ));
        }
    }

    fn reset_code_pan(&mut self) {
        if let Some(session) = self.session.as_mut() {
            session.code_pan_x = 0.0;
            session.code_pan_drag = None;
        }
    }

    /// Current horizontal pan offset for overflowing non-wrapped code rows.
    pub fn code_pan_x(&self) -> f32 {
        self.session
            .as_ref()
            .map(|session| session.code_pan_x)
            .unwrap_or(0.0)
    }

    /// Maximum horizontal overflow of the visible page(s).
    pub fn code_overflow_extent(&self) -> f32 {
        self.session
            .as_ref()
            .map(ReaderSession::current_code_overflow_extent)
            .unwrap_or(0.0)
    }

    /// Sets the horizontal pan offset (clamped to the current overflow).
    pub fn set_code_pan(&mut self, pan_x: f32) {
        let Some(session) = self.session.as_mut() else {
            return;
        };
        let max_pan = session.current_code_overflow_extent();
        session.code_pan_x = if pan_x.is_finite() {
            pan_x.clamp(0.0, max_pan)
        } else {
            0.0
        };
        session.code_pan_drag = None;
    }

    /// Pans overflowing code rows horizontally by `delta` pixels (positive
    /// reveals content to the right), clamped to the horizontal overflow.
    pub fn pan_code_horizontal(&mut self, delta: f32) -> bool {
        if !delta.is_finite() || delta == 0.0 {
            return false;
        }
        let Some(session) = self.session.as_mut() else {
            return false;
        };
        let max_pan = session.current_code_overflow_extent();
        if max_pan <= 0.0 {
            return false;
        }
        let before = session.code_pan_x;
        session.code_pan_x = (before + delta).clamp(0.0, max_pan);
        session.code_pan_drag = None;
        (session.code_pan_x - before).abs() > f32::EPSILON
    }

    /// Current logical viewport used for pagination and hit testing.
    pub fn viewport(&self) -> [f32; 2] {
        self.viewport
    }

    /// Updates the logical viewport and reflows an active session. In dual
    /// page mode the layout is half the viewport width; crossing the `1.25`
    /// aspect threshold toggles single/dual mode automatically.
    pub fn resize(&mut self, width: f32, height: f32) {
        let width = if width.is_finite() && width > 0.0 {
            width
        } else {
            1.0
        };
        let height = if height.is_finite() && height > 0.0 {
            height
        } else {
            1.0
        };
        if self.viewport == [width, height] {
            return;
        }
        self.viewport = [width, height];
        self.reset_zoom_view();
        if let Some(session) = self.session.as_mut() {
            session.code_pan_x = 0.0;
            session.code_pan_drag = None;
            if let Some(reflow) = session.layout.resize(&session.paginator, width, height) {
                session.selection = None;
                if reflow.mode_changed {
                    session.notice = Some(format!(
                        "已切换为{}模式",
                        spread_mode_label(reflow.mode)
                    ));
                }
            }
        }
    }

    /// Active book id, if a reading session is open.
    pub fn active_book_id(&self) -> Option<i64> {
        self.session.as_ref().map(|session| session.book_id)
    }

    pub fn is_active(&self) -> bool {
        self.session.is_some()
    }

    /// True when the given book still needs an open attempt in L3.
    pub fn needs_open(&self, book_id: i64) -> bool {
        self.active_book_id() != Some(book_id) && self.last_open_book_id != Some(book_id)
    }

    /// Prepares all owned inputs needed to parse and paginate a book on a
    /// background thread. Database reads happen here (fast), while the heavy
    /// EPUB/TXT parsing and pagination happen in [`build_reader_session`].
    pub fn begin_open_book(
        &mut self,
        book_id: i64,
        books_dir: &Path,
        database: &Database,
    ) -> Result<ReaderOpenContext, ReaderError> {
        self.last_open_book_id = Some(book_id);
        self.error = None;
        self.status = None;
        self.pending_clipboard = None;
        self.ui_regions.clear();
        self.session = None;
        self.press_origin = None;
        self.press_moved = false;
        self.menu_visible = false;
        self.settings_visible = false;
        self.reset_zoom_view();
        let result = (|| {
            let book = database
                .load_book(book_id)?
                .ok_or_else(|| ReaderError::Message(format!("未找到图书 {book_id}")))?;
            if book.is_deleted {
                return Err(ReaderError::Message(format!("图书 {} 已删除", book.title)));
            }
            let notes: Vec<NoteEntity> = database
                .load_notes()?
                .into_iter()
                .filter(|note| note.book_id == book_id && !note.is_deleted)
                .collect();
            let bookmarks: Vec<BookmarkEntity> = database
                .load_bookmarks()?
                .into_iter()
                .filter(|bookmark| bookmark.book_id == book_id && !bookmark.is_deleted)
                .collect();
            let appearance =
                vplib_common::db::settings::load_reader_appearance(database.connection())
                    .unwrap_or_default();
            self.appearance_config = appearance.clone();
            Ok(ReaderOpenContext {
                book_id,
                book,
                notes,
                bookmarks,
                books_dir: books_dir.to_path_buf(),
                reader_cache_dir: self.reader_cache_dir.clone(),
                viewport: self.viewport,
                settings: self.settings.clone(),
                appearance,
            })
        })();
        if let Err(error) = &result {
            self.error = Some(error.to_string());
        }
        result
    }

    /// Installs a session built on a background thread.
    pub fn finish_open_book(
        &mut self,
        result: Result<ReaderSession, ReaderError>,
    ) -> Result<(), ReaderError> {
        match result {
            Ok(mut session) => {
                session.theme = ReaderTheme::from_appearance(&self.appearance_config);
                session.layout.set_code_layout(
                    &session.paginator,
                    self.settings.code_block_wrap,
                    self.settings.show_code_line_numbers,
                );
                self.image_textures.clear();
                self.session = Some(session);
                Ok(())
            }
            Err(error) => {
                self.error = Some(error.to_string());
                Err(error)
            }
        }
    }

    /// Opens a book from the managed library directory and restores reading
    /// position, notes and bookmarks synchronously.
    pub fn open_book(
        &mut self,
        book_id: i64,
        books_dir: &Path,
        database: &Database,
    ) -> Result<(), ReaderError> {
        let context = self.begin_open_book(book_id, books_dir, database)?;
        let session = build_reader_session(context);
        self.finish_open_book(session)
    }

    /// Drops the active session (called when leaving L3 or on fatal errors).
    pub fn close_session(&mut self) {
        self.image_textures.clear();
        self.session = None;
        self.last_open_book_id = None;
        self.error = None;
        self.status = None;
        self.exit_requested = false;
        self.ui_regions.clear();
        self.pending_clipboard = None;
        self.press_origin = None;
        self.press_moved = false;
        self.menu_visible = false;
        self.settings_visible = false;
        self.reset_zoom_view();
    }

    /// Current page-canvas zoom factor (1.0 = normal view).
    pub fn reader_zoom(&self) -> f32 {
        self.zoom
    }

    /// Current page-canvas pan offset in logical viewport pixels.
    pub fn reader_pan(&self) -> [f32; 2] {
        [self.pan.x, self.pan.y]
    }

    /// True while the page canvas is zoomed in past the normal view.
    pub fn is_zoomed(&self) -> bool {
        self.zoom > MIN_READER_ZOOM + READER_ZOOM_EPSILON
    }

    /// Restores the normal (zoom 1.0, no pan) reading view.
    pub fn reset_zoom_view(&mut self) {
        self.zoom = MIN_READER_ZOOM;
        self.pan = Vec2::ZERO;
        self.pan_drag = None;
        self.last_zoom_click = None;
    }

    /// Clamps pan so the zoomed page always covers the viewport (the Google/
    /// Android reader contract: pan range is `viewport * (zoom - 1)`).
    fn clamp_pan(&mut self) {
        if self.zoom <= MIN_READER_ZOOM + READER_ZOOM_EPSILON {
            self.zoom = MIN_READER_ZOOM;
            self.pan = Vec2::ZERO;
            return;
        }
        let max_x = (self.viewport[0].max(0.0) * (self.zoom - 1.0)).max(0.0);
        let max_y = (self.viewport[1].max(0.0) * (self.zoom - 1.0)).max(0.0);
        self.pan.x = self.pan.x.clamp(-max_x, 0.0);
        self.pan.y = self.pan.y.clamp(-max_y, 0.0);
    }

    /// Maps a logical viewport point to page-canvas (content) coordinates.
    fn screen_to_content(&self, x: f32, y: f32) -> [f32; 2] {
        let zoom = self.zoom.max(MIN_READER_ZOOM);
        [(x - self.pan.x) / zoom, (y - self.pan.y) / zoom]
    }

    /// Scales the page canvas by `factor` around the viewport point `(x, y)`
    /// so the text under the cursor stays fixed, like pushing a sheet of paper
    /// closer or farther. The layout itself is never re-paginated.
    pub fn zoom_view_at(&mut self, x: f32, y: f32, factor: f32) -> bool {
        if !factor.is_finite()
            || factor <= 0.0
            || !x.is_finite()
            || !y.is_finite()
        {
            return false;
        }
        let new_zoom = (self.zoom * factor).clamp(MIN_READER_ZOOM, MAX_READER_ZOOM);
        if (new_zoom - self.zoom).abs() <= 1.0e-4 {
            return false;
        }
        let zoom = self.zoom.max(MIN_READER_ZOOM);
        let content_x = (x - self.pan.x) / zoom;
        let content_y = (y - self.pan.y) / zoom;
        self.zoom = new_zoom;
        self.pan = Vec2::new(x - content_x * new_zoom, y - content_y * new_zoom);
        self.clamp_pan();
        true
    }

    /// Mouse-wheel zoom with line deltas (positive scroll zooms in).
    pub fn handle_wheel_zoom_lines(&mut self, delta_y: f32, x: f32, y: f32) -> bool {
        if !delta_y.is_finite() || delta_y == 0.0 || self.is_editing_note() || self.menu_visible {
            return false;
        }
        let factor =
            WHEEL_ZOOM_PER_LINE.powf(delta_y.clamp(-10.0, 10.0));
        self.zoom_view_at(x, y, factor)
    }

    /// Mouse-wheel zoom with pixel deltas (precision touchpads).
    pub fn handle_wheel_zoom_pixels(&mut self, delta_y: f32, x: f32, y: f32) -> bool {
        if !delta_y.is_finite() || delta_y == 0.0 || self.is_editing_note() || self.menu_visible {
            return false;
        }
        let factor = (delta_y.clamp(-360.0, 360.0)
            * PIXEL_WHEEL_ZOOM_SENSITIVITY)
            .exp();
        self.zoom_view_at(x, y, factor)
    }

    fn handle_zoomed_click(&mut self, x: f32, y: f32) {
        let now = Instant::now();
        let is_double_click = self.last_zoom_click.is_some_and(|(px, py, at)| {
            now.duration_since(at) <= Duration::from_millis(READER_DOUBLE_CLICK_INTERVAL_MS)
                && (x - px).abs() <= READER_DOUBLE_CLICK_DISTANCE
                && (y - py).abs() <= READER_DOUBLE_CLICK_DISTANCE
        });
        if is_double_click {
            self.reset_zoom_view();
        } else {
            self.last_zoom_click = Some((x, y, now));
        }
    }

    /// Summary of the current reading position for persistence on L3 exit.
    pub fn session_summary(&self) -> Option<ReaderSessionSummary> {
        let session = self.session.as_ref()?;
        let anchor = session.paginator.current_anchor();
        Some(ReaderSessionSummary {
            book_id: session.book_id,
            chapter_index: anchor.chapter_index,
            char_offset: anchor.char_offset,
            progress: session.current_progress(),
        })
    }

    pub fn spread_viewport(&self) -> SpreadViewport {
        SpreadViewport::for_viewport(self.viewport[0], self.viewport[1])
    }

    /// Current single/dual mode once a session is open.
    pub fn mode(&self) -> Option<PageSpreadMode> {
        self.session.as_ref().map(|session| session.layout.mode())
    }

    /// Per-page size used for layout and selection hit testing.
    pub fn page_size(&self) -> [f32; 2] {
        self.spread_viewport().page_size()
    }

    /// Current clickable font size.
    pub fn font_size(&self) -> f32 {
        self.session
            .as_ref()
            .map(|session| session.layout.font_size())
            .unwrap_or(self.settings.font_size)
    }

    /// Visible `(side, page layout)` pairs in the current chapter.
    pub fn visible_page_layouts(&self) -> Vec<(SpreadSide, PageLayout)> {
        self.session
            .as_ref()
            .map(|session| session.visible_pages())
            .unwrap_or_default()
    }

    /// Builds the complete render plan for the current page/spread including
    /// all persisted highlights and wavy underlines resolved from offsets.
    pub fn current_plan(&self) -> Option<PageRenderPlan> {
        let session = self.session.as_ref()?;
        let chapter = session.current_chapter();
        let pages = session
            .paginator
            .pages_for_chapter(chapter)
            .or_else(|| session.paginator.wait_for_chapter(chapter))?;
        let count = pages.len();
        if session.layout.is_dual() {
            let (left, right) = spread_pair_for_page(session.current_page_index());
            let left_content = pages
                .get(left)
                .map(|page| session.page_content(chapter, page, count));
            let right_content = pages
                .get(right)
                .map(|page| session.page_content(chapter, page, count));
            Some(compose_spread_plan(
                left_content.as_ref(),
                right_content.as_ref(),
                &session.theme,
                self.viewport,
            ))
        } else {
            let page = pages.get(session.current_page_index())?;
            let content = session.page_content(chapter, page, count);
            Some(build_page_plan(&content, &session.theme, self.viewport))
        }
    }

    /// Current chapter index of the active session.
    pub fn current_chapter_index(&self) -> Option<usize> {
        self.session
            .as_ref()
            .map(|session| session.current_chapter())
    }

    /// Current page index within the current chapter.
    pub fn current_page_index(&self) -> Option<usize> {
        self.session
            .as_ref()
            .map(|session| session.current_page_index())
    }

    /// Jumps to the page containing `(chapter_index, char_offset)`; used by
    /// annotation/search navigation and reflow alignment tests.
    pub fn go_to_anchor(&mut self, chapter_index: usize, char_offset: u64) -> bool {
        let Some(session) = self.session.as_mut() else {
            return false;
        };
        if chapter_index >= session.book.chapter_count() {
            return false;
        }
        session
            .paginator
            .set_reading_anchor(ReadingAnchor::new(chapter_index, char_offset));
        session.selection = None;
        session.code_pan_x = 0.0;
        session.code_pan_drag = None;
        self.zoom = MIN_READER_ZOOM;
        self.pan = Vec2::ZERO;
        self.pan_drag = None;
        self.last_zoom_click = None;
        true
    }

    /// Jumps to the first page of `chapter_index` from the TOC panel and
    /// closes the reader menu. Returns true when the chapter exists.
    pub fn jump_to_chapter(&mut self, chapter_index: usize) -> bool {
        let Some(offset) = self
            .session
            .as_ref()
            .and_then(|session| session.book.chapters.get(chapter_index))
            .map(|chapter| chapter.start_char_offset)
        else {
            return false;
        };
        if self.go_to_anchor(chapter_index, offset) {
            self.menu_visible = false;
            self.settings_visible = false;
            true
        } else {
            false
        }
    }

    /// True while the top toolbar and TOC panel are shown (center tap).
    pub fn menu_visible(&self) -> bool {
        self.menu_visible
    }

    /// True while the TOC panel is showing the reading-settings page.
    pub fn settings_visible(&self) -> bool {
        self.settings_visible
    }

    /// Opens the reading-settings page inside the TOC panel.
    pub fn open_reader_settings(&mut self) {
        if self.session.is_some() {
            self.ensure_available_fonts();
            self.menu_visible = true;
            self.settings_visible = true;
        }
    }

    /// Closes the toolbar/TOC/settings overlay; returns true when it was open.
    pub fn dismiss_reader_menu(&mut self) -> bool {
        let was_open = self.menu_visible || self.settings_visible;
        self.menu_visible = false;
        self.settings_visible = false;
        was_open
    }

    /// Moves to the next page (single) or next spread pair (dual). Returns
    /// true when the visible page changed.
    pub fn next_page(&mut self) -> bool {
        let Some(session) = self.session.as_mut() else {
            return false;
        };
        if session.editing_note.is_some() {
            return false;
        }
        let chapter = session.current_chapter();
        let Some(pages) = session.chapter_pages(chapter) else {
            return false;
        };
        let page_count = pages.len();
        let current = session.current_page_index();
        let target = if session.layout.is_dual() {
            let left = current - (current % 2);
            left.saturating_add(2)
        } else {
            current.saturating_add(1)
        };
        let moved = if target < page_count {
            session.paginator.go_to_page(chapter, target).is_some()
        } else if chapter + 1 < session.book.chapter_count() {
            let next_chapter = chapter + 1;
            let next_pages = session.paginator.wait_for_chapter(next_chapter);
            if next_pages.is_some_and(|pages| !pages.is_empty()) {
                session.paginator.go_to_page(next_chapter, 0).is_some()
            } else {
                false
            }
        } else {
            false
        };
        if moved {
            session.selection = None;
            session.code_pan_x = 0.0;
            session.code_pan_drag = None;
            session.notice = None;
            self.zoom = MIN_READER_ZOOM;
            self.pan = Vec2::ZERO;
            self.pan_drag = None;
            self.last_zoom_click = None;
        }
        moved
    }

    /// Moves to the previous page (single) or previous spread pair (dual).
    pub fn prev_page(&mut self) -> bool {
        let Some(session) = self.session.as_mut() else {
            return false;
        };
        if session.editing_note.is_some() {
            return false;
        }
        let chapter = session.current_chapter();
        if session.chapter_pages(chapter).is_none() {
            return false;
        }
        let current = session.current_page_index();
        let moved = if session.layout.is_dual() {
            let left = current - (current % 2);
            if left >= 2 {
                session.paginator.go_to_page(chapter, left - 2).is_some()
            } else if chapter > 0 {
                let prev_chapter = chapter - 1;
                let Some(prev_pages) = session.paginator.wait_for_chapter(prev_chapter) else {
                    return false;
                };
                let Some(last) = prev_pages.len().checked_sub(1) else {
                    return false;
                };
                session.paginator.go_to_page(prev_chapter, last).is_some()
            } else {
                false
            }
        } else if current > 0 {
            session.paginator.go_to_page(chapter, current - 1).is_some()
        } else if chapter > 0 {
            let prev_chapter = chapter - 1;
            let Some(prev_pages) = session.paginator.wait_for_chapter(prev_chapter) else {
                return false;
            };
            let Some(last) = prev_pages.len().checked_sub(1) else {
                return false;
            };
            session.paginator.go_to_page(prev_chapter, last).is_some()
        } else {
            false
        };
        if moved {
            session.selection = None;
            session.code_pan_x = 0.0;
            session.code_pan_drag = None;
            session.notice = None;
            self.zoom = MIN_READER_ZOOM;
            self.pan = Vec2::ZERO;
            self.pan_drag = None;
            self.last_zoom_click = None;
        }
        moved
    }

    /// Changes the font size and reflows preserving the current anchor.
    ///
    /// `Paginator::change_layout` never overwrites the anchor, so repeated
    /// slider/button changes keep the original reading position without drift.
    /// In dual-page mode the visible spread is always aligned to the even left
    /// page via `current_page_index()`.
    pub fn set_font_size(&mut self, font_size: f32) {
        let clamped = if font_size.is_finite() {
            font_size.clamp(MIN_READER_FONT_SIZE, MAX_READER_FONT_SIZE)
        } else {
            DEFAULT_READER_FONT_SIZE
        };
        let settings_changed = (self.settings.font_size - clamped).abs() > 0.01;
        if settings_changed {
            self.settings.font_size = clamped;
        }
        let mut reflowed = false;
        if let Some(session) = self.session.as_mut() {
            if (session.layout.font_size() - clamped).abs() > 0.01 {
                let locked_anchor = session.paginator.current_anchor();
                if let Some(reflow) = session.layout.set_font_size(&session.paginator, clamped) {
                    debug_assert_eq!(reflow.relocation.anchor, locked_anchor);
                    session.selection = None;
                    session.code_pan_x = 0.0;
                    session.code_pan_drag = None;
                    self.zoom = MIN_READER_ZOOM;
                    self.pan = Vec2::ZERO;
                    self.pan_drag = None;
                    self.last_zoom_click = None;
                    session.notice = Some(format!("字号 {:.0}", clamped));
                    // Recompute the whole-book total immediately if background
                    // pagination has already finished, otherwise the UI keeps showing
                    // the chapter-local page indicator until `total_pages()` is ready.
                    let _ = session.paginator.total_pages();
                    reflowed = true;
                }
            }
        }
        if settings_changed || reflowed {
            self.persist_reader_settings();
        }
    }

    pub fn adjust_font_size(&mut self, delta: f32) {
        let current = self.font_size();
        self.set_font_size(current + delta);
    }

    /// Current selection volume as a text-selection payload (if any).
    pub fn selected_text_selection(&self) -> Option<ReaderTextSelection> {
        let session = self.session.as_ref()?;
        let selection = session.selection.as_ref()?;
        selection.controller.to_text_selection()
    }

    /// True while the floating selection toolbar should be visible.
    pub fn selection_toolbar_visible(&self) -> bool {
        self.session
            .as_ref()
            .and_then(|session| session.selection.as_ref())
            .is_some_and(|selection| selection.controller.visual().menu_visible)
    }

    pub fn is_editing_note(&self) -> bool {
        self.session
            .as_ref()
            .is_some_and(|session| session.editing_note.is_some())
    }

    /// Programmatically selects a chapter character range on a visible page
    /// and opens the floating toolbar (used by tests and accessibility paths).
    pub fn select_range(&mut self, side: SpreadSide, range: SelectionRange) -> bool {
        if range.is_empty() {
            return false;
        }
        let page_size = self.spread_viewport().page_size();
        let Some(session) = self.session.as_mut() else {
            return false;
        };
        let visible = session.visible_pages();
        let Some((side, page)) = visible
            .into_iter()
            .find(|(visible_side, _)| *visible_side == side)
        else {
            return false;
        };
        let index = GlyphHitBoxIndex::from_page_layout(&page, page_size);
        let mut controller = SelectionController::new(index);
        controller.select_range(range);
        controller.open_menu();
        if controller.state() == SelectionState::Idle {
            return false;
        }
        session.selection = Some(ActiveSelection {
            side,
            chapter_index: session.current_chapter(),
            page_index: page.page_index,
            controller,
        });
        true
    }

    /// Dismisses the active selection tool bar/range; returns true when a
    /// selection was present.
    pub fn dismiss_selection(&mut self) -> bool {
        let Some(session) = self.session.as_mut() else {
            return false;
        };
        session.selection.take().is_some()
    }

    fn point_in_page(&self, selection_side: SpreadSide, x: f32, y: f32) -> [f32; 2] {
        let spread = self.spread_viewport();
        let rect = if spread.mode.is_dual() {
            spread
                .side_rect(selection_side)
                .unwrap_or(spread.single_page_rect)
        } else {
            spread.single_page_rect
        };
        [x - rect.x, y - rect.y]
    }

    /// Queries the whole code block under a logical viewport point in L3.
    /// Converts viewport -> spread side -> page-local -> content-box
    /// coordinates before calling `vplib_reader::code_block_at`.
    pub fn code_block_at(&self, x: f32, y: f32) -> Option<CodeBlockHit> {
        if !x.is_finite() || !y.is_finite() {
            return None;
        }
        let [x, y] = self.screen_to_content(x, y);
        let session = self.session.as_ref()?;
        if session.editing_note.is_some() {
            return None;
        }
        let spread = self.spread_viewport();
        let side = if spread.mode.is_dual() {
            spread.side_at_x(x)?
        } else {
            SpreadSide::Left
        };
        let rect = if spread.mode.is_dual() {
            spread.side_rect(side)?
        } else {
            spread.single_page_rect
        };
        let local_x = x - rect.x;
        let local_y = y - rect.y;
        if local_x < 0.0 || local_y < 0.0 || local_x > rect.width || local_y > rect.height {
            return None;
        }
        let chapter = session.current_chapter();
        let current = session.current_page_index();
        let page_index = if spread.mode.is_dual() {
            let (left, right) = spread_pair_for_page(current);
            match side {
                SpreadSide::Left => left,
                SpreadSide::Right => right,
            }
        } else {
            current
        };
        let pages = session.chapter_pages(chapter)?;
        let page = pages.get(page_index)?;
        let (content_x, content_y) = page.viewport_to_content(local_x, local_y);
        query_code_block_at(page, content_x, content_y)
    }

    /// Right-click on a code block in L3: queries the block and queues its
    /// full cleaned text for the OS clipboard, with a status notice.
    pub fn copy_code_block_at(&mut self, x: f32, y: f32) -> bool {
        let Some(hit) = self.code_block_at(x, y) else {
            return false;
        };
        let label = hit
            .language
            .as_deref()
            .map(code_block_badge_label)
            .filter(|label| !label.is_empty());
        let message = match label {
            Some(label) => format!("已复制 {label} 代码块"),
            None => "已复制代码块".to_owned(),
        };
        self.pending_clipboard = Some(hit.text);
        self.set_status_error(message);
        true
    }

    /// Left mouse button pressed in L3 (logical viewport coordinates). Starts
    /// word selection/drag-selection on the page under the pointer.
    pub fn pointer_down(&mut self, x: f32, y: f32) {
        if !x.is_finite() || !y.is_finite() {
            return;
        }
        self.press_origin = Some([x, y]);
        self.press_moved = false;
        if self.menu_visible {
            // The menu overlay scrim swallows the press; pointer_up closes it.
            return;
        }
        if self.is_zoomed() {
            // Zoomed canvas: a drag pans the page like a sheet of paper;
            // selection is disabled until the view returns to normal.
            if let Some(session) = self.session.as_mut() {
                session.selection = None;
                session.code_pan_drag = None;
            }
            self.pan_drag = Some(PagePanDrag {
                start_x: x,
                start_y: y,
                start_pan: self.pan,
            });
            return;
        }
        self.pan_drag = None;
        let [x, y] = self.screen_to_content(x, y);
        let spread = self.spread_viewport();
        let side = if spread.mode.is_dual() {
            match spread.side_at_x(x) {
                Some(side) => side,
                None => {
                    if let Some(session) = self.session.as_mut() {
                        session.selection = None;
                    }
                    return;
                }
            }
        } else {
            SpreadSide::Left
        };
        let rect = if spread.mode.is_dual() {
            spread.side_rect(side).unwrap_or(spread.single_page_rect)
        } else {
            spread.single_page_rect
        };
        let local_x = x - rect.x;
        let local_y = y - rect.y;
        let page_size = spread.page_size();
        let Some(session) = self.session.as_mut() else {
            return;
        };
        if session.editing_note.is_some() {
            return;
        }
        let chapter = session.current_chapter();
        let current = session.current_page_index();
        let page_index = if spread.mode.is_dual() {
            let (left, right) = spread_pair_for_page(current);
            match side {
                SpreadSide::Left => left,
                SpreadSide::Right => right,
            }
        } else {
            current
        };
        let Some(pages) = session.chapter_pages(chapter) else {
            session.selection = None;
            return;
        };
        let Some(page) = pages.get(page_index).cloned() else {
            session.selection = None;
            return;
        };
        // Dragging on a horizontally overflowing code row pans that code
        // horizontally instead of starting a text selection. Selection on
        // prose/non-overflow rows is unchanged.
        if point_on_overflow_code_row(&page, page_size, local_x, local_y) {
            session.selection = None;
            session.code_pan_drag = Some(CodePanDrag {
                side,
                start_pointer_x: x,
                start_pan_x: session.code_pan_x,
            });
            return;
        }
        let panned_page = if session.code_pan_x > 0.0 {
            page.with_code_pan(session.code_pan_x)
        } else {
            page
        };
        let reuse = session.selection.as_ref().is_some_and(|selection| {
            selection.side == side
                && selection.chapter_index == chapter
                && selection.page_index == page_index
        });
        if reuse {
            let mut remove = false;
            if let Some(selection) = session.selection.as_mut() {
                let state = selection.controller.on_touch_down(local_x, local_y);
                if state != SelectionState::DraggingHandle {
                    let state = selection.controller.on_long_press(local_x, local_y);
                    if state == SelectionState::Idle || selection.controller.range().is_none() {
                        remove = true;
                    }
                }
            }
            if remove {
                session.selection = None;
            }
            return;
        }
        session.selection = None;
        let index = GlyphHitBoxIndex::from_page_layout(&panned_page, page_size);
        let mut controller = SelectionController::new(index);
        let state = controller.on_long_press(local_x, local_y);
        if state != SelectionState::Idle && controller.range().is_some() {
            session.selection = Some(ActiveSelection {
                side,
                chapter_index: chapter,
                page_index,
                controller,
            });
        }
    }

    /// Left mouse button held and dragged in L3.
    pub fn pointer_move(&mut self, x: f32, y: f32) {
        if self
            .session
            .as_ref()
            .is_none_or(|session| session.editing_note.is_some())
        {
            return;
        }
        if let Some(origin) = self.press_origin {
            let dx = x - origin[0];
            let dy = y - origin[1];
            if dx * dx + dy * dy > 36.0 {
                self.press_moved = true;
            }
        }
        if let Some(drag) = self.pan_drag {
            let next = drag.start_pan + Vec2::new(x - drag.start_x, y - drag.start_y);
            self.pan = next;
            self.clamp_pan();
            return;
        }
        let [x, y] = self.screen_to_content(x, y);
        if let Some(drag) = self.session.as_ref().and_then(|session| session.code_pan_drag) {
            let max_pan = self
                .session
                .as_ref()
                .map(ReaderSession::current_code_overflow_extent)
                .unwrap_or(0.0);
            if let Some(session) = self.session.as_mut() {
                let proposed = drag.start_pan_x - (x - drag.start_pointer_x);
                session.code_pan_x = if proposed.is_finite() {
                    proposed.clamp(0.0, max_pan)
                } else {
                    0.0
                };
            }
            return;
        }
        let Some(side) = self
            .session
            .as_ref()
            .and_then(|session| session.selection.as_ref().map(|selection| selection.side))
        else {
            return;
        };
        let [local_x, local_y] = self.point_in_page(side, x, y);
        let Some(session) = self.session.as_mut() else {
            return;
        };
        let mut remove = false;
        if let Some(selection) = session.selection.as_mut() {
            let state = selection.controller.on_touch_move(local_x, local_y);
            if state == SelectionState::Idle || selection.controller.range().is_none() {
                remove = true;
            }
        }
        if remove {
            session.selection = None;
        }
    }

    /// Left mouse button released in L3; a finished drag opens the toolbar,
    /// while a non-drag click on the left/right quarter of the window turns the
    /// page.
    pub fn pointer_up(&mut self, x: f32, y: f32) {
        let press_origin = self.press_origin.take();
        let moved = std::mem::take(&mut self.press_moved);
        if self
            .session
            .as_ref()
            .is_none_or(|session| session.editing_note.is_some())
        {
            return;
        }
        if self.menu_visible {
            // Tapping the scrim outside the panel closes the menu without
            // turning pages or starting a selection.
            self.dismiss_reader_menu();
            self.pan_drag = None;
            return;
        }
        if self.pan_drag.take().is_some() {
            if !moved {
                // While zoomed, a quick double-click restores the normal view
                // and single clicks never turn pages or open the menu.
                self.handle_zoomed_click(x, y);
            }
            return;
        }
        if self
            .session
            .as_mut()
            .and_then(|session| session.code_pan_drag.take())
            .is_some()
        {
            return;
        }
        let [x, y] = self.screen_to_content(x, y);
        if let Some(side) = self
            .session
            .as_ref()
            .and_then(|session| session.selection.as_ref().map(|selection| selection.side))
        {
            let [local_x, local_y] = self.point_in_page(side, x, y);
            let mut remove = false;
            if let Some(session) = self.session.as_mut() {
                if let Some(selection) = session.selection.as_mut() {
                    let state = selection.controller.on_touch_up(local_x, local_y);
                    if state == SelectionState::Idle
                        || selection.controller.range().is_none()
                    {
                        remove = true;
                    }
                }
                if remove {
                    session.selection = None;
                }
            }
        }
        if moved {
            return;
        }
        let Some(origin) = press_origin else {
            return;
        };
        let click_x = if x.is_finite() { x } else { origin[0] };
        let click_y = if y.is_finite() { y } else { origin[1] };
        let viewport_width = self.viewport[0].max(1.0);
        let viewport_height = self.viewport[1].max(1.0);
        let fx = click_x / viewport_width;
        let fy = click_y / viewport_height;
        // Central 30% band (mirrors the Android reader): opens the toolbar and
        // the table-of-contents panel instead of turning pages.
        if (0.35..=0.65).contains(&fx) && (0.15..=0.85).contains(&fy) {
            self.dismiss_selection();
            self.menu_visible = true;
            self.settings_visible = false;
        } else if click_x <= viewport_width * 0.25 {
            self.dismiss_selection();
            self.prev_page();
        } else if click_x >= viewport_width * 0.75 {
            self.dismiss_selection();
            self.next_page();
        }
    }

    /// Persists the active selection as an annotation using the Android
    /// `style_type` contract (`HIGHLIGHT`, `UNDERLINE`, `NOTE`). Existing rows
    /// with the same `(chapter, start, end)` anchor are updated in place so the
    /// unique key tuple stays stable across edits and sync.
    pub fn apply_selection_annotation(
        &mut self,
        style_type: &str,
        note_text: &str,
        database: &mut Database,
        device_id: &str,
        now_ms: i64,
    ) -> Result<Option<NoteEntity>, ReaderError> {
        let Some(selection) = self.selected_text_selection() else {
            return Ok(None);
        };
        let note = self.save_selection_note(
            &selection, style_type, note_text, database, device_id, now_ms,
        )?;
        if let Some(session) = self.session.as_mut() {
            session.selection = None;
        }
        Ok(Some(note))
    }

    fn save_selection_note(
        &mut self,
        selection: &ReaderTextSelection,
        style_type: &str,
        note_text: &str,
        database: &mut Database,
        device_id: &str,
        now_ms: i64,
    ) -> Result<NoteEntity, ReaderError> {
        let style = normalize_style_type(style_type);
        let Some(session) = self.session.as_ref() else {
            return Err(ReaderError::Message("没有打开的阅读会话".to_owned()));
        };
        let book_id = session.book_id;
        let chapter_index = selection.chapter_index.min(i32::MAX as u32) as i32;
        let start_char_offset = selection.start_char_offset.min(i32::MAX as u32) as i32;
        let end_char_offset = selection.end_char_offset.min(i32::MAX as u32) as i32;
        let existing = session
            .notes
            .iter()
            .find(|note| {
                !note.is_deleted
                    && note.book_id == book_id
                    && note.chapter_index == chapter_index
                    && note.start_char_offset == start_char_offset
                    && note.end_char_offset == end_char_offset
            })
            .cloned();
        let (note_id, created_at, sync_version) = match existing {
            Some(note) => (
                note.note_id,
                note.created_at.max(0),
                note.sync_version.saturating_add(1),
            ),
            None => (
                deterministic_id(
                    "note",
                    &format!(
                        "{book_id}:{chapter_index}:{start_char_offset}:{end_char_offset}"
                    ),
                ),
                now_ms,
                1,
            ),
        };
        let note = NoteEntity {
            note_id,
            book_id,
            chapter_index,
            start_char_offset,
            end_char_offset,
            style_type: style.to_owned(),
            selected_text: selection.selected_text.clone(),
            note_text: note_text.to_owned(),
            created_at,
            updated_at: now_ms,
            is_deleted: false,
            deleted_at: None,
            sync_version,
        };
        database.upsert_note(&note, device_id, now_ms)?;
        if let Some(session) = self.session.as_mut() {
            session.notes.retain(|item| item.note_id != note.note_id);
            session.notes.push(note.clone());
            session.notice = Some(match style {
                NOTE_STYLE_HIGHLIGHT => "已保存荧光划线批注".to_owned(),
                NOTE_STYLE_UNDERLINE => "已保存波浪线批注".to_owned(),
                _ => "已保存想法批注".to_owned(),
            });
        }
        Ok(note)
    }

    /// Opens the "写想法" editor for the active selection.
    pub fn open_note_editor(&mut self) {
        let Some(selection) = self.selected_text_selection() else {
            return;
        };
        let Some(session) = self.session.as_mut() else {
            return;
        };
        let chapter_index = selection.chapter_index.min(i32::MAX as u32) as i32;
        let start = selection.start_char_offset.min(i32::MAX as u32) as i32;
        let end = selection.end_char_offset.min(i32::MAX as u32) as i32;
        let draft = session
            .notes
            .iter()
            .find(|note| {
                !note.is_deleted
                    && note.book_id == session.book_id
                    && note.chapter_index == chapter_index
                    && note.start_char_offset == start
                    && note.end_char_offset == end
                    && note.style_type.eq_ignore_ascii_case(NOTE_STYLE_NOTE)
            })
            .map(|note| note.note_text.clone())
            .unwrap_or_default();
        session.editing_note = Some(NoteEditor { selection, draft });
    }

    /// Saves the note editor draft and closes the editor.
    pub fn commit_note_editor(
        &mut self,
        database: &mut Database,
        device_id: &str,
        now_ms: i64,
    ) -> Result<Option<NoteEntity>, ReaderError> {
        let Some(editor) = self
            .session
            .as_ref()
            .and_then(|session| session.editing_note.clone())
        else {
            return Ok(None);
        };
        let draft = editor.draft.trim().to_owned();
        let result = self.save_selection_note(
            &editor.selection,
            NOTE_STYLE_NOTE,
            &draft,
            database,
            device_id,
            now_ms,
        );
        if let Some(session) = self.session.as_mut() {
            session.editing_note = None;
            session.selection = None;
        }
        result.map(Some)
    }

    /// Cancels the note editor without writing anything.
    pub fn cancel_note_editor(&mut self) -> bool {
        let Some(session) = self.session.as_mut() else {
            return false;
        };
        session.editing_note.take().is_some()
    }

    /// Toggles a bookmark at the current page's first character offset.
    /// Returns true when the bookmark is now present.
    pub fn toggle_bookmark(
        &mut self,
        database: &mut Database,
        device_id: &str,
        now_ms: i64,
    ) -> Result<bool, ReaderError> {
        let Some(session) = self.session.as_mut() else {
            return Ok(false);
        };
        let chapter = session.current_chapter();
        let anchor = session.paginator.current_anchor();
        let chapter_i32 = chapter.min(i32::MAX as usize) as i32;
        let offset_i32 = anchor.char_offset.min(i32::MAX as u64) as i32;
        let existing = session
            .bookmarks
            .iter()
            .find(|bookmark| {
                !bookmark.is_deleted
                    && bookmark.book_id == session.book_id
                    && bookmark.chapter_index == chapter_i32
                    && bookmark.char_offset == offset_i32
            })
            .cloned();
        if let Some(bookmark) = existing {
            database.soft_delete_bookmark(&bookmark.bookmark_id, device_id, now_ms)?;
            session
                .bookmarks
                .retain(|item| item.bookmark_id != bookmark.bookmark_id);
            session.notice = Some("已取消书签".to_owned());
            return Ok(false);
        }
        let bookmark_id = deterministic_id(
            "bookmark",
            &format!("{}:{chapter_i32}:{offset_i32}", session.book_id),
        );
        let excerpt = session
            .paginator
            .current_page()
            .map(|page| page.text())
            .unwrap_or_default();
        let excerpt: String = excerpt
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
            .chars()
            .take(72)
            .collect();
        let bookmark = BookmarkEntity {
            bookmark_id,
            book_id: session.book_id,
            chapter_index: chapter_i32,
            char_offset: offset_i32,
            excerpt,
            created_at: now_ms,
            updated_at: now_ms,
            is_deleted: false,
            deleted_at: None,
            sync_version: 1,
        };
        database.upsert_bookmark(&bookmark, device_id, now_ms)?;
        session.bookmarks.retain(|item| item.bookmark_id != bookmark.bookmark_id);
        session.bookmarks.push(bookmark);
        session.notice = Some("已添加书签".to_owned());
        Ok(true)
    }

    /// True when the current anchor already has an active bookmark.
    pub fn is_current_bookmarked(&self) -> bool {
        let Some(session) = self.session.as_ref() else {
            return false;
        };
        session.is_bookmarked_at(
            session.current_chapter(),
            session.paginator.current_anchor().char_offset,
        )
    }

    /// True when a viewport point is inside an egui toolbar/editor region
    /// painted on the previous frame.
    pub fn pointer_over_ui(&self, x: f32, y: f32) -> bool {
        self.ui_regions.iter().any(|region| {
            x >= region[0] && x <= region[2] && y >= region[1] && y <= region[3]
        })
    }

    /// True while the reader owns keyboard focus (no note editor open).
    pub fn paging_keys_enabled(&self) -> bool {
        self.session.is_some() && !self.is_editing_note()
    }

    /// Consumes a "返回 L2" click emitted by the HUD toolbar.
    pub fn take_exit_requested(&mut self) -> bool {
        std::mem::take(&mut self.exit_requested)
    }

    /// Shows an error message when no book session is active (or alongside one).
    pub fn report_error(&mut self, message: impl Into<String>) {
        self.set_status_error(message);
    }

    /// Handles a horizontal wheel/shift-wheel gesture while overflowing
    /// non-wrapped code rows are visible. Returns true when the event was
    /// consumed by horizontal code panning (page turning is suppressed).
    pub fn handle_code_wheel(&mut self, delta_x: f32, delta_y: f32, shift: bool) -> bool {
        if self.is_editing_note() {
            return false;
        }
        let extent = self
            .session
            .as_ref()
            .map(ReaderSession::current_code_overflow_extent)
            .unwrap_or(0.0);
        if extent <= 0.0 {
            return false;
        }
        let delta = if shift { delta_y } else { delta_x };
        if !delta.is_finite() || delta == 0.0 {
            return false;
        }
        self.pan_code_horizontal(delta * 36.0);
        true
    }

    /// True when a wheel event at a viewport point should turn pages.
    /// Scrolling over floating HUD widgets (TOC panel, toolbar, selection
    /// toolbar, note editor) only scrolls that widget and never turns pages;
    /// page/chapter jumps are reserved for explicit clicks.
    pub fn wheel_turns_pages_at(&self, x: f32, y: f32) -> bool {
        self.paging_keys_enabled() && !self.pointer_over_ui(x, y)
    }

    /// Handles one scroll delta in L3: positive scrolls back, negative forward.
    pub fn handle_wheel_delta(&mut self, delta_y: f32) -> bool {
        if !delta_y.is_finite() || delta_y == 0.0 || self.is_editing_note() {
            return false;
        }
        if delta_y > 0.0 {
            self.prev_page()
        } else {
            self.next_page()
        }
    }

    fn set_status_error(&mut self, message: impl Into<String>) {
        let message = message.into();
        self.status = Some(message.clone());
        if let Some(session) = self.session.as_mut() {
            session.notice = Some(message);
        }
    }
}

fn spread_mode_label(mode: PageSpreadMode) -> &'static str {
    match mode {
        PageSpreadMode::Single => "单页",
        PageSpreadMode::Dual => "双页",
    }
}

fn normalize_style_type(style_type: &str) -> &'static str {
    match style_type.trim().to_ascii_uppercase().as_str() {
        "UNDERLINE" | "WAVY" | "WAVY_UNDERLINE" => NOTE_STYLE_UNDERLINE,
        "NOTE" => NOTE_STYLE_NOTE,
        _ => NOTE_STYLE_HIGHLIGHT,
    }
}

fn deterministic_id(prefix: &str, seed: &str) -> String {
    let hash = blake3::hash(seed.as_bytes());
    let hex = hash.to_hex();
    format!("{prefix}-{}", &hex[..32])
}

/// True when a chapter carries at least one visible text, code, table or
/// image block. Empty cover/titlepage spine items have no blocks at all.
fn chapter_has_readable_content(chapter: &vplib_reader::ChapterContent) -> bool {
    chapter.blocks.iter().any(|block| match block {
        vplib_reader::SemanticBlock::Image { .. } => true,
        vplib_reader::SemanticBlock::Divider { .. } => false,
        vplib_reader::SemanticBlock::TableRow { cells, .. } => cells
            .iter()
            .any(|cell| cell.iter().any(|span| !span.text.trim().is_empty())),
        vplib_reader::SemanticBlock::CodeBlock { text, spans, .. } => {
            !text.trim().is_empty()
                || spans.iter().any(|span| !span.text.trim().is_empty())
        }
        other => other
            .spans()
            .iter()
            .any(|span| !span.text.trim().is_empty()),
    })
}

fn find_managed_book(books_dir: &Path, content_hash: &str) -> Option<(PathBuf, EbookFormat)> {
    if content_hash.trim().is_empty() {
        return None;
    }
    for format in [EbookFormat::Txt, EbookFormat::Epub, EbookFormat::Pdf] {
        let path = managed_book_path(books_dir, content_hash, format);
        if path.is_file() {
            return Some((path, format));
        }
    }
    None
}

fn egui_color(color: RgbaColor) -> Color32 {
    Color32::from_rgba_unmultiplied(color.r, color.g, color.b, color.a)
}

fn point_on_overflow_code_row(
    page: &PageLayout,
    _page_size: [f32; 2],
    local_x: f32,
    local_y: f32,
) -> bool {
    let (content_x, content_y) = page.viewport_to_content(local_x, local_y);
    page.lines.iter().any(|line| {
        line.code_overflow
            && content_y >= line.y
            && content_y <= line.y + line.height
            && content_x >= 0.0
            && content_x <= page.width
    })
}

fn rect_from_reader(rect: &Rect) -> egui::Rect {
    egui::Rect::from_min_size(
        Pos2::new(rect.x, rect.y),
        Vec2::new(rect.width.max(0.0), rect.height.max(0.0)),
    )
}

fn region_from_egui(rect: egui::Rect) -> [f32; 4] {
    [rect.min.x, rect.min.y, rect.max.x, rect.max.y]
}

#[derive(Debug, Clone)]
struct SelectionOverlay {
    highlight_rects: Vec<Rect>,
    handles: Option<[SelectionHandle; 2]>,
}

#[derive(Debug, Clone)]
struct SelectionToolbarRequest {
    selected_text: String,
    menu_anchor: Option<[f32; 2]>,
    menu_visible: bool,
}

#[derive(Debug, Clone)]
enum ReaderToolbarAction {
    PrevPage,
    NextPage,
    FontDown,
    FontUp,
    ToggleCodeWrap,
    ToggleCodeLineNumbers,
    TopBlankDown,
    TopBlankUp,
    BottomBlankDown,
    BottomBlankUp,
    ToggleBookmark,
    Exit,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ReaderSettingsPage {
    Typography,
    Appearance,
    Font,
    ImportFont,
    Code,
}

impl ReaderSettingsPage {
    const ALL: [Self; 5] = [
        Self::Typography,
        Self::Appearance,
        Self::Font,
        Self::ImportFont,
        Self::Code,
    ];

    fn label(self) -> &'static str {
        match self {
            Self::Typography => "排版",
            Self::Appearance => "纸张与色彩",
            Self::Font => "字体",
            Self::ImportFont => "导入字体",
            Self::Code => "代码",
        }
    }
}

#[derive(Debug, Clone)]
enum ReaderPanelAction {
    OpenSettings,
    CloseSettings,
    CloseMenu,
    JumpToChapter(usize),
    SelectFont(Option<String>),
    ImportFontFiles,
    ImportFontFolder,
    SetSettingsPage(ReaderSettingsPage),
    ApplyAppearance(vplib_common::config::ReaderAppearanceConfig),
}

#[derive(Debug, Clone)]
enum SelectionToolbarAction {
    Copy(String),
    Highlight,
    Underline,
    WriteNote,
    ToggleBookmark,
}

#[derive(Debug, Clone)]
struct TocEntry {
    chapter_index: usize,
    title: String,
    page_label: String,
}

#[derive(Debug, Clone)]
struct ReaderFrameSnapshot {
    viewport: [f32; 2],
    plan: Option<PageRenderPlan>,
    selection: Option<SelectionOverlay>,
    selection_request: Option<SelectionToolbarRequest>,
    title: String,
    page_label: String,
    mode_label: &'static str,
    font_size: f32,
    code_block_wrap: bool,
    show_code_line_numbers: bool,
    top_blank_lines: u32,
    bottom_blank_lines: u32,
    font_family: Option<String>,
    available_fonts: Vec<FontChoice>,
    bookmarked: bool,
    has_session: bool,
    menu_visible: bool,
    settings_visible: bool,
    settings_page: ReaderSettingsPage,
    appearance_config: vplib_common::config::ReaderAppearanceConfig,
    current_chapter: usize,
    toc_entries: Vec<TocEntry>,
    error: Option<String>,
    status: Option<String>,
}

impl ReaderHud {
    fn capture_frame(&self, spread: &SpreadViewport) -> ReaderFrameSnapshot {
        let plan = self.current_plan();
        let mode = spread.mode;
        let mut snapshot = ReaderFrameSnapshot {
            viewport: self.viewport,
            plan,
            selection: None,
            selection_request: None,
            title: String::new(),
            page_label: String::new(),
            mode_label: spread_mode_label(mode),
            font_size: DEFAULT_READER_FONT_SIZE,
            code_block_wrap: self.settings.code_block_wrap,
            show_code_line_numbers: self.settings.show_code_line_numbers,
            top_blank_lines: self.settings.top_blank_lines,
            bottom_blank_lines: self.settings.bottom_blank_lines,
            font_family: self.settings.font_family.clone(),
            available_fonts: if self.settings_visible {
                self.available_fonts.clone().unwrap_or_default()
            } else {
                Vec::new()
            },
            bookmarked: false,
            has_session: false,
            menu_visible: self.menu_visible,
            settings_visible: self.settings_visible,
            settings_page: self.settings_page,
            appearance_config: self.appearance_config.clone(),
            current_chapter: 0,
            toc_entries: Vec::new(),
            error: self.error.clone(),
            status: self.status.clone(),
        };
        let Some(session) = self.session.as_ref() else {
            return snapshot;
        };
        snapshot.has_session = true;
        snapshot.title = session.title.clone();
        snapshot.font_size = session.layout.font_size();
        snapshot.mode_label = spread_mode_label(session.layout.mode());
        snapshot.bookmarked = session.is_bookmarked_at(
            session.current_chapter(),
            session.paginator.current_anchor().char_offset,
        );
        snapshot.status = session.notice.clone().or_else(|| self.status.clone());
        let chapter = session.current_chapter();
        snapshot.current_chapter = chapter;
        snapshot.toc_entries = session
            .book
            .chapters
            .iter()
            .enumerate()
            .map(|(index, item)| {
                let title = if item.title.trim().is_empty() {
                    format!("第 {} 章", index + 1)
                } else {
                    item.title.clone()
                };
                let page_label = if index == chapter {
                    format!("第 {} 页", session.current_page_index() + 1)
                } else {
                    String::new()
                };
                TocEntry {
                    chapter_index: index,
                    title,
                    page_label,
                }
            })
            .collect();
        let chapter_pages = session
            .paginator
            .pages_for_chapter(chapter)
            .or_else(|| session.paginator.wait_for_chapter(chapter));
        let page_count = chapter_pages
            .as_ref()
            .map(|pages| pages.len())
            .unwrap_or(0);
        let chapter_title = session
            .book
            .chapters
            .get(chapter)
            .map(|chapter| chapter.title.as_str())
            .unwrap_or("正文");
        let chapter_progress = format!(
            "第 {}/{} 页",
            session.current_page_index() + 1,
            page_count.max(1)
        );
        snapshot.page_label = match session.paginator.total_pages() {
            Some(total_pages) => format!(
                "{} · {} · 全书 {} 页",
                chapter_title, chapter_progress, total_pages
            ),
            None => format!("{} · {}", chapter_title, chapter_progress),
        };
        if let Some(selection) = session.selection.as_ref() {
            let visual = selection.controller.visual();
            if visual.range.is_some() {
                let dx = if spread.mode.is_dual() {
                    spread
                        .side_rect(selection.side)
                        .map(|rect| rect.x)
                        .unwrap_or(0.0)
                } else {
                    0.0
                };
                let SelectionVisual {
                    highlight_rects,
                    handles,
                    menu_anchor,
                    menu_visible,
                    ..
                } = visual;
                let mut highlight_rects = highlight_rects;
                if dx != 0.0 {
                    for rect in &mut highlight_rects {
                        rect.x += dx;
                    }
                }
                let handles = handles.map(|[mut start, mut end]| {
                    if dx != 0.0 {
                        start.anchor[0] += dx;
                        start.center[0] += dx;
                        end.anchor[0] += dx;
                        end.center[0] += dx;
                    }
                    [start, end]
                });
                let menu_anchor = menu_anchor.map(|anchor| [anchor[0] + dx, anchor[1]]);
                let selected_text = selection
                    .controller
                    .to_text_selection()
                    .map(|selection| selection.selected_text);
                if let Some(selected_text) = selected_text {
                    if session.editing_note.is_none() {
                        snapshot.selection_request = Some(SelectionToolbarRequest {
                            selected_text,
                            menu_anchor,
                            menu_visible,
                        });
                    }
                }
                snapshot.selection = Some(SelectionOverlay {
                    highlight_rects,
                    handles,
                });
            }
        }
        snapshot
    }

    /// Draws the complete L3 reading view (paper pages, annotations, selection
    /// overlay, top toolbar, floating selection toolbar and note editor).
    /// UI clicks are applied immediately against `database`.
    /// Installs the reader page fonts before egui begins a frame. Must be
    /// called outside `Context::run`, because `set_fonts` takes effect on the
    /// next pass and painting with an unbound family would panic.
    pub fn ensure_reader_fonts(&mut self, ctx: &Context) {
        let font_key = self.settings.font_family.clone();
        if self.reader_ui_font_installed.as_ref() != Some(&font_key) {
            install_reader_fonts(ctx, font_key.as_deref());
            self.reader_ui_font_installed = Some(font_key);
        }
    }

    /// Prepares (and caches) the tiled paper texture for `config`. The overlay
    /// encodes height deviations (`R - 128`) as subtle dark/light alpha so the
    /// paper color underneath keeps its hue while texture is applied on top.
    fn prepare_paper_texture(
        &mut self,
        ctx: &Context,
        config: &vplib_common::config::ReaderAppearanceConfig,
    ) -> Option<PaperTextureOverlay> {
        use vplib_common::config::PaperTextureId;
        if config.paper_texture_id == PaperTextureId::None
            || !config.texture_intensity.is_finite()
            || config.texture_intensity <= 0.001
        {
            return None;
        }
        let intensity = config.texture_intensity.clamp(0.0, 1.0);
        let key = format!(
            "{}:{}",
            config.paper_texture_id.as_str(),
            (intensity * 1000.0).round() as i32
        );
        if self
            .paper_texture
            .as_ref()
            .map(|(cached_key, _)| cached_key.as_str())
            != Some(key.as_str())
        {
            let data = vplib_reader::load_or_bake_paper_texture(
                &self.reader_cache_dir,
                config.paper_texture_id,
            );
            let size = data.size as usize;
            if size == 0 || data.pixels.len() < size * size * 4 {
                return None;
            }
            let mut rgba = vec![0u8; size * size * 4];
            for (index, px) in data.pixels.chunks_exact(4).enumerate() {
                let delta = (px[0] as f32 - 128.0) / 127.0;
                // Gamma-boost the zero-mean height deviation so mid-frequency
                // paper grain stays visible at the default 35% intensity while
                // still scaling smoothly up to 100%.
                let alpha =
                    (delta.abs().powf(0.75) * intensity * 0.62).clamp(0.0, 0.85);
                let value = if delta >= 0.0 { 255u8 } else { 0u8 };
                let out = &mut rgba[index * 4..index * 4 + 4];
                out[0] = value;
                out[1] = value;
                out[2] = value;
                out[3] = (alpha * 255.0).round() as u8;
            }
            let image = egui::ColorImage::from_rgba_unmultiplied([size, size], &rgba);
            let handle = ctx.load_texture(
                format!("conilibrary-reader-paper:{key}"),
                image,
                egui::TextureOptions::LINEAR_REPEAT,
            );
            self.paper_texture = Some((key, handle));
        }
        self.paper_texture.as_ref().map(|(_, texture)| PaperTextureOverlay {
            texture: texture.clone(),
            scale: config.texture_scale.clamp(0.5, 3.0),
        })
    }

    pub fn draw(&mut self, ctx: &Context, database: &mut Database, device_id: &str) {
        self.ui_regions.clear();
        if let Some(text) = self.pending_clipboard.take() {
            ctx.copy_text(text);
        }
        let spread = self.spread_viewport();
        let snapshot = self.capture_frame(&spread);
        let viewport = snapshot.viewport;
        let viewport_size = Vec2::new(viewport[0].max(1.0), viewport[1].max(1.0));

        // Upload textures for the images referenced by the visible page(s) on
        // first paint; entries stay cached until the session changes.
        let visible_chapter = self
            .session
            .as_ref()
            .map(|session| session.current_chapter())
            .unwrap_or(0);
        if let (Some(plan), Some(session)) = (snapshot.plan.as_ref(), self.session.as_ref()) {
            for placement in &plan.image_rects {
                let key = image_texture_key(visible_chapter, &placement.src);
                if self.image_textures.contains_key(&key) {
                    continue;
                }
                let Some(encoded) = session.image_sources.get(&key) else {
                    continue;
                };
                let Some(texture) = decode_epub_image_texture(ctx, &key, encoded) else {
                    continue;
                };
                self.image_textures.insert(key, texture);
            }
        }

        let appearance_for_texture = self.appearance_config.clone();
        let paper_overlay = self.prepare_paper_texture(ctx, &appearance_for_texture);

        let page_layer_id =
            egui::LayerId::new(egui::Order::Background, Id::new("conilibrary_reader_page"));
        egui::Area::new(Id::new("conilibrary_reader_canvas"))
            .fixed_pos(Pos2::ZERO)
            .order(egui::Order::Background)
            .show(ctx, |ui| {
                let (_, painter) = ui.allocate_painter(viewport_size, egui::Sense::hover());
                painter.rect_filled(
                    egui::Rect::from_min_size(Pos2::ZERO, viewport_size),
                    0.0,
                    Color32::from_rgb(20, 14, 10),
                );
                if !snapshot.has_session {
                    let message = snapshot
                        .error
                        .clone()
                        .unwrap_or_else(|| "正在准备阅读视图…".to_owned());
                    painter.text(
                        Pos2::new(viewport[0] * 0.5, viewport[1] * 0.5),
                        Align2::CENTER_CENTER,
                        message,
                        FontId::new(18.0, FontFamily::Proportional),
                        Color32::from_rgb(230, 220, 200),
                    );
                }
            });

        // Page sheet layer: painted in unzoomed page coordinates and scaled /
        // translated as a whole so wheel zoom never reflows the text.
        egui::Area::new(Id::new("conilibrary_reader_page"))
            .fixed_pos(Pos2::ZERO)
            .order(egui::Order::Background)
            .show(ctx, |ui| {
                let (_, painter) = ui.allocate_painter(viewport_size, egui::Sense::hover());
                if let Some(plan) = snapshot.plan.as_ref() {
                    paint_page_plan(
                        &painter,
                        plan,
                        &self.image_textures,
                        visible_chapter,
                        paper_overlay.as_ref(),
                    );
                }
                if let Some(selection) = snapshot.selection.as_ref() {
                    paint_selection_overlay(&painter, selection);
                }
            });
        ctx.set_transform_layer(
            page_layer_id,
            egui::emath::TSTransform::new(self.pan, self.zoom),
        );

        if snapshot.menu_visible {
            // Scrim behind the TOC/settings panel (mirrors Android);
            // clicking it closes the menu without turning pages.
            egui::Area::new(Id::new("conilibrary_reader_scrim"))
                .fixed_pos(Pos2::ZERO)
                .order(egui::Order::Middle)
                .show(ctx, |ui| {
                    let (_, painter) = ui.allocate_painter(viewport_size, egui::Sense::hover());
                    painter.rect_filled(
                        egui::Rect::from_min_size(Pos2::ZERO, viewport_size),
                        0.0,
                        Color32::from_rgba_unmultiplied(0, 0, 0, 70),
                    );
                });
        }

        // Top reader toolbar and TOC/settings panel. Both stay hidden by
        // default and are revealed only after tapping the central 30% band.
        let mut toolbar_actions: Vec<ReaderToolbarAction> = Vec::new();
        let mut panel_actions: Vec<ReaderPanelAction> = Vec::new();
        let mut appearance_panel_state = self.appearance_panel_state.clone();
        let button_fill = Color32::from_rgb(239, 226, 204);
        if snapshot.menu_visible && snapshot.has_session {
            let toolbar_response = egui::Area::new(Id::new("conilibrary_reader_toolbar"))
                .anchor(Align2::CENTER_TOP, [0.0, 10.0])
                .order(egui::Order::Foreground)
                .show(ctx, |ui| {
                    let frame = egui::Frame::window(&ctx.style())
                        .fill(Color32::from_rgba_unmultiplied(251, 243, 228, 245))
                        .stroke(Stroke::new(
                            1.0_f32,
                            Color32::from_rgba_unmultiplied(160, 120, 80, 120),
                        ))
                        .inner_margin(egui::Margin::symmetric(12, 8))
                        .corner_radius(10.0);
                    ui.set_max_width((viewport[0] - 24.0).max(320.0));
                    frame.show(ui, |ui| {
                        ui.horizontal_wrapped(|ui| {
                            let title_chars: Vec<char> = snapshot.title.chars().collect();
                            let title_label = if title_chars.len() > 24 {
                                format!("{}…", title_chars[..24].iter().collect::<String>())
                            } else {
                                snapshot.title.clone()
                            };
                            ui.label(
                                egui::RichText::new(title_label)
                                    .strong()
                                    .color(Color32::from_rgb(43, 33, 24)),
                            );
                            let page_chars: Vec<char> = snapshot.page_label.chars().collect();
                            let page_label = if page_chars.len() > 34 {
                                format!("{}…", page_chars[..34].iter().collect::<String>())
                            } else {
                                snapshot.page_label.clone()
                            };
                            ui.label(
                                egui::RichText::new(page_label)
                                    .color(Color32::from_rgb(122, 82, 48)),
                            );
                            ui.separator();
                            if ui
                                .add(egui::Button::new("上一页").fill(button_fill))
                                .clicked()
                            {
                                toolbar_actions.push(ReaderToolbarAction::PrevPage);
                            }
                            if ui
                                .add(egui::Button::new("下一页").fill(button_fill))
                                .clicked()
                            {
                                toolbar_actions.push(ReaderToolbarAction::NextPage);
                            }
                            ui.separator();
                            let bookmark_label = if snapshot.bookmarked {
                                "★ 书签 Ctrl+B"
                            } else {
                                "☆ 书签 Ctrl+B"
                            };
                            if ui
                                .add(egui::Button::new(bookmark_label).fill(button_fill))
                                .clicked()
                            {
                                toolbar_actions.push(ReaderToolbarAction::ToggleBookmark);
                            }
                            if ui
                                .add(egui::Button::new("目录 / 设置").fill(button_fill))
                                .clicked()
                            {
                                panel_actions.push(ReaderPanelAction::OpenSettings);
                            }
                            ui.separator();
                            if ui
                                .add(egui::Button::new("返回 L2  Esc").fill(button_fill))
                                .clicked()
                            {
                                toolbar_actions.push(ReaderToolbarAction::Exit);
                            }
                        });
                    });
                });
            self.ui_regions
                .push(region_from_egui(toolbar_response.response.rect));

            // TOC panel (index page first, gear/"设置" opens reading settings),
            // mirroring the Android reader's bottom-sheet menu structure.
            // The settings page spans the full visible viewport height (top to
            // bottom); the index page stays a centered floating panel.
            let (panel_anchor, panel_offset) = if snapshot.settings_visible {
                (Align2::RIGHT_TOP, [-24.0, 0.0])
            } else {
                (Align2::RIGHT_CENTER, [-24.0, 16.0])
            };
            let panel_response = egui::Area::new(Id::new("conilibrary_reader_toc"))
                .anchor(panel_anchor, panel_offset)
                .order(egui::Order::Foreground)
                .show(ctx, |ui| {
                    let frame = egui::Frame::window(&ctx.style())
                        .fill(Color32::from_rgba_unmultiplied(251, 243, 228, 248))
                        .stroke(Stroke::new(
                            1.0_f32,
                            Color32::from_rgba_unmultiplied(160, 120, 80, 120),
                        ))
                        .inner_margin(egui::Margin::symmetric(14, 12))
                        .corner_radius(12.0);
                    ui.set_max_width((viewport[0] * 0.34).clamp(300.0, 430.0));
                    let panel_height = (viewport[1] * 0.62).max(240.0);
                    // Frame inner vertical margin is 12px top + 12px bottom.
                    let settings_height = (viewport[1] - 24.0).max(160.0);
                    frame.show(ui, |ui| {
                        let panel_width = ui.available_width();
                        if !snapshot.settings_visible {
                            ui.set_min_height(panel_height);
                            ui.set_max_height(panel_height);
                            ui.horizontal(|ui| {
                                ui.label(
                                    egui::RichText::new("目录索引")
                                        .strong()
                                        .size(18.0)
                                        .color(Color32::from_rgb(43, 33, 24)),
                                );
                                ui.with_layout(
                                    egui::Layout::right_to_left(egui::Align::Center),
                                    |ui| {
                                        if ui
                                            .add(egui::Button::new("关闭").fill(button_fill))
                                            .clicked()
                                        {
                                            panel_actions.push(ReaderPanelAction::CloseMenu);
                                        }
                                        if ui
                                            .add(egui::Button::new("设置").fill(button_fill))
                                            .clicked()
                                        {
                                            panel_actions.push(ReaderPanelAction::OpenSettings);
                                        }
                                    },
                                );
                            });
                            ui.separator();
                            egui::ScrollArea::vertical()
                                .max_height((panel_height - 64.0).max(160.0))
                                .show(ui, |ui| {
                                    if snapshot.toc_entries.is_empty() {
                                        ui.label(
                                            egui::RichText::new("暂无目录").color(Color32::from_rgb(
                                                154, 132, 104,
                                            )),
                                        );
                                    }
                                    for entry in &snapshot.toc_entries {
                                        let selected =
                                            entry.chapter_index == snapshot.current_chapter;
                                        let fill = if selected {
                                            Color32::from_rgb(234, 217, 188)
                                        } else {
                                            button_fill
                                        };
                                        let title_chars: Vec<char> =
                                            entry.title.chars().collect();
                                        let title = if title_chars.len() > 28 {
                                            format!(
                                                "{}…",
                                                title_chars[..28].iter().collect::<String>()
                                            )
                                        } else {
                                            entry.title.clone()
                                        };
                                        let text_color = if selected {
                                            Color32::from_rgb(43, 33, 24)
                                        } else {
                                            Color32::from_rgb(43, 33, 24)
                                        };
                                        ui.horizontal(|ui| {
                                            let row_width = ui.available_width();
                                            let label_width = if entry.page_label.is_empty() {
                                                0.0
                                            } else {
                                                78.0
                                            };
                                            let button_width =
                                                (row_width - label_width).max(120.0);
                                            let (row_rect, row_response) = ui.allocate_exact_size(
                                                egui::vec2(button_width, 30.0),
                                                egui::Sense::click(),
                                            );
                                            let row_fill = if selected {
                                                fill
                                            } else if row_response.hovered() {
                                                Color32::from_rgb(243, 232, 212)
                                            } else {
                                                fill
                                            };
                                            ui.painter().rect_filled(row_rect, 4.0, row_fill);
                                            ui.painter().text(
                                                Pos2::new(row_rect.left() + 10.0, row_rect.center().y),
                                                Align2::LEFT_CENTER,
                                                title,
                                                FontId::new(14.0, FontFamily::Proportional),
                                                text_color,
                                            );
                                            if row_response.clicked() {
                                                panel_actions.push(
                                                    ReaderPanelAction::JumpToChapter(
                                                        entry.chapter_index,
                                                    ),
                                                );
                                            }
                                            if !entry.page_label.is_empty() {
                                                ui.label(
                                                    egui::RichText::new(&entry.page_label)
                                                        .size(12.0)
                                                        .color(Color32::from_rgb(122, 82, 48)),
                                                );
                                            }
                                        });
                                    }
                                });
                        } else {
                            ui.set_min_height(settings_height);
                            ui.set_max_height(settings_height);
                            ui.horizontal(|ui| {
                                if ui
                                    .add(egui::Button::new("← 目录").fill(button_fill))
                                    .clicked()
                                {
                                    panel_actions.push(ReaderPanelAction::CloseSettings);
                                }
                                ui.label(
                                    egui::RichText::new("阅读设置")
                                        .strong()
                                        .size(18.0)
                                        .color(Color32::from_rgb(43, 33, 24)),
                                );
                                ui.with_layout(
                                    egui::Layout::right_to_left(egui::Align::Center),
                                    |ui| {
                                        if ui
                                            .add(egui::Button::new("完成").fill(button_fill))
                                            .clicked()
                                        {
                                            panel_actions.push(ReaderPanelAction::CloseMenu);
                                        }
                                    },
                                );
                            });
                            ui.separator();
                            ui.horizontal_wrapped(|ui| {
                                for page in ReaderSettingsPage::ALL {
                                    let selected = snapshot.settings_page == page;
                                    let fill = if selected {
                                        Color32::from_rgb(234, 217, 188)
                                    } else {
                                        button_fill
                                    };
                                    if ui
                                        .add(egui::Button::new(page.label()).fill(fill))
                                        .clicked()
                                    {
                                        panel_actions
                                            .push(ReaderPanelAction::SetSettingsPage(page));
                                    }
                                }
                            });
                            ui.separator();
                            match snapshot.settings_page {
                                ReaderSettingsPage::Appearance => {
                                    let mut appearance = snapshot.appearance_config.clone();
                                    if crate::ui::appearance_panel::show_appearance_panel(
                                        ui,
                                        &mut appearance_panel_state,
                                        &mut appearance,
                                    ) {
                                        panel_actions.push(ReaderPanelAction::ApplyAppearance(
                                            appearance,
                                        ));
                                    }
                                }
                                ReaderSettingsPage::Typography => {
                                    ui.horizontal(|ui| {
                                        ui.label(
                                            egui::RichText::new("字号")
                                                .strong()
                                                .color(Color32::from_rgb(43, 33, 24)),
                                        );
                                        if ui
                                            .add(egui::Button::new("A-").fill(button_fill))
                                            .clicked()
                                        {
                                            toolbar_actions.push(ReaderToolbarAction::FontDown);
                                        }
                                        ui.label(
                                            egui::RichText::new(format!("{:.0}", snapshot.font_size))
                                                .color(Color32::from_rgb(43, 33, 24)),
                                        );
                                        if ui
                                            .add(egui::Button::new("A+").fill(button_fill))
                                            .clicked()
                                        {
                                            toolbar_actions.push(ReaderToolbarAction::FontUp);
                                        }
                                        ui.label(
                                            egui::RichText::new(format!(
                                                "排版：{}",
                                                snapshot.mode_label
                                            ))
                                            .color(Color32::from_rgb(122, 82, 48)),
                                        );
                                    });
                                    ui.add_space(10.0);
                                    ui.label(
                                        egui::RichText::new("页面上下留白（行）")
                                            .strong()
                                            .color(Color32::from_rgb(43, 33, 24)),
                                    );
                                    ui.horizontal(|ui| {
                                        ui.label(
                                            egui::RichText::new(format!(
                                                "顶部 {}",
                                                snapshot.top_blank_lines
                                            ))
                                            .color(Color32::from_rgb(43, 33, 24)),
                                        );
                                        if ui
                                            .add_enabled(
                                                snapshot.top_blank_lines > 0,
                                                egui::Button::new("-").fill(button_fill),
                                            )
                                            .clicked()
                                        {
                                            toolbar_actions
                                                .push(ReaderToolbarAction::TopBlankDown);
                                        }
                                        if ui
                                            .add_enabled(
                                                snapshot.top_blank_lines < MAX_READER_BLANK_LINES,
                                                egui::Button::new("+").fill(button_fill),
                                            )
                                            .clicked()
                                        {
                                            toolbar_actions.push(ReaderToolbarAction::TopBlankUp);
                                        }
                                    });
                                    ui.horizontal(|ui| {
                                        ui.label(
                                            egui::RichText::new(format!(
                                                "底部 {}",
                                                snapshot.bottom_blank_lines
                                            ))
                                            .color(Color32::from_rgb(43, 33, 24)),
                                        );
                                        if ui
                                            .add_enabled(
                                                snapshot.bottom_blank_lines > 0,
                                                egui::Button::new("-").fill(button_fill),
                                            )
                                            .clicked()
                                        {
                                            toolbar_actions
                                                .push(ReaderToolbarAction::BottomBlankDown);
                                        }
                                        if ui
                                            .add_enabled(
                                                snapshot.bottom_blank_lines
                                                    < MAX_READER_BLANK_LINES,
                                                egui::Button::new("+").fill(button_fill),
                                            )
                                            .clicked()
                                        {
                                            toolbar_actions
                                                .push(ReaderToolbarAction::BottomBlankUp);
                                        }
                                    });
                                    ui.add_space(10.0);
                                    ui.label(
                                        egui::RichText::new(
                                            "滚轮缩放页面（以光标为中心），放大后拖动平移，快速双击恢复正常视图；点击中部 30% 区域打开菜单，点击页面边缘翻页；Esc 关闭菜单。",
                                        )
                                        .size(11.0)
                                        .color(Color32::from_rgb(122, 82, 48)),
                                    );
                                }
                                ReaderSettingsPage::Font => {
                                    ui.label(
                                        egui::RichText::new("阅读字体")
                                            .strong()
                                            .color(Color32::from_rgb(43, 33, 24)),
                                    );
                                    ui.add_space(4.0);
                                    let current_font_label = snapshot
                                        .font_family
                                        .as_deref()
                                        .map(|id| {
                                            snapshot
                                                .available_fonts
                                                .iter()
                                                .find(|choice| choice.id == id)
                                                .map(|choice| choice.label.clone())
                                                .unwrap_or_else(|| font_display_label(id))
                                        })
                                        .unwrap_or_else(|| BUNDLED_READER_FONT_LABEL.to_owned());
                                    ui.label(
                                        egui::RichText::new(format!(
                                            "当前字体：{current_font_label}"
                                        ))
                                        .small()
                                        .color(Color32::from_rgb(122, 82, 48)),
                                    );
                                    ui.add_space(4.0);
                                    let list_height = (settings_height - 190.0).max(180.0);
                                    egui::ScrollArea::vertical()
                                        .id_salt("conireader_reader_font_list")
                                        .max_height(list_height)
                                        .auto_shrink([false, false])
                                        .show(ui, |ui| {
                                            if ui
                                                .radio(
                                                    snapshot.font_family.is_none(),
                                                    BUNDLED_READER_FONT_LABEL,
                                                )
                                                .clicked()
                                            {
                                                panel_actions
                                                    .push(ReaderPanelAction::SelectFont(None));
                                            }
                                            for choice in &snapshot.available_fonts {
                                                let selected = snapshot
                                                    .font_family
                                                    .as_deref()
                                                    == Some(choice.id.as_str());
                                                if ui.radio(selected, &choice.label).clicked() {
                                                    panel_actions.push(
                                                        ReaderPanelAction::SelectFont(Some(
                                                            choice.id.clone(),
                                                        )),
                                                    );
                                                }
                                            }
                                        });
                                }
                                ReaderSettingsPage::ImportFont => {
                                    ui.label(
                                        egui::RichText::new("导入阅读字体")
                                            .strong()
                                            .color(Color32::from_rgb(43, 33, 24)),
                                    );
                                    ui.add_space(4.0);
                                    ui.label(
                                        egui::RichText::new(
                                            "从本地选择一个或多个字体文件，或直接导入整个文件夹（含子文件夹），导入后自动出现在“字体”页的列表中并切换为当前阅读字体。",
                                        )
                                        .small()
                                        .color(Color32::from_rgb(122, 82, 48)),
                                    );
                                    ui.add_space(8.0);
                                    if ui
                                        .add_sized(
                                            [panel_width, 34.0],
                                            egui::Button::new("选择字体文件并导入（可多选）")
                                                .fill(button_fill),
                                        )
                                        .clicked()
                                    {
                                        panel_actions.push(ReaderPanelAction::ImportFontFiles);
                                    }
                                    ui.add_space(6.0);
                                    if ui
                                        .add_sized(
                                            [panel_width, 34.0],
                                            egui::Button::new("选择字体文件夹并批量导入")
                                                .fill(button_fill),
                                        )
                                        .clicked()
                                    {
                                        panel_actions.push(ReaderPanelAction::ImportFontFolder);
                                    }
                                    ui.add_space(6.0);
                                    ui.label(
                                        egui::RichText::new("支持 .ttf / .otf / .ttc / .otc")
                                            .small()
                                            .color(Color32::from_rgb(122, 82, 48)),
                                    );
                                }
                                ReaderSettingsPage::Code => {
                                    ui.label(
                                        egui::RichText::new("代码显示")
                                            .strong()
                                            .color(Color32::from_rgb(43, 33, 24)),
                                    );
                                    ui.add_space(4.0);
                                    let wrap_label = if snapshot.code_block_wrap {
                                        "代码块：折行"
                                    } else {
                                        "代码块：横向滚动"
                                    };
                                    if ui
                                        .add_sized(
                                            [panel_width, 32.0],
                                            egui::Button::new(wrap_label).fill(button_fill),
                                        )
                                        .clicked()
                                    {
                                        toolbar_actions
                                            .push(ReaderToolbarAction::ToggleCodeWrap);
                                    }
                                    let numbers_label = if snapshot.show_code_line_numbers {
                                        "显示代码行号：开"
                                    } else {
                                        "显示代码行号：关"
                                    };
                                    if ui
                                        .add_sized(
                                            [panel_width, 32.0],
                                            egui::Button::new(numbers_label).fill(button_fill),
                                        )
                                        .clicked()
                                    {
                                        toolbar_actions
                                            .push(ReaderToolbarAction::ToggleCodeLineNumbers);
                                    }
                                }
                            }
                        }
                    });
                });
            self.ui_regions
                .push(region_from_egui(panel_response.response.rect));
        }

        // Floating selection toolbar anchored above the selected range.
        let mut selection_actions: Vec<SelectionToolbarAction> = Vec::new();
        if let Some(request) = snapshot.selection_request.as_ref() {
            if request.menu_visible {
                let anchor = request.menu_anchor.unwrap_or([viewport[0] * 0.5, 160.0]);
                let estimated_width = 430.0_f32;
                let x = (anchor[0] - estimated_width * 0.5)
                    .clamp(8.0, (viewport[0] - estimated_width - 8.0).max(8.0));
                let y = (anchor[1] - 54.0).clamp(64.0, (viewport[1] - 56.0).max(64.0));
                let response = egui::Area::new(Id::new("conilibrary_reader_selection_toolbar"))
                    .fixed_pos(Pos2::new(x, y))
                    .order(egui::Order::Foreground)
                    .show(ctx, |ui| {
                        let frame = egui::Frame::window(&ctx.style())
                            .fill(Color32::from_rgba_unmultiplied(251, 243, 228, 245))
                            .stroke(Stroke::new(
                                1.0_f32,
                                Color32::from_rgba_unmultiplied(160, 120, 80, 120),
                            ))
                            .inner_margin(egui::Margin::symmetric(8, 6))
                            .corner_radius(10.0);
                        frame.show(ui, |ui| {
                            ui.horizontal(|ui| {
                                if ui
                                    .add(egui::Button::new("复制").fill(button_fill))
                                    .clicked()
                                {
                                    selection_actions.push(SelectionToolbarAction::Copy(
                                        request.selected_text.clone(),
                                    ));
                                }
                                if ui
                                    .add(egui::Button::new("荧光划线").fill(button_fill))
                                    .clicked()
                                {
                                    selection_actions.push(SelectionToolbarAction::Highlight);
                                }
                                if ui
                                    .add(egui::Button::new("波浪线").fill(button_fill))
                                    .clicked()
                                {
                                    selection_actions.push(SelectionToolbarAction::Underline);
                                }
                                if ui
                                    .add(egui::Button::new("写想法").fill(button_fill))
                                    .clicked()
                                {
                                    selection_actions.push(SelectionToolbarAction::WriteNote);
                                }
                                if ui
                                    .add(egui::Button::new("书签 Ctrl+B").fill(button_fill))
                                    .clicked()
                                {
                                    selection_actions.push(SelectionToolbarAction::ToggleBookmark);
                                }
                            });
                        });
                    });
                self.ui_regions
                    .push(region_from_egui(response.response.rect));
            }
        }

        // "写想法" note editor window.
        self.draw_note_editor(ctx, database, device_id);

        // Apply selection actions collected this frame.
        for action in selection_actions {
            let now_ms = crate::ui::unix_time_ms();
            match action {
                SelectionToolbarAction::Copy(text) => {
                    ctx.copy_text(text);
                    self.dismiss_selection();
                    self.set_status_error("已复制选中文本");
                }
                SelectionToolbarAction::Highlight => {
                    if let Err(error) = self.apply_selection_annotation(
                        NOTE_STYLE_HIGHLIGHT,
                        "",
                        database,
                        device_id,
                        now_ms,
                    ) {
                        self.set_status_error(format!("保存荧光划线失败：{error}"));
                    }
                }
                SelectionToolbarAction::Underline => {
                    if let Err(error) = self.apply_selection_annotation(
                        NOTE_STYLE_UNDERLINE,
                        "",
                        database,
                        device_id,
                        now_ms,
                    ) {
                        self.set_status_error(format!("保存波浪线失败：{error}"));
                    }
                }
                SelectionToolbarAction::WriteNote => self.open_note_editor(),
                SelectionToolbarAction::ToggleBookmark => {
                    if let Err(error) = self.toggle_bookmark(database, device_id, now_ms) {
                        self.set_status_error(format!("切换书签失败：{error}"));
                    }
                }
            }
        }

        // Apply top toolbar actions.
        for action in toolbar_actions {
            let now_ms = crate::ui::unix_time_ms();
            match action {
                ReaderToolbarAction::PrevPage => {
                    self.prev_page();
                }
                ReaderToolbarAction::NextPage => {
                    self.next_page();
                }
                ReaderToolbarAction::FontDown => self.adjust_font_size(-2.0),
                ReaderToolbarAction::FontUp => self.adjust_font_size(2.0),
                ReaderToolbarAction::ToggleCodeWrap => self.toggle_code_block_wrap(),
                ReaderToolbarAction::ToggleCodeLineNumbers => self.toggle_code_line_numbers(),
                ReaderToolbarAction::TopBlankDown => {
                    let (top, bottom) = self.current_blank_lines();
                    self.set_blank_lines(top.saturating_sub(1), bottom);
                }
                ReaderToolbarAction::TopBlankUp => {
                    let (top, bottom) = self.current_blank_lines();
                    self.set_blank_lines(top + 1, bottom);
                }
                ReaderToolbarAction::BottomBlankDown => {
                    let (top, bottom) = self.current_blank_lines();
                    self.set_blank_lines(top, bottom.saturating_sub(1));
                }
                ReaderToolbarAction::BottomBlankUp => {
                    let (top, bottom) = self.current_blank_lines();
                    self.set_blank_lines(top, bottom + 1);
                }
                ReaderToolbarAction::ToggleBookmark => {
                    if let Err(error) = self.toggle_bookmark(database, device_id, now_ms) {
                        self.set_status_error(format!("切换书签失败：{error}"));
                    }
                }
                ReaderToolbarAction::Exit => self.exit_requested = true,
            }
        }

        // Apply TOC/settings panel actions collected this frame.
        for action in panel_actions {
            match action {
                ReaderPanelAction::OpenSettings => {
                    if self.session.is_some() {
                        self.ensure_available_fonts();
                        self.appearance_config =
                            vplib_common::db::settings::load_reader_appearance(
                                database.connection(),
                            )
                            .unwrap_or_default();
                        if let Some(session) = self.session.as_mut() {
                            session.theme =
                                ReaderTheme::from_appearance(&self.appearance_config);
                        }
                        self.menu_visible = true;
                        self.settings_visible = true;
                        self.settings_page = ReaderSettingsPage::Typography;
                        ctx.request_repaint();
                    }
                }
                ReaderPanelAction::ApplyAppearance(config) => {
                    let mut updated = config;
                    updated.normalize();
                    updated.updated_at_ms = crate::ui::unix_time_ms().max(updated.updated_at_ms);
                    if let Err(error) = vplib_common::db::settings::save_reader_appearance(
                        database.connection(),
                        &updated,
                    ) {
                        eprintln!("ConiReader: failed to save appearance: {error}");
                    }
                    self.appearance_config = updated.clone();
                    if let Some(session) = self.session.as_mut() {
                        session.theme = ReaderTheme::from_appearance(&updated);
                    }
                    self.appearance_panel_state = appearance_panel_state.clone();
                    ctx.request_repaint();
                }
                ReaderPanelAction::CloseSettings => self.settings_visible = false,
                ReaderPanelAction::SetSettingsPage(page) => {
                    self.settings_page = page;
                }
                ReaderPanelAction::CloseMenu => {
                    self.dismiss_reader_menu();
                }
                ReaderPanelAction::JumpToChapter(chapter_index) => {
                    self.jump_to_chapter(chapter_index);
                }
                ReaderPanelAction::SelectFont(family) => {
                    self.set_font_family(family.as_deref());
                    self.settings_visible = true;
                }
                ReaderPanelAction::ImportFontFiles => {
                    self.import_font_files_from_dialog();
                    self.settings_visible = true;
                }
                ReaderPanelAction::ImportFontFolder => {
                    self.import_font_folder_from_dialog();
                    self.settings_visible = true;
                }
            }
        }

        self.appearance_panel_state = appearance_panel_state;

        // Status notice toast.
        if let Some(status) = self
            .session
            .as_ref()
            .and_then(|session| session.notice.clone())
            .or_else(|| self.status.clone())
        {
            egui::Area::new(Id::new("conilibrary_reader_notice"))
                .anchor(Align2::CENTER_BOTTOM, [0.0, -18.0])
                .order(egui::Order::Foreground)
                .show(ctx, |ui| {
                    egui::Frame::window(&ctx.style())
                        .fill(Color32::from_rgba_unmultiplied(251, 243, 228, 240))
                        .stroke(Stroke::new(
                            1.0_f32,
                            Color32::from_rgba_unmultiplied(160, 120, 80, 120),
                        ))
                        .inner_margin(egui::Margin::symmetric(14, 7))
                        .corner_radius(8.0)
                        .show(ui, |ui| {
                            ui.label(status);
                        });
                });
        }
    }

    fn draw_note_editor(&mut self, ctx: &Context, database: &mut Database, device_id: &str) {
        let mut save = false;
        let mut cancel = false;
        let mut window_rect: Option<egui::Rect> = None;
        if let Some(session) = self.session.as_mut() {
            if let Some(editor) = session.editing_note.as_mut() {
                let preview: String = editor.selection.selected_text.chars().take(90).collect();
                let mut open = true;
                let response = egui::Window::new("写想法")
                    .collapsible(false)
                    .resizable(false)
                    .anchor(Align2::CENTER_CENTER, [0.0, 0.0])
                    .open(&mut open)
                    .show(ctx, |ui| {
                        ui.label(
                            egui::RichText::new(format!("选中文本：{preview}"))
                                .color(Color32::from_rgb(122, 82, 48)),
                        );
                        ui.add_space(6.0);
                        ui.add(
                            egui::TextEdit::multiline(&mut editor.draft)
                                .desired_rows(4)
                                .desired_width(340.0)
                                .hint_text("输入批注内容"),
                        );
                        ui.add_space(8.0);
                        ui.horizontal(|ui| {
                            if ui
                                .add(
                                    egui::Button::new("保存")
                                        .fill(Color32::from_rgb(239, 226, 204)),
                                )
                                .clicked()
                            {
                                save = true;
                            }
                            if ui
                                .add(
                                    egui::Button::new("取消")
                                        .fill(Color32::from_rgb(239, 226, 204)),
                                )
                                .clicked()
                            {
                                cancel = true;
                            }
                        });
                    });
                if let Some(response) = response {
                    window_rect = Some(response.response.rect);
                }
                if !open {
                    cancel = true;
                }
            }
        }
        if let Some(rect) = window_rect {
            self.ui_regions.push(region_from_egui(rect));
        }
        if save {
            let now_ms = crate::ui::unix_time_ms();
            if let Err(error) = self.commit_note_editor(database, device_id, now_ms) {
                self.set_status_error(format!("保存想法失败：{error}"));
            }
        } else if cancel {
            self.cancel_note_editor();
        }
    }
}

/// Decodes a PNG/JPEG/GIF/WebP image from EPUB bytes into an egui texture.
fn decode_epub_image_texture(
    ctx: &Context,
    key: &str,
    encoded: &[u8],
) -> Option<egui::TextureHandle> {
    let decoded = image::load_from_memory(encoded).ok()?.to_rgba8();
    let (width, height) = decoded.dimensions();
    if width == 0 || height == 0 {
        return None;
    }
    let color_image = egui::ColorImage::from_rgba_unmultiplied(
        [width as usize, height as usize],
        decoded.as_raw(),
    );
    Some(ctx.load_texture(
        format!("conilibrary-reader-image:{key}"),
        color_image,
        egui::TextureOptions::LINEAR,
    ))
}

struct PaperTextureOverlay {
    texture: egui::TextureHandle,
    scale: f32,
}

fn paint_page_plan(
    painter: &egui::Painter,
    plan: &PageRenderPlan,
    image_textures: &std::collections::HashMap<String, egui::TextureHandle>,
    chapter_index: usize,
    paper_overlay: Option<&PaperTextureOverlay>,
) {
    let page_rect = egui::Rect::from_min_size(
        Pos2::ZERO,
        Vec2::new(plan.size[0].max(1.0), plan.size[1].max(1.0)),
    );
    painter.rect_filled(page_rect, 0.0, egui_color(plan.background));
    if let Some(overlay) = paper_overlay {
        let texture_size = overlay.texture.size();
        let tile = (texture_size[0] as f32 * overlay.scale).max(32.0);
        if tile > 0.0 {
            let uv = egui::Rect::from_min_size(
                Pos2::ZERO,
                Vec2::new(page_rect.width() / tile, page_rect.height() / tile),
            );
            painter.image(overlay.texture.id(), page_rect, uv, Color32::WHITE);
        }
    }

    for strip in &plan.gutter_shadow_rects {
        painter.rect_filled(rect_from_reader(&strip.rect), 0.0, egui_color(strip.color));
    }
    for quad in &plan.decoration_quads {
        let rect = rect_from_reader(&quad.rect);
        let radius = quad
            .corner_radius
            .max(quad.corner_radius_bottom)
            .clamp(0.0, 255.0) as u8;
        painter.rect_filled(
            rect,
            egui::CornerRadius::same(radius),
            egui_color(quad.bg_color),
        );
        if quad.border_width > 0.0 && quad.border_color.a > 0 {
            painter.rect_stroke(
                rect,
                egui::CornerRadius::same(radius),
                Stroke::new(quad.border_width, egui_color(quad.border_color)),
                egui::StrokeKind::Inside,
            );
        }
    }
    for rect in &plan.highlight_rects {
        painter.rect_filled(rect_from_reader(&rect.rect), 2.0, egui_color(rect.color));
    }
    for rect in &plan.image_placeholder_rects {
        painter.rect_filled(rect_from_reader(&rect.rect), 0.0, egui_color(rect.color));
    }
    for placement in &plan.image_rects {
        let key = image_texture_key(chapter_index, &placement.src);
        if let Some(texture) = image_textures.get(&key) {
            painter.image(
                texture.id(),
                rect_from_reader(&placement.rect),
                egui::Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
                Color32::WHITE,
            );
        }
    }
    for rect in &plan.divider_rects {
        painter.rect_filled(rect_from_reader(&rect.rect), 0.0, egui_color(rect.color));
    }
    if let Some(bar) = &plan.header_bar {
        painter.rect_filled(rect_from_reader(&bar.rect), 0.0, egui_color(bar.color));
    }
    if let Some(bar) = &plan.footer_bar {
        painter.rect_filled(rect_from_reader(&bar.rect), 0.0, egui_color(bar.color));
    }
    if let Some(track) = &plan.progress_track {
        painter.rect_filled(rect_from_reader(&track.rect), 0.0, egui_color(track.color));
    }
    if let Some(fill) = &plan.progress_fill {
        painter.rect_filled(rect_from_reader(&fill.rect), 0.0, egui_color(fill.color));
    }

    for stroke in &plan.underline_strokes {
        let color = egui_color(stroke.color);
        for segment in expand_wavy_stroke(stroke) {
            painter.line_segment(
                [
                    Pos2::new(segment.start[0], segment.start[1]),
                    Pos2::new(segment.end[0], segment.end[1]),
                ],
                Stroke::new(segment.thickness.max(0.5), color),
            );
        }
    }

    for line in &plan.text_lines {
        let text = line.text();
        if text.is_empty() {
            continue;
        }
        let color = line
            .spans
            .first()
            .map(|span| egui_color(span.color))
            .unwrap_or(Color32::from_rgb(40, 32, 24));
        let monospace = line.role == TextRole::CodeLineNumber
            || line.spans.iter().any(|span| span.code);
        let family = if monospace {
            FontFamily::Monospace
        } else {
            FontFamily::Name(READER_PAGE_FONT_FAMILY.into())
        };
        if line.role == TextRole::CodeLineNumber {
            // Right-align line numbers against the gutter edge (`max_width`
            // carries the measured label width; `x + max_width` is its right
            // edge). They are metadata-only, never selection glyphs.
            let right_x = line.x + line.max_width.unwrap_or(0.0);
            painter.text(
                Pos2::new(right_x, line.y),
                Align2::RIGHT_TOP,
                text,
                FontId::new(line.font_size.max(1.0), family),
                color,
            );
        } else {
            let align = match line.align {
                TextAlign::Center => Align2::CENTER_TOP,
                TextAlign::Right => Align2::RIGHT_TOP,
                TextAlign::Left | TextAlign::Justify => Align2::LEFT_TOP,
            };
            painter.text(
                Pos2::new(line.x, line.y),
                align,
                text,
                FontId::new(line.font_size.max(1.0), family),
                color,
            );
        }
    }
}

fn paint_selection_overlay(painter: &egui::Painter, selection: &SelectionOverlay) {
    let selection_fill = Color32::from_rgba_unmultiplied(46, 125, 50, 96);
    for rect in &selection.highlight_rects {
        painter.rect_filled(rect_from_reader(rect), 3.0, selection_fill);
    }
    let handle_color = Color32::from_rgb(46, 125, 50);
    if let Some([start, end]) = selection.handles.as_ref() {
        for handle in [start, end] {
            let anchor = Pos2::new(handle.anchor[0], handle.anchor[1]);
            let center = Pos2::new(handle.center[0], handle.center[1]);
            painter.line_segment(
                [anchor, center],
                Stroke::new((handle.radius * 0.55).max(2.0), handle_color),
            );
            painter.circle_filled(center, handle.radius, handle_color);
            painter.circle_stroke(
                center,
                handle.radius,
                Stroke::new(1.5_f32, Color32::from_rgb(245, 240, 228)),
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::BookEntity;
    use crate::importer::EbookFormat;
    use crate::ui::{persist_reading_progress, unix_time_ms};
    use std::fs;
    use tempfile::TempDir;
    use vplib_reader::{LayoutBlockBox, LayoutLine, TextLinePlan};

    fn sample_reader_text() -> String {
        let paragraph = "城市在清晨的雾气里慢慢醒来，图书馆的钟声穿过长廊，落在每一排书脊上。读者推门而入，翻开一本旧书，纸页间夹着昨天的批注与书签。";
        let mut text = String::new();
        let titles = ["第一章 起点", "第二章 转折", "第三章 归途"];
        for title in titles {
            text.push_str(title);
            text.push('\n');
            for _ in 0..18 {
                text.push_str(paragraph);
                text.push('\n');
            }
        }
        text
    }

    fn test_book(book_id: i64, content_hash: &str, status: &str, pinned: bool, updated_at: i64) -> BookEntity {
        BookEntity {
            book_id,
            title: format!("测试之书{book_id}"),
            author: "测试作者".to_owned(),
            category_id: 1,
            zone: "A".to_owned(),
            category_color_hex: "#D97706".to_owned(),
            spine_width_mm: 30,
            spine_height_mm: 210,
            progress: 0.0,
            chapter_index: 0,
            char_offset: 0,
            status: status.to_owned(),
            is_pinned: pinned,
            content_hash: content_hash.to_owned(),
            source_device: "test-device".to_owned(),
            imported_at: 100,
            updated_at,
            sync_version: 1,
            ..BookEntity::default()
        }
    }

    fn build_code_epub_with_code(code: &str) -> Vec<u8> {
        use std::io::{Cursor, Write};

        fn write_zip_file<W: Write + std::io::Seek>(
            zip: &mut zip::ZipWriter<W>,
            name: &str,
            data: &[u8],
        ) {
            let options = zip::write::SimpleFileOptions::default()
                .compression_method(zip::CompressionMethod::Deflated);
            zip.start_file(name, options).unwrap();
            zip.write_all(data).unwrap();
        }

        let container = r#"<?xml version="1.0" encoding="UTF-8"?>
<container version="1.0" xmlns="urn:oasis:names:tc:opendocument:xmlns:container">
  <rootfiles>
    <rootfile full-path="OEBPS/content.opf" media-type="application/oebps-package+xml"/>
  </rootfiles>
</container>"#;
        let opf = r#"<?xml version="1.0" encoding="UTF-8"?>
<package xmlns="http://www.idpf.org/2007/opf" version="3.0" unique-identifier="book-id">
  <metadata xmlns:dc="http://purl.org/dc/elements/1.1/">
    <dc:title>代码测试</dc:title>
    <dc:language>zh-CN</dc:language>
  </metadata>
  <manifest>
    <item id="chap1" href="chapter1.xhtml" media-type="application/xhtml+xml"/>
  </manifest>
  <spine>
    <itemref idref="chap1"/>
  </spine>
</package>"#;
        let escaped = code
            .replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('>', "&gt;");
        let chapter = format!(
            r#"<?xml version="1.0" encoding="UTF-8"?>
<html xmlns="http://www.w3.org/1999/xhtml">
<head><title>第一章</title></head>
<body>
  <h1>第一章 代码</h1>
  <p>下面的示例演示代码块折行与行号显示。</p>
  <pre><code class="language-rust">{escaped}</code></pre>
  <p>代码块后面的段落。</p>
</body>
</html>"#
        );
        let mut cursor = Cursor::new(Vec::new());
        {
            let mut zip = zip::ZipWriter::new(&mut cursor);
            write_zip_file(&mut zip, "mimetype", b"application/epub+zip");
            write_zip_file(&mut zip, "META-INF/container.xml", container.as_bytes());
            write_zip_file(&mut zip, "OEBPS/content.opf", opf.as_bytes());
            write_zip_file(&mut zip, "OEBPS/chapter1.xhtml", chapter.as_bytes());
            zip.finish().unwrap();
        }
        cursor.into_inner()
    }

    struct CodeReaderFixture {
        _dir: TempDir,
        database: Database,
        books_dir: PathBuf,
        store: ReaderSettingsStore,
        hud: ReaderHud,
    }

    fn setup_code_reader(
        code: &str,
        initial: Option<ReaderSettings>,
        viewport: [f32; 2],
    ) -> CodeReaderFixture {
        let dir = tempfile::tempdir().unwrap();
        let books_dir = dir.path().join("books");
        fs::create_dir_all(&books_dir).unwrap();
        let store = ReaderSettingsStore::new(dir.path().join("reader_settings.json"));
        if let Some(settings) = initial {
            store.save(&settings).unwrap();
        }
        let mut database = Database::open(dir.path().join("reader-settings-test.db")).unwrap();
        let epub = build_code_epub_with_code(code);
        let content_hash = blake3::hash(&epub).to_hex().to_string();
        let path = managed_book_path(&books_dir, &content_hash, EbookFormat::Epub);
        fs::write(&path, &epub).unwrap();
        let book = test_book(1, &content_hash, "READING", false, 100);
        database.upsert_book(&book, "test-device", 100).unwrap();
        let mut hud = ReaderHud::new()
            .with_settings_store(store.clone())
            .with_reader_cache_dir(dir.path().join("cache").join("reader"));
        hud.resize(viewport[0], viewport[1]);
        hud.open_book(1, &books_dir, &database).unwrap();
        CodeReaderFixture {
            _dir: dir,
            database,
            books_dir,
            store,
            hud,
        }
    }

    fn code_lines_in_boxes(page: &PageLayout) -> Vec<&LayoutLine> {
        page.lines
            .iter()
            .filter(|line| {
                let center_y = line.y + line.height * 0.5;
                page.block_boxes.iter().any(|block| {
                    block.code_text.is_some()
                        && center_y >= block.y
                        && center_y <= block.y + block.height
                })
            })
            .collect()
    }

    fn code_page_from_hud(hud: &ReaderHud) -> (SpreadSide, PageLayout, LayoutBlockBox) {
        let visible = hud.visible_page_layouts();
        let (side, page) = visible
            .iter()
            .find(|(_, page)| page.block_boxes.iter().any(|block| block.code_text.is_some()))
            .map(|(side, page)| (*side, page.clone()))
            .expect("page with code block");
        let code_box = page
            .block_boxes
            .iter()
            .find(|block| block.code_text.is_some())
            .cloned()
            .unwrap();
        (side, page, code_box)
    }

    struct ReaderFixture {
        _dir: TempDir,
        database: Database,
        hud: ReaderHud,
    }

    fn setup_reader(viewport: [f32; 2]) -> ReaderFixture {
        let dir = tempfile::tempdir().unwrap();
        let books_dir = dir.path().join("books");
        fs::create_dir_all(&books_dir).unwrap();
        let mut database = Database::open(dir.path().join("reader-test.db")).unwrap();
        let content = sample_reader_text();
        let content_hash = blake3::hash(content.as_bytes()).to_hex().to_string();
        let path = managed_book_path(&books_dir, &content_hash, EbookFormat::Txt);
        fs::write(&path, content.as_bytes()).unwrap();
        let book = test_book(1, &content_hash, "UNREAD", false, 100);
        database.upsert_book(&book, "test-device", 100).unwrap();
        let mut hud = ReaderHud::new()
            .with_reader_cache_dir(dir.path().join("cache").join("reader"));
        hud.resize(viewport[0], viewport[1]);
        hud.open_book(1, &books_dir, &database).unwrap();
        ReaderFixture {
            _dir: dir,
            database,
            hud,
        }
    }

    fn first_line_offsets(page: &PageLayout) -> (u64, u64, u64, u64) {
        for line in &page.lines {
            if line.glyphs.len() >= 22 {
                let glyphs = &line.glyphs;
                let a_start = glyphs[1].char_offset;
                let a_end = glyphs[7].char_offset + 1;
                let b_start = glyphs[11].char_offset;
                let b_end = glyphs[19].char_offset + 1;
                return (a_start, a_end, b_start, b_end);
            }
        }
        panic!("expected a text line with at least 22 glyphs");
    }

    fn select_and_apply(
        hud: &mut ReaderHud,
        database: &mut Database,
        side: SpreadSide,
        range: SelectionRange,
        style: &str,
        text: &str,
        now_ms: i64,
    ) -> NoteEntity {
        assert!(hud.select_range(side, range), "range must be selectable");
        hud.apply_selection_annotation(style, text, database, "test-device", now_ms)
            .unwrap()
            .expect("annotation saved")
    }

    fn expected_highlight_rects(
        page: &PageLayout,
        page_size: [f32; 2],
        start: u64,
        end: u64,
    ) -> Vec<Rect> {
        let index = GlyphHitBoxIndex::from_page_layout(page, page_size);
        let mut rects = index.selection_rects(SelectionRange::new(start, end));
        rects.sort_by(|a, b| {
            a.y.partial_cmp(&b.y)
                .unwrap_or(std::cmp::Ordering::Equal)
                .then_with(|| a.x.partial_cmp(&b.x).unwrap_or(std::cmp::Ordering::Equal))
        });
        rects
    }

    fn expected_stroke_runs(
        page: &PageLayout,
        page_size: [f32; 2],
        start: u64,
        end: u64,
    ) -> Vec<Rect> {
        let _ = page_size;
        let [padding_x, padding_y] = page.content_origin;
        let mut runs = Vec::new();
        for line in &page.lines {
            let mut current: Option<(f32, f32)> = None;
            for glyph in &line.glyphs {
                let inside = glyph.char_offset >= start && glyph.char_offset < end;
                if inside {
                    let gx = padding_x + line.x + glyph.x;
                    let gw = glyph.width.max(0.5);
                    match current.as_mut() {
                        Some((_, run_end)) => {
                            if gx + gw > *run_end {
                                *run_end = gx + gw;
                            }
                        }
                        None => current = Some((gx, gx + gw)),
                    }
                } else if let Some((x0, x1)) = current.take() {
                    runs.push(Rect::new(x0, padding_y + line.y, x1 - x0, line.height));
                }
            }
            if let Some((x0, x1)) = current.take() {
                runs.push(Rect::new(x0, padding_y + line.y, x1 - x0, line.height));
            }
        }
        runs
    }

    fn assert_aligned(
        hud: &ReaderHud,
        page: &PageLayout,
        side: SpreadSide,
        a_range: SelectionRange,
        b_range: SelectionRange,
    ) {
        let plan = hud.current_plan().expect("plan must exist");
        let page_size = hud.page_size();
        let dx = if hud.mode().is_some_and(|mode| mode.is_dual()) {
            hud.spread_viewport()
                .side_rect(side)
                .map(|rect| rect.x)
                .unwrap_or(0.0)
        } else {
            0.0
        };
        let expected_highlights = expected_highlight_rects(page, page_size, a_range.start_offset, a_range.end_offset);
        let highlight_rects: Vec<Rect> = plan
            .highlight_rects
            .iter()
            .map(|item| item.rect)
            .filter(|rect| rect.x >= dx - 0.5 && rect.x <= dx + page_size[0] + 0.5)
            .collect();
        assert_eq!(
            highlight_rects.len(),
            expected_highlights.len(),
            "highlight geometry must stay on the annotated glyph runs"
        );
        let mut actual_sorted = highlight_rects;
        actual_sorted.sort_by(|a, b| {
            a.y.partial_cmp(&b.y)
                .unwrap_or(std::cmp::Ordering::Equal)
                .then_with(|| a.x.partial_cmp(&b.x).unwrap_or(std::cmp::Ordering::Equal))
        });
        for (actual, expected) in actual_sorted.iter().zip(expected_highlights.iter()) {
            assert!((actual.x - (expected.x + dx)).abs() < 1.0, "x mismatch: {actual:?} vs {expected:?}");
            assert!(
                (actual.width - expected.width).abs() < 1.0,
                "width mismatch: {actual:?} vs {expected:?}"
            );
            assert!(actual.y >= expected.y - 0.25 && actual.bottom() <= expected.bottom() + 0.25);
            assert!(actual.y >= 0.0 && actual.bottom() <= page_size[1] + 0.5);
        }

        let expected_runs = expected_stroke_runs(page, page_size, b_range.start_offset, b_range.end_offset);
        let strokes: Vec<&vplib_reader::WavyStroke> = plan
            .underline_strokes
            .iter()
            .filter(|stroke| stroke.x0 >= dx - 0.5 && stroke.x1 <= dx + page_size[0] + 0.5)
            .collect();
        assert_eq!(strokes.len(), expected_runs.len(), "wavy underline must cover each line run");
        for run in &expected_runs {
            let found = strokes.iter().any(|stroke| {
                (stroke.x0 - (run.x + dx)).abs() < 1.0
                    && (stroke.x1 - (run.right() + dx)).abs() < 1.5
                    && stroke.y >= run.y
                    && stroke.y <= run.bottom() + 0.5
            });
            assert!(found, "missing wavy stroke aligned to run {run:?} in {strokes:?}");
        }
    }

    #[test]
    fn selection_annotations_match_android_styles_and_write_sync_log() {
        let mut fixture = setup_reader([1360.0, 910.0]);
        assert_eq!(fixture.hud.mode(), Some(PageSpreadMode::Dual));
        let visible = fixture.hud.visible_page_layouts();
        assert!(!visible.is_empty());
        let page = visible[0].1.clone();
        let (a_start, a_end, b_start, b_end) = first_line_offsets(&page);
        let chapter = page.chapter_index;

        let highlight = select_and_apply(
            &mut fixture.hud,
            &mut fixture.database,
            SpreadSide::Left,
            SelectionRange::new(a_start, a_end),
            NOTE_STYLE_HIGHLIGHT,
            "",
            200,
        );
        assert_eq!(highlight.style_type, "HIGHLIGHT");
        assert_eq!(highlight.chapter_index, chapter as i32);
        assert_eq!(highlight.start_char_offset, a_start as i32);
        assert_eq!(highlight.end_char_offset, a_end as i32);
        assert!(!highlight.selected_text.is_empty());
        assert_eq!(highlight.note_text, "");

        let underline = select_and_apply(
            &mut fixture.hud,
            &mut fixture.database,
            SpreadSide::Left,
            SelectionRange::new(b_start, b_end),
            NOTE_STYLE_UNDERLINE,
            "",
            210,
        );
        assert_eq!(underline.style_type, "UNDERLINE");
        assert_eq!(underline.start_char_offset, b_start as i32);

        assert!(fixture.hud.select_range(
            SpreadSide::Left,
            SelectionRange::new(a_start + 1, a_start + 5)
        ));
        fixture.hud.open_note_editor();
        assert!(fixture.hud.is_editing_note());
        fixture
            .hud
            .session
            .as_mut()
            .unwrap()
            .editing_note
            .as_mut()
            .unwrap()
            .draft = "这是一条想法批注".to_owned();
        let note = fixture
            .hud
            .commit_note_editor(&mut fixture.database, "test-device", 220)
            .unwrap()
            .unwrap();
        assert_eq!(note.style_type, "NOTE");
        assert_eq!(note.note_text, "这是一条想法批注");
        assert!(!fixture.hud.is_editing_note());

        let notes = fixture.database.load_notes().unwrap();
        assert_eq!(notes.len(), 3);
        assert!(notes.iter().any(|item| item.style_type == "HIGHLIGHT"));
        assert!(notes.iter().any(|item| item.style_type == "UNDERLINE"));
        assert!(notes.iter().any(|item| item.style_type == "NOTE"));

        let log = fixture.database.load_sync_log().unwrap();
        let note_logs: Vec<_> = log
            .iter()
            .filter(|entry| entry.entity_type == "note")
            .collect();
        assert_eq!(note_logs.len(), 3);
        assert!(note_logs
            .iter()
            .all(|entry| entry.operation == "UPSERT" && entry.device_id == "test-device"));
        assert!(note_logs
            .iter()
            .any(|entry| entry.entity_id == highlight.note_id));
        assert!(note_logs
            .iter()
            .any(|entry| entry.entity_id == underline.note_id));
        assert!(note_logs.iter().any(|entry| entry.entity_id == note.note_id));

        // Updating the same anchor reuses the note_id instead of duplicating it.
        let updated = select_and_apply(
            &mut fixture.hud,
            &mut fixture.database,
            SpreadSide::Left,
            SelectionRange::new(a_start, a_end),
            NOTE_STYLE_HIGHLIGHT,
            "更新",
            230,
        );
        assert_eq!(updated.note_id, highlight.note_id);
        assert_eq!(updated.created_at, highlight.created_at);
        assert_eq!(updated.sync_version, highlight.sync_version + 1);
        assert_eq!(fixture.database.load_notes().unwrap().len(), 3);
    }

    #[test]
    fn reading_pages_omit_header_and_center_footer_without_background_bar() {
        let fixture = setup_reader([1360.0, 910.0]);
        let plan = fixture.hud.current_plan().expect("dual-page plan");
        assert!(plan.header_bar.is_none());
        assert!(plan.footer_bar.is_none());
        assert!(plan
            .text_lines
            .iter()
            .all(|line| line.role != TextRole::Header));
        let footers: Vec<_> = plan
            .text_lines
            .iter()
            .filter(|line| line.role == TextRole::Footer)
            .collect();
        assert_eq!(footers.len(), 2, "one centered footer per visible page");
        assert!(footers.iter().any(|line| (line.x - 340.0).abs() < 0.01));
        assert!(footers.iter().any(|line| (line.x - 1020.0).abs() < 0.01));
        assert!(footers.iter().all(|line| line.align == TextAlign::Center));
        assert!(footers
            .iter()
            .all(|line| line.y <= 910.0 - 32.0 + 0.01 && line.y + line.line_height < 910.0 - 8.0));
    }

    #[test]
    fn bookmark_toggle_persists_and_tombstones_with_sync_log() {
        let mut fixture = setup_reader([1360.0, 910.0]);
        let added = fixture
            .hud
            .toggle_bookmark(&mut fixture.database, "test-device", 300)
            .unwrap();
        assert!(added);
        assert!(fixture.hud.is_current_bookmarked());
        let bookmarks = fixture.database.load_bookmarks().unwrap();
        assert_eq!(bookmarks.len(), 1);
        assert!(!bookmarks[0].excerpt.is_empty());

        let removed = fixture
            .hud
            .toggle_bookmark(&mut fixture.database, "test-device", 310)
            .unwrap();
        assert!(!removed);
        assert!(!fixture.hud.is_current_bookmarked());
        assert!(fixture.database.load_bookmarks().unwrap().is_empty());

        let log = fixture.database.load_sync_log().unwrap();
        let bookmark_logs: Vec<_> = log
            .iter()
            .filter(|entry| entry.entity_type == "bookmark")
            .collect();
        assert_eq!(bookmark_logs.len(), 2);
        assert_eq!(bookmark_logs[0].operation, "UPSERT");
        assert_eq!(bookmark_logs[1].operation, "TOMBSTONE");
    }

    #[test]
    fn dual_reflow_keeps_even_left_page_and_locked_anchor() {
        let mut fixture = setup_reader([1360.0, 910.0]);
        assert_eq!(fixture.hud.mode(), Some(PageSpreadMode::Dual));

        let chapter = fixture.hud.current_chapter_index().unwrap();
        let pages = fixture
            .hud
            .session
            .as_ref()
            .unwrap()
            .paginator
            .wait_for_chapter(chapter)
            .expect("chapter paginated");
        assert!(pages.len() >= 2, "fixture must produce multiple pages");
        // Anchor on an odd page; dual mode must expose the spread whose left
        // leaf is the even predecessor page.
        let odd_page = &pages[1];
        assert!(fixture
            .hud
            .go_to_anchor(chapter, odd_page.char_offset_start));
        let locked_anchor = fixture.hud.session.as_ref().unwrap().paginator.current_anchor();
        assert_eq!(fixture.hud.current_page_index(), Some(0));
        let visible = fixture.hud.visible_page_layouts();
        assert_eq!(visible.len(), 2);
        assert_eq!(visible[0].0, SpreadSide::Left);
        assert_eq!(visible[0].1.page_index, 0);
        assert_eq!(visible[1].0, SpreadSide::Right);
        assert_eq!(visible[1].1.page_index, 1);

        // Repeated font-size changes never drift the anchor and keep the left
        // page index even while the spread always contains the current line.
        for font_size in [24.0, 28.0, 14.0, 18.0] {
            fixture.hud.set_font_size(font_size);
            let session = fixture.hud.session.as_ref().unwrap();
            assert_eq!(session.paginator.current_anchor(), locked_anchor);
            let current = fixture.hud.current_page_index().unwrap();
            assert_eq!(current % 2, 0, "dual left page must be even");
            let spread = fixture.hud.visible_page_layouts();
            assert!(spread.iter().any(|(_, page)| page.contains_offset(locked_anchor.char_offset)));
            let _ = session.paginator.total_pages();
            let snapshot = fixture.hud.capture_frame(&fixture.hud.spread_viewport());
            assert!(
                snapshot.page_label.contains("页"),
                "page label must stay populated after reflow"
            );
            assert!(!snapshot.page_label.contains("全书 0 页"));
        }
    }

    #[test]
    fn annotations_stay_aligned_across_mode_and_font_size_reflow() {
        let mut fixture = setup_reader([1360.0, 910.0]);
        assert_eq!(fixture.hud.mode(), Some(PageSpreadMode::Dual));
        let (side, page) = fixture.hud.visible_page_layouts()[0].clone();
        let (a_start, a_end, b_start, b_end) = first_line_offsets(&page);
        let chapter = page.chapter_index;
        let a_range = SelectionRange::new(a_start, a_end);
        let b_range = SelectionRange::new(b_start, b_end);
        select_and_apply(
            &mut fixture.hud,
            &mut fixture.database,
            side,
            a_range,
            NOTE_STYLE_HIGHLIGHT,
            "",
            400,
        );
        select_and_apply(
            &mut fixture.hud,
            &mut fixture.database,
            side,
            b_range,
            NOTE_STYLE_UNDERLINE,
            "",
            410,
        );
        assert_aligned(&fixture.hud, &page, side, a_range, b_range);

        // Switch to narrow portrait single-page mode.
        fixture.hud.resize(800.0, 1000.0);
        assert_eq!(fixture.hud.mode(), Some(PageSpreadMode::Single));
        assert!(fixture.hud.go_to_anchor(chapter, a_start));
        let visible = fixture.hud.visible_page_layouts();
        assert_eq!(visible.len(), 1);
        let (single_side, single_page) = visible[0].clone();
        assert_eq!(single_side, SpreadSide::Left);
        assert_aligned(&fixture.hud, &single_page, SpreadSide::Left, a_range, b_range);

        // Change font size in single mode and re-verify geometry.
        fixture.hud.set_font_size(24.0);
        assert!((fixture.hud.font_size() - 24.0).abs() < 0.01);
        assert!(fixture.hud.go_to_anchor(chapter, a_start));
        let (_, resized_page) = fixture.hud.visible_page_layouts()[0].clone();
        assert_aligned(&fixture.hud, &resized_page, SpreadSide::Left, a_range, b_range);

        // Return to wide dual-page mode; annotation may now sit on either side.
        fixture.hud.resize(1360.0, 910.0);
        assert_eq!(fixture.hud.mode(), Some(PageSpreadMode::Dual));
        assert!(fixture.hud.go_to_anchor(chapter, a_start));
        let visible = fixture.hud.visible_page_layouts();
        let (dual_side, dual_page) = visible
            .iter()
            .find(|(_, page)| {
                page.chapter_index == chapter
                    && a_start >= page.char_offset_start
                    && a_start < page.char_offset_end.max(page.char_offset_start + 1)
            })
            .cloned()
            .expect("annotated page must be visible after reflow");
        assert_aligned(&fixture.hud, &dual_page, dual_side, a_range, b_range);

        // Reload notes from SQLite: offsets remain identical regardless of layout.
        let stored = fixture.database.load_notes().unwrap();
        assert_eq!(stored.len(), 2);
        assert!(stored.iter().any(|note| note.start_char_offset == a_start as i32
            && note.end_char_offset == a_end as i32
            && note.style_type == "HIGHLIGHT"));
        assert!(stored.iter().any(|note| note.start_char_offset == b_start as i32
            && note.end_char_offset == b_end as i32
            && note.style_type == "UNDERLINE"));
    }

    #[test]
    fn pointer_drag_selects_text_and_opens_floating_toolbar() {
        let mut fixture = setup_reader([1360.0, 910.0]);
        let (side, page) = fixture.hud.visible_page_layouts()[0].clone();
        assert_eq!(side, SpreadSide::Left);
        let page_size = fixture.hud.page_size();
        let index = GlyphHitBoxIndex::from_page_layout(&page, page_size);
        let origin = fixture
            .hud
            .spread_viewport()
            .side_rect(side)
            .unwrap_or(fixture.hud.spread_viewport().single_page_rect);
        let line = index
            .lines()
            .iter()
            .find(|line| line.glyphs.len() >= 12)
            .expect("page must have a selectable line");
        let start_glyph = &line.glyphs[1];
        let end_glyph = &line.glyphs[9];
        let start = [
            origin.x + start_glyph.rect.x + start_glyph.rect.width * 0.5,
            origin.y + start_glyph.rect.y + start_glyph.rect.height * 0.5,
        ];
        let end = [
            origin.x + end_glyph.rect.x + end_glyph.rect.width * 0.5,
            origin.y + end_glyph.rect.y + end_glyph.rect.height * 0.5,
        ];
        fixture.hud.pointer_down(start[0], start[1]);
        fixture.hud.pointer_move(end[0], end[1]);
        fixture.hud.pointer_up(end[0], end[1]);
        assert!(fixture.hud.selection_toolbar_visible());
        let selection = fixture
            .hud
            .selected_text_selection()
            .expect("drag must produce selection");
        assert_eq!(selection.chapter_index, page.chapter_index as u32);
        assert!(selection.end_char_offset >= end_glyph.char_offset as u32);
        assert!(!selection.selected_text.is_empty());
        // The floating toolbar supplies highlight/underline/note/bookmark actions.
        assert!(fixture.hud.dismiss_selection());
        assert!(!fixture.hud.selection_toolbar_visible());
    }

    #[test]
    fn wheel_over_toc_panel_region_does_not_turn_pages() {
        let mut fixture = setup_reader([1360.0, 910.0]);
        // Wheel over the reading canvas still turns pages.
        assert!(fixture.hud.wheel_turns_pages_at(400.0, 460.0));
        // Simulate the TOC/settings panel HUD region registered on draw.
        fixture.hud.ui_regions.push([1000.0, 200.0, 1330.0, 700.0]);
        assert!(!fixture.hud.wheel_turns_pages_at(1150.0, 450.0));
        // Outside the panel the wheel keeps paging.
        assert!(fixture.hud.wheel_turns_pages_at(400.0, 460.0));
        // Unknown cursor position must not be treated as over UI.
        assert!(fixture.hud.wheel_turns_pages_at(-1.0, -1.0));
    }

    #[test]
    fn wheel_zooms_reader_canvas_and_double_click_resets() {
        let mut fixture = setup_reader([1360.0, 910.0]);
        assert_eq!(fixture.hud.reader_zoom(), MIN_READER_ZOOM);
        assert!(fixture.hud.handle_wheel_zoom_lines(1.0, 680.0, 455.0));
        let zoomed = fixture.hud.reader_zoom();
        assert!(zoomed > MIN_READER_ZOOM && zoomed <= MAX_READER_ZOOM);
        assert!(fixture.hud.is_zoomed());
        // Zooming in past the upper limit clamps at MAX_READER_ZOOM.
        assert!(fixture.hud.handle_wheel_zoom_lines(10.0, 680.0, 455.0));
        assert!(fixture.hud.reader_zoom() <= MAX_READER_ZOOM);
        // Zooming out to the minimum restores the exact normal view.
        for _ in 0..12 {
            if !fixture.hud.is_zoomed() {
                break;
            }
            fixture.hud.handle_wheel_zoom_lines(-10.0, 680.0, 455.0);
        }
        assert_eq!(fixture.hud.reader_zoom(), MIN_READER_ZOOM);
        assert_eq!(fixture.hud.reader_pan(), [0.0, 0.0]);
        // Zoom back in, then a quick double-click restores the normal view.
        assert!(fixture.hud.handle_wheel_zoom_lines(1.0, 680.0, 455.0));
        assert!(fixture.hud.is_zoomed());
        fixture.hud.pointer_down(680.0, 455.0);
        fixture.hud.pointer_up(680.0, 455.0);
        assert!(fixture.hud.is_zoomed(), "single click must not reset zoom");
        fixture.hud.pointer_down(682.0, 456.0);
        fixture.hud.pointer_up(682.0, 456.0);
        assert!(!fixture.hud.is_zoomed());
        assert_eq!(fixture.hud.reader_zoom(), MIN_READER_ZOOM);
        assert_eq!(fixture.hud.reader_pan(), [0.0, 0.0]);
    }

    #[test]
    fn zoomed_page_pans_with_clamped_drag_and_keeps_position() {
        let mut fixture = setup_reader([1360.0, 910.0]);
        let before = fixture.hud.session_summary().unwrap();
        assert!(fixture.hud.handle_wheel_zoom_lines(3.0, 680.0, 455.0));
        let zoom = fixture.hud.reader_zoom();
        assert!(zoom > 1.0);
        fixture.hud.pointer_down(680.0, 455.0);
        fixture.hud.pointer_move(200.0, 200.0);
        fixture.hud.pointer_up(200.0, 200.0);
        let pan = fixture.hud.reader_pan();
        assert!(pan[0] <= 0.0 && pan[0] >= -1360.0 * (zoom - 1.0) - 0.01);
        assert!(pan[1] <= 0.0 && pan[1] >= -910.0 * (zoom - 1.0) - 0.01);
        let after = fixture.hud.session_summary().unwrap();
        assert_eq!(after.chapter_index, before.chapter_index);
        assert_eq!(after.char_offset, before.char_offset);
    }

    #[test]
    fn page_turning_reaches_book_end_and_progress_hits_finished() {
        let mut fixture = setup_reader([1360.0, 910.0]);
        let initial = fixture.hud.session_summary().unwrap();
        assert!(initial.progress < 0.5);
        assert!(fixture.hud.handle_wheel_delta(-1.0));
        let after_wheel = fixture.hud.session_summary().unwrap();
        assert!(fixture.hud.handle_wheel_delta(1.0));
        let after_back = fixture.hud.session_summary().unwrap();
        assert_eq!(after_back.chapter_index, initial.chapter_index);
        assert!(after_wheel.chapter_index >= initial.chapter_index);

        let mut turns = 0usize;
        while fixture.hud.next_page() {
            turns += 1;
            assert!(turns < 200, "pagination must make progress");
        }
        assert!(turns > 0);
        let end = fixture.hud.session_summary().unwrap();
        assert!(end.progress >= 0.999, "last page must report finished progress");
        assert!(fixture.hud.session.is_some());
        assert!(fixture.hud.prev_page());
        assert!(fixture.hud.session_summary().unwrap().progress < 1.0);
    }

    #[test]
    fn finish_reading_session_persists_progress_status_and_sync_log() {
        let dir = tempfile::tempdir().unwrap();
        let books_dir = dir.path().join("books");
        fs::create_dir_all(&books_dir).unwrap();
        let mut database = Database::open(dir.path().join("workspace-test.db")).unwrap();
        let content = sample_reader_text();
        let hash = blake3::hash(content.as_bytes()).to_hex().to_string();
        let path = managed_book_path(&books_dir, &hash, EbookFormat::Txt);
        fs::write(&path, content.as_bytes()).unwrap();
        let book_a = test_book(1, &hash, "UNREAD", true, 100);
        let book_c = test_book(3, "hash-c", "UNREAD", false, 200);
        database.upsert_book(&book_a, "test-device", 100).unwrap();
        database.upsert_book(&book_c, "test-device", 200).unwrap();

        let mut hud = ReaderHud::new()
            .with_reader_cache_dir(dir.path().join("cache").join("reader"));
        hud.resize(1360.0, 910.0);
        hud.open_book(1, &books_dir, &database).unwrap();
        let summary = hud.session_summary().unwrap();
        assert!(summary.progress > 0.0 && summary.progress < 1.0);
        let log_before = database.load_sync_log().unwrap().len();
        let now_ms = unix_time_ms();
        persist_reading_progress(
            &mut database,
            "test-device",
            summary.book_id,
            summary.chapter_index as i32,
            summary.char_offset as i32,
            summary.progress,
            now_ms,
        )
        .unwrap();

        let saved = database.load_book(1).unwrap().unwrap();
        assert_eq!(saved.status, "READING");
        assert_eq!(saved.updated_at, now_ms);
        assert_eq!(saved.sync_version, 2);
        assert!((saved.progress - summary.progress).abs() < 1.0e-6);
        assert_eq!(saved.chapter_index, summary.chapter_index as i32);
        assert_eq!(saved.char_offset, summary.char_offset as i32);

        let log = database.load_sync_log().unwrap();
        assert!(log.len() > log_before);
        let entry = log.last().unwrap();
        assert_eq!(entry.entity_type, "book");
        assert_eq!(entry.entity_id, "1");
        assert_eq!(entry.operation, "UPSERT");

        // Finishing the book marks it FINISHED.
        persist_reading_progress(
            &mut database,
            "test-device",
            3,
            2,
            4096,
            1.0,
            now_ms + 10,
        )
        .unwrap();
        let finished = database.load_book(3).unwrap().unwrap();
        assert_eq!(finished.status, "FINISHED");
    }

    #[test]
    fn right_click_code_block_queues_whole_cleaned_text_for_clipboard() {
        use std::io::{Cursor, Write};

        fn write_zip_file<W: Write + std::io::Seek>(
            zip: &mut zip::ZipWriter<W>,
            name: &str,
            data: &[u8],
        ) {
            let options = zip::write::SimpleFileOptions::default()
                .compression_method(zip::CompressionMethod::Deflated);
            zip.start_file(name, options).unwrap();
            zip.write_all(data).unwrap();
        }

        fn build_code_epub() -> Vec<u8> {
            let container = r#"<?xml version="1.0" encoding="UTF-8"?>
<container version="1.0" xmlns="urn:oasis:names:tc:opendocument:xmlns:container">
  <rootfiles>
    <rootfile full-path="OEBPS/content.opf" media-type="application/oebps-package+xml"/>
  </rootfiles>
</container>"#;
            let opf = r#"<?xml version="1.0" encoding="UTF-8"?>
<package xmlns="http://www.idpf.org/2007/opf" version="3.0" unique-identifier="book-id">
  <metadata xmlns:dc="http://purl.org/dc/elements/1.1/">
    <dc:title>代码测试</dc:title>
    <dc:language>zh-CN</dc:language>
  </metadata>
  <manifest>
    <item id="chap1" href="chapter1.xhtml" media-type="application/xhtml+xml"/>
  </manifest>
  <spine>
    <itemref idref="chap1"/>
  </spine>
</package>"#;
            let chapter = r#"<?xml version="1.0" encoding="UTF-8"?>
<html xmlns="http://www.w3.org/1999/xhtml">
<head><title>第一章</title></head>
<body>
  <h1>第一章 代码</h1>
  <p>下面的示例演示了如何复制整段代码。</p>
  <pre><code class="language-go">package main

func main() {
    println("hello")
}</code></pre>
  <p>代码块后面的段落。</p>
</body>
</html>"#;
            let mut cursor = Cursor::new(Vec::new());
            {
                let mut zip = zip::ZipWriter::new(&mut cursor);
                write_zip_file(&mut zip, "mimetype", b"application/epub+zip");
                write_zip_file(&mut zip, "META-INF/container.xml", container.as_bytes());
                write_zip_file(&mut zip, "OEBPS/content.opf", opf.as_bytes());
                write_zip_file(&mut zip, "OEBPS/chapter1.xhtml", chapter.as_bytes());
                zip.finish().unwrap();
            }
            cursor.into_inner()
        }

        let dir = tempfile::tempdir().unwrap();
        let books_dir = dir.path().join("books");
        fs::create_dir_all(&books_dir).unwrap();
        let mut database = Database::open(dir.path().join("code-test.db")).unwrap();
        let epub = build_code_epub();
        let content_hash = blake3::hash(&epub).to_hex().to_string();
        let path = managed_book_path(&books_dir, &content_hash, EbookFormat::Epub);
        fs::write(&path, &epub).unwrap();
        let book = test_book(1, &content_hash, "READING", false, 100);
        database.upsert_book(&book, "test-device", 100).unwrap();

        let mut hud = ReaderHud::new()
            .with_reader_cache_dir(dir.path().join("cache").join("reader"));
        hud.resize(800.0, 900.0);
        hud.open_book(1, &books_dir, &database).unwrap();
        let visible = hud.visible_page_layouts();
        let (side, page) = visible
            .iter()
            .find(|(_, page)| page.block_boxes.iter().any(|block| block.code_text.is_some()))
            .expect("page with code block");
        let code_box = page
            .block_boxes
            .iter()
            .find(|block| block.code_text.is_some())
            .unwrap();
        assert_eq!(code_box.language.as_deref(), Some("go"));
        let code_text = code_box.code_text.clone().unwrap();

        let spread = hud.spread_viewport();
        let rect = if spread.mode.is_dual() {
            spread.side_rect(*side).unwrap()
        } else {
            spread.single_page_rect
        };
        let (local_x, local_y) =
            page.content_to_viewport(code_box.x + code_box.width * 0.5, code_box.y + code_box.height * 0.5);
        let x = rect.x + local_x;
        let y = rect.y + local_y;

        let hit = hud.code_block_at(x, y).expect("code block under pointer");
        assert_eq!(hit.language.as_deref(), Some("go"));
        assert_eq!(hit.text, code_text);
        assert!(hud.code_block_at(rect.x + 1.0, rect.y + 1.0).is_none());

        assert!(hud.copy_code_block_at(x, y));
        assert_eq!(hud.pending_clipboard.as_deref(), Some(code_text.as_str()));
        assert!(hud
            .session
            .as_ref()
            .and_then(|session| session.notice.as_deref())
            .is_some_and(|notice| notice.contains("GO")));
        assert!(!hud.copy_code_block_at(rect.x + 1.0, rect.y + 1.0));
    }

    #[test]
    fn reader_settings_store_defaults_and_lossless_persistence() {
        let dir = tempfile::tempdir().unwrap();
        let store = ReaderSettingsStore::new(dir.path().join(READER_SETTINGS_FILE));
        let defaults = store.load();
        assert!(defaults.code_block_wrap);
        assert!(!defaults.show_code_line_numbers);
        assert_eq!(defaults.top_blank_lines, DEFAULT_READER_BLANK_LINES);
        assert_eq!(defaults.bottom_blank_lines, DEFAULT_READER_BLANK_LINES);
        assert_eq!(defaults, ReaderSettings::default());

        let first = ReaderSettings {
            code_block_wrap: false,
            show_code_line_numbers: true,
            font_family: Some("Microsoft YaHei".to_owned()),
            font_size: 24.0,
            top_blank_lines: 2,
            bottom_blank_lines: 3,
        };
        store.save(&first).unwrap();
        assert_eq!(store.load(), first);
        let second = ReaderSettings {
            code_block_wrap: true,
            show_code_line_numbers: false,
            font_family: None,
            font_size: DEFAULT_READER_FONT_SIZE,
            top_blank_lines: 1,
            bottom_blank_lines: 1,
        };
        store.save(&second).unwrap();
        assert_eq!(store.load(), second);
        let backup = fs::read_to_string(dir.path().join("reader_settings.json.bak")).unwrap();
        let saved_first: ReaderSettings = serde_json::from_str(&backup).unwrap();
        assert_eq!(saved_first, first);

        // Legacy/partial JSON (missing the new toggles) loads with safe
        // per-field defaults without rewriting or truncating the file.
        let partial = r#"{"code_block_wrap":false}"#;
        fs::write(store.path(), partial).unwrap();
        let loaded = store.load();
        assert!(!loaded.code_block_wrap);
        assert!(!loaded.show_code_line_numbers);
        assert_eq!(loaded.font_family, None);
        assert_eq!(loaded.font_size, DEFAULT_READER_FONT_SIZE);
        assert_eq!(loaded.top_blank_lines, DEFAULT_READER_BLANK_LINES);
        assert_eq!(loaded.bottom_blank_lines, DEFAULT_READER_BLANK_LINES);
        assert_eq!(fs::read_to_string(store.path()).unwrap(), partial);
    }

    #[test]
    fn font_size_persists_globally_across_opened_books() {
        let mut fixture = setup_code_reader(
            "第一段中文正文，用于验证字号切换后阅读锚点保持不变。\n第二段中文正文。",
            None,
            [800.0, 900.0],
        );
        let store = fixture.store.clone();
        fixture.hud.set_font_size(26.0);
        assert!((fixture.hud.font_size() - 26.0).abs() < 0.01);
        assert!((store.load().font_size - 26.0).abs() < 0.01);

        // Opening a new book with a fresh HUD (or after restart) must restore
        // the saved global font size instead of defaulting to 18sp.
        let mut reopened = ReaderHud::new()
            .with_settings_store(store.clone())
            .with_reader_cache_dir(fixture._dir.path().join("cache").join("reader"));
        reopened.resize(800.0, 900.0);
        reopened
            .open_book(1, &fixture.books_dir, &fixture.database)
            .unwrap();
        assert!((reopened.font_size() - 26.0).abs() < 0.01);
        assert!((reopened.settings().font_size - 26.0).abs() < 0.01);

        // Even without an active session the global choice is persisted.
        let mut idle = ReaderHud::new().with_settings_store(store.clone());
        idle.set_font_size(22.0);
        assert!((store.load().font_size - 22.0).abs() < 0.01);
    }

    #[test]
    fn font_family_selection_persists_reflows_and_falls_back_for_missing_font() {
        let mut fixture = setup_code_reader(
            "第一段中文正文，用于验证字体切换后阅读锚点保持不变。\n第二段中文正文。",
            None,
            [800.0, 900.0],
        );
        let store = fixture.store.clone();
        let hud = &mut fixture.hud;
        assert_eq!(hud.font_family(), None);
        let anchor_before = hud.session_summary().unwrap();

        // Invalid/missing family falls back to bundled WenJin and clears the
        // stored selection instead of panicking during pagination.
        hud.set_font_family(Some("__ConiLibraryMissingFont__"));
        assert_eq!(hud.font_family(), None);
        assert_eq!(store.load().font_family, None);
        let anchor_after = hud.session_summary().unwrap();
        assert_eq!(anchor_after.chapter_index, anchor_before.chapter_index);
        assert_eq!(anchor_after.char_offset, anchor_before.char_offset);

        // On Windows, pick an installed family and verify anchor preservation
        // plus persistence; on other hosts only the fallback path is checked.
        #[cfg(target_os = "windows")]
        {
            let families = crate::platform::win_fonts::SystemFontCatalog::load()
                .available_families();
            if let Some(family) = families
                .iter()
                .find(|family| family.contains("SimSun") || family.contains("宋体"))
                .cloned()
                .or_else(|| families.into_iter().next())
            {
                hud.set_font_family(Some(&family));
                let selected = hud.font_family().unwrap_or_default();
                assert!(!selected.is_empty());
                assert_eq!(store.load().font_family.as_deref(), Some(selected));
                let anchor_selected = hud.session_summary().unwrap();
                assert_eq!(anchor_selected.chapter_index, anchor_before.chapter_index);
                assert_eq!(anchor_selected.char_offset, anchor_before.char_offset);
                assert!(hud
                    .session
                    .as_ref()
                    .unwrap()
                    .paginator
                    .wait_for_chapter(anchor_selected.chapter_index)
                    .is_some());
            }
        }

        hud.set_font_family(None);
        assert_eq!(hud.font_family(), None);
        assert_eq!(store.load().font_family, None);
    }

    #[test]
    fn code_wrap_and_line_number_toggles_reflow_persist_and_preserve_offsets() {
        let long_line = "let very_long_line = compute_alpha_beta_gamma_delta_epsilon_zeta_eta_theta_iota_kappa_lambda_mu_nu_xi_omicron_pi_rho_sigma_tau();";
        let code = format!("{long_line}\nlet y = 2;");
        let mut fixture = setup_code_reader(&code, None, [800.0, 900.0]);
        let store = fixture.store.clone();
        let hud = &mut fixture.hud;
        assert!(hud.settings().code_block_wrap);
        assert!(!hud.settings().show_code_line_numbers);

        let (side, wrap_page, _) = code_page_from_hud(hud);
        let wrap_lines = code_lines_in_boxes(&wrap_page);
        assert!(
            wrap_lines.len() > 2,
            "wrap ON splits the long source line, got {}",
            wrap_lines.len()
        );
        assert!(wrap_lines
            .iter()
            .all(|line| !line.code_overflow && line.code_line_number.is_none()));
        assert_eq!(wrap_page.code_overflow_extent(), 0.0);
        let wrap_plan = hud.current_plan().unwrap();
        assert_eq!(wrap_plan.code_overflow_extent, 0.0);
        assert!(wrap_plan
            .text_lines
            .iter()
            .all(|line| line.role != TextRole::CodeLineNumber));
        let raw_offsets: Vec<(u64, char)> = wrap_lines
            .iter()
            .flat_map(|line| line.glyphs.iter().map(|glyph| (glyph.char_offset, glyph.ch)))
            .collect();

        let anchor_before = hud.session_summary().unwrap();
        hud.set_code_block_wrap(false);
        assert!(!hud.settings().code_block_wrap);
        assert!(!store.load().code_block_wrap);
        assert!(!store.load().show_code_line_numbers);
        let anchor_after = hud.session_summary().unwrap();
        assert_eq!(anchor_after.chapter_index, anchor_before.chapter_index);
        assert_eq!(anchor_after.char_offset, anchor_before.char_offset);

        let (_, scroll_page, _) = code_page_from_hud(hud);
        let scroll_lines = code_lines_in_boxes(&scroll_page);
        assert_eq!(scroll_lines.len(), 2);
        assert_eq!(scroll_lines[0].text(), long_line);
        assert_eq!(scroll_lines[1].text(), "let y = 2;");
        assert!(scroll_lines[0].code_overflow);
        assert!(!scroll_lines[1].code_overflow);
        assert!(scroll_page.code_overflow_extent() > 0.0);
        let scroll_offsets: Vec<(u64, char)> = scroll_lines
            .iter()
            .flat_map(|line| line.glyphs.iter().map(|glyph| (glyph.char_offset, glyph.ch)))
            .collect();
        assert_eq!(scroll_offsets, raw_offsets);

        hud.set_code_line_numbers(true);
        assert!(hud.settings().show_code_line_numbers);
        assert!(store.load().show_code_line_numbers);
        assert!(!store.load().code_block_wrap);
        let (side_numbers, numbered_page, numbered_box) = code_page_from_hud(hud);
        let numbered_lines = code_lines_in_boxes(&numbered_page);
        assert_eq!(numbered_lines.len(), 2);
        assert_eq!(numbered_lines[0].code_line_number.unwrap().number, 1);
        assert_eq!(numbered_lines[1].code_line_number.unwrap().number, 2);
        assert_eq!(numbered_lines[0].text(), long_line);
        assert_eq!(numbered_lines[1].text(), "let y = 2;");
        for (plain, numbered) in scroll_lines.iter().zip(&numbered_lines) {
            let gutter = numbered.x - plain.x;
            assert!(gutter > 0.0, "code body shifts right by the gutter");
            assert!(numbered.code_line_number.unwrap().right_x < numbered.x);
            assert_eq!(numbered.code_overflow, plain.code_overflow);
        }
        let numbered_offsets: Vec<(u64, char)> = numbered_lines
            .iter()
            .flat_map(|line| line.glyphs.iter().map(|glyph| (glyph.char_offset, glyph.ch)))
            .collect();
        assert_eq!(numbered_offsets, raw_offsets);

        let numbered_plan = hud.current_plan().unwrap();
        assert!(numbered_plan.code_overflow_extent > 0.0);
        let number_plans: Vec<&TextLinePlan> = numbered_plan
            .text_lines
            .iter()
            .filter(|line| line.role == TextRole::CodeLineNumber)
            .collect();
        assert_eq!(number_plans.len(), 2);
        assert_eq!(number_plans[0].text(), "1");
        assert_eq!(number_plans[1].text(), "2");
        let code_body_plan = numbered_plan
            .text_lines
            .iter()
            .find(|line| line.role == TextRole::Body && line.text().starts_with("let very_long_line"))
            .expect("code body text plan");
        assert!(!code_body_plan.text().starts_with('1'));

        // Panning shifts overflowing code bodies only; gutter numbers stay
        // anchored and the raw code block query is unaffected.
        let extent = hud.code_overflow_extent();
        assert!(extent > 0.0);
        let body_x_before = code_body_plan.x;
        let number_x_before = number_plans[0].x;
        hud.set_code_pan(extent * 0.5);
        assert!((hud.code_pan_x() - extent * 0.5).abs() < 0.01);
        let panned = hud.current_plan().unwrap();
        let panned_body_x = panned
            .text_lines
            .iter()
            .find(|line| line.role == TextRole::Body && line.text().starts_with("let very_long_line"))
            .unwrap()
            .x;
        assert!((body_x_before - panned_body_x - extent * 0.5).abs() < 0.1);
        let panned_number_x = panned
            .text_lines
            .iter()
            .find(|line| line.role == TextRole::CodeLineNumber)
            .unwrap()
            .x;
        assert!((panned_number_x - number_x_before).abs() < 0.01);
        hud.set_code_pan(extent * 99.0);
        assert!((hud.code_pan_x() - extent).abs() < 0.01);
        hud.set_code_pan(0.0);
        assert_eq!(hud.code_pan_x(), 0.0);

        let spread = hud.spread_viewport();
        let rect = if spread.mode.is_dual() {
            spread.side_rect(side_numbers).unwrap()
        } else {
            spread.single_page_rect
        };
        let (local_x, local_y) = numbered_page.content_to_viewport(
            numbered_box.x + numbered_box.width * 0.5,
            numbered_box.y + numbered_box.height * 0.5,
        );
        let x = rect.x + local_x;
        let y = rect.y + local_y;
        let hit = hud.code_block_at(x, y).expect("code block under pointer");
        assert_eq!(hit.text, code);
        assert!((hit.char_offset as u64) == numbered_lines[0].glyphs[0].char_offset);

        hud.set_code_pan(extent * 0.5);
        assert!(hud.handle_code_wheel(1.0, 0.0, false));
        assert!(hud.code_pan_x() > extent * 0.5);
        hud.toggle_code_line_numbers();
        assert!(!hud.settings().show_code_line_numbers);
        assert_eq!(hud.code_pan_x(), 0.0);
        hud.toggle_code_block_wrap();
        assert!(hud.settings().code_block_wrap);
        assert!(store.load().code_block_wrap);
        assert!(!store.load().show_code_line_numbers);
    }

    fn build_epub_with_blank_leading_cover() -> Vec<u8> {
        use std::io::{Cursor, Write};
        fn write_zip_file<W: Write + std::io::Seek>(
            zip: &mut zip::ZipWriter<W>,
            name: &str,
            data: &[u8],
        ) {
            let options = zip::write::SimpleFileOptions::default()
                .compression_method(zip::CompressionMethod::Deflated);
            zip.start_file(name, options).unwrap();
            zip.write_all(data).unwrap();
        }
        let container = r#"<?xml version="1.0" encoding="UTF-8"?>
<container version="1.0" xmlns="urn:oasis:names:tc:opendocument:xmlns:container">
  <rootfiles>
    <rootfile full-path="OEBPS/content.opf" media-type="application/oebps-package+xml"/>
  </rootfiles>
</container>"#;
        let opf = r#"<?xml version="1.0" encoding="UTF-8"?>
<package xmlns="http://www.idpf.org/2007/opf" version="3.0" unique-identifier="book-id">
  <metadata xmlns:dc="http://purl.org/dc/elements/1.1/">
    <dc:title>空封面测试</dc:title>
    <dc:language>zh-CN</dc:language>
  </metadata>
  <manifest>
    <item id="cover" href="cover.xhtml" media-type="application/xhtml+xml"/>
    <item id="body" href="body.xhtml" media-type="application/xhtml+xml"/>
  </manifest>
  <spine>
    <itemref idref="cover"/>
    <itemref idref="body"/>
  </spine>
</package>"#;
        let cover = r#"<?xml version="1.0" encoding="UTF-8"?>
<html xmlns="http://www.w3.org/1999/xhtml"><head><title>cover</title></head><body></body></html>"#;
        let mut paragraphs = String::new();
        for index in 0..40 {
            paragraphs.push_str(&format!(
                "<p>第{index}段正文内容，用来验证打开空封面章节后自动进入可阅读页面，并且点击页面边缘能够翻页。</p>"
            ));
        }
        let body = format!(
            r#"<?xml version="1.0" encoding="UTF-8"?>
<html xmlns="http://www.w3.org/1999/xhtml"><head><title>第一章</title></head><body>{paragraphs}</body></html>"#
        );
        let mut cursor = Cursor::new(Vec::new());
        {
            let mut zip = zip::ZipWriter::new(&mut cursor);
            write_zip_file(&mut zip, "mimetype", b"application/epub+zip");
            write_zip_file(&mut zip, "META-INF/container.xml", container.as_bytes());
            write_zip_file(&mut zip, "OEBPS/content.opf", opf.as_bytes());
            write_zip_file(&mut zip, "OEBPS/cover.xhtml", cover.as_bytes());
            write_zip_file(&mut zip, "OEBPS/body.xhtml", body.as_bytes());
            zip.finish().unwrap();
        }
        cursor.into_inner()
    }

    #[test]
    fn opening_skips_blank_leading_cover_and_edge_click_turns_pages() {
        let dir = tempfile::tempdir().unwrap();
        let books_dir = dir.path().join("books");
        fs::create_dir_all(&books_dir).unwrap();
        let mut database = Database::open(dir.path().join("blank-cover-test.db")).unwrap();
        let epub = build_epub_with_blank_leading_cover();
        let content_hash = blake3::hash(&epub).to_hex().to_string();
        let path = managed_book_path(&books_dir, &content_hash, EbookFormat::Epub);
        fs::write(&path, &epub).unwrap();
        let book = test_book(1, &content_hash, "UNREAD", false, 100);
        database.upsert_book(&book, "test-device", 100).unwrap();

        let mut hud = ReaderHud::new()
            .with_reader_cache_dir(dir.path().join("cache").join("reader"));
        hud.resize(1360.0, 910.0);
        hud.open_book(1, &books_dir, &database).unwrap();
        assert_eq!(hud.current_chapter_index(), Some(1));
        let plan = hud.current_plan().expect("readable page plan");
        assert!(plan
            .text_lines
            .iter()
            .any(|line| line.text().contains("正文内容")));
        let before = (hud.current_chapter_index(), hud.current_page_index());

        // A plain click on the right quarter turns to the next page/spread.
        hud.pointer_down(1360.0 * 0.9, 910.0 * 0.5);
        hud.pointer_up(1360.0 * 0.9, 910.0 * 0.5);
        let after_next = (hud.current_chapter_index(), hud.current_page_index());
        assert_ne!(after_next, before);

        // A plain click on the left quarter returns to the previous page/spread.
        hud.pointer_down(1360.0 * 0.1, 910.0 * 0.5);
        hud.pointer_up(1360.0 * 0.1, 910.0 * 0.5);
        assert_eq!(
            (hud.current_chapter_index(), hud.current_page_index()),
            before
        );
    }

    #[test]
    fn center_tap_shows_toolbar_and_toc_while_edges_still_turn_pages() {
        let mut fixture = setup_reader([1360.0, 910.0]);
        let hud = &mut fixture.hud;
        assert!(!hud.menu_visible());
        assert!(!hud.settings_visible());

        // Edge clicks keep paging while the menu is hidden.
        let page_before_edge = (hud.current_chapter_index(), hud.current_page_index());
        hud.pointer_down(1360.0 * 0.9, 910.0 * 0.5);
        hud.pointer_up(1360.0 * 0.9, 910.0 * 0.5);
        assert_ne!(
            (hud.current_chapter_index(), hud.current_page_index()),
            page_before_edge
        );

        // Center tap opens toolbar + TOC panel and does not turn the page.
        let before = (hud.current_chapter_index(), hud.current_page_index());
        hud.pointer_down(1360.0 * 0.5, 910.0 * 0.5);
        hud.pointer_up(1360.0 * 0.5, 910.0 * 0.5);
        assert!(hud.menu_visible());
        assert!(!hud.settings_visible());
        assert_eq!(
            (hud.current_chapter_index(), hud.current_page_index()),
            before
        );

        // Tapping outside the panel closes the scrim without turning pages.
        hud.pointer_down(1360.0 * 0.9, 910.0 * 0.5);
        hud.pointer_up(1360.0 * 0.9, 910.0 * 0.5);
        assert!(!hud.menu_visible());
        assert_eq!(
            (hud.current_chapter_index(), hud.current_page_index()),
            before
        );

        // Settings page is reached from the TOC panel and closes on "完成".
        hud.pointer_down(1360.0 * 0.5, 910.0 * 0.5);
        hud.pointer_up(1360.0 * 0.5, 910.0 * 0.5);
        hud.open_reader_settings();
        assert!(hud.menu_visible());
        assert!(hud.settings_visible());
        assert!(hud.dismiss_reader_menu());
        assert!(!hud.menu_visible());
        assert!(!hud.settings_visible());

        // Jumping from the TOC closes the overlay and lands on the chapter.
        assert!(hud.jump_to_chapter(2));
        assert_eq!(hud.current_chapter_index(), Some(2));
        assert!(!hud.menu_visible());
        assert!(!hud.settings_visible());
    }

    #[test]
    fn open_book_generates_reader_cache_recovers_from_corruption_and_survives_unwritable_cache() {
        let dir = tempfile::tempdir().unwrap();
        let books_dir = dir.path().join("books");
        fs::create_dir_all(&books_dir).unwrap();
        let cache_dir = dir.path().join("cache").join("reader");
        let mut database = Database::open(dir.path().join("reader-cache-test.db")).unwrap();
        let content = sample_reader_text();
        let content_hash = blake3::hash(content.as_bytes()).to_hex().to_string();
        let path = managed_book_path(&books_dir, &content_hash, EbookFormat::Txt);
        fs::write(&path, content.as_bytes()).unwrap();
        let book = test_book(1, &content_hash, "UNREAD", false, 100);
        database.upsert_book(&book, "test-device", 100).unwrap();

        let mut hud = ReaderHud::new()
            .with_reader_cache_dir(cache_dir.clone())
            .with_settings_store(ReaderSettingsStore::new(
                dir.path().join(READER_SETTINGS_FILE),
            ));
        hud.resize(1360.0, 910.0);
        hud.open_book(1, &books_dir, &database).unwrap();
        let cache_path = vplib_reader::cache_file_path(&cache_dir, &content_hash);
        assert!(cache_path.is_file(), "first open must write parse cache");
        let first_anchor = hud.session_summary().unwrap();

        // Second open hits the cache and restores the same session.
        hud.close_session();
        hud.open_book(1, &books_dir, &database).unwrap();
        let second_anchor = hud.session_summary().unwrap();
        assert_eq!(first_anchor.chapter_index, second_anchor.chapter_index);
        assert!(
            !cache_dir
                .join(format!("{}.tmp", cache_path.file_name().unwrap().to_string_lossy()))
                .exists()
        );

        // Corrupt cache is transparently rebuilt from the source file.
        fs::write(&cache_path, b"corrupted-cache-bytes").unwrap();
        hud.close_session();
        hud.open_book(1, &books_dir, &database).unwrap();
        let rebuilt = vplib_reader::read_cache(&cache_path, &content_hash)
            .expect("corrupted cache must be rebuilt atomically");
        assert!(!rebuilt.payload.chapters.is_empty());
        assert!(hud.session_summary().is_some());

        // Unwritable cache location must not block opening the book.
        let blocker = dir.path().join("cache-is-a-file");
        fs::write(&blocker, b"not a directory").unwrap();
        hud.set_reader_cache_dir(&blocker);
        hud.close_session();
        hud.open_book(1, &books_dir, &database).unwrap();
        assert!(hud.session_summary().is_some());
    }
}