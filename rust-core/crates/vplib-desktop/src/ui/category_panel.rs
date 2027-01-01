//! Right-bottom 21-category statistics legend and left-side "常用书架"
//! quick list.
//!
//! The legend is driven by [`crate::ui::LibraryCatalog::category_stats`] so all
//! 21 fixed categories (including empty ones) always appear in canonical
//! A~E zone colour order. Clicking a category flies the camera to its shelf,
//! while the pinned shelf shortcut jumps directly to a pinned book.

use egui::{Align2, Color32, Context, Frame, Id, RichText};
use vplib_scene::Zone;

use crate::ui::{
    parse_srgb_hex, zone_display_name, CategoryStat, LibraryCatalog, WorkspaceAction,
};

/// UI state for the category index legend and pinned-book shortcuts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CategoryPanelState {
    /// Whether the full 21-category legend body is visible.
    pub collapsed: bool,
    /// Category highlighted by the latest search / shelf jump.
    pub highlighted_category_id: Option<i32>,
    /// Whether the central "常用书架" quick list is expanded.
    pub pinned_list_open: bool,
}

impl Default for CategoryPanelState {
    fn default() -> Self {
        Self {
            collapsed: false,
            highlighted_category_id: None,
            pinned_list_open: true,
        }
    }
}

impl CategoryPanelState {
    pub fn toggle_collapsed(&mut self) {
        self.collapsed = !self.collapsed;
    }

    pub fn toggle_pinned_list(&mut self) {
        self.pinned_list_open = !self.pinned_list_open;
    }
}

fn zone_color(zone: Zone) -> Color32 {
    parse_srgb_hex(zone.color_hex())
        .map(|[r, g, b]| Color32::from_rgb(r, g, b))
        .unwrap_or_else(|| Color32::from_rgb(210, 160, 105))
}

fn category_color(stat: &CategoryStat) -> Color32 {
    let rgb = parse_srgb_hex(&stat.color_hex)
        .unwrap_or_else(|| [210, 160, 105]);
    crate::ui::readable_on_light(rgb)
}

fn panel_frame(frame: Frame) -> Frame {
    frame
        .fill(crate::ui::PANEL_BG)
        .stroke(egui::Stroke::new(1.0_f32, crate::ui::PANEL_BORDER))
        .inner_margin(egui::Margin::symmetric(10, 8))
        .corner_radius(9.0)
}

/// Draws the 21-category legend, plus the pinned-book quick list when the
/// library overview (home) scene is active.
pub fn draw(
    ctx: &Context,
    state: &mut CategoryPanelState,
    catalog: &LibraryCatalog,
    actions: &mut Vec<WorkspaceAction>,
    show_pinned_shelf: bool,
) {
    if show_pinned_shelf {
        draw_pinned_shelf(ctx, state, catalog, actions);
    }
    draw_category_legend(ctx, state, catalog, actions);
}

/// Left-anchored quick list of pinned books ("常用书架").
pub fn draw_pinned_shelf(
    ctx: &Context,
    state: &mut CategoryPanelState,
    catalog: &LibraryCatalog,
    actions: &mut Vec<WorkspaceAction>,
) {
    let pinned = catalog.pinned_books();
    egui::Area::new(Id::new("conilibrary_pinned_books"))
        .anchor(Align2::LEFT_CENTER, [14.0, 0.0])
        .order(egui::Order::Foreground)
        .show(ctx, |ui| {
            panel_frame(Frame::window(&ctx.style())).show(ui, |ui| {
                ui.set_max_width(230.0);
                ui.horizontal(|ui| {
                    let header = if state.pinned_list_open {
                        format!("常用书架 · {} 本", pinned.len())
                    } else {
                        format!("常用书架 · {} 本（展开）", pinned.len())
                    };
                    if ui
                        .selectable_label(state.pinned_list_open, RichText::new(header).strong())
                        .clicked()
                    {
                        state.toggle_pinned_list();
                    }
                });
                if !state.pinned_list_open {
                    return;
                }
                ui.separator();
                if pinned.is_empty() {
                    ui.label(RichText::new("暂无常用书籍").weak());
                    ui.label(RichText::new("在图书详情中点「加入常用书架」").weak());
                    return;
                }
                egui::ScrollArea::vertical()
                    .id_salt("conilibrary_pinned_book_list")
                    .max_height(260.0)
                    .show(ui, |ui| {
                        for book in pinned {
                            let title = if book.author.trim().is_empty() {
                                format!("《{}》", book.title)
                            } else {
                                format!("《{}》 · {}", book.title, book.author.trim())
                            };
                            if ui.selectable_label(false, title).clicked() {
                                actions.push(WorkspaceAction::SelectPinnedBook {
                                    book_id: book.book_id,
                                });
                            }
                        }
                    });
            });
        });
}

/// Bottom-right 21-category legend with per-status counts.
pub fn draw_category_legend(
    ctx: &Context,
    state: &mut CategoryPanelState,
    catalog: &LibraryCatalog,
    actions: &mut Vec<WorkspaceAction>,
) {
    let stats = catalog.category_stats();
    egui::Area::new(Id::new("conilibrary_category_legend"))
        .anchor(Align2::RIGHT_BOTTOM, [-14.0, -14.0])
        .order(egui::Order::Foreground)
        .show(ctx, |ui| {
            panel_frame(Frame::window(&ctx.style())).show(ui, |ui| {
                ui.set_width(336.0);
                ui.horizontal(|ui| {
                    ui.label(RichText::new("21 类分类索引").strong());
                    ui.label(RichText::new(format!("馆藏 {} 本", catalog.books().len())).weak());
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let toggle = if state.collapsed { "展开" } else { "收起" };
                        if ui.button(toggle).clicked() {
                            state.toggle_collapsed();
                        }
                    });
                });
                if state.collapsed {
                    return;
                }
                ui.separator();
                egui::ScrollArea::vertical()
                    .id_salt("conilibrary_category_legend_scroll")
                    .max_height(430.0)
                    .show(ui, |ui| {
                        for zone in Zone::ALL {
                            let color = zone_color(zone);
                            ui.horizontal(|ui| {
                                let (rect, _) = ui.allocate_exact_size(
                                    egui::vec2(8.0, 18.0),
                                    egui::Sense::hover(),
                                );
                                ui.painter().rect_filled(rect, 2.0, color);
                                let zone_label_color = crate::ui::readable_on_light([
                                    color.r(),
                                    color.g(),
                                    color.b(),
                                ]);
                                ui.label(
                                    RichText::new(format!(
                                        "{} 区 · {}",
                                        zone.as_str(),
                                        zone_display_name(zone)
                                    ))
                                    .strong()
                                    .color(zone_label_color),
                                );
                            });
                            for stat in stats.iter().filter(|stat| stat.zone == zone.as_str()) {
                                let row_color = category_color(stat);
                                let selected =
                                    state.highlighted_category_id == Some(stat.category_id);
                                ui.horizontal(|ui| {
                                    let label = format!("{}  ·  {}", stat.name, stat.total);
                                    if ui
                                        .selectable_label(
                                            selected,
                                            RichText::new(label).color(row_color),
                                        )
                                        .clicked()
                                    {
                                        actions.push(WorkspaceAction::SelectCategory {
                                            category_id: stat.category_id,
                                        });
                                    }
                                    ui.label(
                                        RichText::new(format!(
                                            "未{} 读{} 完{}",
                                            stat.unread, stat.reading, stat.finished
                                        ))
                                        .weak()
                                        .small(),
                                    );
                                });
                            }
                        }
                    });
            });
        });
}
