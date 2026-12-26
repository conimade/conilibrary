//! Desktop L2 frontal bookshelf view.
//!
//! Mirrors the Android `L2ShelfScreen` 2D elevation: a 5x6 wooden bookcase
//! whose spines come from the shared `vplib_scene::L2ShelfDeck` layout. The
//! same frame rectangle transform is used by pointer picking so clicks land on
//! the spine that is painted under the cursor.

use egui::{Align2, Color32, Context, FontId, Pos2, Rect, Stroke, StrokeKind};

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

/// Maps a logical window pointer position into shelf-bay frame pixels.
pub fn viewport_to_frame(px: f32, py: f32, viewport_width: f32, viewport_height: f32) -> (f32, f32) {
    let viewport = Rect::from_min_size(
        Pos2::ZERO,
        egui::vec2(viewport_width.max(1.0), viewport_height.max(1.0)),
    );
    let frame = shelf_screen_rect(viewport);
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
        "Esc 返回 L1 · A/D 或 ←/→ 切换书架 · 点击书脊抽书",
        FontId::proportional(12.0),
        Color32::from_rgb(232, 201, 166),
    );

    let frame = shelf_screen_rect(screen);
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
            // Stacked spine title in the upper part of the book.
            if let Some(book) = controller.catalog.book(span.book_id as i64) {
                let font_size = (spine.width() * 0.58).clamp(8.0, 15.0);
                let line_h = font_size * 1.08;
                let max_chars = ((spine.height() * 0.72) / line_h).floor().max(0.0) as usize;
                let title: Vec<char> = book.title.chars().filter(|c| !c.is_whitespace()).take(max_chars).collect();
                let start_y = spine.top() + font_size * 0.9;
                for (index, ch) in title.iter().enumerate() {
                    painter.text(
                        Pos2::new(spine.center().x, start_y + index as f32 * line_h),
                        Align2::CENTER_CENTER,
                        ch.to_string(),
                        FontId::proportional(font_size),
                        Color32::from_rgb(255, 250, 238),
                    );
                }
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
