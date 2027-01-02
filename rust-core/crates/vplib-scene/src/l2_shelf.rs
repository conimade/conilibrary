//! L2 shelf horizontal swiping, cumulative-width spine picking and book pull animation (T15).
//!
//! The L2 shelf bay follows the renderer's canonical 15-column x 15-tier grid.
//! Books are packed left-to-right inside each cell, with cumulative pixel end
//! offsets stored so a tap resolves to a book in logarithmic comparisons
//! (binary search over cumulative widths, constant work per comparison, no
//! per-book linear scan).
//!
//! Horizontal swipes switch between adjacent shelf groups of the same A~E
//! zone. Selecting a spine starts the 250 ms pull animation (40% of the book
//! depth along the shelf Z axis plus a slight upward tilt) and invokes
//! on_book_selected(book_id).

use std::collections::{HashMap, HashSet};
use std::fmt;

use glam::Vec2;

use crate::topology::{LibraryTopology, Zone};
use crate::transition::{cubic_bezier_ease, BOOK_PULL_DURATION};

/// Minimum visual spine width in millimetres.
pub const SPINE_MIN_WIDTH_MM: f32 = 18.0;
/// Maximum visual spine width in millimetres.
pub const SPINE_MAX_WIDTH_MM: f32 = 55.0;
/// Canonical shelf bay columns matching the renderer frame.
pub const L2_SHELF_COLUMNS: usize = 15;
/// Canonical shelf bay tiers matching the renderer frame.
pub const L2_SHELF_TIERS: usize = 15;
/// Maximum number of book spines packed into one shelf cell.
pub const BOOKS_PER_CELL: usize = 20;
/// Physical shelf frame width in millimetres (3.2 m from topology).
pub const L2_SHELF_WIDTH_MM: f32 = 3200.0;
/// Physical shelf frame height in millimetres (2.2 m from topology).
pub const L2_SHELF_HEIGHT_MM: f32 = 2200.0;
/// Renderer board/divider thickness in millimetres.
pub const L2_SHELF_BOARD_MM: f32 = 70.0;
/// Default pixel density used to convert millimetre spine widths to pixels.
pub const DEFAULT_PIXELS_PER_MM: f32 = 1.0;
/// Duration of the selected-spine pull-out animation (250 ms).
pub const SPINE_PULL_DURATION_SECONDS: f32 = BOOK_PULL_DURATION;
/// Fraction of the book depth pulled out along +Z at animation completion.
pub const SPINE_PULL_OUT_FRACTION: f32 = 0.40;
/// Slight upward tilt of the pulled spine at animation completion.
pub const SPINE_PULL_TILT_DEGREES: f32 = 6.0;
/// Fraction of viewport width needed to commit a horizontal swipe.
pub const SWIPE_DISTANCE_FRACTION: f32 = 0.12;
/// Minimum swipe distance in pixels regardless of viewport width.
pub const SWIPE_MIN_DISTANCE_PX: f32 = 48.0;
/// Horizontal travel must exceed vertical travel by this factor.
pub const SWIPE_HORIZONTAL_DOMINANCE: f32 = 1.5;

const EPSILON: f32 = 1.0e-4;
const PICK_EPSILON: f32 = 1.0e-3;

/// Errors returned while validating books, building shelf layouts or driving
/// the L2 shelf deck.
#[derive(Debug, Clone, PartialEq)]
pub enum L2ShelfError {
    InvalidConfig(&'static str),
    InvalidSpineWidth { book_id: u64, width_mm: f32 },
    InvalidSpineHeight { book_id: u64, height_mm: f32 },
    DuplicateBookId { book_id: u64 },
    ShelfNotFound(u64),
    ShelfOverflow {
        shelf_id: u64,
        book_id: u64,
        width_px: f32,
        available_px: f32,
    },
    EmptyTopology,
}

impl fmt::Display for L2ShelfError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidConfig(reason) => write!(f, "invalid L2 shelf config: {reason}"),
            Self::InvalidSpineWidth { book_id, width_mm } => write!(
                f,
                "book {book_id} spine width {width_mm} mm is outside 18..=55 mm"
            ),
            Self::InvalidSpineHeight { book_id, height_mm } => {
                write!(f, "book {book_id} spine height {height_mm} mm is invalid")
            }
            Self::DuplicateBookId { book_id } => {
                write!(f, "duplicate book id {book_id} in one shelf layout")
            }
            Self::ShelfNotFound(shelf_id) => write!(f, "unknown shelf id {shelf_id}"),
            Self::ShelfOverflow {
                shelf_id,
                book_id,
                width_px,
                available_px,
            } => write!(
                f,
                "shelf {shelf_id} has no slot for book {book_id} ({width_px:.2} px > {available_px:.2} px)"
            ),
            Self::EmptyTopology => write!(f, "library topology has no shelf groups"),
        }
    }
}

impl std::error::Error for L2ShelfError {}

/// One book spine request for L2 layout and picking.
#[derive(Debug, Clone, PartialEq)]
pub struct SpineBook {
    pub book_id: u64,
    /// Visual spine thickness in millimetres, constrained to 18..=55 mm.
    pub width_mm: f32,
    /// Visual spine height in millimetres.
    pub height_mm: f32,
    /// Optional explicit tier-major bay slot (0..=columns*tiers-1). `None`
    /// lets the layout place the spine automatically.
    pub slot: Option<usize>,
}

impl SpineBook {
    pub fn new(book_id: u64, width_mm: f32, height_mm: f32) -> Self {
        Self {
            book_id,
            width_mm,
            height_mm,
            slot: None,
        }
    }

    pub fn with_slot(book_id: u64, width_mm: f32, height_mm: f32, slot: Option<usize>) -> Self {
        Self {
            book_id,
            width_mm,
            height_mm,
            slot,
        }
    }

    pub fn with_width(book_id: u64, width_mm: f32) -> Self {
        Self::new(book_id, width_mm, 210.0)
    }

    pub fn validate(&self) -> Result<(), L2ShelfError> {
        if !self.width_mm.is_finite()
            || self.width_mm < SPINE_MIN_WIDTH_MM
            || self.width_mm > SPINE_MAX_WIDTH_MM
        {
            return Err(L2ShelfError::InvalidSpineWidth {
                book_id: self.book_id,
                width_mm: self.width_mm,
            });
        }
        if !self.height_mm.is_finite()
            || self.height_mm <= 0.0
            || self.height_mm > L2_SHELF_HEIGHT_MM
        {
            return Err(L2ShelfError::InvalidSpineHeight {
                book_id: self.book_id,
                height_mm: self.height_mm,
            });
        }
        Ok(())
    }
}

/// Layout density and grid configuration for L2 shelf bays.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ShelfLayoutConfig {
    pub columns: usize,
    pub tiers: usize,
    pub pixels_per_mm: f32,
}

impl Default for ShelfLayoutConfig {
    fn default() -> Self {
        Self {
            columns: L2_SHELF_COLUMNS,
            tiers: L2_SHELF_TIERS,
            pixels_per_mm: DEFAULT_PIXELS_PER_MM,
        }
    }
}

