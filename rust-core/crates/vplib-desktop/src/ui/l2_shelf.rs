//! Desktop L2 frontal bookshelf view.
//!
//! Mirrors the Android `L2ShelfScreen` 2D elevation: a 15x15 wooden bookcase
//! whose spines come from the shared `vplib_scene::L2ShelfDeck` layout. The
//! same frame rectangle transform is used by pointer picking so clicks land on
//! the spine that is painted under the cursor.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use egui::epaint::TextShape;
use egui::text::{LayoutJob, TextFormat};
use egui::{Align, Align2, Color32, Context, FontId, Galley, Painter, Pos2, Rect, Stroke, StrokeKind};

use super::{category_display_name, parse_srgb_hex, WorkspaceController};

const SHELF_WOOD_DARK: Color32 = Color32::from_rgb(0x6E, 0x42, 0x1F);
const SHELF_WOOD_MID: Color32 = Color32::from_rgb(0xA6, 0x6B, 0x37);
const SHELF_WOOD_LIGHT: Color32 = Color32::from_rgb(0xD9, 0xA2, 0x5E);
const SHELF_WOOD_HIGHLIGHT: Color32 = Color32::from_rgb(0xF2, 0xCE, 0x94);
const SHELF_BACK_WALL: Color32 = Color32::from_rgb(0x4A, 0x2A, 0x14);
const SHELF_INTERIOR_TOP: Color32 = Color32::from_rgb(0x36, 0x20, 0x0F);
const SHELF_INTERIOR_BOTTOM: Color32 = Color32::from_rgb(0x5B, 0x37, 0x1B);
const SHELF_GOLD: Color32 = Color32::from_rgb(0xF6, 0xC4, 0x45);

/// Height reserved at the top of the window for the L2 status bar.
pub const L2_TOP_BAR_HEIGHT: f32 = 62.0;
/// Smallest L2 shelf zoom factor (wheel zoom-out limit, 1/4 size).
pub const L2_MIN_ZOOM: f32 = 0.25;
/// Largest L2 shelf zoom factor (wheel zoom-in limit).
pub const L2_MAX_ZOOM: f32 = 8.0;
/// Per-frame time budget spent streaming missing spine title layouts.
const SPINE_TEXT_FRAME_BUDGET: Duration = Duration::from_millis(3);
/// Upper bound on cached title entries kept across shelves (guards huge
/// libraries against unbounded galley memory).
const MAX_CACHED_SPINE_TEXT_ENTRIES: usize = 40_000;

/// Key for one laid-out spine title. `extent` is the maximum character count
/// for stacked CJK titles or the 4px-quantized maximum line length for rotated
/// titles. `font_size_px` is already quantized to even points.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct SpineTextKey {
    book_id: u64,
    font_size_px: u32,
    extent: u32,
    rotated: bool,
}

#[derive(Clone)]
struct SpineTextEntry {
    galley: Arc<Galley>,
    row_height: f32,
}

#[derive(Default)]
struct ShelfTextCache {
    revision: Option<u64>,
    entries: HashMap<SpineTextKey, SpineTextEntry>,
}

/// Persistent L2 spine-title layout cache with per-shelf streaming.
///
/// Entries are keyed by book id, quantized font size, layout extent and
/// orientation, and are invalidated whenever the catalog revision changes.
#[derive(Default)]
pub struct L2SpineTextCache {
    shelves: HashMap<u64, ShelfTextCache>,
    total_entries: usize,
}

impl L2SpineTextCache {
    fn shelf_mut(&mut self, shelf_id: u64, revision: u64) -> &mut ShelfTextCache {
        let cache = self.shelves.entry(shelf_id).or_default();
        if cache.revision != Some(revision) {
            let stale = cache.entries.len();
            cache.entries.clear();
            cache.revision = Some(revision);
            self.total_entries = self.total_entries.saturating_sub(stale);
        }
        cache
    }

    fn insert(&mut self, shelf_id: u64, revision: u64, key: SpineTextKey, entry: SpineTextEntry) {
        let cache = self.shelf_mut(shelf_id, revision);
        if cache.entries.insert(key, entry).is_none() {
            self.total_entries += 1;
        }
        if self.total_entries > MAX_CACHED_SPINE_TEXT_ENTRIES {
            let mut removed = 0usize;
            for (id, shelf) in self.shelves.iter_mut() {
                if *id != shelf_id {
                    removed += shelf.entries.len();
                    shelf.entries.clear();
                    shelf.revision = None;
                }
            }
            self.total_entries = self.total_entries.saturating_sub(removed);
        }
    }

    #[cfg(test)]
    fn len_for_shelf(&self, shelf_id: u64) -> usize {
        self.shelves
            .get(&shelf_id)
            .map(|shelf| shelf.entries.len())
            .unwrap_or(0)
    }
}

/// User-controlled zoom and pan of the L2 frontal shelf bay.
///
/// `pan_x`/`pan_y` are logical screen-pixel offsets from the fitted position
/// and are not clamped, so the whole shelf can be moved freely on both axes.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct L2ShelfView {
    pub zoom: f32,
    pub pan_x: f32,
    pub pan_y: f32,
    shelf_id: Option<u64>,
}

impl Default for L2ShelfView {
    fn default() -> Self {
        Self {
            zoom: 1.0,
            pan_x: 0.0,
            pan_y: 0.0,
            shelf_id: None,
        }
    }
}

impl L2ShelfView {
    /// Returns the shelf to the fitted (zoom 1, no pan) view.
    pub fn reset(&mut self) {
        self.zoom = 1.0;
        self.pan_x = 0.0;
        self.pan_y = 0.0;
    }

    /// Resets the zoom/pan whenever the displayed shelf changes.
    pub fn sync_shelf(&mut self, shelf_id: u64) {
        if self.shelf_id != Some(shelf_id) {
            self.shelf_id = Some(shelf_id);
            self.reset();
        }
    }

