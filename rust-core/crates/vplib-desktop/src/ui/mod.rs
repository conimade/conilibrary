//! Desktop workspace UI: service-desk search, 21-category index panels,
//! pinned-shelf shortcuts and pulled-book detail/classification overlays.
//!
//! The modules in this folder render with `egui` and are driven by the pure
//! [`WorkspaceController`], which keeps the L1/L2/L3 scene transition, shelf
//! deck, search catalog and highlighted book synchronized. All state changes
//! that navigate the 3D library go through this controller so the complete
//! `service desk search -> L2 shelf -> pull book -> detail -> L3 reading`
//! chain is covered by deterministic unit tests without requiring a GPU.
//!
//! T40 keeps the SQLite schema untouched: classification changes update the
//! existing `category_id`, `zone`, `category_color_hex`, `updated_at` and
//! `sync_version` columns through the atomic WAL `upsert_book` journal path.

pub mod book_detail;
pub mod category_panel;
pub mod l2_shelf;
pub mod paths;
pub mod service_desk;
pub mod settings_dialog;
pub mod sync_dialog;

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use thiserror::Error;

use vplib_common::SceneAction;
use vplib_scene::{
    category_spec, L1Camera, L2ShelfDeck, L2ShelfError, LibraryTopology, SceneState, SceneTransition,
    ShelfBayGeometry, ShelfBayLayout, ShelfLayoutConfig, SpineBook, TransitionDirection,
    TransitionError, Zone, L2_SHELF_COLUMNS, L2_SHELF_HEIGHT_MM, L2_SHELF_TIERS,
    SPINE_MAX_WIDTH_MM, SPINE_MIN_WIDTH_MM,
};

use crate::db::{BookEntity, Database, DbError, NoteEntity};
use crate::importer::{ImportReport, ImportedBook};
use crate::sync::types::SyncReport;
use crate::ui_overlay::OverlayState;

pub use book_detail::BookDetailState;
pub use category_panel::CategoryPanelState;
pub use service_desk::{search_books, SearchField, SearchHit, ServiceDeskState};
pub use sync_dialog::{ConflictSide, SyncDialogAction, SyncDialogState};

/// Canonical Chinese display names for the five fixed A~E colour zones.
pub fn zone_display_name(zone: Zone) -> &'static str {
    match zone {
        Zone::A => "人文与语言",
        Zone::B => "社会与经管",
        Zone::C => "自然科学",
        Zone::D => "工程科技",
        Zone::E => "生活与艺术",
    }
}

/// Parses a `#RRGGBB` colour string into sRGB bytes.
pub fn parse_srgb_hex(hex: &str) -> Option<[u8; 3]> {
    let hex = hex.trim().trim_start_matches('#');
    if hex.len() != 6 || !hex.is_ascii() {
        return None;
    }
    let parse = |range: std::ops::Range<usize>| u8::from_str_radix(&hex[range], 16).ok();
    Some([parse(0..2)?, parse(2..4)?, parse(4..6)?])
}

/// Shared warm parchment palette for every desktop overlay panel so text is
/// always legible against light backgrounds (matching ConiReader's light UI).
pub const PANEL_BG: egui::Color32 = egui::Color32::from_rgb(0xFB, 0xF3, 0xE4);
pub const CARD_BG: egui::Color32 = egui::Color32::from_rgb(0xF3, 0xE8, 0xD6);
pub const BUTTON_BG: egui::Color32 = egui::Color32::from_rgb(0xEF, 0xE2, 0xCC);
pub const BUTTON_ACTIVE_BG: egui::Color32 = egui::Color32::from_rgb(0xEA, 0xD9, 0xBC);
pub const PANEL_BORDER: egui::Color32 = egui::Color32::from_rgb(0xD5, 0xC1, 0xA3);
pub const ACCENT: egui::Color32 = egui::Color32::from_rgb(0x7A, 0x52, 0x30);
pub const INK: egui::Color32 = egui::Color32::from_rgb(0x2B, 0x21, 0x18);
pub const INK_WEAK: egui::Color32 = egui::Color32::from_rgb(0x75, 0x62, 0x4E);

/// Darkens a zone/category colour so coloured labels stay readable on the
/// light parchment panels instead of washing out.
pub fn readable_on_light(rgb: [u8; 3]) -> egui::Color32 {
    let channel = |value: u8| ((value as f32) * 0.58).round() as u8;
    egui::Color32::from_rgb(channel(rgb[0]), channel(rgb[1]), channel(rgb[2]))
}

/// Returns the display name of a category id (`1..=21`).
pub fn category_display_name(category_id: i32) -> &'static str {
    u32::try_from(category_id)
        .ok()
        .and_then(category_spec)
        .map(|spec| spec.name)
        .unwrap_or("未分类")
}

/// User-visible commands emitted by the desktop workspace overlays.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WorkspaceAction {
    CloseServiceDesk,
    SelectSearchHit { book_id: i64 },
    SelectCategory { category_id: i32 },
    SelectPinnedBook { book_id: i64 },
    StartReading { book_id: i64 },
    ReclassifyBook { book_id: i64, category_id: i32 },
    TogglePinnedBook { book_id: i64 },
    ReshelveSelectedBook,
    CloseBookDetail,
}

/// One persisted annotation attached to a catalog book (used for search).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LibraryNote {
    pub note_id: String,
    pub chapter_index: i32,
    pub style_type: String,
    pub selected_text: String,
    pub note_text: String,
}

/// Read model of an active desktop book plus its searchable notes.
#[derive(Debug, Clone, PartialEq)]
pub struct LibraryBook {
    pub book_id: i64,
    pub title: String,
    pub author: String,
    /// ISBN metadata captured from import/report or sync (empty when unknown).
    pub isbn: String,
    pub category_id: i32,
    pub zone: String,
    pub color_hex: String,
    pub spine_width_mm: i32,
    pub spine_height_mm: i32,
    pub progress: f64,
    pub chapter_index: i32,
    pub char_offset: i32,
    pub status: String,
    pub is_pinned: bool,
    pub content_hash: String,
    pub source_device: String,
    pub cover_path: Option<String>,
    pub imported_at: i64,
    pub updated_at: i64,
    pub notes: Vec<LibraryNote>,
    /// Persisted manual tier-major shelf bay slot (0..29) or None for auto.
    pub shelf_slot: Option<i32>,
}

impl LibraryBook {
    pub fn note_count(&self) -> usize {
        self.notes.len()
    }

    /// True when the spine should render the red/gold reading bookmark ribbon.
    pub fn has_reading_ribbon(&self) -> bool {
        self.status == "READING"
    }

    /// True when the spine should render the finished golden glow.
    pub fn has_finished_glow(&self) -> bool {
        self.status == "FINISHED"
    }

    /// Status label in the desktop UI.
    pub fn status_label(&self) -> &'static str {
        match self.status.as_str() {
            "READING" => "在读",
            "FINISHED" => "已读完",
            _ => "未读",
        }
    }
}

/// Per-category statistics for the right-bottom legend and sidebar.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CategoryStat {
    pub category_id: i32,
    pub name: String,
    pub zone: String,
    pub color_hex: String,
    pub total: usize,
    pub unread: usize,
    pub reading: usize,
    pub finished: usize,
}

/// In-memory catalog built from the lossless SQLite store.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct LibraryCatalog {
    books: Vec<LibraryBook>,
    isbn_by_book_id: HashMap<i64, String>,
    revision: u64,
}

impl LibraryCatalog {
    /// Empty catalog used when no books have been imported yet.
    pub fn empty() -> Self {
        Self::default()
    }

    /// Loads all active books and notes from `database` (newest import first).
    pub fn from_database(database: &Database) -> Result<Self, DbError> {
        let books = database.load_books()?;
        let notes = database.load_notes()?;
        Ok(Self {
            books: Self::build_books(books, notes),
            isbn_by_book_id: HashMap::new(),
            revision: 1,
        })
    }

    /// Builds a catalog from raw rows (handy for tests and sync ingestion).
    pub fn from_records(books: Vec<BookEntity>, notes: Vec<NoteEntity>) -> Self {
        Self {
            books: Self::build_books(books, notes),
            isbn_by_book_id: HashMap::new(),
            revision: 1,
        }
    }

    /// Reloads rows from `database`, preserving in-session ISBN metadata for
    /// books that are still present. Bumps [`LibraryCatalog::revision`].
    pub fn reload_from_database(&mut self, database: &Database) -> Result<(), DbError> {
        let books = database.load_books()?;
        let notes = database.load_notes()?;
        self.books = Self::build_books(books, notes);
        let live_ids: HashSet<i64> = self.books.iter().map(|book| book.book_id).collect();
        self.isbn_by_book_id.retain(|book_id, _| live_ids.contains(book_id));
        for book in &mut self.books {
            if let Some(isbn) = self.isbn_by_book_id.get(&book.book_id) {
                book.isbn = isbn.clone();
            }
        }
        self.bump_revision();
        Ok(())
    }

    fn build_books(books: Vec<BookEntity>, notes: Vec<NoteEntity>) -> Vec<LibraryBook> {
        let mut active: Vec<BookEntity> = books
            .into_iter()
            .filter(|book| !book.is_deleted)
            .collect();
        active.sort_by(|a, b| {
            b.imported_at
                .cmp(&a.imported_at)
                .then_with(|| a.book_id.cmp(&b.book_id))
        });
        let live_ids: HashSet<i64> = active.iter().map(|book| book.book_id).collect();

        let mut notes_by_book: HashMap<i64, Vec<LibraryNote>> = HashMap::new();
        for note in notes.into_iter().filter(|note| !note.is_deleted) {
            if !live_ids.contains(&note.book_id) {
                continue;
            }
            notes_by_book.entry(note.book_id).or_default().push(LibraryNote {
                note_id: note.note_id,
                chapter_index: note.chapter_index,
                style_type: note.style_type,
                selected_text: note.selected_text,
                note_text: note.note_text,
            });
        }
        for book_notes in notes_by_book.values_mut() {
            book_notes.sort_by(|a, b| {
                a.chapter_index
                    .cmp(&b.chapter_index)
                    .then_with(|| a.note_id.cmp(&b.note_id))
            });
        }

        active
            .into_iter()
            .map(|book| {
                let notes = notes_by_book.remove(&book.book_id).unwrap_or_default();
                LibraryBook {
                    book_id: book.book_id,
                    title: book.title,
                    author: book.author,
                    isbn: String::new(),
                    category_id: book.category_id,
                    zone: book.zone,
                    color_hex: book.category_color_hex,
                    spine_width_mm: book.spine_width_mm,
                    spine_height_mm: book.spine_height_mm,
                    progress: book.progress,
                    chapter_index: book.chapter_index,
                    char_offset: book.char_offset,
                    status: book.status,
                    is_pinned: book.is_pinned,
                    content_hash: book.content_hash,
                    source_device: book.source_device,
                    cover_path: book.cover_path,
                    imported_at: book.imported_at,
                    updated_at: book.updated_at,
                    notes,
                    shelf_slot: book.shelf_slot,
                }
            })
            .collect()
    }