impl ShelfLayoutConfig {
    pub fn validate(&self) -> Result<(), L2ShelfError> {
        if self.columns == 0 || self.columns > 32 {
            return Err(L2ShelfError::InvalidConfig(
                "columns must be between 1 and 32",
            ));
        }
        if self.tiers == 0 || self.tiers > 32 {
            return Err(L2ShelfError::InvalidConfig(
                "tiers must be between 1 and 32",
            ));
        }
        if !self.pixels_per_mm.is_finite() || self.pixels_per_mm <= 0.0 {
            return Err(L2ShelfError::InvalidConfig(
                "pixels_per_mm must be finite and positive",
            ));
        }
        Ok(())
    }
}

/// Pixel geometry of one L2 shelf bay (origin at the frame's top-left).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ShelfBayGeometry {
    pub frame_width_px: f32,
    pub frame_height_px: f32,
    pub board_px: f32,
    pub columns: usize,
    pub tiers: usize,
    pub cell_width_px: f32,
    pub cell_height_px: f32,
    pub pixels_per_mm: f32,
}

impl ShelfBayGeometry {
    pub fn from_config(config: &ShelfLayoutConfig) -> Result<Self, L2ShelfError> {
        config.validate()?;
        let pixels_per_mm = config.pixels_per_mm;
        let frame_width_px = L2_SHELF_WIDTH_MM * pixels_per_mm;
        let frame_height_px = L2_SHELF_HEIGHT_MM * pixels_per_mm;
        let board_px = L2_SHELF_BOARD_MM * pixels_per_mm;
        let inner_width =
            frame_width_px - board_px * 2.0 - board_px * (config.columns.saturating_sub(1) as f32);
        let inner_height =
            frame_height_px - board_px * 2.0 - board_px * (config.tiers.saturating_sub(1) as f32);
        if inner_width <= 0.0 || inner_height <= 0.0 {
            return Err(L2ShelfError::InvalidConfig(
                "shelf bay grid leaves no space for cells",
            ));
        }
        let cell_width_px = inner_width / config.columns as f32;
        let cell_height_px = inner_height / config.tiers as f32;
        if cell_width_px <= EPSILON || cell_height_px <= EPSILON {
            return Err(L2ShelfError::InvalidConfig(
                "shelf cell dimensions must be positive",
            ));
        }
        Ok(Self {
            frame_width_px,
            frame_height_px,
            board_px,
            columns: config.columns,
            tiers: config.tiers,
            cell_width_px,
            cell_height_px,
            pixels_per_mm,
        })
    }

    /// Returns the top-left origin of a cell, or None for an out-of-range index.
    pub fn cell_origin_px(&self, column: usize, tier: usize) -> Option<(f32, f32)> {
        if column >= self.columns || tier >= self.tiers {
            return None;
        }
        let x = self.board_px + column as f32 * (self.cell_width_px + self.board_px);
        let y = self.board_px + tier as f32 * (self.cell_height_px + self.board_px);
        Some((x, y))
    }

    fn locate_cell(&self, x_px: f32, y_px: f32) -> Option<(usize, usize, f32, f32)> {
        if !x_px.is_finite() || !y_px.is_finite() {
            return None;
        }
        let step_x = self.cell_width_px + self.board_px;
        let step_y = self.cell_height_px + self.board_px;
        let relative_x = x_px - self.board_px;
        let relative_y = y_px - self.board_px;
        if relative_x < 0.0 || relative_y < 0.0 {
            return None;
        }
        let column = (relative_x / step_x).floor() as usize;
        let tier = (relative_y / step_y).floor() as usize;
        if column >= self.columns || tier >= self.tiers {
            return None;
        }
        let local_x = relative_x - column as f32 * step_x;
        let local_y = relative_y - tier as f32 * step_y;
        if local_x >= self.cell_width_px || local_y >= self.cell_height_px {
            return None;
        }
        Some((column, tier, local_x, local_y))
    }
}

/// One spine placed inside its shelf cell with cumulative pixel offsets.
#[derive(Debug, Clone, PartialEq)]
pub struct SpineSpan {
    pub book_id: u64,
    pub width_mm: f32,
    pub height_mm: f32,
    /// Local offset from the cell's inner left edge.
    pub start_px: f32,
    /// Local cumulative end offset from the cell's inner left edge.
    pub end_px: f32,
}

impl SpineSpan {
    pub fn width_px(&self) -> f32 {
        self.end_px - self.start_px
    }
}

/// One cell of the 15x15 shelf grid and the books packed into it.
#[derive(Debug, Clone, PartialEq)]
pub struct ShelfSlotLayout {
    pub slot_index: usize,
    pub column: usize,
    pub tier: usize,
    /// Frame-relative top-left corner in pixels.
    pub origin_x_px: f32,
    pub origin_y_px: f32,
    pub width_px: f32,
    pub height_px: f32,
    pub used_width_px: f32,
    pub books: Vec<SpineSpan>,
}

impl ShelfSlotLayout {
    /// Binary-searches cumulative end offsets to resolve a local X coordinate.
    pub fn pick_local_x(&self, local_x_px: f32) -> Option<usize> {
        if !local_x_px.is_finite() || local_x_px < 0.0 || local_x_px >= self.used_width_px {
            return None;
        }
        // Frame coordinates are reconstructed from float cell offsets, so
        // use a tiny tolerance to keep exact spine boundaries deterministic.
        let index = self
            .books
            .partition_point(|span| span.end_px <= local_x_px + PICK_EPSILON);
        self.books.get(index).map(|_| index)
    }

    /// Picks the spine at a frame-relative X within this slot's cell.
    pub fn pick_frame_x(&self, frame_x_px: f32) -> Option<&SpineSpan> {
        let local_x = frame_x_px - self.origin_x_px;
        if local_x < 0.0 || local_x >= self.width_px {
            return None;
        }
        self.pick_local_x(local_x)
            .and_then(|index| self.books.get(index))
    }
}

/// Result of a successful tap on a book spine.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SpinePick {
    pub shelf_id: u64,
    pub slot_index: usize,
    pub column: usize,
    pub tier: usize,
    pub book_index: usize,
    pub book_id: u64,
    /// X offset inside the slot cell in pixels.
    pub local_x_px: f32,
}

/// Complete laid-out L2 shelf bay with cumulative-width spine lookup.
#[derive(Debug, Clone, PartialEq)]
pub struct ShelfBayLayout {
    pub shelf_id: u64,
    pub config: ShelfLayoutConfig,
    pub geometry: ShelfBayGeometry,
    /// Cell order is tier-major (top to bottom, then left to right).
    pub slots: Vec<ShelfSlotLayout>,
}