    /// Moves the whole shelf by a logical screen-pixel delta (unlimited).
    pub fn pan_by(&mut self, dx: f32, dy: f32) {
        if dx.is_finite() {
            self.pan_x += dx;
        }
        if dy.is_finite() {
            self.pan_y += dy;
        }
    }

    /// Scales the shelf around the pointer so the book under the cursor
    /// stays under the cursor.
    pub fn zoom_at(
        &mut self,
        px: f32,
        py: f32,
        viewport_width: f32,
        viewport_height: f32,
        factor: f32,
    ) {
        if !px.is_finite()
            || !py.is_finite()
            || !factor.is_finite()
            || factor <= 0.0
            || !viewport_width.is_finite()
            || !viewport_height.is_finite()
            || viewport_width <= 0.0
            || viewport_height <= 0.0
        {
            return;
        }
        let viewport = Rect::from_min_size(
            Pos2::ZERO,
            egui::vec2(viewport_width, viewport_height),
        );
        let base = shelf_screen_rect(viewport);
        let current = shelf_screen_rect_with_view(viewport, self);
        let anchor_u = (px - current.left()) / current.width().max(1.0);
        let anchor_v = (py - current.top()) / current.height().max(1.0);
        let new_zoom = (self.zoom * factor).clamp(L2_MIN_ZOOM, L2_MAX_ZOOM);
        if (new_zoom - self.zoom).abs() <= 1.0e-6 {
            return;
        }
        let size = base.size() * new_zoom;
        let center = Pos2::new(
            px - anchor_u * size.x + size.x * 0.5,
            py - anchor_v * size.y + size.y * 0.5,
        );
        self.zoom = new_zoom;
        let offset = center - base.center();
        self.pan_x = offset.x;
        self.pan_y = offset.y;
    }
}

/// Rectangles the canonical 3200x2200 shelf bay inside the current window.
pub fn shelf_screen_rect(viewport: Rect) -> Rect {
    let margin = 14.0;
    let available = Rect::from_min_max(
        Pos2::new(viewport.left() + margin, viewport.top() + L2_TOP_BAR_HEIGHT),
        Pos2::new(
            viewport.right() - margin,
            (viewport.bottom() - margin).max(viewport.top() + L2_TOP_BAR_HEIGHT + 1.0),
        ),
    );
    let aspect = vplib_scene::L2_SHELF_WIDTH_MM / vplib_scene::L2_SHELF_HEIGHT_MM;
    let mut width = available.width().max(1.0);
    let mut height = width / aspect;
    if height > available.height() {
        height = available.height().max(1.0);
        width = height * aspect;
    }
    Rect::from_center_size(available.center(), egui::vec2(width, height))
}

/// Maps the canonical shelf bay into the window after zoom and pan.
pub fn shelf_screen_rect_with_view(viewport: Rect, view: &L2ShelfView) -> Rect {
    let base = shelf_screen_rect(viewport);
    let zoom = if view.zoom.is_finite() {
        view.zoom.clamp(L2_MIN_ZOOM, L2_MAX_ZOOM)
    } else {
        1.0
    };
    let pan_x = if view.pan_x.is_finite() { view.pan_x } else { 0.0 };
    let pan_y = if view.pan_y.is_finite() { view.pan_y } else { 0.0 };
    Rect::from_center_size(
        base.center() + egui::vec2(pan_x, pan_y),
        base.size() * zoom,
    )
}

/// Maps a logical window pointer position into shelf-bay frame pixels.
pub fn viewport_to_frame(px: f32, py: f32, viewport_width: f32, viewport_height: f32) -> (f32, f32) {
    viewport_to_frame_with_view(
        px,
        py,
        viewport_width,
        viewport_height,
        &L2ShelfView::default(),
    )
}

/// Maps shelf-bay frame pixels back into logical window coordinates using the
/// same zoom/pan transform as the painter.
pub fn frame_to_viewport_with_view(
    frame_x: f32,
    frame_y: f32,
    viewport_width: f32,
    viewport_height: f32,
    view: &L2ShelfView,
) -> (f32, f32) {
    let viewport = Rect::from_min_size(
        Pos2::ZERO,
        egui::vec2(viewport_width.max(1.0), viewport_height.max(1.0)),
    );
    let frame = shelf_screen_rect_with_view(viewport, view);
    let px = frame.left()
        + frame_x / vplib_scene::L2_SHELF_WIDTH_MM.max(1.0) * frame.width().max(1.0);
    let py = frame.top()
        + frame_y / vplib_scene::L2_SHELF_HEIGHT_MM.max(1.0) * frame.height().max(1.0);
    (px, py)
}

/// Active L2 spine drag: the dragged book follows the cursor and the bay cell
/// under the pointer is highlighted as the drop target.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct L2SpineDrag {
    pub book_id: u64,
    /// Logical window-space cursor position (egui points).
    pub cursor: [f32; 2],
    /// Cursor offset from the spine centre at press time, in logical points.
    pub grab_offset: [f32; 2],
    /// Tier-major bay slot currently under the cursor (None outside the shelf).
    pub target_slot: Option<usize>,
}

/// Maps a logical window pointer position into shelf-bay frame pixels using
/// the same zoom/pan transform as the painter.
pub fn viewport_to_frame_with_view(
    px: f32,
    py: f32,
    viewport_width: f32,
    viewport_height: f32,
    view: &L2ShelfView,
) -> (f32, f32) {
    let viewport = Rect::from_min_size(
        Pos2::ZERO,
        egui::vec2(viewport_width.max(1.0), viewport_height.max(1.0)),
    );
    let frame = shelf_screen_rect_with_view(viewport, view);
    let frame_x = (px - frame.left()) / frame.width().max(1.0)
        * vplib_scene::L2_SHELF_WIDTH_MM;
    let frame_y = (py - frame.top()) / frame.height().max(1.0)
        * vplib_scene::L2_SHELF_HEIGHT_MM;
    (frame_x, frame_y)
}