    /// Records ISBN metadata discovered during import without altering the
    /// database schema. Existing valid ISBN values are kept for the session.
    pub fn set_isbn(&mut self, book_id: i64, isbn: impl Into<String>) {
        let isbn = isbn.into();
        let trimmed = isbn.trim();
        let changed = if trimmed.is_empty() {
            self.isbn_by_book_id.remove(&book_id).is_some()
        } else if self.isbn_by_book_id.get(&book_id).map(String::as_str) != Some(trimmed) {
            self.isbn_by_book_id
                .insert(book_id, trimmed.to_owned());
            true
        } else {
            false
        };
        if let Some(book) = self.books.iter_mut().find(|book| book.book_id == book_id) {
            book.isbn = trimmed.to_owned();
        }
        if changed {
            self.bump_revision();
        }
    }

    /// Applies ISBN metadata from a completed background import report.
    pub fn apply_import_report(&mut self, report: &ImportReport) {
        for imported in &report.imported {
            if !imported.isbn.trim().is_empty() {
                self.set_isbn(imported.book_id, imported.isbn.clone());
            }
        }
    }

    /// Streams one freshly committed imported book into the live catalog and
    /// returns its category id when the catalog actually changed.
    pub fn apply_imported_book(&mut self, imported: &ImportedBook) -> Option<u32> {
        if self.books.iter().any(|book| book.book_id == imported.book_id) {
            return None;
        }
        let isbn = imported.isbn.trim().to_owned();
        if !isbn.is_empty() {
            self.isbn_by_book_id
                .insert(imported.book_id, isbn.clone());
        }
        let book = LibraryBook {
            book_id: imported.book_id,
            title: imported.title.clone(),
            author: imported.author.clone(),
            isbn,
            category_id: imported.category_id,
            zone: imported.zone.clone(),
            color_hex: imported.category_color_hex.clone(),
            spine_width_mm: imported.spine_width_mm,
            spine_height_mm: imported.spine_height_mm,
            progress: 0.0,
            chapter_index: 0,
            char_offset: 0,
            status: "UNREAD".to_owned(),
            is_pinned: false,
            content_hash: imported.content_hash.clone(),
            source_device: imported.source_device.clone(),
            cover_path: None,
            imported_at: imported.imported_at,
            updated_at: imported.updated_at,
            notes: Vec::new(),
            shelf_slot: None,
        };
        let position = self.books.partition_point(|existing| {
            existing.imported_at > book.imported_at
                || (existing.imported_at == book.imported_at
                    && existing.book_id < book.book_id)
        });
        self.books.insert(position, book);
        self.bump_revision();
        u32::try_from(imported.category_id).ok()
    }

    pub fn revision(&self) -> u64 {
        self.revision
    }

    pub fn books(&self) -> &[LibraryBook] {
        &self.books
    }

    pub fn book(&self, book_id: i64) -> Option<&LibraryBook> {
        self.books.iter().find(|book| book.book_id == book_id)
    }

    /// Always returns all 21 fixed categories in canonical id order, including
    /// zero-count categories, so the index legend stays stable.
    pub fn category_stats(&self) -> Vec<CategoryStat> {
        vplib_scene::CATEGORIES
            .iter()
            .map(|spec| {
                let mut stat = CategoryStat {
                    category_id: spec.id as i32,
                    name: spec.name.to_owned(),
                    zone: spec.zone.as_str().to_owned(),
                    color_hex: spec.color_hex().to_owned(),
                    total: 0,
                    unread: 0,
                    reading: 0,
                    finished: 0,
                };
                for book in &self.books {
                    if book.category_id as u32 != spec.id {
                        continue;
                    }
                    stat.total += 1;
                    match book.status.as_str() {
                        "READING" => stat.reading += 1,
                        "FINISHED" => stat.finished += 1,
                        _ => stat.unread += 1,
                    }
                }
                stat
            })
            .collect()
    }

    /// Pinned books shown by the central "常用书架" quick list.
    pub fn pinned_books(&self) -> Vec<&LibraryBook> {
        let mut pinned: Vec<&LibraryBook> = self
            .books
            .iter()
            .filter(|book| book.is_pinned)
            .collect();
        pinned.sort_by(|a, b| {
            b.updated_at
                .cmp(&a.updated_at)
                .then_with(|| a.title.cmp(&b.title))
                .then_with(|| a.book_id.cmp(&b.book_id))
        });
        pinned
    }

    fn bump_revision(&mut self) {
        self.revision = self.revision.wrapping_add(1).max(1);
    }
}

/// Canonical shelf bay grid shared with Android (15 columns x 15 tiers) so
/// persisted tier-major `shelf_slot` indices mean the same cell on both ends.
pub const CANONICAL_SHELF_SLOTS: i32 = (L2_SHELF_COLUMNS * L2_SHELF_TIERS) as i32;

/// Collects one category's books as display spines in shelf order.
fn shelf_spines(catalog: &LibraryCatalog, category_id: u32) -> Vec<SpineBook> {
    let mut books: Vec<&LibraryBook> = catalog
        .books()
        .iter()
        .filter(|book| book.category_id as u32 == category_id)
        .collect();
    books.sort_by(|a, b| {
        a.imported_at
            .cmp(&b.imported_at)
            .then_with(|| a.book_id.cmp(&b.book_id))
    });
    let mut spines = Vec::with_capacity(books.len());
    for book in books {
        let Ok(book_id) = u64::try_from(book.book_id) else {
            continue;
        };
        if book_id == 0 {
            continue;
        }
        let width = (book.spine_width_mm as f32).clamp(SPINE_MIN_WIDTH_MM, SPINE_MAX_WIDTH_MM);
        let height = (book.spine_height_mm as f32).clamp(80.0, L2_SHELF_HEIGHT_MM);
        let slot = book
            .shelf_slot
            .filter(|slot| (0..CANONICAL_SHELF_SLOTS).contains(slot))
            .and_then(|slot| usize::try_from(slot).ok());
        spines.push(SpineBook::with_slot(book_id, width, height, slot));
    }
    spines
}

/// Uses the canonical 15x15 shelf grid shared with Android so persisted
/// tier-major `shelf_slot` indices map to the same cell on both platforms.
fn choose_shelf_config(_topology: &LibraryTopology, _catalog: &LibraryCatalog) -> ShelfLayoutConfig {
    ShelfLayoutConfig {
        columns: L2_SHELF_COLUMNS,
        tiers: L2_SHELF_TIERS,
        ..ShelfLayoutConfig::default()
    }
}