impl ShelfBayLayout {
    pub fn new(
        shelf_id: u64,
        books: &[SpineBook],
        config: ShelfLayoutConfig,
    ) -> Result<Self, L2ShelfError> {
        let geometry = ShelfBayGeometry::from_config(&config)?;
        let mut slots = Vec::with_capacity(geometry.columns * geometry.tiers);
        for tier in 0..geometry.tiers {
            for column in 0..geometry.columns {
                let (origin_x_px, origin_y_px) = geometry
                    .cell_origin_px(column, tier)
                    .ok_or(L2ShelfError::InvalidConfig("missing cell origin"))?;
                slots.push(ShelfSlotLayout {
                    slot_index: slots.len(),
                    column,
                    tier,
                    origin_x_px,
                    origin_y_px,
                    width_px: geometry.cell_width_px,
                    height_px: geometry.cell_height_px,
                    used_width_px: 0.0,
                    books: Vec::new(),
                });
            }
        }

        let mut seen_ids = HashSet::with_capacity(books.len());
        let mut auto_books: Vec<&SpineBook> = Vec::new();
        for book in books {
            book.validate()?;
            if !seen_ids.insert(book.book_id) {
                return Err(L2ShelfError::DuplicateBookId {
                    book_id: book.book_id,
                });
            }
            let width_px = book.width_mm * config.pixels_per_mm;
            let placed = book
                .slot
                .and_then(|slot_index| slots.get_mut(slot_index))
                .and_then(|slot| {
                    if slot.books.len() >= BOOKS_PER_CELL {
                        return None;
                    }
                    let start_px = slot.used_width_px;
                    let end_px = start_px + width_px;
                    slot.used_width_px = end_px;
                    slot.books.push(SpineSpan {
                        book_id: book.book_id,
                        width_mm: book.width_mm,
                        height_mm: book.height_mm,
                        start_px,
                        end_px,
                    });
                    Some(())
                });
            if placed.is_none() {
                // Synced or legacy slot metadata may exceed the canonical bay
                // or overfill a cell; keep the book visible via the automatic
                // shelf flow instead of failing the whole shelf.
                auto_books.push(book);
            }
        }

        let mut slot_cursor = 0_usize;
        for book in auto_books {
            let width_px = book.width_mm * config.pixels_per_mm;
            loop {
                let Some(slot) = slots.get_mut(slot_cursor) else {
                    return Err(L2ShelfError::ShelfOverflow {
                        shelf_id,
                        book_id: book.book_id,
                        width_px,
                        available_px: 0.0,
                    });
                };
                if slot.books.len() < BOOKS_PER_CELL {
                    let start_px = slot.used_width_px;
                    let end_px = start_px + width_px;
                    slot.used_width_px = end_px;
                    slot.books.push(SpineSpan {
                        book_id: book.book_id,
                        width_mm: book.width_mm,
                        height_mm: book.height_mm,
                        start_px,
                        end_px,
                    });
                    break;
                }
                slot_cursor += 1;
            }
        }

        // Scale each cell's spines down proportionally so up to
        // BOOKS_PER_CELL (20) books fit side by side inside the cell width.
        for slot in &mut slots {
            if slot.books.is_empty() {
                continue;
            }
            let total = slot.used_width_px;
            if total > slot.width_px + EPSILON {
                let scale = slot.width_px / total;
                for span in &mut slot.books {
                    span.start_px *= scale;
                    span.end_px *= scale;
                }
                slot.used_width_px = slot.width_px;
            }
        }

        Ok(Self {
            shelf_id,
            config,
            geometry,
            slots,
        })
    }

    pub fn empty(shelf_id: u64, config: ShelfLayoutConfig) -> Result<Self, L2ShelfError> {
        Self::new(shelf_id, &[], config)
    }

    pub fn total_books(&self) -> usize {
        self.slots.iter().map(|slot| slot.books.len()).sum()
    }

    /// Resolves a frame-relative tap to a spine span and its slot index.
    pub fn pick_span_at(&self, x_px: f32, y_px: f32) -> Option<(usize, &SpineSpan)> {
        let (column, tier, local_x, _local_y) = self.geometry.locate_cell(x_px, y_px)?;
        let slot_index = tier * self.geometry.columns + column;
        let slot = self.slots.get(slot_index)?;
        let book_index = slot.pick_local_x(local_x)?;
        Some((slot_index, slot.books.get(book_index)?))
    }

    /// Picks a spine and returns its shelf/grid coordinates.
    pub fn pick_at(&self, x_px: f32, y_px: f32) -> Option<SpinePick> {
        let (column, tier, local_x, _local_y) = self.geometry.locate_cell(x_px, y_px)?;
        let slot_index = tier * self.geometry.columns + column;
        let slot = self.slots.get(slot_index)?;
        let book_index = slot.pick_local_x(local_x)?;
        let span = slot.books.get(book_index)?;
        Some(SpinePick {
            shelf_id: self.shelf_id,
            slot_index,
            column,
            tier,
            book_index,
            book_id: span.book_id,
            local_x_px: local_x,
        })
    }

    pub fn pick_book_id_at(&self, x_px: f32, y_px: f32) -> Option<u64> {
        self.pick_at(x_px, y_px).map(|pick| pick.book_id)
    }

    /// Resolves a frame-relative point to its tier-major bay slot index,
    /// regardless of whether the cell currently contains any books.
    pub fn slot_index_at(&self, x_px: f32, y_px: f32) -> Option<usize> {
        let (column, tier, _local_x, _local_y) = self.geometry.locate_cell(x_px, y_px)?;
        let slot_index = tier * self.geometry.columns + column;
        if slot_index < self.slots.len() {
            Some(slot_index)
        } else {
            None
        }
    }

    /// Returns the tier-major slot index currently occupied by `book_id`.
    pub fn slot_of_book(&self, book_id: u64) -> Option<usize> {
        self.slots
            .iter()
            .find(|slot| slot.books.iter().any(|span| span.book_id == book_id))
            .map(|slot| slot.slot_index)
    }
}

/// Animated pose of the selected book spine while it is pulled towards the reader.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BookPullPose {
    pub book_id: u64,
    /// Linear animation progress in 0..=1.
    pub progress: f32,
    /// Eased progress used for displacement and tilt.
    pub eased_progress: f32,
    /// Fraction of the book depth translated along +Z (0..=0.40).
    pub pull_fraction: f32,
    /// Upward tilt applied to the spine in radians (0..=6 degrees).
    pub tilt_radians: f32,
    /// True once the 250 ms animation has finished.
    pub completed: bool,
}

impl BookPullPose {
    /// Converts the normalized pull fraction into world-space depth for a
    /// book whose full depth is book_depth.
    pub fn pulled_depth(&self, book_depth: f32) -> f32 {
        if !book_depth.is_finite() || book_depth <= 0.0 {
            return 0.0;
        }
        book_depth * self.pull_fraction
    }
}

/// 250 ms animation pulling one selected spine out 40% with a slight tilt.
#[derive(Debug, Clone, PartialEq)]
pub struct BookPullAnimation {
    book_id: u64,
    elapsed_seconds: f32,
    duration_seconds: f32,
}