fn shade(color: [u8; 3], factor: f32) -> Color32 {
    let channel = |value: u8| {
        (value as f32 * factor)
            .round()
            .clamp(0.0, 255.0) as u8
    };
    Color32::from_rgb(channel(color[0]), channel(color[1]), channel(color[2]))
}

fn book_spine_color(base: [u8; 3], book_id: u64) -> Color32 {
    // Deterministic brightness variation so neighbouring spines stay distinct.
    let h = book_id.wrapping_mul(0x9E37_79B9_7F4A_7C15) >> 32;
    let factor = 0.72 + (h % 40) as f32 / 100.0;
    shade(base, factor)
}

/// True when `ch` belongs to a CJK script that is written vertically on
/// book spines (Chinese ideographs, kana, Hangul).
fn is_cjk_char(ch: char) -> bool {
    matches!(
        ch as u32,
        0x3040..=0x30FF
            | 0x3400..=0x4DBF
            | 0x4E00..=0x9FFF
            | 0xAC00..=0xD7AF
            | 0xF900..=0xFAFF
            | 0x20000..=0x323AF
    )
}

/// Chinese-only titles keep stacked upright glyphs on the spine. Titles with
/// any alphabetic non-CJK letter (English or mixed Chinese-English) rotate 90
/// degrees clockwise so the whole line reads top-to-bottom like a real spine.
pub fn spine_title_rotates(title: &str) -> bool {
    title
        .chars()
        .any(|ch| ch.is_alphabetic() && !is_cjk_char(ch))
}

/// Square-cell spine layout mirrors `vplib-renderer`: cell side `S = W * 0.72`,
/// glyph em `W * 0.85`, and a centre-to-centre pitch of `S * 0.85`, so cells
/// overlap by 15% of `S` and the rendered ink fills the pitch (no leading gap).
const SPINE_CELL_WIDTH_FACTOR: f32 = 0.72;
const SPINE_CELL_OVERLAP_FACTOR: f32 = 0.15;
const SPINE_GLYPH_SCALE: f32 = 0.85;

/// Spine title size scales linearly with the rendered spine width so the
/// glyphs stay glued to the spine when the shelf is zoomed: at 8x zoom the
/// spine dimensions grow 8x and so does the title. The size is the glyph em
/// (`W * 0.85`), rounded to a whole pixel and floored for readability; egui
/// caches galleys by this integer point size so panning/redrawing stays cheap.
fn spine_font_size(spine_width: f32) -> f32 {
    if !spine_width.is_finite() || spine_width <= 0.0 {
        return 8.0;
    }
    (spine_width * SPINE_GLYPH_SCALE).round().clamp(2.0, 160.0)
}

const SPINE_TITLE_COLOR: Color32 = Color32::from_rgb(255, 250, 238);

/// Subtle negative tracking for rotated English spine titles so the line reads
/// compactly along the spine instead of looking letter-spaced.
const SPINE_ROTATED_TRACKING_FACTOR: f32 = -0.045;

/// Vertical advance for the stacked grid. With em `W * 0.85` this yields
/// `S * 0.85` (15% cell overlap); the glyph ink fills the pitch so glyphs touch.
fn spine_line_height(font_size: f32) -> f32 {
    let pitch_factor =
        (SPINE_CELL_WIDTH_FACTOR * (1.0 - SPINE_CELL_OVERLAP_FACTOR)) / SPINE_GLYPH_SCALE;
    (font_size * pitch_factor).max(1.0)
}

/// Computes the cache key for a spine title. Returns `None` when the title has
/// no drawable glyphs or the spine is too small to fit any.
fn spine_text_key(
    book_id: u64,
    title: &str,
    spine: Rect,
    font_size: f32,
    row_height: f32,
) -> Option<(SpineTextKey, f32)> {
    let font_size_px = font_size as u32;
    if spine_title_rotates(title) {
        if title.trim().is_empty() {
            return None;
        }
        let max_length = (spine.height() - font_size * 0.5).max(font_size);
        // Quantize to 4 logical px so continuous zooming reuses cached entries.
        let extent = ((max_length.max(0.0) / 4.0).round() as u32 * 4).max(4);
        Some((
            SpineTextKey {
                book_id,
                font_size_px,
                extent,
                rotated: true,
            },
            0.0,
        ))
    } else {
        let glyph_count = title.chars().filter(|c| !c.is_whitespace()).count();
        if glyph_count == 0 {
            return None;
        }
        let available_height = (spine.height() - font_size * 0.45).max(0.0);
        let max_chars = (available_height / row_height.max(1.0))
            .floor()
            .max(0.0) as usize;
        if max_chars == 0 {
            return None;
        }
        let extent = max_chars.min(glyph_count) as u32;
        Some((
            SpineTextKey {
                book_id,
                font_size_px,
                extent,
                rotated: false,
            },
            row_height,
        ))
    }
}

fn layout_vertical_galley(
    painter: &Painter,
    title: &str,
    font_id: FontId,
    color: Color32,
    max_chars: usize,
) -> Arc<Galley> {
    let chars: Vec<char> = title.chars().filter(|c| !c.is_whitespace()).collect();
    let truncated = chars.len() > max_chars;
    let visible = if truncated && max_chars > 1 {
        max_chars - 1
    } else {
        max_chars
    };
    let mut text = String::new();
    let mut push_char = |ch: char| {
        if !text.is_empty() {
            text.push('\n');
        }
        text.push(ch);
    };
    for ch in chars.iter().take(visible) {
        push_char(*ch);
    }
    if truncated && max_chars > 0 {
        push_char('…');
    }
    let line_height = spine_line_height(font_id.size);
    let mut job = LayoutJob::default();
    job.halign = Align::Center;
    job.wrap.max_width = f32::INFINITY;
    job.append(
        &text,
        0.0,
        TextFormat {
            font_id,
            color,
            line_height: Some(line_height),
            ..Default::default()
        },
    );
    painter.layout_job(job)
}