/// Errors returned by desktop workspace navigation and classification.
#[derive(Debug, Error)]
pub enum WorkspaceError {
    #[error("database error: {0}")]
    Database(#[from] DbError),
    #[error("shelf layout error: {0}")]
    Shelf(#[from] L2ShelfError),
    #[error("scene transition error: {0}")]
    Transition(#[from] TransitionError),
    #[error("book {0} was not found")]
    BookNotFound(i64),
    #[error("book {0} is deleted")]
    BookDeleted(i64),
    #[error("category {0} is not one of the 21 fixed categories")]
    UnknownCategory(i32),
    #[error("shelf slot {0} is outside the canonical 0..225 bay grid")]
    InvalidShelfSlot(i32),
    #[error("this action is not available in the current scene state")]
    InvalidScene,
    #[error("book {requested} is not the selected book ({selected:?})")]
    WrongSelectedBook {
        requested: i64,
        selected: Option<i64>,
    },
}

/// Pure host-side controller for workspace navigation, detail and reading
/// transitions. It owns the L1 camera, scene state machine, L2 shelf deck and
/// catalog so both the winit event loop and headless tests exercise the same
/// interaction path.
#[derive(Debug)]
pub struct WorkspaceController {
    pub topology: LibraryTopology,
    pub camera: L1Camera,
    pub scene: SceneTransition,
    pub deck: L2ShelfDeck,
    pub catalog: LibraryCatalog,
    pub highlighted_book_id: Option<i64>,
    pub highlighted_category_id: Option<i32>,
    /// Zoom/pan of the L2 frontal shelf bay (wheel zoom + drag pan).
    pub l2_view: l2_shelf::L2ShelfView,
    /// Active L2 spine drag (book following the cursor to a new bay slot).
    pub l2_book_drag: Option<l2_shelf::L2SpineDrag>,
    /// Managed copies directory used to resolve `SceneAction::RequestOpenBook`.
    books_dir: PathBuf,
    /// External hand-off actions emitted by the V2.0 library host.
    pending_scene_actions: Vec<SceneAction>,
    viewport_width: f32,
    viewport_height: f32,
}

impl WorkspaceController {
    pub fn new(
        viewport_width: f32,
        viewport_height: f32,
        catalog: LibraryCatalog,
    ) -> Result<Self, WorkspaceError> {
        let books_dir = crate::db::default_db_path()
            .parent()
            .map(|parent| parent.join("books"))
            .unwrap_or_else(|| PathBuf::from("books"));
        Self::new_with_books_dir(viewport_width, viewport_height, catalog, books_dir)
    }

    pub fn new_with_books_dir(
        viewport_width: f32,
        viewport_height: f32,
        catalog: LibraryCatalog,
        books_dir: PathBuf,
    ) -> Result<Self, WorkspaceError> {
        let viewport_width = sanitize_dimension(viewport_width);
        let viewport_height = sanitize_dimension(viewport_height);
        let topology = LibraryTopology::generate_l1();
        let mut camera = L1Camera::new(topology.bounds);
        camera.fit_overview(&topology.bounds, viewport_width / viewport_height);
        let scene = SceneTransition::from_l1_camera(&camera);

        let config = choose_shelf_config(&topology, &catalog);
        let deck = L2ShelfDeck::new(&topology, config)?;
        let mut controller = Self {
            topology,
            camera,
            scene,
            deck,
            catalog,
            highlighted_book_id: None,
            highlighted_category_id: None,
            l2_view: l2_shelf::L2ShelfView::default(),
            l2_book_drag: None,
            books_dir,
            pending_scene_actions: Vec::new(),
            viewport_width,
            viewport_height,
        };
        controller.reload_deck()?;
        Ok(controller)
    }

    /// Drains external scene actions emitted since the previous frame.
    pub fn take_scene_actions(&mut self) -> Vec<SceneAction> {
        std::mem::take(&mut self.pending_scene_actions)
    }

    pub fn viewport(&self) -> (f32, f32) {
        (self.viewport_width, self.viewport_height)
    }

    pub fn resize(&mut self, width: u32, height: u32) {
        if width > 0 && height > 0 {
            self.viewport_width = width as f32;
            self.viewport_height = height as f32;
        }
    }

    pub fn aspect(&self) -> f32 {
        (self.viewport_width / self.viewport_height).clamp(0.25, 8.0)
    }

    /// Rebuilds every category-zone shelf layout from the current catalog.
    pub fn reload_deck(&mut self) -> Result<(), WorkspaceError> {
        let config = choose_shelf_config(&self.topology, &self.catalog);
        if config != self.deck.config() {
            let current_shelf = self.deck.current_shelf_id();
            let mut deck = L2ShelfDeck::new(&self.topology, config)?;
            let _ = deck.set_current_shelf(current_shelf);
            self.deck = deck;
        }
        let groups: Vec<(u64, u32)> = self
            .topology
            .shelf_groups
            .iter()
            .map(|group| (group.id, group.category_id))
            .collect();
        for (shelf_id, category_id) in groups {
            self.reload_shelf(shelf_id, category_id)?;
        }
        Ok(())
    }

    /// Rebuilds a single category shelf from the current catalog, leaving all
    /// other shelves untouched (used after incremental sync / import updates).
    /// Spines that no longer fit in the bay stay in the catalog and are still
    /// reachable from search and pinned shelves instead of failing the reload.
    fn reload_shelf(&mut self, shelf_id: u64, category_id: u32) -> Result<(), WorkspaceError> {
        let spines = shelf_spines(&self.catalog, category_id);
        match self.deck.load_books(shelf_id, &spines) {
            Ok(()) => return Ok(()),
            Err(L2ShelfError::ShelfOverflow { .. }) => {}
            Err(error) => return Err(error.into()),
        }
        // Overflow: binary-search the longest prefix of spines that fits.
        let mut lo = 0_usize;
        let mut hi = spines.len();
        while lo + 1 < hi {
            let mid = lo + (hi - lo) / 2;
            match self.deck.load_books(shelf_id, &spines[..mid]) {
                Ok(()) => lo = mid,
                Err(L2ShelfError::ShelfOverflow { .. }) => hi = mid,
                Err(error) => return Err(error.into()),
            }
        }
        self.deck.load_books(shelf_id, &spines[..lo])?;
        Ok(())
    }

    /// Applies a reader-reported progress update from the shared database and
    /// refreshes only the affected category shelf (ribbon/glow update without
    /// rebuilding the whole 3D scene).
    pub fn refresh_book_ribbon(
        &mut self,
        book_id: i64,
        database: &Database,
    ) -> Result<bool, WorkspaceError> {
        let Some(entity) = database.load_book(book_id)? else {
            return Ok(false);
        };
        let Some(book) = self
            .catalog
            .books
            .iter_mut()
            .find(|book| book.book_id == book_id)
        else {
            return Ok(false);
        };
        book.progress = entity.progress;
        book.chapter_index = entity.chapter_index;
        book.char_offset = entity.char_offset;
        book.status = entity.status.clone();
        book.updated_at = entity.updated_at;
        let category_id = u32::try_from(book.category_id).unwrap_or(0);
        self.catalog.revision = self.catalog.revision.wrapping_add(1);
        if let Some(group) = self.topology.shelf_for_category(category_id) {
            let shelf_id = group.id;
            self.reload_shelf(shelf_id, category_id)?;
        }
        Ok(true)
    }

    /// Reloads the catalog after a sync session and refreshes only the 3D
    /// shelves whose category appears in `report.affected_category_ids`.
    pub fn reload_after_sync(
        &mut self,
        database: &Database,
        report: &SyncReport,
    ) -> Result<(), WorkspaceError> {
        self.catalog.reload_from_database(database)?;
        let mut categories: Vec<u32> = report
            .affected_category_ids
            .iter()
            .filter_map(|category_id| u32::try_from(*category_id).ok())
            .collect();
        categories.sort_unstable();
        categories.dedup();
        for category_id in categories {
            if let Some(group) = self.topology.shelf_for_category(category_id) {
                self.reload_shelf(group.id, category_id)?;
            }
        }
        if let Some(book_id) = self.highlighted_book_id {
            if self.catalog.book(book_id).is_none() {
                self.highlighted_book_id = None;
            }
        }
        if let Some(book_id) = self.detail_book_id() {
            if self.catalog.book(book_id).is_none() {
                let _ = self.scene.request_back();
            }
        }
        Ok(())
    }

    /// Opens the service-desk search overlay and requests text-field focus.
    pub fn open_service_desk(&mut self, overlay: &mut OverlayState) {
        overlay.open_search();
        overlay.book_detail.reclassify_open = false;
    }

    /// Closes the service-desk search overlay.
    pub fn close_service_desk(&mut self, overlay: &mut OverlayState) {
        overlay.search_open = false;
        overlay.search.focus_requested = false;
    }

    /// Flies from L1/L2 to the selected category's shelf group and highlights it.
    pub fn focus_category(
        &mut self,
        category_id: i32,
        overlay: &mut OverlayState,
    ) -> Result<u64, WorkspaceError> {
        let category_u32 =
            u32::try_from(category_id).map_err(|_| WorkspaceError::UnknownCategory(category_id))?;
        if category_spec(category_u32).is_none() {
            return Err(WorkspaceError::UnknownCategory(category_id));
        }
        let shelf_id = self
            .topology
            .shelf_for_category(category_u32)
            .ok_or(WorkspaceError::UnknownCategory(category_id))?
            .id;
        self.scene
            .jump_to_shelf(&self.topology, shelf_id, self.aspect())?;
        self.deck.set_current_shelf(shelf_id)?;
        self.highlighted_category_id = Some(category_id);
        self.highlighted_book_id = None;
        overlay.category_panel.highlighted_category_id = Some(category_id);
        overlay.book_detail.reclassify_open = false;
        Ok(shelf_id)
    }

    /// Flies to a book's category shelf, highlights its spine and closes the
    /// service-desk overlay (used by search results and pinned shortcuts).
    pub fn focus_book(
        &mut self,
        book_id: i64,
        overlay: &mut OverlayState,
    ) -> Result<(i32, u64), WorkspaceError> {
        let (category_id, shelf_id) = {
            let book = self
                .catalog
                .book(book_id)
                .ok_or(WorkspaceError::BookNotFound(book_id))?;
            let category_u32 = u32::try_from(book.category_id)
                .map_err(|_| WorkspaceError::UnknownCategory(book.category_id))?;
            if category_spec(category_u32).is_none() {
                return Err(WorkspaceError::UnknownCategory(book.category_id));
            }
            let shelf_id = self
                .topology
                .shelf_for_category(category_u32)
                .ok_or(WorkspaceError::UnknownCategory(book.category_id))?
                .id;
            (book.category_id, shelf_id)
        };
        self.scene
            .jump_to_shelf(&self.topology, shelf_id, self.aspect())?;
        self.deck.set_current_shelf(shelf_id)?;
        self.highlighted_book_id = Some(book_id);
        self.highlighted_category_id = Some(category_id);
        overlay.category_panel.highlighted_category_id = Some(category_id);
        overlay.search_open = false;
        overlay.search.focus_requested = false;
        overlay.book_detail.reclassify_open = false;
        Ok((category_id, shelf_id))
    }

    /// Book id whose detail card is currently shown after an L2 pull.
    pub fn detail_book_id(&self) -> Option<i64> {
        if self.scene.state() != SceneState::BookPulledOut
            || self.scene.direction() != TransitionDirection::Forward
        {
            return None;
        }
        self.scene
            .book_id()
            .and_then(|book_id| i64::try_from(book_id).ok())
    }

    pub fn detail_book(&self) -> Option<&LibraryBook> {
        let book_id = self.detail_book_id()?;
        self.catalog.book(book_id)
    }

    /// True when the 250 ms pull-out animation has finished and the "开始阅读"
    /// button may open the book into L3.
    pub fn book_detail_ready(&self) -> bool {
        self.detail_book_id().is_some()
            && self.scene.book_pull_progress() >= 1.0 - 1.0e-4
            && !self.scene.is_animating()
    }

    /// Emits the V2.0 `SceneAction::RequestOpenBook` hand-off instead of
    /// switching the library scene into an internal L3 reading state.
    pub fn start_reading(
        &mut self,
        book_id: i64,
        overlay: &mut OverlayState,
    ) -> Result<(), WorkspaceError> {
        if self.scene.state() != SceneState::BookPulledOut
            || self.scene.direction() != TransitionDirection::Forward
            || !self.book_detail_ready()
        {
            return Err(WorkspaceError::InvalidScene);
        }
        let selected = self
            .scene
            .book_id()
            .and_then(|selected| i64::try_from(selected).ok());
        if selected != Some(book_id) {
            return Err(WorkspaceError::WrongSelectedBook {
                requested: book_id,
                selected,
            });
        }
        let book = self
            .catalog
            .book(book_id)
            .ok_or(WorkspaceError::BookNotFound(book_id))?;
        let file_path = crate::importer::find_managed_book_path(
            &self.books_dir,
            &book.content_hash,
        )
        .unwrap_or_else(|| {
            self.books_dir
                .join(format!("{}.txt", book.content_hash))
        });
        let progress = if book.progress.is_finite() {
            book.progress.clamp(0.0, 1.0) as f32
        } else {
            0.0
        };
        let action = SceneAction::request_open_book(
            u64::try_from(book_id).unwrap_or(0),
            file_path.to_string_lossy().into_owned(),
            progress,
        );
        self.pending_scene_actions.push(action);
        overlay.book_detail.reclassify_open = false;
        overlay.status_message = None;
        Ok(())
    }

    /// Returns the currently pulled book to its shelf (detail "放回书架").
    pub fn reshelve_selected(&mut self, overlay: &mut OverlayState) -> Result<(), WorkspaceError> {
        if self.scene.state() != SceneState::BookPulledOut
            || self.scene.direction() != TransitionDirection::Forward
        {
            return Err(WorkspaceError::InvalidScene);
        }
        self.scene.request_back()?;
        overlay.book_detail.reclassify_open = false;
        Ok(())
    }

    /// Returns the local shelf-bay pixel coordinate at the centre of a spine
    /// in the currently displayed shelf layout.
    pub fn spine_center_px(&self, book_id: i64) -> Option<(f32, f32)> {
        let target = u64::try_from(book_id).ok()?;
        let layout = self.deck.current_layout()?;
        for slot in &layout.slots {
            for span in &slot.books {
                if span.book_id == target {
                    let x = slot.origin_x_px + (span.start_px + span.end_px) * 0.5;
                    let y = slot.origin_y_px + slot.height_px * 0.5;
                    return Some((x, y));
                }
            }
        }
        None
    }

    /// Checks whether a book currently occupies a shelf bay layout.
    pub fn shelf_contains_book(&self, shelf_id: u64, book_id: i64) -> bool {
        let Ok(target) = u64::try_from(book_id) else {
            return false;
        };
        self.deck
            .shelf_layout(shelf_id)
            .map(|layout| {
                layout
                    .slots
                    .iter()
                    .any(|slot| slot.books.iter().any(|span| span.book_id == target))
            })
            .unwrap_or(false)
    }

    /// Persists a manual classification change and reflows the 3D shelves.
    pub fn reclassify_book(
        &mut self,
        database: &mut Database,
        device_id: &str,
        book_id: i64,
        category_id: i32,
        now_ms: i64,
        overlay: &mut OverlayState,
    ) -> Result<(), WorkspaceError> {
        let category_u32 =
            u32::try_from(category_id).map_err(|_| WorkspaceError::UnknownCategory(category_id))?;
        let spec = category_spec(category_u32).ok_or(WorkspaceError::UnknownCategory(category_id))?;
        let mut entity = database
            .load_book(book_id)?
            .ok_or(WorkspaceError::BookNotFound(book_id))?;
        if entity.is_deleted {
            return Err(WorkspaceError::BookDeleted(book_id));
        }
        let changed = entity.category_id != category_id;
        if changed {
            entity.category_id = category_id;
            entity.zone = spec.zone.as_str().to_owned();
            entity.category_color_hex = spec.color_hex().to_owned();
            entity.updated_at = now_ms;
            entity.sync_version = entity.sync_version.max(1).saturating_add(1);
            database.upsert_book(&entity, device_id, now_ms)?;
            self.catalog.reload_from_database(database)?;
            self.reload_deck()?;
        }

        self.highlighted_category_id = Some(category_id);
        self.highlighted_book_id = None;
        overlay.category_panel.highlighted_category_id = Some(category_id);
        overlay.book_detail.reclassify_open = false;
        if self.scene.state() == SceneState::BookPulledOut
            && self.scene.book_id() == Some(book_id as u64)
        {
            let _ = self.scene.request_back();
        }
        overlay.status_message = Some(if changed {
            format!(
                "已将《{}》调整至 {} 区 · {}",
                entity.title,
                spec.zone.as_str(),
                spec.name
            )
        } else {
            format!("《{}》已属于 {} 区 · {}", entity.title, spec.zone.as_str(), spec.name)
        });
        Ok(())
    }

    /// Persists a manual L2 spine drag result into `books.shelf_slot` and
    /// reflows the shelves. A bay cell holds multiple spines side by side, so
    /// dropping onto an occupied cell appends the dragged book there instead
    /// of evicting/swapping the existing books. Only the dragged book is
    /// mutated; it increments `sync_version` and appends a `book` UPSERT row
    /// to `sync_log` via `Database::upsert_book`.
    #[allow(clippy::too_many_arguments)]
    pub fn move_book_to_slot(
        &mut self,
        database: &mut Database,
        device_id: &str,
        book_id: i64,
        target_slot: i32,
        now_ms: i64,
        overlay: &mut OverlayState,
    ) -> Result<(), WorkspaceError> {
        if !(0..CANONICAL_SHELF_SLOTS).contains(&target_slot) {
            return Err(WorkspaceError::InvalidShelfSlot(target_slot));
        }
        let mut entity = database
            .load_book(book_id)?
            .ok_or(WorkspaceError::BookNotFound(book_id))?;
        if entity.is_deleted {
            return Err(WorkspaceError::BookDeleted(book_id));
        }
        let current_slot = entity
            .shelf_slot
            .or_else(|| {
                let category_id = u32::try_from(entity.category_id).ok()?;
                let shelf_id = self.topology.shelf_for_category(category_id)?.id;
                let slot = self.deck.shelf_layout(shelf_id)?.slot_of_book(book_id as u64)?;
                i32::try_from(slot).ok()
            });
        if current_slot == Some(target_slot)
            && entity.shelf_slot == Some(target_slot)
        {
            overlay.status_message = Some(format!(
                "《{}》已在第 {} 层第 {} 列",
                entity.title,
                target_slot / L2_SHELF_COLUMNS as i32 + 1,
                target_slot % L2_SHELF_COLUMNS as i32 + 1
            ));
            return Ok(());
        }

        entity.shelf_slot = Some(target_slot);
        entity.updated_at = now_ms;
        entity.sync_version = entity.sync_version.max(1).saturating_add(1);
        database.upsert_book(&entity, device_id, now_ms)?;
        self.catalog.reload_from_database(database)?;
        self.reload_deck()?;
        self.highlighted_book_id = Some(book_id);
        self.highlighted_category_id = Some(entity.category_id);
        overlay.category_panel.highlighted_category_id = Some(entity.category_id);
        overlay.status_message = Some(format!(
            "已将《{}》移动到第 {} 层第 {} 列并写入同步日志",
            entity.title,
            target_slot / L2_SHELF_COLUMNS as i32 + 1,
            target_slot % L2_SHELF_COLUMNS as i32 + 1
        ));
        Ok(())
    }

    /// Toggles whether a book appears in the central "常用书架" shortcut list.
    pub fn toggle_pinned_book(
        &mut self,
        database: &mut Database,
        device_id: &str,
        book_id: i64,
        now_ms: i64,
        overlay: &mut OverlayState,
    ) -> Result<bool, WorkspaceError> {
        let mut entity = database
            .load_book(book_id)?
            .ok_or(WorkspaceError::BookNotFound(book_id))?;
        if entity.is_deleted {
            return Err(WorkspaceError::BookDeleted(book_id));
        }
        entity.is_pinned = !entity.is_pinned;
        entity.updated_at = now_ms;
        entity.sync_version = entity.sync_version.max(1).saturating_add(1);
        database.upsert_book(&entity, device_id, now_ms)?;
        self.catalog.reload_from_database(database)?;
        self.reload_deck()?;
        if self.highlighted_book_id == Some(book_id) {
            // Pinning does not move the book between category shelves.
        }
        let pinned = entity.is_pinned;
        overlay.status_message = Some(if pinned {
            format!("已将《{}》加入常用书架", entity.title)
        } else {
            format!("已将《{}》移出常用书架", entity.title)
        });
        Ok(pinned)
    }

    /// Persists the final reading position/status of an L3 session (T43) and
    /// refreshes the catalog, shelf deck, reading ribbon status and pinned
    /// "常用书架" ordering. The book upsert appends a `book` entry to `sync_log`.
    #[allow(clippy::too_many_arguments)]
    pub fn finish_reading_session(
        &mut self,
        database: &mut Database,
        device_id: &str,
        book_id: i64,
        chapter_index: i32,
        char_offset: i32,
        progress_value: f64,
        now_ms: i64,
        overlay: &mut OverlayState,
    ) -> Result<(), WorkspaceError> {
        let mut entity = database
            .load_book(book_id)?
            .ok_or(WorkspaceError::BookNotFound(book_id))?;
        if entity.is_deleted {
            return Err(WorkspaceError::BookDeleted(book_id));
        }
        let progress = if progress_value.is_finite() {
            progress_value.clamp(0.0, 1.0)
        } else {
            0.0
        };
        let status = if progress >= 0.999 { "FINISHED" } else { "READING" };
        entity.progress = progress;
        entity.chapter_index = chapter_index.max(0);
        entity.char_offset = char_offset.max(0);
        entity.status = status.to_owned();
        entity.updated_at = now_ms;
        entity.sync_version = entity.sync_version.max(1).saturating_add(1);
        database.upsert_book(&entity, device_id, now_ms)?;
        self.catalog.reload_from_database(database)?;
        self.reload_deck()?;
        self.highlighted_book_id = Some(book_id);
        self.highlighted_category_id = Some(entity.category_id);
        overlay.category_panel.highlighted_category_id = Some(entity.category_id);
        overlay.status_message = Some(if status == "FINISHED" {
            format!("已读完《{}》，书架已更新并写入同步日志", entity.title)
        } else {
            format!("已保存《{}》的阅读进度与批注并写入同步日志", entity.title)
        });
        Ok(())
    }

    /// Keeps transient overlay flags aligned with the current scene frame.
    pub fn sync_overlay(&mut self, overlay: &mut OverlayState) {
        if self.scene.state() == SceneState::OverviewL1 {
            self.highlighted_book_id = None;
            self.highlighted_category_id = None;
        }
        overlay.category_panel.highlighted_category_id = self.highlighted_category_id;
        if self.detail_book_id().is_none() {
            overlay.book_detail.reclassify_open = false;
        }
        if !overlay.search_open {
            overlay.search.focus_requested = false;
        }
    }

    /// Advances camera/scene and shelf-pull animations together. Hosts call
    /// this once per frame before drawing the workspace overlays.
    pub fn advance(&mut self, dt_seconds: f32) {
        self.scene.update(dt_seconds);
        self.deck.update(dt_seconds);
        match self.scene.state() {
            SceneState::ShelfViewL2 => self.l2_view.sync_shelf(self.deck.current_shelf_id()),
            SceneState::OverviewL1 => self.l2_view.reset(),
            _ => {}
        }
    }

    /// Dispatches a UI-emitted workspace action through the same navigation
    /// and persistence paths used by keyboard/mouse input and tests.
    pub fn apply_workspace_action(
        &mut self,
        action: WorkspaceAction,
        database: &mut Database,
        device_id: &str,
        overlay: &mut OverlayState,
    ) -> Result<(), WorkspaceError> {
        match action {
            WorkspaceAction::CloseServiceDesk => {
                self.close_service_desk(overlay);
                Ok(())
            }
            WorkspaceAction::SelectSearchHit { book_id }
            | WorkspaceAction::SelectPinnedBook { book_id } => {
                self.focus_book(book_id, overlay)?;
                overlay.status_message = None;
                Ok(())
            }
            WorkspaceAction::SelectCategory { category_id } => {
                self.focus_category(category_id, overlay)?;
                overlay.status_message = None;
                Ok(())
            }
            WorkspaceAction::StartReading { book_id } => self.start_reading(book_id, overlay),
            WorkspaceAction::ReclassifyBook {
                book_id,
                category_id,
            } => self.reclassify_book(
                database,
                device_id,
                book_id,
                category_id,
                unix_time_ms(),
                overlay,
            ),
            WorkspaceAction::TogglePinnedBook { book_id } => {
                let _ = self.toggle_pinned_book(
                    database,
                    device_id,
                    book_id,
                    unix_time_ms(),
                    overlay,
                )?;
                Ok(())
            }
            WorkspaceAction::ReshelveSelectedBook | WorkspaceAction::CloseBookDetail => {
                self.reshelve_selected(overlay)
            }
        }
    }

    /// Incrementally reloads catalog + affected shelf decks while a background
    /// import batch is still running so category counts stream into the UI.
    /// Only categories whose book set changed are rebuilt, keeping the UI
    /// thread work small enough to stay responsive during a large import.
    pub fn reload_catalog_incremental(
        &mut self,
        database: &Database,
    ) -> Result<(), WorkspaceError> {
        let previous: HashMap<i64, i32> = self
            .catalog
            .books()
            .iter()
            .map(|book| (book.book_id, book.category_id))
            .collect();
        self.catalog.reload_from_database(database)?;
        let mut changed_categories: HashSet<u32> = HashSet::new();
        let mut seen: HashSet<i64> = HashSet::with_capacity(self.catalog.books().len());
        for book in self.catalog.books() {
            seen.insert(book.book_id);
            if previous.get(&book.book_id).copied() != Some(book.category_id) {
                if let Ok(category_id) = u32::try_from(book.category_id) {
                    changed_categories.insert(category_id);
                }
            }
        }
        for (book_id, category_id) in previous {
            if !seen.contains(&book_id) {
                if let Ok(category_id) = u32::try_from(category_id) {
                    changed_categories.insert(category_id);
                }
            }
        }
        self.reload_changed_categories(&changed_categories)
    }

    /// Streams a single imported book into the catalog and rebuilds only its
    /// category shelf (or every shelf if the shelf grid must grow a column).
    pub fn apply_imported_book(&mut self, imported: &ImportedBook) -> Result<(), WorkspaceError> {
        let mut changed = HashSet::new();
        if let Some(category_id) = self.catalog.apply_imported_book(imported) {
            changed.insert(category_id);
        }
        self.reload_changed_categories(&changed)
    }

    /// Coalesced streaming refresh for a throttled batch of imported books:
    /// inserts all of them into the in-memory catalog, then rebuilds each
    /// affected category shelf at most once.
    pub fn apply_imported_books(
        &mut self,
        imported: &[ImportedBook],
    ) -> Result<(), WorkspaceError> {
        let mut changed = HashSet::new();
        for book in imported {
            if let Some(category_id) = self.catalog.apply_imported_book(book) {
                changed.insert(category_id);
            }
        }
        self.reload_changed_categories(&changed)
    }

    fn reload_changed_categories(
        &mut self,
        changed_categories: &HashSet<u32>,
    ) -> Result<(), WorkspaceError> {
        if changed_categories.is_empty() {
            return Ok(());
        }
        let config = choose_shelf_config(&self.topology, &self.catalog);
        if config != self.deck.config() {
            return self.reload_deck();
        }
        let shelves: Vec<(u64, u32)> = self
            .topology
            .shelf_groups
            .iter()
            .filter(|group| changed_categories.contains(&group.category_id))
            .map(|group| (group.id, group.category_id))
            .collect();
        for (shelf_id, category_id) in shelves {
            self.reload_shelf(shelf_id, category_id)?;
        }
        Ok(())
    }

    /// Reloads catalog + shelf decks after the background importer finished.
    pub fn reload_after_import(
        &mut self,
        database: &Database,
        report: &ImportReport,
    ) -> Result<(), WorkspaceError> {
        self.reload_catalog_incremental(database)?;
        self.catalog.apply_import_report(report);
        Ok(())
    }
}

/// Draws every workspace overlay owned by `OverlayState` in z-order: the
/// category legend / pinned shelf and pulled-book detail card sit above the
/// scene, and the global search window is drawn last in `Order::Foreground`
/// so it is never covered by either panel. All clicks are emitted as
/// [`WorkspaceAction`].
pub fn draw_overlays(
    ctx: &egui::Context,
    controller: &WorkspaceController,
    overlay: &mut OverlayState,
    actions: &mut Vec<WorkspaceAction>,
) {
    category_panel::draw(
        ctx,
        &mut overlay.category_panel,
        &controller.catalog,
        actions,
        controller.scene.state() == SceneState::OverviewL1,
    );
    book_detail::draw(
        ctx,
        &mut overlay.book_detail,
        controller.detail_book(),
        controller.book_detail_ready(),
        actions,
    );
    let search_open = overlay.search_open;
    service_desk::draw(
        ctx,
        search_open,
        &mut overlay.search,
        &controller.catalog,
        actions,
    );
}

/// Current Unix time in milliseconds (saturating at 0 on clock errors).
pub fn unix_time_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis().min(i64::MAX as u128) as i64)
        .unwrap_or(0)
}

fn sanitize_dimension(value: f32) -> f32 {
    if value.is_finite() && value > 0.0 {
        value
    } else {
        1.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::{BookEntity, Database, NoteEntity};
    use crate::input_mapper::{InputEffect, InputMapper, MappedKey};
    use vplib_scene::{
        shelf_view_pose_by_id, BOOK_PULL_DURATION, FLY_TO_SHELF_DURATION,
    };

    fn test_book(
        book_id: i64,
        title: &str,
        author: &str,
        category_id: i32,
        zone: &str,
        color_hex: &str,
        status: &str,
        imported_at: i64,
    ) -> BookEntity {
        BookEntity {
            book_id,
            title: title.to_owned(),
            author: author.to_owned(),
            category_id,
            zone: zone.to_owned(),
            category_color_hex: color_hex.to_owned(),
            spine_width_mm: 30,
            spine_height_mm: 210,
            progress: if status == "FINISHED" { 1.0 } else { 0.25 },
            chapter_index: 2,
            char_offset: 128,
            status: status.to_owned(),
            content_hash: format!("hash-{book_id}"),
            source_device: "test-device".to_owned(),
            imported_at,
            updated_at: imported_at,
            sync_version: 1,
            ..BookEntity::default()
        }
    }

    fn test_note(note_id: &str, book_id: i64, selected: &str, note: &str) -> NoteEntity {
        NoteEntity {
            note_id: note_id.to_owned(),
            book_id,
            chapter_index: 1,
            start_char_offset: 10,
            end_char_offset: 20,
            style_type: "highlight".to_owned(),
            selected_text: selected.to_owned(),
            note_text: note.to_owned(),
            created_at: 100,
            updated_at: 100,
            sync_version: 1,
            ..NoteEntity::default()
        }
    }

    fn open_temp_db() -> (tempfile::TempDir, Database) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("ui-test-library.db");
        let database = Database::open(path).unwrap();
        (dir, database)
    }

    #[test]
    fn service_desk_search_matches_title_author_isbn_and_notes() {
        let mut catalog = LibraryCatalog::from_records(
            vec![
                test_book(101, "Rust 编程", "Steve", 13, "D", "#7C3AED", "UNREAD", 300),
                test_book(102, "人类简史", "尤瓦尔", 2, "A", "#D97706", "READING", 200),
                test_book(103, "三体", "刘慈欣", 1, "A", "#D97706", "FINISHED", 100),
            ],
            vec![test_note(
                "note-1",
                102,
                "认知革命",
                "农业革命改变了人类社会的组织方式",
            )],
        );
        catalog.set_isbn(101, "978-7-111-12345-6");

        let title_hits = search_books(&catalog, "rust", SearchField::All);
        assert_eq!(title_hits.len(), 1);
        assert_eq!(title_hits[0].book_id, 101);
        assert_eq!(title_hits[0].matched_field, SearchField::Title);

        let author_hits = search_books(&catalog, "刘慈欣", SearchField::All);
        assert_eq!(author_hits.len(), 1);
        assert_eq!(author_hits[0].book_id, 103);
        assert_eq!(author_hits[0].matched_field, SearchField::Author);

        let isbn_hits = search_books(&catalog, "9787111123456", SearchField::All);
        assert_eq!(isbn_hits.len(), 1);
        assert_eq!(isbn_hits[0].book_id, 101);
        assert_eq!(isbn_hits[0].matched_field, SearchField::Isbn);

        let note_hits = search_books(&catalog, "农业革命", SearchField::All);
        assert_eq!(note_hits.len(), 1);
        assert_eq!(note_hits[0].book_id, 102);
        assert_eq!(note_hits[0].matched_field, SearchField::Notes);
        assert!(note_hits[0]
            .snippet
            .as_deref()
            .unwrap_or("")
            .contains("农业革命"));

        assert!(search_books(&catalog, "rust", SearchField::Notes).is_empty());
        assert!(search_books(&catalog, "不存在的词", SearchField::All).is_empty());

        let all_books = search_books(&catalog, "   ", SearchField::All);
        assert_eq!(all_books.len(), 3);
        assert!(all_books.iter().all(|hit| hit.matched_field == SearchField::All));
    }

    #[test]
    fn category_stats_always_cover_all_21_fixed_categories() {
        let catalog = LibraryCatalog::from_records(
            vec![
                test_book(1, "在读一", "甲", 1, "A", "#D97706", "READING", 1),
                test_book(2, "读完二", "乙", 1, "A", "#D97706", "FINISHED", 2),
                test_book(3, "工程书", "丙", 13, "D", "#7C3AED", "UNREAD", 3),
            ],
            Vec::new(),
        );
        let stats = catalog.category_stats();
        assert_eq!(stats.len(), vplib_scene::CATEGORY_COUNT);
        for (index, stat) in stats.iter().enumerate() {
            assert_eq!(stat.category_id, index as i32 + 1);
            let spec = vplib_scene::CATEGORIES[index];
            assert_eq!(stat.name, spec.name);
            assert_eq!(stat.zone, spec.zone.as_str());
            assert_eq!(stat.color_hex, spec.zone.color_hex());
        }
        assert_eq!(
            (
                stats[0].total,
                stats[0].unread,
                stats[0].reading,
                stats[0].finished
            ),
            (2, 0, 1, 1)
        );
        assert_eq!(
            (
                stats[12].total,
                stats[12].unread,
                stats[12].reading,
                stats[12].finished
            ),
            (1, 1, 0, 0)
        );
        assert!(stats
            .iter()
            .filter(|stat| stat.category_id != 1 && stat.category_id != 13)
            .all(|stat| stat.total == 0));
    }

    #[test]
    fn service_desk_search_to_l2_pull_detail_and_l3_reading_full_chain() {
        let (_dir, mut database) = open_temp_db();
        let book = test_book(
            42,
            "深入理解计算机系统",
            "Randal",
            13,
            "D",
            "#7C3AED",
            "UNREAD",
            500,
        );
        database.upsert_book(&book, "desktop-test", 500).unwrap();
        database
            .upsert_note(
                &test_note("note-cs", 42, "虚拟内存", "分页缓存与页表遍历"),
                "desktop-test",
                500,
            )
            .unwrap();
        let catalog = LibraryCatalog::from_database(&database).unwrap();
        let mut controller = WorkspaceController::new(1360.0, 910.0, catalog).unwrap();
        let mut overlay = OverlayState::default();
        let mut input = InputMapper::new(1360.0, 910.0);

        // Ctrl+F opens the service desk and focuses the live search field.
        let effect = input.on_key_pressed(
            MappedKey::CtrlF,
            false,
            &controller.topology,
            &mut controller.scene,
            &mut controller.deck,
            &mut overlay,
        );
        assert_eq!(effect, InputEffect::OpenSearch);
        assert!(overlay.search_open);
        assert!(overlay.search.focus_requested);

        overlay.search.query = "页表".to_owned();
        let hits = search_books(&controller.catalog, &overlay.search.query, overlay.search.field);
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].book_id, 42);
        assert_eq!(hits[0].matched_field, SearchField::Notes);