impl BookPullAnimation {
    pub fn start(book_id: u64) -> Self {
        Self {
            book_id,
            elapsed_seconds: 0.0,
            duration_seconds: SPINE_PULL_DURATION_SECONDS,
        }
    }

    pub fn book_id(&self) -> u64 {
        self.book_id
    }

    pub fn elapsed_seconds(&self) -> f32 {
        self.elapsed_seconds
    }

    pub fn duration_seconds(&self) -> f32 {
        self.duration_seconds
    }

    pub fn progress(&self) -> f32 {
        if self.duration_seconds <= 0.0 {
            return 1.0;
        }
        (self.elapsed_seconds / self.duration_seconds).clamp(0.0, 1.0)
    }

    pub fn eased_progress(&self) -> f32 {
        cubic_bezier_ease(self.progress())
    }

    pub fn is_active(&self) -> bool {
        self.elapsed_seconds < self.duration_seconds
    }

    pub fn is_complete(&self) -> bool {
        !self.is_active()
    }

    /// Advances the animation by dt_seconds; negative/NaN deltas are ignored.
    pub fn update(&mut self, dt_seconds: f32) {
        if !dt_seconds.is_finite() || dt_seconds <= 0.0 {
            return;
        }
        self.elapsed_seconds = (self.elapsed_seconds + dt_seconds).min(self.duration_seconds);
    }

    pub fn pose(&self) -> BookPullPose {
        let progress = self.progress();
        let eased_progress = self.eased_progress();
        BookPullPose {
            book_id: self.book_id,
            progress,
            eased_progress,
            pull_fraction: eased_progress * SPINE_PULL_OUT_FRACTION,
            tilt_radians: eased_progress * SPINE_PULL_TILT_DEGREES.to_radians(),
            completed: progress >= 1.0,
        }
    }
}

/// Callback invoked when a spine tap selects a book in L2.
pub trait BookSelectedCallback {
    fn on_book_selected(&self, book_id: u64);
}

impl<F> BookSelectedCallback for F
where
    F: Fn(u64) + ?Sized,
{
    fn on_book_selected(&self, book_id: u64) {
        self(book_id);
    }
}

/// Horizontal direction of a shelf swipe or programmatic shelf switch.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HorizontalDirection {
    Previous,
    Next,
}

/// Description of a completed same-zone shelf switch.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ShelfSwitch {
    pub from_shelf_id: u64,
    pub to_shelf_id: u64,
    pub zone: Zone,
    pub direction: HorizontalDirection,
}

#[derive(Debug, Clone, Copy, PartialEq, Default)]
struct SwipeTracker {
    start: Option<Vec2>,
    last: Vec2,
}

impl SwipeTracker {
    fn begin(&mut self, x_px: f32, y_px: f32) {
        if x_px.is_finite() && y_px.is_finite() {
            let point = Vec2::new(x_px, y_px);
            self.start = Some(point);
            self.last = point;
        } else {
            self.reset();
        }
    }

    fn update(&mut self, x_px: f32, y_px: f32) {
        if self.start.is_some() && x_px.is_finite() && y_px.is_finite() {
            self.last = Vec2::new(x_px, y_px);
        }
    }

    fn reset(&mut self) {
        self.start = None;
        self.last = Vec2::ZERO;
    }
}

/// L2 shelf interaction controller: same-zone horizontal swiping, picking and
/// book pull animation, with callbacks for selected book ids.
#[derive(Debug, Clone)]
pub struct L2ShelfDeck {
    zone_neighbors: HashMap<u64, [Option<u64>; 2]>,
    shelf_zones: HashMap<u64, Zone>,
    layouts: HashMap<u64, ShelfBayLayout>,
    current_shelf_id: u64,
    config: ShelfLayoutConfig,
    pull: Option<BookPullAnimation>,
    swipe: SwipeTracker,
}

impl L2ShelfDeck {
    /// Builds a deck over all 21 topology shelf groups with empty shelf layouts.
    pub fn new(
        topology: &LibraryTopology,
        config: ShelfLayoutConfig,
    ) -> Result<Self, L2ShelfError> {
        config.validate()?;
        if topology.shelf_groups.is_empty() {
            return Err(L2ShelfError::EmptyTopology);
        }
        let mut zone_shelves: HashMap<Zone, Vec<(u32, u64)>> = HashMap::new();
        for group in &topology.shelf_groups {
            zone_shelves
                .entry(group.zone)
                .or_default()
                .push((group.slot_in_zone, group.id));
        }

        let mut zone_neighbors = HashMap::new();
        let mut shelf_zones = HashMap::new();
        for (zone, mut shelves) in zone_shelves {
            shelves.sort_by_key(|(slot_in_zone, _)| *slot_in_zone);
            let ids: Vec<u64> = shelves.into_iter().map(|(_, id)| id).collect();
            for (index, &shelf_id) in ids.iter().enumerate() {
                shelf_zones.insert(shelf_id, zone);
                zone_neighbors.insert(
                    shelf_id,
                    [
                        index.checked_sub(1).and_then(|prev| ids.get(prev).copied()),
                        ids.get(index + 1).copied(),
                    ],
                );
            }
        }

        let mut layouts = HashMap::with_capacity(topology.shelf_groups.len());
        for group in &topology.shelf_groups {
            layouts.insert(group.id, ShelfBayLayout::empty(group.id, config)?);
        }
        let current_shelf_id = topology.shelf_groups[0].id;
        Ok(Self {
            zone_neighbors,
            shelf_zones,
            layouts,
            current_shelf_id,
            config,
            pull: None,
            swipe: SwipeTracker::default(),
        })
    }

    pub fn with_shelves(
        topology: &LibraryTopology,
        shelves: Vec<(u64, Vec<SpineBook>)>,
        config: ShelfLayoutConfig,
    ) -> Result<Self, L2ShelfError> {
        let mut deck = Self::new(topology, config)?;
        for (shelf_id, books) in shelves {
            deck.load_books(shelf_id, &books)?;
        }
        Ok(deck)
    }

    pub fn config(&self) -> ShelfLayoutConfig {
        self.config
    }

    pub fn current_shelf_id(&self) -> u64 {
        self.current_shelf_id
    }

    pub fn current_zone(&self) -> Option<Zone> {
        self.shelf_zones.get(&self.current_shelf_id).copied()
    }

    pub fn shelf_zone(&self, shelf_id: u64) -> Option<Zone> {
        self.shelf_zones.get(&shelf_id).copied()
    }

    pub fn current_layout(&self) -> Option<&ShelfBayLayout> {
        self.layouts.get(&self.current_shelf_id)
    }

    pub fn shelf_layout(&self, shelf_id: u64) -> Option<&ShelfBayLayout> {
        self.layouts.get(&shelf_id)
    }

    pub fn load_books(
        &mut self,
        shelf_id: u64,
        books: &[SpineBook],
    ) -> Result<(), L2ShelfError> {
        if !self.layouts.contains_key(&shelf_id) {
            return Err(L2ShelfError::ShelfNotFound(shelf_id));
        }
        let layout = ShelfBayLayout::new(shelf_id, books, self.config)?;
        self.layouts.insert(shelf_id, layout);
        Ok(())
    }