fn layout_spine_galley(painter: &Painter, title: &str, key: SpineTextKey) -> Arc<Galley> {
    let font_size = key.font_size_px as f32;
    let font_id = FontId::proportional(font_size);
    if key.rotated {
        fit_rotated_galley(
            painter,
            title.trim(),
            &font_id,
            SPINE_TITLE_COLOR,
            key.extent as f32,
        )
    } else {
        layout_vertical_galley(
            painter,
            title,
            font_id,
            SPINE_TITLE_COLOR,
            key.extent as usize,
        )
    }
}

fn paint_spine_text(painter: &Painter, spine: Rect, key: SpineTextKey, entry: &SpineTextEntry) {
    if !spine.intersects(painter.clip_rect()) || entry.galley.size().x <= 0.0 {
        return;
    }
    let clip = spine.intersect(painter.clip_rect());
    if !clip.is_positive() {
        return;
    }
    if key.rotated {
        painter
            .with_clip_rect(clip)
            .add(rotated_text_shape(spine.center(), entry.galley.clone(), SPINE_TITLE_COLOR));
    } else {
        let font_size = key.font_size_px as f32;
        // Vertically center short titles; tight titles fill the spine.
        let free = (spine.height() - entry.galley.size().y).max(0.0);
        let start_y = spine.top() + free * 0.5 + font_size * 0.9 - entry.row_height * 0.5;
        // `LayoutJob::halign = Center` lays the stacked glyph rows out around
        // local x = 0, so the galley's mesh bounds are centered on zero rather
        // than starting at zero. Offset by the mesh centre to keep the glyphs
        // centered on the spine.
        let local_center_x = entry.galley.mesh_bounds.center().x;
        let pos = Pos2::new(spine.center().x - local_center_x, start_y);
        painter.with_clip_rect(clip).add(egui::Shape::Text(TextShape::new(
            pos,
            entry.galley.clone(),
            SPINE_TITLE_COLOR,
        )));
    }
}

fn fit_rotated_galley(
    painter: &Painter,
    text: &str,
    font_id: &FontId,
    color: Color32,
    max_length: f32,
) -> Arc<Galley> {
    let layout_line = |line: String| {
        let mut job = LayoutJob::default();
        job.wrap.max_width = f32::INFINITY;
        job.append(
            &line,
            0.0,
            TextFormat {
                font_id: font_id.clone(),
                color,
                extra_letter_spacing: font_id.size * SPINE_ROTATED_TRACKING_FACTOR,
                ..Default::default()
            },
        );
        painter.layout_job(job)
    };
    let full = layout_line(text.to_owned());
    if text.is_empty() || full.size().x <= max_length {
        return full;
    }
    let chars: Vec<char> = text.chars().collect();
    let candidate = |keep: usize| {
        let mut candidate: String = chars[..keep].iter().collect();
        let trimmed_len = candidate.trim_end().len();
        candidate.truncate(trimmed_len);
        if keep > 0 {
            candidate.push('…');
        }
        candidate
    };
    // Binary-search the longest prefix that fits instead of relayouting every
    // shorter prefix (O(n^2) layouts for long English titles).
    let mut lo = 0usize;
    let mut hi = chars.len().saturating_sub(1);
    let mut best: Option<Arc<Galley>> = None;
    while lo <= hi {
        let mid = (lo + hi) / 2;
        let galley = layout_line(candidate(mid));
        if galley.size().x <= max_length {
            best = Some(galley);
            lo = mid + 1;
        } else if mid == 0 {
            break;
        } else {
            hi = mid - 1;
        }
    }
    best.unwrap_or_else(|| layout_line(candidate(0)))
}

/// Builds a single-line text shape rotated 90 degrees clockwise and centered
/// at `center`, so the line runs from top to bottom.
fn rotated_text_shape(center: Pos2, galley: Arc<Galley>, color: Color32) -> egui::Shape {
    let angle = std::f32::consts::FRAC_PI_2;
    // Positive text angles rotate clockwise around `pos`; at 90 degrees the
    // local text center (cx, cy) maps to (-cy, cx). Shift `pos` so the rotated
    // line is centered at `center`.
    let local_center = galley.mesh_bounds.center().to_vec2();
    let rotated_center = egui::vec2(-local_center.y, local_center.x);
    let pos = center - rotated_center;
    egui::Shape::Text(TextShape::new(pos, galley, color).with_angle(angle))
}

struct SpineDraw<'a> {
    rect: Rect,
    book_id: u64,
    title: &'a str,
}