        // Selecting the result flies the L1 camera into category 13's L2 shelf.
        controller
            .apply_workspace_action(
                WorkspaceAction::SelectSearchHit { book_id: 42 },
                &mut database,
                "desktop-test",
                &mut overlay,
            )
            .unwrap();
        assert!(!overlay.search_open);
        assert_eq!(controller.scene.state(), SceneState::ShelfViewL2);
        let shelf_id = controller.topology.shelf_for_category(13).unwrap().id;
        assert_eq!(shelf_id, 112);
        assert_eq!(controller.scene.shelf_id(), Some(shelf_id));
        assert_eq!(controller.deck.current_shelf_id(), shelf_id);
        assert_eq!(controller.highlighted_book_id, Some(42));
        assert_eq!(controller.highlighted_category_id, Some(13));
        assert_eq!(overlay.category_panel.highlighted_category_id, Some(13));

        controller.advance(FLY_TO_SHELF_DURATION);
        assert_eq!(controller.scene.state(), SceneState::ShelfViewL2);
        assert_eq!(controller.scene.direction(), TransitionDirection::Forward);
        assert_eq!(
            controller.scene.camera_pose(),
            shelf_view_pose_by_id(&controller.topology, shelf_id, 1360.0 / 910.0).unwrap()
        );

        // The highlighted spine is present and pickable at its computed centre.
        assert!(controller.shelf_contains_book(shelf_id, 42));
        let (spine_x, spine_y) = controller.spine_center_px(42).expect("spine center");
        let pick = controller.deck.select_current_at(spine_x, spine_y).unwrap();
        assert_eq!(pick.book_id, 42);
        controller.scene.pull_book(pick.book_id).unwrap();
        assert_eq!(controller.scene.state(), SceneState::BookPulledOut);
        assert_eq!(controller.detail_book_id(), Some(42));
        assert_eq!(
            controller.detail_book().unwrap().title,
            "深入理解计算机系统"
        );
        assert!(!controller.book_detail_ready());

