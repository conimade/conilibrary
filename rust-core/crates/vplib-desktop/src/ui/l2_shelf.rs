//! Desktop L2 frontal bookshelf view.
//!
//! Mirrors the Android `L2ShelfScreen` 2D elevation: a 5x6 wooden bookcase
//! whose spines come from the shared `vplib_scene::L2ShelfDeck` layout. The
//! same frame rectangle transform is used by pointer picking so clicks land on
//! the spine that is painted under the cursor.

use std::sync::Arc;

use egui::epaint::TextShape;
use egui::{Align2, Color32, Context, FontId, Galley, Painter, Pos2, Rect, Stroke, StrokeKind};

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
/// Smallest L2 shelf zoom factor (wheel zoom-out limit).
pub const L2_MIN_ZOOM: f32 = 0.5;
/// Largest L2 shelf zoom factor (wheel zoom-in limit).
pub const L2_MAX_ZOOM: f32 = 8.0;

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

fn draw_spine_title(painter: &Painter, spine: Rect, title: &str) {
    let font_size = (spine.width() * 0.58).clamp(8.0, 15.0);
    let color = Color32::from_rgb(255, 250, 238);
    if spine_title_rotates(title) {
        let font_id = FontId::proportional(font_size);
        let max_length = (spine.height() - font_size * 1.8).max(font_size);
        let galley = fit_rotated_galley(painter, title.trim(), &font_id, color, max_length);
        if galley.size().x > 0.0 {
            let clip = spine.intersect(painter.clip_rect());
            if clip.is_positive() {
                painter
                    .with_clip_rect(clip)
                    .add(rotated_text_shape(spine.center(), galley, color));
            }
        }
        return;
    }
    // Stacked spine title in the upper part of the book.
    let line_h = font_size * 1.08;
    let max_chars = ((spine.height() * 0.72) / line_h).floor().max(0.0) as usize;
    let title: Vec<char> = title
        .chars()
        .filter(|c| !c.is_whitespace())
        .take(max_chars)
        .collect();
    let start_y = spine.top() + font_size * 0.9;
    for (index, ch) in title.iter().enumerate() {
        painter.text(
            Pos2::new(spine.center().x, start_y + index as f32 * line_h),
            Align2::CENTER_CENTER,
            ch.to_string(),
            FontId::proportional(font_size),
            color,
        );
    }
}

fn fit_rotated_galley(
    painter: &Painter,
    text: &str,
    font_id: &FontId,
    color: Color32,
    max_length: f32,
) -> Arc<Galley> {
    let full = painter.layout_no_wrap(text.to_owned(), font_id.clone(), color);
    if text.is_empty() || full.size().x <= max_length {
        return full;
    }
    let chars: Vec<char> = text.chars().collect();
    let mut keep = chars.len().saturating_sub(1);
    loop {
        let mut candidate: String = chars[..keep].iter().collect();
        let trimmed_len = candidate.trim_end().len();
        candidate.truncate(trimmed_len);
        if keep > 0 {
            candidate.push('…');
        }
        let galley = painter.layout_no_wrap(candidate, font_id.clone(), color);
        if galley.size().x <= max_length || keep == 0 {
            return galley;
        }
        keep -= 1;
    }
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

/// Draws the L2 bookshelf screen for the currently selected shelf.
pub fn draw(ctx: &Context, controller: &WorkspaceController) {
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
    painter.rect_filled(bar_rect, 10.0, Color32::from_rgba_unmultiplied(35, 22, 13, 235));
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
        Color32::from_rgb(255, 241, 220),
    );
    painter.text(
        Pos2::new(bar_rect.right() - 14.0, bar_rect.center().y),
        Align2::RIGHT_CENTER,
        "Esc 返回 L1 · A/D 或 ←/→ 切换书架 · 点击书脊抽书 · 滚轮缩放 · 拖动木框或空白移动书架",
        FontId::proportional(12.0),
        Color32::from_rgb(232, 201, 166),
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

    let highlighted = controller.highlighted_book_id.and_then(|id| u64::try_from(id).ok());
    for slot in &layout.slots {
        let cell = map_rect(slot.origin_x_px, slot.origin_y_px, slot.width_px, slot.height_px);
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
            let color = controller
                .catalog
                .book(span.book_id as i64)
                .and_then(|book| parse_srgb_hex(&book.color_hex))
                .unwrap_or(base_color);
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
            if let Some(book) = controller.catalog.book(span.book_id as i64) {
                draw_spine_title(&painter, spine, &book.title);
            }
        }
    }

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