#[allow(clippy::too_many_arguments)]
fn draw_spine_titles(
    ctx: &Context,
    painter: &Painter,
    cache: &mut L2SpineTextCache,
    shelf_id: u64,
    revision: u64,
    spines: &[SpineDraw<'_>],
    row_height_for: &impl Fn(f32) -> f32,
    budget: Duration,
) {
    if spines.is_empty() {
        return;
    }
    let mut entries: Vec<Option<(SpineTextKey, SpineTextEntry)>> =
        Vec::with_capacity(spines.len());
    let mut missing: Vec<(usize, SpineTextKey, f32)> = Vec::new();
    {
        let shelf_cache = cache.shelf_mut(shelf_id, revision);
        for (index, spine) in spines.iter().enumerate() {
            let font_size = spine_font_size(spine.rect.width());
            let row_height = row_height_for(font_size);
            let Some((key, row_height)) =
                spine_text_key(spine.book_id, spine.title, spine.rect, font_size, row_height)
            else {
                entries.push(None);
                continue;
            };
            match shelf_cache.entries.get(&key) {
                Some(entry) => entries.push(Some((key, entry.clone()))),
                None => {
                    entries.push(None);
                    missing.push((index, key, row_height));
                }
            }
        }
    }

    for (spine, entry) in spines.iter().zip(entries.iter()) {
        if let Some((key, entry)) = entry {
            paint_spine_text(painter, spine.rect, *key, entry);
        }
    }
    if missing.is_empty() {
        return;
    }

    // Stream missing titles within a small per-frame budget so entering or
    // zooming a large shelf never blocks the UI thread on one massive frame.
    let started = Instant::now();
    let mut built: Vec<(SpineTextKey, SpineTextEntry)> = Vec::new();
    let mut remaining = false;
    for (processed, (index, key, row_height)) in missing.into_iter().enumerate() {
        if processed > 0 && started.elapsed() >= budget {
            remaining = true;
            break;
        }
        let spine = &spines[index];
        let galley = layout_spine_galley(painter, spine.title, key);
        let entry = SpineTextEntry {
            galley,
            row_height,
        };
        paint_spine_text(painter, spine.rect, key, &entry);
        built.push((key, entry));
    }
    for (key, entry) in built {
        cache.insert(shelf_id, revision, key, entry);
    }
    if remaining {
        ctx.request_repaint_after(Duration::from_millis(16));
    }
}

/// Draws the L2 bookshelf screen for the currently selected shelf.
pub fn draw(ctx: &Context, controller: &WorkspaceController, cache: &mut L2SpineTextCache) {
    draw_with_budget(ctx, controller, cache, SPINE_TEXT_FRAME_BUDGET);
}

fn draw_with_budget(
    ctx: &Context,
    controller: &WorkspaceController,
    cache: &mut L2SpineTextCache,
    budget: Duration,
) {
    let screen = ctx.screen_rect();
    let painter = ctx.layer_painter(egui::LayerId::new(
        egui::Order::Background,
        egui::Id::new("conilibrary_l2_shelf"),
    ));
    painter.rect_filled(screen, 0.0, SHELF_BACK_WALL);

    let Some(layout) = controller.deck.current_layout() else {
        return;
    };
    let Some(group) = controller.topology.shelf_group(layout.shelf_id) else {
        return;
    };
    let category_name = category_display_name(group.category_id as i32);
    let base_color = controller
        .topology
        .shelf_group(layout.shelf_id)
        .and_then(|g| parse_srgb_hex(g.zone_color_hex))
        .unwrap_or([166, 107, 55]);

    // Top status bar: category title + navigation hint.
    let bar_rect = Rect::from_min_max(
        Pos2::new(screen.left() + 12.0, screen.top() + 10.0),
        Pos2::new(screen.right() - 12.0, screen.top() + L2_TOP_BAR_HEIGHT - 6.0),
    );
    painter.rect_filled(bar_rect, 10.0, crate::ui::PANEL_BG);
    painter.rect_stroke(
        bar_rect,
        10.0,
        Stroke::new(1.0, crate::ui::PANEL_BORDER),
        StrokeKind::Inside,
    );
    painter.text(
        Pos2::new(bar_rect.left() + 14.0, bar_rect.center().y),
        Align2::LEFT_CENTER,
        format!(
            "{} · {} 区 · {} 本",
            category_name,
            group.zone.as_str(),
            layout.total_books()
        ),
        FontId::proportional(17.0),
        crate::ui::INK,
    );
    painter.text(
        Pos2::new(bar_rect.right() - 14.0, bar_rect.center().y),
        Align2::RIGHT_CENTER,
        "Esc 返回 L1 · A/D 或 ←/→ 切换书架 · 点击书脊抽书 · 拖动书脊换位 · 滚轮缩放(0.25x–8x) · 拖动木框或空白移动书架",
        FontId::proportional(12.0),
        crate::ui::INK_WEAK,
    );

    let frame = shelf_screen_rect_with_view(screen, &controller.l2_view);
    let geometry = &layout.geometry;
    let sx = frame.width() / geometry.frame_width_px.max(1.0);
    let sy = frame.height() / geometry.frame_height_px.max(1.0);
    let map_rect = |x: f32, y: f32, w: f32, h: f32| {
        Rect::from_min_max(
            Pos2::new(frame.left() + x * sx, frame.top() + y * sy),
            Pos2::new(frame.left() + (x + w) * sx, frame.top() + (y + h) * sy),
        )
    };

    // Outer wooden carcass.
    painter.rect_filled(frame, 4.0, SHELF_WOOD_MID);
    // Crown moulding and base plinth bands.
    let crown_h = (geometry.board_px * 0.55).max(6.0);
    painter.rect_filled(
        map_rect(0.0, 0.0, geometry.frame_width_px, crown_h),
        2.0,
        SHELF_WOOD_HIGHLIGHT,
    );
    painter.rect_filled(
        map_rect(
            0.0,
            geometry.frame_height_px - crown_h,
            geometry.frame_width_px,
            crown_h,
        ),
        2.0,
        SHELF_WOOD_DARK,
    );

    let row_height_for = |size: f32| spine_line_height(size);

    let books_by_id: HashMap<i64, &super::LibraryBook> = controller
        .catalog
        .books()
        .iter()
        .map(|book| (book.book_id, book))
        .collect();
    let highlighted = controller.highlighted_book_id.and_then(|id| u64::try_from(id).ok());
    let spine_drag = controller.l2_book_drag;
    let mut drag_ghost: Option<(Rect, [u8; 3], u64, &str)> = None;
    let mut spine_draws: Vec<SpineDraw<'_>> = Vec::new();
    for slot in &layout.slots {
        let cell = map_rect(slot.origin_x_px, slot.origin_y_px, slot.width_px, slot.height_px);
        if spine_drag.and_then(|drag| drag.target_slot) == Some(slot.slot_index) {
            painter.rect_filled(
                cell,
                2.0,
                Color32::from_rgba_unmultiplied(246, 196, 69, 42),
            );
            painter.rect_stroke(
                cell.shrink(1.5),
                2.0,
                Stroke::new(3.0, SHELF_GOLD),
                StrokeKind::Inside,
            );
        }
        // Recessed dark interior with a lighter bottom lip.
        painter.rect_filled(cell, 1.5, SHELF_INTERIOR_TOP);
        let lower = Rect::from_min_max(
            Pos2::new(cell.left(), cell.top() + cell.height() * 0.55),
            cell.max,
        );
        painter.rect_filled(lower, 1.5, SHELF_INTERIOR_BOTTOM);

        // Shelf board lip under each cell.
        let lip_h = (geometry.board_px * 0.35 * sy).max(2.5);
        let lip = Rect::from_min_max(
            Pos2::new(cell.left(), cell.bottom()),
            Pos2::new(cell.right(), cell.bottom() + lip_h),
        );
        painter.rect_filled(lip, 1.0, SHELF_WOOD_LIGHT);
        painter.line_segment(
            [lip.left_bottom(), lip.right_bottom()],
            Stroke::new(1.0, Color32::from_rgb(0x3F, 0x24, 0x11)),
        );

        let px_per_mm = geometry.pixels_per_mm.max(f32::EPSILON);
        let cell_height_mm = slot.height_px / px_per_mm;
        for span in &slot.books {
            let x = slot.origin_x_px + span.start_px;
            let height_mm = span.height_mm.clamp(60.0, cell_height_mm * 0.96);
            let fraction = (height_mm / cell_height_mm).clamp(0.35, 0.96);
            let top = slot.origin_y_px + slot.height_px * (1.0 - fraction);
            let spine = map_rect(x, top, span.width_px().max(1.0), slot.height_px * fraction);
            if !spine.intersects(painter.clip_rect()) {
                continue;
            }
            let book = books_by_id.get(&(span.book_id as i64)).copied();
            let color = book
                .and_then(|book| parse_srgb_hex(&book.color_hex))
                .unwrap_or(base_color);
            if spine_drag.is_some_and(|drag| drag.book_id == span.book_id) {
                if let Some(book) = book {
                    let ghost_center = Pos2::new(
                        spine_drag.unwrap().cursor[0] - spine_drag.unwrap().grab_offset[0],
                        spine_drag.unwrap().cursor[1] - spine_drag.unwrap().grab_offset[1],
                    );
                    let ghost = Rect::from_center_size(
                        ghost_center,
                        spine.size() * 1.04,
                    );
                    drag_ghost = Some((ghost, color, span.book_id, &book.title));
                }
                continue;
            }
            painter.rect_filled(spine, 1.0, book_spine_color(color, span.book_id));
            // Edge light/shadow for a subtle 3D spine bevel.
            painter.rect_stroke(
                spine,
                1.0,
                Stroke::new(1.0, Color32::from_rgba_unmultiplied(255, 255, 255, 38)),
                StrokeKind::Inside,
            );
            if highlighted == Some(span.book_id) {
                painter.rect_stroke(
                    spine.expand(1.5),
                    2.0,
                    Stroke::new(2.0, SHELF_GOLD),
                    StrokeKind::Outside,
                );
            }
            // Spine title: CJK-only titles stack upright glyphs; English and
            // mixed Chinese-English titles rotate 90 degrees clockwise.
            if let Some(book) = book {
                spine_draws.push(SpineDraw {
                    rect: spine,
                    book_id: span.book_id,
                    title: &book.title,
                });
            }
        }
    }

    if let Some((ghost, color, book_id, title)) = drag_ghost {
        painter.rect_filled(
            ghost.translate(egui::vec2(4.0, 5.0)),
            2.0,
            Color32::from_rgba_unmultiplied(0, 0, 0, 90),
        );
        painter.rect_filled(ghost, 1.5, book_spine_color(color, book_id));
        painter.rect_stroke(
            ghost.expand(1.5),
            2.0,
            Stroke::new(2.5, SHELF_GOLD),
            StrokeKind::Outside,
        );
        spine_draws.push(SpineDraw {
            rect: ghost,
            book_id,
            title,
        });
    }

    draw_spine_titles(
        ctx,
        &painter,
        cache,
        layout.shelf_id,
        controller.catalog.revision(),
        &spine_draws,
        &row_height_for,
        budget,
    );

    // Soft edge vignette strips.
    painter.rect_filled(
        Rect::from_min_max(frame.min, Pos2::new(frame.left() + frame.width() * 0.04, frame.bottom())),
        0.0,
        Color32::from_rgba_unmultiplied(0, 0, 0, 48),
    );
    painter.rect_filled(
        Rect::from_min_max(Pos2::new(frame.right() - frame.width() * 0.04, frame.top()), frame.max),
        0.0,
        Color32::from_rgba_unmultiplied(0, 0, 0, 48),
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    fn viewport() -> Rect {
        Rect::from_min_size(Pos2::ZERO, egui::vec2(1360.0, 910.0))
    }

    #[test]
    fn spine_font_size_scales_with_zoom_but_stays_bounded() {
        // Fixed-size titles looked tiny once the 8x zoom magnified the spine.
        let at_1x = spine_font_size(15.0);
        let at_8x = spine_font_size(15.0 * 8.0);
        assert!(at_8x > 15.0, "zoomed-in title must grow: {at_8x}");
        assert!(
            (at_8x / at_1x - 8.0).abs() < 1.0,
            "title must scale with spine: {at_1x} -> {at_8x}"
        );
        assert_eq!(spine_font_size(f32::NAN), 8.0);
        assert_eq!(spine_font_size(0.0), 8.0);
        assert!(spine_font_size(1.0) >= 2.0);
    }

    fn count_text_in_shape(shape: &egui::Shape) -> usize {
        match shape {
            egui::Shape::Text(_) => 1,
            egui::Shape::Vec(children) => children.iter().map(count_text_in_shape).sum(),
            _ => 0,
        }
    }

    fn count_text_shapes(shapes: &[egui::epaint::ClippedShape]) -> usize {
        shapes
            .iter()
            .map(|clipped| count_text_in_shape(&clipped.shape))
            .sum()
    }

    #[test]
    fn stacked_cjk_spine_title_uses_one_cached_text_shape() {
        let ctx = Context::default();
        let output = ctx.run(
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, egui::vec2(1360.0, 910.0))),
                ..Default::default()
            },
            |ctx| {
                let painter = ctx.layer_painter(egui::LayerId::new(
                    egui::Order::Background,
                    egui::Id::new("stacked_spine_test"),
                ));
                let spine = Rect::from_min_size(Pos2::new(100.0, 100.0), egui::vec2(18.0, 300.0));
                let font_size = spine_font_size(spine.width());
                let row_height = spine_line_height(font_size);
                let (key, row_height) =
                    spine_text_key(1, "黑暗物质三部曲", spine, font_size, row_height)
                        .expect("title key");
                let entry = SpineTextEntry {
                    galley: layout_spine_galley(&painter, "黑暗物质三部曲", key),
                    row_height,
                };
                paint_spine_text(&painter, spine, key, &entry);
            },
        );
        assert_eq!(count_text_shapes(&output.shapes), 1);
    }

    #[test]
    fn stacked_cjk_spine_title_is_horizontally_centered_on_spine() {
        let ctx = Context::default();
        let spine = Rect::from_min_size(Pos2::new(100.0, 100.0), egui::vec2(18.0, 300.0));
        let output = ctx.run(
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, egui::vec2(1360.0, 910.0))),
                ..Default::default()
            },
            |ctx| {
                let painter = ctx.layer_painter(egui::LayerId::new(
                    egui::Order::Background,
                    egui::Id::new("stacked_spine_center_test"),
                ));
                let font_size = spine_font_size(spine.width());
                let row_height = spine_line_height(font_size);
                let (key, row_height) =
                    spine_text_key(1, "黑暗物质三部曲", spine, font_size, row_height)
                        .expect("title key");
                let entry = SpineTextEntry {
                    galley: layout_spine_galley(&painter, "黑暗物质三部曲", key),
                    row_height,
                };
                paint_spine_text(&painter, spine, key, &entry);
            },
        );
        let mut found = false;
        for clipped in &output.shapes {
            if let egui::Shape::Text(text) = &clipped.shape {
                let bounds = text.visual_bounding_rect();
                assert!(
                    (bounds.center().x - spine.center().x).abs() < 0.01,
                    "spine title {bounds:?} should be centered on spine {spine:?}"
                );
                found = true;
            }
        }
        assert!(found, "expected one spine title text shape");
    }

    #[test]
    fn spine_titles_stream_and_are_reused_from_cache() {
        use crate::db::BookEntity;
        use crate::ui::{LibraryCatalog, WorkspaceController};

        let books: Vec<BookEntity> = (0..12)
            .map(|index| {
                let mut book = BookEntity::default();
                book.book_id = 100 + index;
                book.title = format!("Streaming Book {index}");
                book.author = "Author".to_owned();
                book.category_id = 1;
                book.zone = "A".to_owned();
                book.category_color_hex = "#D97706".to_owned();
                book.spine_width_mm = 40;
                book.spine_height_mm = 210;
                book.status = "UNREAD".to_owned();
                book.content_hash = format!("hash-{index}");
                book.source_device = "test".to_owned();
                book.imported_at = index;
                book.updated_at = index;
                book.sync_version = 1;
                book
            })
            .collect();
        let catalog = LibraryCatalog::from_records(books, Vec::new());
        let mut controller = WorkspaceController::new(1360.0, 910.0, catalog).unwrap();
        let mut overlay = crate::ui_overlay::OverlayState::default();
        controller.focus_category(1, &mut overlay).unwrap();
        controller.advance(2.0);
        let shelf_id = controller.deck.current_shelf_id();
        let ctx = Context::default();
        let input = || egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, egui::vec2(1360.0, 910.0))),
            ..Default::default()
        };
        let mut cache = L2SpineTextCache::default();

        // A zero budget builds at most one title per frame, so the shelf
        // streams in gradually instead of stalling one frame.
        let _ = ctx.run(input(), |ctx| {
            draw_with_budget(ctx, &controller, &mut cache, Duration::ZERO)
        });
        assert_eq!(cache.len_for_shelf(shelf_id), 1);
        for expected in 2..=12 {
            let _ = ctx.run(input(), |ctx| {
                draw_with_budget(ctx, &controller, &mut cache, Duration::ZERO)
            });
            assert_eq!(cache.len_for_shelf(shelf_id), expected);
        }

        // Once warm, a redraw resolves every title from the cache.
        let before = cache.len_for_shelf(shelf_id);
        let output = ctx.run(input(), |ctx| {
            draw_with_budget(ctx, &controller, &mut cache, Duration::ZERO)
        });
        assert_eq!(cache.len_for_shelf(shelf_id), before);
        assert_eq!(before, 12);
        // 12 spine titles plus the two status-bar texts.
        assert_eq!(count_text_shapes(&output.shapes), 14);
    }

    #[test]
    fn spine_title_orientation_follows_language() {
        assert!(!spine_title_rotates("活着"));
        assert!(!spine_title_rotates("黑暗物质三部曲"));
        assert!(!spine_title_rotates("9787505722587"));
        assert!(!spine_title_rotates(""));
        assert!(spine_title_rotates("Harry Potter"));
        assert!(spine_title_rotates("A Practical Guide to Go"));
        assert!(spine_title_rotates("Learn Rust the Hard Way"));
        assert!(spine_title_rotates("Python编程：从入门到实践"));
        assert!(spine_title_rotates("Kotlin 实战"));
    }

    #[test]
    fn rotated_english_spine_title_runs_top_to_bottom_inside_spine() {
        let ctx = Context::default();
        let _ = ctx.run(Default::default(), |ctx| {
            let painter = ctx.layer_painter(egui::LayerId::new(
                egui::Order::Background,
                egui::Id::new("spine_title_test"),
            ));
            let spine = Rect::from_min_size(Pos2::new(100.0, 100.0), egui::vec2(24.0, 300.0));
            let font_id = FontId::proportional(13.0);
            let max_length = (spine.height() - font_id.size * 1.8).max(font_id.size);
            let galley = fit_rotated_galley(
                &painter,
                "A Practical Guide to Go",
                &font_id,
                Color32::WHITE,
                max_length,
            );
            let shape = rotated_text_shape(spine.center(), galley, Color32::WHITE);
            let bounds = rotated_text_bounds(&shape);
            assert!(
                spine.contains_rect(bounds),
                "rotated title {bounds:?} must stay inside {spine:?}"
            );
            assert!(
                bounds.height() > bounds.width(),
                "rotated title {bounds:?} must run top-to-bottom"
            );
            assert!((bounds.center().x - spine.center().x).abs() < 0.01);
            assert!((bounds.center().y - spine.center().y).abs() < 0.01);
        });
    }

    /// Mirrors epaint's tessellation: text vertices rotate clockwise around
    /// `pos` by `angle`.
    fn rotated_text_bounds(shape: &egui::Shape) -> Rect {
        let egui::Shape::Text(text) = shape else {
            panic!("expected a text shape");
        };
        let local = text.galley.mesh_bounds;
        let (sin, cos) = text.angle.sin_cos();
        let mut min = Pos2::new(f32::INFINITY, f32::INFINITY);
        let mut max = Pos2::new(f32::NEG_INFINITY, f32::NEG_INFINITY);
        for corner in [
            local.left_top(),
            local.right_top(),
            local.left_bottom(),
            local.right_bottom(),
        ] {
            let v = corner.to_vec2();
            let rotated = egui::vec2(v.x * cos - v.y * sin, v.x * sin + v.y * cos);
            let world = text.pos + rotated;
            min.x = min.x.min(world.x);
            min.y = min.y.min(world.y);
            max.x = max.x.max(world.x);
            max.y = max.y.max(world.y);
        }
        Rect::from_min_max(min, max)
    }

    #[test]
    fn wheel_zoom_keeps_point_under_pointer_fixed() {
        let mut view = L2ShelfView::default();
        let (px, py) = (900.0, 300.0);
        let before = viewport_to_frame_with_view(px, py, 1360.0, 910.0, &view);
        view.zoom_at(px, py, 1360.0, 910.0, 1.12);
        assert!(view.zoom > 1.0);
        let after = viewport_to_frame_with_view(px, py, 1360.0, 910.0, &view);
        assert!((before.0 - after.0).abs() < 0.01, "anchor drifted: {before:?} vs {after:?}");
        assert!((before.1 - after.1).abs() < 0.01, "anchor drifted: {before:?} vs {after:?}");

        let zoomed_in = view.zoom;
        view.zoom_at(px, py, 1360.0, 910.0, 1.0 / 1.12);
        assert!(view.zoom < zoomed_in);

        for _ in 0..100 {
            view.zoom_at(px, py, 1360.0, 910.0, 2.0);
        }
        assert!((view.zoom - L2_MAX_ZOOM).abs() < 1.0e-4);
        for _ in 0..200 {
            view.zoom_at(px, py, 1360.0, 910.0, 0.5);
        }
        assert!((view.zoom - L2_MIN_ZOOM).abs() < 1.0e-4);

        let stable = view;
        view.zoom_at(f32::NAN, py, 1360.0, 910.0, 1.5);
        view.zoom_at(px, py, 1360.0, 910.0, f32::NAN);
        assert_eq!(view, stable);
    }

    #[test]
    fn pan_moves_shelf_freely_and_hit_mapping_follows() {
        let mut view = L2ShelfView::default();
        let before = shelf_screen_rect_with_view(viewport(), &view);
        view.pan_by(120.0, -80.0);
        let moved = shelf_screen_rect_with_view(viewport(), &view);
        assert!((moved.center().x - before.center().x - 120.0).abs() < 1.0e-3);
        assert!((moved.center().y - before.center().y + 80.0).abs() < 1.0e-3);

        // The same shelf point maps back to the same frame pixel after panning.
        let base = L2ShelfView::default();
        let frame_before = viewport_to_frame_with_view(
            before.center().x,
            before.center().y,
            1360.0,
            910.0,
            &base,
        );
        let frame_after = viewport_to_frame_with_view(
            moved.center().x,
            moved.center().y,
            1360.0,
            910.0,
            &view,
        );
        assert!((frame_before.0 - frame_after.0).abs() < 1.0e-2);
        assert!((frame_before.1 - frame_after.1).abs() < 1.0e-2);

        // Pan is not clamped in any direction.
        for _ in 0..50 {
            view.pan_by(400.0, 400.0);
        }
        assert!(view.pan_x > 10_000.0 && view.pan_y > 10_000.0);
        view.pan_by(f32::NAN, f32::INFINITY);
        assert!(view.pan_x.is_finite() && view.pan_y.is_finite());
    }

    #[test]
    fn shelf_switch_and_reset_restore_fitted_view() {
        let mut view = L2ShelfView::default();
        view.sync_shelf(100);
        view.zoom_at(400.0, 300.0, 1360.0, 910.0, 1.5);
        view.pan_by(60.0, 40.0);
        assert!(view.zoom > 1.0 && view.pan_x != 0.0);

        // Re-syncing the same shelf keeps the user's zoom/pan.
        view.sync_shelf(100);
        assert!(view.zoom > 1.0 && view.pan_x != 0.0);

        // Switching shelf restores the fitted view.
        view.sync_shelf(101);
        assert_eq!(
            view,
            L2ShelfView {
                zoom: 1.0,
                pan_x: 0.0,
                pan_y: 0.0,
                shelf_id: Some(101),
            }
        );
        view.pan_by(10.0, 10.0);
        view.reset();
        assert!((view.zoom - 1.0).abs() < 1.0e-6);
        assert_eq!(view.pan_x, 0.0);
        assert_eq!(view.pan_y, 0.0);
    }
}