    /// Changes the active shelf without requiring adjacency.
    pub fn set_current_shelf(&mut self, shelf_id: u64) -> Result<(), L2ShelfError> {
        if !self.layouts.contains_key(&shelf_id) {
            return Err(L2ShelfError::ShelfNotFound(shelf_id));
        }
        if self.current_shelf_id != shelf_id {
            self.current_shelf_id = shelf_id;
            self.pull = None;
            self.swipe.reset();
        }
        Ok(())
    }

    /// Returns the adjacent shelf id in the same A~E zone, if any.
    pub fn adjacent_shelf_id(&self, direction: HorizontalDirection) -> Option<u64> {
        let neighbors = self.zone_neighbors.get(&self.current_shelf_id)?;
        match direction {
            HorizontalDirection::Previous => neighbors[0],
            HorizontalDirection::Next => neighbors[1],
        }
    }

    /// Switches to the previous/next shelf within the same zone (no wrap).
    pub fn switch_adjacent(&mut self, direction: HorizontalDirection) -> Option<ShelfSwitch> {
        let from_shelf_id = self.current_shelf_id;
        let to_shelf_id = self.adjacent_shelf_id(direction)?;
        let zone = *self.shelf_zones.get(&to_shelf_id)?;
        self.current_shelf_id = to_shelf_id;
        self.pull = None;
        self.swipe.reset();
        Some(ShelfSwitch {
            from_shelf_id,
            to_shelf_id,
            zone,
            direction,
        })
    }

    pub fn swipe_begin(&mut self, x_px: f32, y_px: f32) {
        self.swipe.begin(x_px, y_px);
    }

    pub fn swipe_update(&mut self, x_px: f32, y_px: f32) {
        self.swipe.update(x_px, y_px);
    }

    pub fn swipe_cancel(&mut self) {
        self.swipe.reset();
    }

    pub fn swipe_is_active(&self) -> bool {
        self.swipe.start.is_some()
    }

    /// Ends a horizontal drag: a left swipe selects the next same-zone shelf
    /// and a right swipe selects the previous one, subject to distance,
    /// horizontal dominance and edge limits.
    pub fn swipe_end(
        &mut self,
        x_px: f32,
        y_px: f32,
        viewport_width_px: f32,
    ) -> Option<ShelfSwitch> {
        let start = self.swipe.start.take()?;
        self.swipe.reset();
        if !x_px.is_finite() || !y_px.is_finite() {
            return None;
        }
        let delta = Vec2::new(x_px, y_px) - start;
        let viewport_width = if viewport_width_px.is_finite() && viewport_width_px > 0.0 {
            viewport_width_px
        } else {
            0.0
        };
        let threshold = (viewport_width * SWIPE_DISTANCE_FRACTION).max(SWIPE_MIN_DISTANCE_PX);
        if delta.x.abs() < threshold {
            return None;
        }
        if delta.x.abs() < delta.y.abs() * SWIPE_HORIZONTAL_DOMINANCE {
            return None;
        }
        let direction = if delta.x < 0.0 {
            HorizontalDirection::Next
        } else {
            HorizontalDirection::Previous
        };
        self.switch_adjacent(direction)
    }

    /// Picks the book under a tap in the current shelf layout.
    pub fn pick_current_at(&self, x_px: f32, y_px: f32) -> Option<SpinePick> {
        self.current_layout()?.pick_at(x_px, y_px)
    }

    pub fn pick_current_book_id(&self, x_px: f32, y_px: f32) -> Option<u64> {
        self.pick_current_at(x_px, y_px).map(|pick| pick.book_id)
    }

    /// Selects a spine and starts its pull animation without a callback.
    pub fn select_current_at(&mut self, x_px: f32, y_px: f32) -> Option<SpinePick> {
        let pick = self.pick_current_at(x_px, y_px)?;
        self.pull = Some(BookPullAnimation::start(pick.book_id));
        Some(pick)
    }

    /// Selects a spine, starts the 250 ms pull animation and invokes the
    /// callback with on_book_selected(book_id).
    pub fn select_current_at_with_callback(
        &mut self,
        x_px: f32,
        y_px: f32,
        callback: &dyn BookSelectedCallback,
    ) -> Option<SpinePick> {
        let pick = self.select_current_at(x_px, y_px)?;
        callback.on_book_selected(pick.book_id);
        Some(pick)
    }

    pub fn clear_pull(&mut self) {
        self.pull = None;
    }

    pub fn pull_animation(&self) -> Option<&BookPullAnimation> {
        self.pull.as_ref()
    }

    pub fn pull_pose(&self) -> Option<BookPullPose> {
        self.pull.as_ref().map(BookPullAnimation::pose)
    }

    pub fn pull_progress(&self) -> f32 {
        self.pull
            .as_ref()
            .map(BookPullAnimation::progress)
            .unwrap_or(0.0)
    }