        // Start Reading cannot skip the 250 ms pull-out animation.
        let early = controller.apply_workspace_action(
            WorkspaceAction::StartReading { book_id: 42 },
            &mut database,
            "desktop-test",
            &mut overlay,
        );
        assert!(matches!(early, Err(WorkspaceError::InvalidScene)));

        controller.advance(BOOK_PULL_DURATION);
        assert!(controller.book_detail_ready());
        assert!(controller.deck.pull_pose().unwrap().completed);

        controller
            .apply_workspace_action(
                WorkspaceAction::StartReading { book_id: 42 },
                &mut database,
                "desktop-test",
                &mut overlay,
            )
            .unwrap();
        assert_eq!(controller.scene.state(), SceneState::BookPulledOut);
        assert!(!overlay.book_detail.reclassify_open);
        let actions = controller.take_scene_actions();
        assert_eq!(actions.len(), 1);
        match &actions[0] {
            SceneAction::RequestOpenBook {
                book_id,
                file_path,
                progress,
            } => {
                assert_eq!(*book_id, 42);
                assert!(file_path.ends_with("hash-42.txt"));
                assert!((*progress - 0.25).abs() < 1e-6);
            }
        }
        assert!(controller.take_scene_actions().is_empty());
    }

    #[test]
    fn category_legend_selection_flies_to_category_shelf_in_l2() {
        let (_dir, mut database) = open_temp_db();
        let book = test_book(7, "算法导论", "Cormen", 13, "D", "#7C3AED", "UNREAD", 10);
        database.upsert_book(&book, "desktop-test", 10).unwrap();
        let catalog = LibraryCatalog::from_database(&database).unwrap();
        let mut controller = WorkspaceController::new(1360.0, 910.0, catalog).unwrap();
        let mut overlay = OverlayState::default();

        controller
            .apply_workspace_action(
                WorkspaceAction::SelectCategory { category_id: 13 },
                &mut database,
                "desktop-test",
                &mut overlay,
            )
            .unwrap();
        let shelf_id = controller.deck.current_shelf_id();
        assert_eq!(shelf_id, 112);
        assert_eq!(controller.scene.state(), SceneState::ShelfViewL2);
        assert_eq!(controller.highlighted_category_id, Some(13));
        assert_eq!(overlay.category_panel.highlighted_category_id, Some(13));
        controller.advance(FLY_TO_SHELF_DURATION);
        assert_eq!(controller.scene.state(), SceneState::ShelfViewL2);
        assert!(controller.shelf_contains_book(shelf_id, 7));

        // Category jumps also work from another L2 shelf.
        controller
            .apply_workspace_action(
                WorkspaceAction::SelectCategory { category_id: 1 },
                &mut database,
                "desktop-test",
                &mut overlay,
            )
            .unwrap();
        assert_eq!(controller.deck.current_shelf_id(), 100);
        assert_eq!(controller.scene.state(), SceneState::ShelfViewL2);
        controller.advance(FLY_TO_SHELF_DURATION);
        assert_eq!(controller.scene.state(), SceneState::ShelfViewL2);

        let mut panel = CategoryPanelState::default();
        assert!(!panel.collapsed);
        panel.toggle_collapsed();
        assert!(panel.collapsed);
        panel.toggle_pinned_list();
        assert!(!panel.pinned_list_open);
    }

    #[test]
    fn detail_reclassification_persists_without_data_loss_and_reflows_shelves() {
        let (_dir, mut database) = open_temp_db();
        let mut book = test_book(501, "计算机组成原理", "唐朔飞", 1, "A", "#D97706", "READING", 500);
        book.is_pinned = false;
        database.upsert_book(&book, "desktop-test", 500).unwrap();
        database
            .upsert_note(
                &test_note("note-501", 501, "指令周期", "取指、译码、执行"),
                "desktop-test",
                500,
            )
            .unwrap();

        let mut catalog = LibraryCatalog::from_database(&database).unwrap();
        catalog.set_isbn(501, "978-7-04-000000-1");
        let mut controller = WorkspaceController::new(1360.0, 910.0, catalog).unwrap();
        let mut overlay = OverlayState::default();

        // Pull the book so the detail card is visible, then open the reclassify popup.
        controller
            .apply_workspace_action(
                WorkspaceAction::SelectSearchHit { book_id: 501 },
                &mut database,
                "desktop-test",
                &mut overlay,
            )
            .unwrap();
        controller.advance(FLY_TO_SHELF_DURATION);
        let (x, y) = controller.spine_center_px(501).unwrap();
        let pick = controller.deck.select_current_at(x, y).unwrap();
        controller.scene.pull_book(pick.book_id).unwrap();
        controller.advance(BOOK_PULL_DURATION);
        assert!(controller.book_detail_ready());
        assert_eq!(controller.detail_book_id(), Some(501));
        assert_eq!(
            controller.detail_book().unwrap().isbn,
            "978-7-04-000000-1"
        );

        overlay.book_detail.open_reclassify();
        overlay.search_open = true;
        let mut popup_state = overlay.clone();
        assert!(popup_state.close_top_popup());
        assert!(!popup_state.book_detail.reclassify_open);
        assert!(popup_state.search_open);
        assert!(popup_state.close_top_popup());
        assert!(!popup_state.search_open);
        overlay.search_open = false;
        overlay.book_detail.open_reclassify();

        let old_shelf = controller.topology.shelf_for_category(1).unwrap().id;
        let new_shelf = controller.topology.shelf_for_category(13).unwrap().id;
        assert!(controller.shelf_contains_book(old_shelf, 501));
        assert!(!controller.shelf_contains_book(new_shelf, 501));

        let logs_before = database.load_sync_log().unwrap().len();
        controller
            .apply_workspace_action(
                WorkspaceAction::ReclassifyBook {
                    book_id: 501,
                    category_id: 13,
                },
                &mut database,
                "desktop-test",
                &mut overlay,
            )
            .unwrap();

        let row = database.load_book(501).unwrap().unwrap();
        assert_eq!(row.category_id, 13);
        assert_eq!(row.zone, "D");
        assert_eq!(row.category_color_hex, "#7C3AED");
        assert_eq!(row.sync_version, 2);
        assert!(row.updated_at >= 500);
        assert_eq!(database.load_notes().unwrap().len(), 1);
        assert_eq!(database.load_notes().unwrap()[0].note_id, "note-501");

        let logs = database.load_sync_log().unwrap();
        assert_eq!(logs.len(), logs_before + 1);
        let last_log = logs.last().unwrap();
        assert_eq!(last_log.entity_type, "book");
        assert_eq!(last_log.entity_id, "501");
        assert_eq!(last_log.operation, "UPSERT");
        let decoded = crate::db::decode_book_envelope(&last_log.payload_msgpack).unwrap();
        assert_eq!(decoded.record.category_id, 13);
        assert_eq!(decoded.record.zone, "D");

        let moved = controller.catalog.book(501).unwrap();
        assert_eq!(moved.category_id, 13);
        assert_eq!(moved.zone, "D");
        assert_eq!(moved.isbn, "978-7-04-000000-1");
        assert!(!controller.shelf_contains_book(old_shelf, 501));
        assert!(controller.shelf_contains_book(new_shelf, 501));
        assert_eq!(controller.highlighted_category_id, Some(13));
        assert!(overlay
            .status_message
            .as_deref()
            .unwrap_or("")
            .contains("计算机组成原理"));
        assert!(!overlay.book_detail.reclassify_open);
        assert_eq!(controller.scene.state(), SceneState::BookPulledOut);
        assert_eq!(controller.scene.direction(), TransitionDirection::Reverse);
        controller.advance(BOOK_PULL_DURATION);
        assert_eq!(controller.scene.state(), SceneState::ShelfViewL2);

        // Pinning is persisted through the same lossless book upsert path.
        controller
            .apply_workspace_action(
                WorkspaceAction::TogglePinnedBook { book_id: 501 },
                &mut database,
                "desktop-test",
                &mut overlay,
            )
            .unwrap();
        assert!(database.load_book(501).unwrap().unwrap().is_pinned);
        assert_eq!(
            controller
                .catalog
                .pinned_books()
                .iter()
                .filter(|book| book.book_id == 501)
                .count(),
            1
        );
        controller
            .apply_workspace_action(
                WorkspaceAction::TogglePinnedBook { book_id: 501 },
                &mut database,
                "desktop-test",
                &mut overlay,
            )
            .unwrap();
        assert!(!database.load_book(501).unwrap().unwrap().is_pinned);
        assert!(controller
            .catalog
            .pinned_books()
            .iter()
            .all(|book| book.book_id != 501));
    }

    #[test]
    fn close_book_detail_action_reshelves_pulled_book_and_dismisses_card() {
        let (_dir, mut database) = open_temp_db();
        let book = test_book(66, "关闭详情测试", "甲", 1, "A", "#D97706", "UNREAD", 50);
        database.upsert_book(&book, "desktop-test", 50).unwrap();
        let catalog = LibraryCatalog::from_database(&database).unwrap();
        let mut controller = WorkspaceController::new(1360.0, 910.0, catalog).unwrap();
        let mut overlay = OverlayState::default();

        controller
            .apply_workspace_action(
                WorkspaceAction::SelectSearchHit { book_id: 66 },
                &mut database,
                "desktop-test",
                &mut overlay,
            )
            .unwrap();
        controller.advance(FLY_TO_SHELF_DURATION);
        let (x, y) = controller.spine_center_px(66).unwrap();
        let pick = controller.deck.select_current_at(x, y).unwrap();
        controller.scene.pull_book(pick.book_id).unwrap();
        controller.advance(BOOK_PULL_DURATION);
        assert_eq!(controller.detail_book_id(), Some(66));

        overlay.book_detail.open_reclassify();
        controller
            .apply_workspace_action(
                WorkspaceAction::CloseBookDetail,
                &mut database,
                "desktop-test",
                &mut overlay,
            )
            .unwrap();
        assert_eq!(controller.scene.direction(), TransitionDirection::Reverse);
        assert_eq!(controller.detail_book_id(), None);
        assert!(!overlay.book_detail.reclassify_open);
        controller.advance(BOOK_PULL_DURATION);
        assert_eq!(controller.scene.state(), SceneState::ShelfViewL2);
    }

    #[test]
    fn search_hit_from_open_detail_cancels_pull_and_flies_to_target_shelf() {
        let (_dir, mut database) = open_temp_db();
        let first = test_book(71, "第一本书", "甲", 1, "A", "#D97706", "UNREAD", 40);
        let second = test_book(72, "第二本书", "乙", 13, "D", "#7C3AED", "UNREAD", 41);
        database.upsert_book(&first, "desktop-test", 40).unwrap();
        database.upsert_book(&second, "desktop-test", 41).unwrap();
        let catalog = LibraryCatalog::from_database(&database).unwrap();
        let mut controller = WorkspaceController::new(1360.0, 910.0, catalog).unwrap();
        let mut overlay = OverlayState::default();

        controller
            .apply_workspace_action(
                WorkspaceAction::SelectSearchHit { book_id: 71 },
                &mut database,
                "desktop-test",
                &mut overlay,
            )
            .unwrap();
        controller.advance(FLY_TO_SHELF_DURATION);
        let (x, y) = controller.spine_center_px(71).unwrap();
        let pick = controller.deck.select_current_at(x, y).unwrap();
        controller.scene.pull_book(pick.book_id).unwrap();
        controller.advance(BOOK_PULL_DURATION);
        assert_eq!(controller.detail_book_id(), Some(71));

        // Ctrl+F while the detail card is open, then click another search hit.
        controller.open_service_desk(&mut overlay);
        overlay.search_open = true;
        controller
            .apply_workspace_action(
                WorkspaceAction::SelectSearchHit { book_id: 72 },
                &mut database,
                "desktop-test",
                &mut overlay,
            )
            .unwrap();
        assert!(!overlay.search_open);
        assert_eq!(controller.scene.state(), SceneState::ShelfViewL2);
        assert_eq!(controller.detail_book_id(), None);
        let target_shelf = controller.topology.shelf_for_category(13).unwrap().id;
        assert_eq!(controller.scene.shelf_id(), Some(target_shelf));
        assert_eq!(controller.highlighted_book_id, Some(72));
        controller.advance(FLY_TO_SHELF_DURATION);
        assert_eq!(controller.scene.state(), SceneState::ShelfViewL2);
        assert!(controller.shelf_contains_book(target_shelf, 72));
    }

    #[test]
    fn service_desk_window_stays_compact_and_above_other_overlays() {
        let long_title = "非常长的图书标题用于验证服务台检索窗口不会被结果行撑宽".repeat(4);
        let catalog = LibraryCatalog::from_records(
            vec![
                test_book(601, &long_title, "作者甲", 2, "B", "#2563EB", "UNREAD", 10),
                test_book(602, "短标题", "作者乙", 13, "D", "#7C3AED", "UNREAD", 11),
            ],
            vec![],
        );
        let controller = WorkspaceController::new(1360.0, 910.0, catalog).unwrap();
        let mut overlay = OverlayState::default();
        overlay.search_open = true;
        let ctx = egui::Context::default();
        let input = || egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1360.0, 910.0),
            )),
            ..egui::RawInput::default()
        };
        let search_id = egui::Id::new("conilibrary_service_desk");
        let search_layer = egui::LayerId::new(egui::Order::Foreground, search_id);
        let mut actions = Vec::new();
        let mut rect = egui::Rect::NOTHING;
        for _ in 0..6 {
            actions.clear();
            let _ = ctx.run(input(), |ctx| {
                draw_overlays(ctx, &controller, &mut overlay, &mut actions);
            });
            rect = ctx
                .memory(|memory| memory.area_rect(search_id))
                .expect("service desk window must be laid out");
        }
        assert!(
            (rect.width() - service_desk::SERVICE_DESK_WIDTH).abs() < 80.0,
            "service desk width {} px (rect {rect:?})",
            rect.width()
        );
        assert!(rect.left() >= 0.0 && rect.right() <= 1360.0);
        assert_eq!(ctx.layer_id_at(rect.center()), Some(search_layer));
        ctx.memory(|memory| {
            let layers: Vec<_> = memory.layer_ids().collect();
            let search_pos = layers
                .iter()
                .position(|layer| *layer == search_layer)
                .expect("search layer registered");
            for other in [
                egui::Id::new("conilibrary_category_legend"),
                egui::Id::new("conilibrary_pinned_books"),
                egui::Id::new("conilibrary_book_detail"),
            ] {
                if let Some(other_pos) = layers.iter().position(|layer| layer.id == other) {
                    assert!(
                        search_pos > other_pos,
                        "service desk must draw above {other:?} (search={search_pos}, other={other_pos})"
                    );
                }
            }
        });
    }

    #[test]
    fn book_detail_window_stays_compact_instead_of_filling_the_screen() {
        let catalog = LibraryCatalog::from_records(
            vec![test_book(
                501,
                "股票魔法师",
                "作者",
                2,
                "B",
                "#2563EB",
                "UNREAD",
                10,
            )],
            vec![],
        );
        let book = catalog.book(501).unwrap();
        let ctx = egui::Context::default();
        let mut state = BookDetailState::default();
        let mut actions = Vec::new();
        let input = || egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1360.0, 910.0),
            )),
            ..egui::RawInput::default()
        };
        let window_id = egui::Id::new("conilibrary_book_detail");
        let mut rect = egui::Rect::NOTHING;
        for _ in 0..4 {
            actions.clear();
            let _ = ctx.run(input(), |ctx| {
                book_detail::draw(ctx, &mut state, Some(book), true, &mut actions);
            });
            rect = ctx
                .memory(|memory| memory.area_rect(window_id))
                .expect("detail window must be laid out");
        }
        assert!(
            rect.height() < 620.0,
            "detail window grew to {} px tall (rect {rect:?})",
            rect.height()
        );
        assert!(
            (rect.width() - 450.0).abs() < 90.0,
            "detail window width {} px (rect {rect:?})",
            rect.width()
        );
        assert!(rect.center().y < 560.0, "detail window drifted to {rect:?}");
        assert!(actions.is_empty());
    }

    #[test]
    fn unknown_reclassification_is_rejected_without_touching_database() {
        let (_dir, mut database) = open_temp_db();
        let book = test_book(88, "保持原位", "甲", 1, "A", "#D97706", "UNREAD", 20);
        database.upsert_book(&book, "desktop-test", 20).unwrap();
        let catalog = LibraryCatalog::from_database(&database).unwrap();
        let mut controller = WorkspaceController::new(1360.0, 910.0, catalog).unwrap();
        let mut overlay = OverlayState::default();
        let logs_before = database.load_sync_log().unwrap().len();

        for bad_category in [0, 22, -3] {
            let error = controller
                .apply_workspace_action(
                    WorkspaceAction::ReclassifyBook {
                        book_id: 88,
                        category_id: bad_category,
                    },
                    &mut database,
                    "desktop-test",
                    &mut overlay,
                )
                .unwrap_err();
            assert!(matches!(error, WorkspaceError::UnknownCategory(id) if id == bad_category));
        }
        let row = database.load_book(88).unwrap().unwrap();
        assert_eq!(row.category_id, 1);
        assert_eq!(row.zone, "A");
        assert_eq!(row.sync_version, 1);
        assert_eq!(database.load_sync_log().unwrap().len(), logs_before);
        assert_eq!(controller.catalog.book(88).unwrap().category_id, 1);
    }

    #[test]
    fn reload_after_sync_updates_catalog_and_only_affected_category_shelves() {
        let (_dir, mut database) = open_temp_db();
        let existing = test_book(101, "人文旧书", "甲", 1, "A", "#D97706", "READING", 100);
        database.upsert_book(&existing, "desktop-test", 100).unwrap();
        let catalog = LibraryCatalog::from_database(&database).unwrap();
        let mut controller = WorkspaceController::new(1360.0, 910.0, catalog).unwrap();
        let shelf_a = controller
            .topology
            .shelf_for_category(1)
            .expect("category 1 shelf")
            .id;
        let shelf_d = controller
            .topology
            .shelf_for_category(13)
            .expect("category 13 shelf")
            .id;
        assert!(controller.shelf_contains_book(shelf_a, 101));
        assert!(!controller.shelf_contains_book(shelf_d, 404));

        let untouched_category_book =
            test_book(303, "未标记分类新书", "乙", 1, "A", "#D97706", "UNREAD", 200);
        let synced_book = test_book(404, "工程同步新书", "丙", 13, "D", "#7C3AED", "UNREAD", 300);
        database
            .upsert_book(&untouched_category_book, "android-peer", 200)
            .unwrap();
        database
            .upsert_book(&synced_book, "android-peer", 300)
            .unwrap();

        let report = SyncReport {
            peer_device_id: "android-peer".to_owned(),
            peer_device_name: "Pixel 9".to_owned(),
            books_changed: 2,
            affected_book_ids: vec![404],
            affected_category_ids: vec![13],
            summary: "同步完成".to_owned(),
            succeeded: true,
            ..SyncReport::default()
        };
        controller.reload_after_sync(&database, &report).unwrap();

        assert!(controller.catalog.book(303).is_some());
        assert!(controller.catalog.book(404).is_some());
        assert!(controller.shelf_contains_book(shelf_d, 404));
        assert!(
            !controller.shelf_contains_book(shelf_a, 303),
            "unaffected category 1 shelf must not be rebuilt by a category 13 sync"
        );

        controller.reload_deck().unwrap();
        assert!(controller.shelf_contains_book(shelf_a, 303));
    }

    #[test]
    fn startup_layout_fits_hundreds_of_books_in_one_category() {
        let widths = [21, 54, 30, 47, 18, 55, 25, 38];
        let books: Vec<BookEntity> = (0..386)
            .map(|index| {
                let mut book = test_book(
                    1000 + index,
                    &format!("书 {index}"),
                    "作者",
                    1,
                    "A",
                    "#D97706",
                    "UNREAD",
                    index,
                );
                book.spine_width_mm = widths[index as usize % widths.len()];
                book
            })
            .collect();
        let catalog = LibraryCatalog::from_records(books, Vec::new());
        let controller = WorkspaceController::new(1360.0, 910.0, catalog).unwrap();
        let shelf = controller.topology.shelf_for_category(1).unwrap().id;
        let layout = controller.deck.shelf_layout(shelf).unwrap();
        assert_eq!(layout.total_books(), 386);
        assert!(layout.geometry.cell_width_px >= SPINE_MAX_WIDTH_MM);
        assert!(layout.geometry.columns < 32);

        // Oversized categories degrade to the spines that physically fit
        // instead of failing workspace startup.
        let crowded: Vec<BookEntity> = (0..600)
            .map(|index| {
                let mut book = test_book(
                    5000 + index,
                    &format!("挤满 {index}"),
                    "作者",
                    1,
                    "A",
                    "#D97706",
                    "UNREAD",
                    index,
                );
                book.spine_width_mm = 55;
                book
            })
            .collect();
        let catalog = LibraryCatalog::from_records(crowded, Vec::new());
        let controller = WorkspaceController::new(1360.0, 910.0, catalog).unwrap();
        let layout = controller.deck.shelf_layout(shelf).unwrap();
        assert!(layout.total_books() > 0);
        assert!(layout.total_books() < 600);
    }

    #[test]
    fn incremental_catalog_reload_streams_new_books_and_category_counts() {
        let (_dir, mut database) = open_temp_db();
        let mut controller =
            WorkspaceController::new(1360.0, 910.0, LibraryCatalog::empty()).unwrap();
        assert_eq!(controller.catalog.books().len(), 0);

        let first = test_book(701, "文学新书", "作者", 1, "A", "#D97706", "UNREAD", 100);
        database.upsert_book(&first, "desktop-test", 100).unwrap();
        controller.reload_catalog_incremental(&database).unwrap();

        assert_eq!(controller.catalog.books().len(), 1);
        let stats = controller.catalog.category_stats();
        assert_eq!(stats.len(), 21);
        assert_eq!(stats[0].total, 1);
        assert_eq!(stats[1].total, 0);
        let shelf_a = controller.topology.shelf_for_category(1).unwrap().id;
        assert!(controller.shelf_contains_book(shelf_a, 701));

        let second = test_book(702, "工程新书", "作者", 13, "D", "#7C3AED", "UNREAD", 200);
        database.upsert_book(&second, "desktop-test", 200).unwrap();
        controller.reload_catalog_incremental(&database).unwrap();

        assert_eq!(controller.catalog.books().len(), 2);
        let stats = controller.catalog.category_stats();
        assert_eq!(stats[0].total, 1);
        assert_eq!(stats[12].category_id, 13);
        assert_eq!(stats[12].total, 1);
    }

    fn imported_book(book_id: i64, category_id: i32, imported_at: i64) -> ImportedBook {
        let spec = category_spec(category_id as u32).unwrap();
        ImportedBook {
            book_id,
            title: format!("流式书籍 {book_id}"),
            author: "作者".to_owned(),
            publisher: String::new(),
            description: String::new(),
            isbn: String::new(),
            language: "zh".to_owned(),
            format: crate::importer::EbookFormat::Txt,
            content_hash: format!("hash-{book_id}"),
            page_count: 1,
            spine_width_mm: 30,
            spine_height_mm: 210,
            category_id,
            zone: spec.zone.as_str().to_owned(),
            category_color_hex: spec.color_hex().to_owned(),
            shelf_slot: crate::importer::ShelfSlot {
                category_id,
                slot_index: 0,
                shelf_group_index: 0,
                column: 0,
                tier: 0,
            },
            managed_path: std::path::PathBuf::from(format!("books/hash-{book_id}.txt")),
            source_path: std::path::PathBuf::from(format!("inbox/book-{book_id}.txt")),
            source_device: "desktop-test".to_owned(),
            imported_at,
            updated_at: imported_at,
        }
    }

    #[test]
    fn apply_imported_books_batches_catalog_and_all_21_category_stats() {
        let mut controller =
            WorkspaceController::new(1360.0, 910.0, LibraryCatalog::empty()).unwrap();
        let mut batch = Vec::new();
        let mut expected = HashMap::new();
        for index in 0..210_i64 {
            let category_id = (index % 21) as i32 + 1;
            *expected.entry(category_id).or_insert(0_usize) += 1;
            batch.push(imported_book(10_000 + index, category_id, 1_000 + index));
        }

        controller.apply_imported_books(&batch).unwrap();

        assert_eq!(controller.catalog.books().len(), 210);
        let stats = controller.catalog.category_stats();
        assert_eq!(stats.len(), 21);
        let total: usize = stats.iter().map(|stat| stat.total).sum();
        assert_eq!(total, 210);
        for stat in &stats {
            assert_eq!(stat.total, *expected.get(&stat.category_id).unwrap());
            let shelf_id = controller
                .topology
                .shelf_for_category(stat.category_id as u32)
                .unwrap()
                .id;
            assert!(
                controller.deck.shelf_layout(shelf_id).is_some(),
                "category {} shelf must rebuild after batched streaming",
                stat.category_id
            );
        }
    }

    #[test]
    fn move_book_to_slot_appends_into_occupied_cell_without_displacing_existing_books() {
        let (_dir, mut database) = open_temp_db();
        let mut first = test_book(201, "拖拽书一", "甲", 1, "A", "#D97706", "UNREAD", 10);
        first.shelf_slot = Some(2);
        let mut second = test_book(202, "拖拽书二", "乙", 1, "A", "#D97706", "UNREAD", 20);
        second.shelf_slot = Some(7);
        database.upsert_book(&first, "desktop-test", 10).unwrap();
        database.upsert_book(&second, "desktop-test", 20).unwrap();
        let mut others = Vec::new();
        for index in 0..4_i64 {
            let mut book = test_book(
                203 + index,
                &format!("拖拽书{}", index + 3),
                "丙",
                1,
                "A",
                "#D97706",
                "UNREAD",
                30 + index,
            );
            book.shelf_slot = Some(index as i32);
            database.upsert_book(&book, "desktop-test", 30 + index).unwrap();
            others.push(book);
        }
        let catalog = LibraryCatalog::from_database(&database).unwrap();
        let mut controller = WorkspaceController::new(1360.0, 910.0, catalog).unwrap();
        let mut overlay = OverlayState::default();
        let shelf_id = controller.topology.shelf_for_category(1).unwrap().id;

        // Dragging 201 and then four more books onto book 202's cell keeps all
        // of them in that cell side by side; existing occupants never move.
        for (offset, book) in others.iter().enumerate() {
            let now = 500 + offset as i64;
            controller
                .move_book_to_slot(
                    &mut database,
                    "desktop-test",
                    book.book_id,
                    7,
                    now,
                    &mut overlay,
                )
                .unwrap();
            let stored = database.load_book(book.book_id).unwrap().unwrap();
            assert_eq!(stored.shelf_slot, Some(7));
            assert!(stored.sync_version > book.sync_version);
            assert_eq!(stored.chapter_index, book.chapter_index);
            assert_eq!(stored.char_offset, book.char_offset);
            assert_eq!(stored.content_hash, book.content_hash);
        }
        controller
            .move_book_to_slot(&mut database, "desktop-test", 201, 7, 600, &mut overlay)
            .unwrap();
        let stored_first = database.load_book(201).unwrap().unwrap();
        let stored_second = database.load_book(202).unwrap().unwrap();
        assert_eq!(stored_first.shelf_slot, Some(7));
        assert_eq!(stored_second.shelf_slot, Some(7));
        assert_eq!(stored_second.sync_version, second.sync_version);
        assert!(stored_first.sync_version > first.sync_version);

        let layout = controller.deck.shelf_layout(shelf_id).unwrap();
        for book_id in [201_u64, 202, 203, 204, 205, 206] {
            assert_eq!(layout.slot_of_book(book_id), Some(7));
        }
        assert!(overlay
            .status_message
            .as_deref()
            .unwrap()
            .contains("移动到第 1 层第 8 列"));

        // Out-of-range slot is rejected without touching the database.
        let invalid = controller.move_book_to_slot(
            &mut database,
            "desktop-test",
            201,
            225,
            600,
            &mut overlay,
        );
        assert!(matches!(
            invalid,
            Err(WorkspaceError::InvalidShelfSlot(225))
        ));
        assert_eq!(
            database.load_book(201).unwrap().unwrap().shelf_slot,
            Some(7)
        );
    }

    #[test]
    fn pinned_shelf_overlay_only_appears_in_library_overview() {
        let catalog = LibraryCatalog::from_records(
            vec![test_book(701, "常用书", "作者", 1, "A", "#D97706", "READING", 10)],
            vec![],
        );
        let controller = WorkspaceController::new(1360.0, 910.0, catalog).unwrap();
        let mut overlay = OverlayState::default();
        let input = || egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1360.0, 910.0),
            )),
            ..egui::RawInput::default()
        };
        let pinned_id = egui::Id::new("conilibrary_pinned_books");
        let legend_id = egui::Id::new("conilibrary_category_legend");

        let l1_ctx = egui::Context::default();
        let _ = l1_ctx.run(input(), |ctx| {
            draw_overlays(ctx, &controller, &mut overlay, &mut Vec::new());
        });
        assert!(l1_ctx.memory(|m| m.area_rect(pinned_id)).is_some());
        assert!(l1_ctx.memory(|m| m.area_rect(legend_id)).is_some());

        let mut l2_controller = WorkspaceController::new(
            1360.0,
            910.0,
            LibraryCatalog::from_records(
                vec![test_book(702, "书架书", "作者", 1, "A", "#D97706", "READING", 11)],
                vec![],
            ),
        )
        .unwrap();
        l2_controller.focus_category(1, &mut overlay).unwrap();
        let l2_ctx = egui::Context::default();
        let _ = l2_ctx.run(input(), |ctx| {
            draw_overlays(ctx, &l2_controller, &mut overlay, &mut Vec::new());
        });
        assert!(l2_ctx.memory(|m| m.area_rect(pinned_id)).is_none());
        assert!(l2_ctx.memory(|m| m.area_rect(legend_id)).is_some());
    }
}