    pub fn update(&mut self, dt_seconds: f32) {
        if let Some(pull) = self.pull.as_mut() {
            pull.update(dt_seconds);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    struct RecordingCallback {
        selected: Mutex<Vec<u64>>,
    }

    impl RecordingCallback {
        fn new() -> Self {
            Self {
                selected: Mutex::new(Vec::new()),
            }
        }

        fn selected(&self) -> Vec<u64> {
            self.selected.lock().unwrap().clone()
        }
    }

    impl BookSelectedCallback for RecordingCallback {
        fn on_book_selected(&self, book_id: u64) {
            self.selected.lock().unwrap().push(book_id);
        }
    }

    fn mixed_width_books(count: usize) -> Vec<SpineBook> {
        (0..count)
            .map(|index| {
                let tenths = 180 + ((index * 37) % 371) as u32;
                let width_mm = tenths as f32 / 10.0;
                let height_mm = 170.0 + (index % 5) as f32 * 12.0;
                SpineBook::new(1000 + index as u64, width_mm, height_mm)
            })
            .collect()
    }

    #[test]
    fn shelf_geometry_matches_canonical_grid() {
        let config = ShelfLayoutConfig::default();
        let geometry = ShelfBayGeometry::from_config(&config).unwrap();
        assert_eq!(geometry.columns, L2_SHELF_COLUMNS);
        assert_eq!(geometry.tiers, L2_SHELF_TIERS);
        assert!((geometry.frame_width_px - 3200.0).abs() < 1.0e-3);
        assert!((geometry.frame_height_px - 2200.0).abs() < 1.0e-3);
        assert!((geometry.cell_width_px - 138.66667).abs() < 1.0e-3);
        assert!((geometry.cell_height_px - 72.0).abs() < 1.0e-3);

        let layout = ShelfBayLayout::empty(100, config).unwrap();
        assert_eq!(layout.slots.len(), L2_SHELF_COLUMNS * L2_SHELF_TIERS);
        assert_eq!(layout.total_books(), 0);
        for (index, slot) in layout.slots.iter().enumerate() {
            let tier = index / L2_SHELF_COLUMNS;
            let column = index % L2_SHELF_COLUMNS;
            assert_eq!(slot.column, column);
            assert_eq!(slot.tier, tier);
            assert_eq!(slot.slot_index, index);
            let (origin_x, origin_y) = geometry.cell_origin_px(column, tier).unwrap();
            assert!((slot.origin_x_px - origin_x).abs() < 1.0e-4);
            assert!((slot.origin_y_px - origin_y).abs() < 1.0e-4);
            assert!(slot.origin_x_px >= geometry.board_px);
            assert!(slot.origin_x_px + slot.width_px <= geometry.frame_width_px);
            assert!(slot.origin_y_px >= geometry.board_px);
            assert!(slot.origin_y_px + slot.height_px <= geometry.frame_height_px);
        }
        assert!(geometry.cell_origin_px(L2_SHELF_COLUMNS, 0).is_none());
        assert!(geometry.cell_origin_px(0, L2_SHELF_TIERS).is_none());
        assert!(layout.pick_at(0.0, 0.0).is_none());
        assert!(layout
            .pick_at(geometry.frame_width_px - 1.0, geometry.frame_height_px * 0.5)
            .is_none());
    }

    #[test]
    fn mixed_18_to_55_mm_spines_pick_100_percent_accurately() {
        let config = ShelfLayoutConfig::default();
        let books = mixed_width_books(240);
        let layout = ShelfBayLayout::new(100, &books, config).unwrap();
        assert_eq!(layout.total_books(), books.len());

        let mut seen_ids = HashSet::new();
        let mut sampled = 0_usize;
        let mut mismatches = 0_usize;
        for slot in &layout.slots {
            let mut cursor = 0.0_f32;
            assert!(slot.books.len() <= BOOKS_PER_CELL);
            assert!(slot.used_width_px <= slot.width_px + 1.0e-3);
            let slot_scale = slot
                .books
                .first()
                .map(|span| span.width_px() / (span.width_mm * config.pixels_per_mm))
                .unwrap_or(1.0);
            for span in &slot.books {
                assert!(seen_ids.insert(span.book_id), "book placed twice");
                assert!((span.start_px - cursor).abs() < 1.0e-3);
                let expected_width = span.width_mm * config.pixels_per_mm * slot_scale;
                assert!(
                    (span.width_px() - expected_width).abs() < 2.0e-2,
                    "span width {} vs expected {}",
                    span.width_px(),
                    expected_width
                );
                cursor = span.end_px;
            }
            assert!((cursor - slot.used_width_px).abs() < 1.0e-3);
            if let Some(last) = slot.books.last() {
                assert!(layout
                    .pick_at(
                        slot.origin_x_px + last.end_px,
                        slot.origin_y_px + slot.height_px * 0.5,
                    )
                    .is_none());
            }

            let sample_y = slot.origin_y_px + slot.height_px * 0.5;
            for (index, span) in slot.books.iter().enumerate() {
                let width = span.end_px - span.start_px;
                for fraction in [0.0_f32, 0.01, 0.25, 0.5, 0.75, 0.99] {
                    let local_x = span.start_px + width * fraction;
                    let frame_x = slot.origin_x_px + local_x;
                    let picked = layout.pick_at(frame_x, sample_y);
                    sampled += 1;
                    if picked.map(|pick| pick.book_id) != Some(span.book_id) {
                        mismatches += 1;
                    }
                    let pick = picked.expect("every sampled point must hit a spine");
                    assert_eq!(pick.shelf_id, 100);
                    assert_eq!(pick.slot_index, slot.slot_index);
                    assert_eq!(pick.column, slot.column);
                    assert_eq!(pick.tier, slot.tier);
                    assert_eq!(pick.book_index, index);
                    assert!((pick.local_x_px - local_x).abs() < 1.0e-3);
                    let (span_slot, picked_span) = layout.pick_span_at(frame_x, sample_y).unwrap();
                    assert_eq!(span_slot, slot.slot_index);
                    assert_eq!(picked_span.book_id, span.book_id);
                }

                // Exact boundary semantics: [start, end), so end belongs to
                // the next spine if one exists, otherwise to empty slot space.
                let boundary_x = slot.origin_x_px + span.end_px;
                let boundary_pick = layout.pick_at(boundary_x, sample_y).map(|pick| pick.book_id);
                let expected_boundary = slot.books.get(index + 1).map(|next| next.book_id);
                assert_eq!(boundary_pick, expected_boundary);
            }
            // The rest of an unfilled cell is empty wood, not a spine.
            assert!(layout
                .pick_at(
                    slot.origin_x_px + slot.used_width_px + 0.01,
                    sample_y,
                )
                .is_none());
        }
        assert_eq!(seen_ids.len(), books.len());
        assert!(sampled >= books.len() * 6);
        assert_eq!(mismatches, 0, "mixed-width picking must be 100% accurate");

        // Board/divider pixels are not pickable.
        let first_slot = &layout.slots[0];
        let board_y = first_slot.origin_y_px - geometry_board_half(&layout);
        assert!(layout.pick_at(first_slot.origin_x_px + 5.0, board_y).is_none());
        let divider_x = first_slot.origin_x_px + first_slot.width_px + geometry_board_half(&layout);
        assert!(layout
            .pick_at(divider_x, first_slot.origin_y_px + first_slot.height_px * 0.5)
            .is_none());
    }

    fn geometry_board_half(layout: &ShelfBayLayout) -> f32 {
        layout.geometry.board_px * 0.5
    }

    #[test]
    fn invalid_books_config_and_overflow_are_rejected() {
        assert!(matches!(
            ShelfLayoutConfig {
                columns: 0,
                ..ShelfLayoutConfig::default()
            }
            .validate(),
            Err(L2ShelfError::InvalidConfig(_))
        ));
        assert!(matches!(
            ShelfLayoutConfig {
                tiers: 0,
                ..ShelfLayoutConfig::default()
            }
            .validate(),
            Err(L2ShelfError::InvalidConfig(_))
        ));
        assert!(matches!(
            ShelfLayoutConfig {
                pixels_per_mm: f32::NAN,
                ..ShelfLayoutConfig::default()
            }
            .validate(),
            Err(L2ShelfError::InvalidConfig(_))
        ));
        assert!(matches!(
            ShelfLayoutConfig {
                pixels_per_mm: 0.0,
                ..ShelfLayoutConfig::default()
            }
            .validate(),
            Err(L2ShelfError::InvalidConfig(_))
        ));

        let config = ShelfLayoutConfig::default();
        for width_mm in [17.99_f32, 55.01, f32::NAN, f32::INFINITY] {
            let error = ShelfBayLayout::new(1, &[SpineBook::with_width(7, width_mm)], config)
                .unwrap_err();
            assert!(matches!(
                error,
                L2ShelfError::InvalidSpineWidth { book_id: 7, .. }
            ));
        }
        assert!(matches!(
            ShelfBayLayout::new(
                1,
                &[SpineBook::new(8, 30.0, f32::NAN)],
                config
            ),
            Err(L2ShelfError::InvalidSpineHeight { book_id: 8, .. })
        ));
        assert!(matches!(
            ShelfBayLayout::new(
                1,
                &[
                    SpineBook::with_width(9, 22.0),
                    SpineBook::with_width(9, 35.0)
                ],
                config
            ),
            Err(L2ShelfError::DuplicateBookId { book_id: 9 })
        ));

        let narrow = ShelfLayoutConfig {
            columns: 32,
            tiers: 1,
            pixels_per_mm: 1.0,
        };
        let sides: Vec<SpineBook> = (0..(32 * BOOKS_PER_CELL + 1))
            .map(|index| SpineBook::with_width(1000 + index as u64, 55.0))
            .collect();
        let overflow = ShelfBayLayout::new(100, &sides, narrow).unwrap_err();
        assert!(matches!(
            overflow,
            L2ShelfError::ShelfOverflow { shelf_id: 100, .. }
        ));
        if let L2ShelfError::ShelfOverflow { book_id, .. } = overflow {
            assert_eq!(book_id, 1000 + (32 * BOOKS_PER_CELL) as u64);
        }

        let topology = LibraryTopology::generate_l1();
        let mut deck = L2ShelfDeck::new(&topology, config).unwrap();
        assert!(matches!(
            deck.load_books(999, &[]),
            Err(L2ShelfError::ShelfNotFound(999))
        ));
        assert!(matches!(
            deck.set_current_shelf(999),
            Err(L2ShelfError::ShelfNotFound(999))
        ));
    }

    #[test]
    fn swipe_switches_same_zone_adjacent_shelves_only() {
        let topology = LibraryTopology::generate_l1();
        let mut deck = L2ShelfDeck::new(&topology, ShelfLayoutConfig::default()).unwrap();
        assert_eq!(deck.current_shelf_id(), 100);
        assert_eq!(deck.current_zone(), Some(Zone::A));
        assert_eq!(
            deck.adjacent_shelf_id(HorizontalDirection::Next),
            Some(101)
        );
        assert_eq!(
            deck.adjacent_shelf_id(HorizontalDirection::Previous),
            None
        );

        // Short drags and mostly vertical drags do not switch shelves.
        deck.swipe_begin(800.0, 500.0);
        deck.swipe_update(740.0, 505.0);
        assert!(deck.swipe_end(740.0, 505.0, 1080.0).is_none());
        assert_eq!(deck.current_shelf_id(), 100);

        deck.swipe_begin(800.0, 500.0);
        deck.swipe_update(600.0, 900.0);
        assert!(deck.swipe_end(600.0, 900.0, 1080.0).is_none());
        assert_eq!(deck.current_shelf_id(), 100);

        deck.swipe_begin(800.0, 500.0);
        deck.swipe_cancel();
        assert!(!deck.swipe_is_active());
        assert!(deck.swipe_end(300.0, 500.0, 1080.0).is_none());

        // Left swipe goes to the next shelf in the same zone.
        deck.swipe_begin(800.0, 500.0);
        deck.swipe_update(600.0, 510.0);
        let next = deck.swipe_end(600.0, 510.0, 1080.0).unwrap();
        assert_eq!(
            next,
            ShelfSwitch {
                from_shelf_id: 100,
                to_shelf_id: 101,
                zone: Zone::A,
                direction: HorizontalDirection::Next,
            }
        );
        assert_eq!(deck.current_shelf_id(), 101);

        // Right swipe returns to the previous shelf.
        deck.swipe_begin(500.0, 500.0);
        deck.swipe_update(750.0, 490.0);
        let previous = deck.swipe_end(750.0, 490.0, 1080.0).unwrap();
        assert_eq!(previous.from_shelf_id, 101);
        assert_eq!(previous.to_shelf_id, 100);
        assert_eq!(previous.direction, HorizontalDirection::Previous);

        // Swiping past either edge never crosses into another zone.
        assert_eq!(
            deck.switch_adjacent(HorizontalDirection::Previous),
            None
        );
        assert_eq!(
            deck.switch_adjacent(HorizontalDirection::Next)
                .unwrap()
                .to_shelf_id,
            101
        );
        assert_eq!(
            deck.switch_adjacent(HorizontalDirection::Next)
                .unwrap()
                .to_shelf_id,
            102
        );
        assert_eq!(
            deck.switch_adjacent(HorizontalDirection::Next)
                .unwrap()
                .to_shelf_id,
            103
        );
        assert_eq!(deck.current_shelf_id(), 103);
        assert_eq!(deck.current_zone(), Some(Zone::A));
        assert_eq!(deck.adjacent_shelf_id(HorizontalDirection::Next), None);
        deck.swipe_begin(800.0, 500.0);
        assert!(deck.swipe_end(400.0, 500.0, 1080.0).is_none());
        assert_eq!(deck.current_shelf_id(), 103);

        // A fresh zone starts its own ordered chain.
        deck.set_current_shelf(104).unwrap();
        assert_eq!(deck.current_zone(), Some(Zone::B));
        let zone_b = deck.switch_adjacent(HorizontalDirection::Next).unwrap();
        assert_eq!(zone_b.to_shelf_id, 105);
        assert_eq!(zone_b.zone, Zone::B);

        // Changing current shelf resets active pull/swipe state.
        deck.load_books(105, &mixed_width_books(12)).unwrap();
        let pick = {
            let layout = deck.current_layout().unwrap();
            let slot = &layout.slots[0];
            let span = &slot.books[0];
            let point = (
                slot.origin_x_px + span.start_px + span.width_px() * 0.5,
                slot.origin_y_px + slot.height_px * 0.5,
            );
            deck.select_current_at(point.0, point.1).unwrap()
        };
        assert_eq!(pick.shelf_id, 105);
        assert!(deck.pull_animation().is_some());
        deck.swipe_begin(800.0, 400.0);
        let switched = deck.swipe_end(500.0, 400.0, 1080.0).unwrap();
        assert_eq!(switched.to_shelf_id, 106);
        assert!(deck.pull_animation().is_none());
        assert!(!deck.swipe_is_active());

        // Zone E (5 shelves, 116..=120) ends cleanly at 120.
        deck.set_current_shelf(120).unwrap();
        assert_eq!(deck.current_zone(), Some(Zone::E));
        assert_eq!(deck.adjacent_shelf_id(HorizontalDirection::Next), None);
        assert_eq!(
            deck.adjacent_shelf_id(HorizontalDirection::Previous),
            Some(119)
        );
    }

    #[test]
    fn tap_selects_spine_starts_250ms_pull_and_calls_callback() {
        assert!((SPINE_PULL_DURATION_SECONDS - 0.25).abs() < 1.0e-6);
        assert!((SPINE_PULL_OUT_FRACTION - 0.40).abs() < 1.0e-6);
        assert!((SPINE_PULL_TILT_DEGREES - 6.0).abs() < 1.0e-6);

        let topology = LibraryTopology::generate_l1();
        let books = mixed_width_books(36);
        let mut deck = L2ShelfDeck::with_shelves(
            &topology,
            vec![(100, books.clone())],
            ShelfLayoutConfig::default(),
        )
        .unwrap();
        let layout = deck.current_layout().unwrap().clone();
        assert_eq!(layout.total_books(), 36);

        let (slot, target_span, next_span) = {
            let slot = layout
                .slots
                .iter()
                .find(|slot| slot.books.len() >= 2)
                .expect("at least one cell has two books");
            (
                slot.clone(),
                slot.books[0].clone(),
                slot.books[1].clone(),
            )
        };
        let target_x =
            slot.origin_x_px + target_span.start_px + target_span.width_px() * 0.5;
        let target_y = slot.origin_y_px + slot.height_px * 0.5;

        let callback = RecordingCallback::new();
        let pick = deck
            .select_current_at_with_callback(target_x, target_y, &callback)
            .expect("tap must pick the first spine in the slot");
        assert_eq!(pick.book_id, target_span.book_id);
        assert_eq!(pick.slot_index, slot.slot_index);
        assert_eq!(callback.selected(), vec![target_span.book_id]);

        let animation = deck.pull_animation().expect("pull animation started");
        assert_eq!(animation.book_id(), target_span.book_id);
        assert_eq!(animation.elapsed_seconds(), 0.0);
        assert!((animation.duration_seconds() - 0.25).abs() < 1.0e-6);
        assert!(animation.is_active());
        assert!(!animation.is_complete());
        let start_pose = deck.pull_pose().unwrap();
        assert_eq!(start_pose.progress, 0.0);
        assert_eq!(start_pose.pull_fraction, 0.0);
        assert_eq!(start_pose.tilt_radians, 0.0);
        assert!(!start_pose.completed);

        deck.update(SPINE_PULL_DURATION_SECONDS * 0.5);
        let mid_pose = deck.pull_pose().unwrap();
        assert!((mid_pose.progress - 0.5).abs() < 1.0e-4);
        assert!(mid_pose.eased_progress > 0.0 && mid_pose.eased_progress < 1.0);
        assert!(mid_pose.pull_fraction > 0.0 && mid_pose.pull_fraction < 0.40);
        assert!(mid_pose.tilt_radians > 0.0);
        assert!(mid_pose.tilt_radians < SPINE_PULL_TILT_DEGREES.to_radians());
        assert!(!mid_pose.completed);
        assert!(deck.pull_animation().unwrap().is_active());

        deck.update(SPINE_PULL_DURATION_SECONDS * 0.5);
        let done_pose = deck.pull_pose().unwrap();
        assert_eq!(done_pose.progress, 1.0);
        assert_eq!(done_pose.eased_progress, 1.0);
        assert!((done_pose.pull_fraction - 0.40).abs() < 1.0e-6);
        assert!(
            (done_pose.tilt_radians - SPINE_PULL_TILT_DEGREES.to_radians()).abs() < 1.0e-6
        );
        assert!(done_pose.completed);
        assert!((done_pose.pulled_depth(0.24) - 0.096).abs() < 1.0e-6);
        assert!(deck.pull_animation().unwrap().is_complete());

        // Further time and invalid deltas keep the completed pose stable.
        deck.update(1.0);
        assert_eq!(deck.pull_pose().unwrap().progress, 1.0);
        deck.update(f32::NAN);
        deck.update(-0.5);
        assert_eq!(deck.pull_pose().unwrap().progress, 1.0);

        // A miss does not fire the callback or replace the animation.
        let miss = deck.select_current_at_with_callback(0.0, 0.0, &callback);
        assert!(miss.is_none());
        assert_eq!(callback.selected(), vec![target_span.book_id]);

        // Tapping the next spine selects it and restarts the animation.
        let next_x = slot.origin_x_px + next_span.start_px + next_span.width_px() * 0.5;
        let second_pick = deck
            .select_current_at_with_callback(next_x, target_y, &callback)
            .unwrap();
        assert_eq!(second_pick.book_id, next_span.book_id);
        assert_eq!(
            callback.selected(),
            vec![target_span.book_id, next_span.book_id]
        );
        assert_eq!(deck.pull_progress(), 0.0);
        assert_eq!(
            deck.pull_animation().unwrap().book_id(),
            next_span.book_id
        );

        // Closure callbacks receive the same event.
        let closure_ids = Mutex::new(Vec::new());
        let closure = |book_id: u64| closure_ids.lock().unwrap().push(book_id);
        let third_slot = layout
            .slots
            .iter()
            .find(|slot| slot.books.len() >= 3)
            .unwrap();
        let third = third_slot.books[2].clone();
        let third_x = third_slot.origin_x_px
            + third.start_px
            + third.width_px() * 0.5;
        let third_y = third_slot.origin_y_px + third_slot.height_px * 0.5;
        let third_pick = deck
            .select_current_at_with_callback(third_x, third_y, &closure)
            .unwrap();
        assert_eq!(third_pick.book_id, third.book_id);
        assert_eq!(*closure_ids.lock().unwrap(), vec![third.book_id]);

        deck.clear_pull();
        assert!(deck.pull_animation().is_none());
        assert_eq!(deck.pull_progress(), 0.0);
    }

    #[test]
    fn explicit_slots_place_spines_in_requested_cells_and_keep_auto_flow() {
        let config = ShelfLayoutConfig::default();
        let books = vec![
            SpineBook::with_slot(1, 30.0, 210.0, Some(17)),
            SpineBook::with_slot(2, 30.0, 210.0, Some(0)),
            SpineBook::with_slot(3, 30.0, 210.0, None),
            // Out-of-range slot must not fail the shelf; falls back to auto.
            SpineBook::with_slot(4, 30.0, 210.0, Some(999)),
        ];
        let layout = ShelfBayLayout::new(100, &books, config).unwrap();
        assert_eq!(layout.total_books(), 4);
        assert_eq!(layout.slot_of_book(1), Some(17));
        assert_eq!(layout.slot_of_book(2), Some(0));
        assert_eq!(
            layout.slots[17].books.iter().map(|s| s.book_id).collect::<Vec<_>>(),
            vec![1]
        );
        // Auto books (3 and the out-of-range 4) flow into the first cell that
        // still has room, which already contains explicit book 2.
        assert_eq!(
            layout.slots[0].books.iter().map(|s| s.book_id).collect::<Vec<_>>(),
            vec![2, 3, 4]
        );
        assert_eq!(layout.slot_of_book(3), Some(0));
        assert_eq!(layout.slot_of_book(4), Some(0));

        // slot_index_at resolves any cell center to its tier-major index.
        let slot = &layout.slots[17];
        assert_eq!(
            layout.slot_index_at(
                slot.origin_x_px + slot.width_px * 0.5,
                slot.origin_y_px + slot.height_px * 0.5,
            ),
            Some(17)
        );
    }
}


