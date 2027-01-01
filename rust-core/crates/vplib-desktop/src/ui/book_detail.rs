//! Pulled-book detail overlay with "开始阅读" (Start Reading), pinned-shelf
//! toggle, reshelve action and 21-category reclassification controls.
//!
//! The detail card only appears while the L2 pull animation is in its forward
//! `BookPulledOut` state. "开始阅读" stays disabled until the 250 ms pull-out
//! animation has finished, matching `SceneTransition::open_book` preconditions.

use egui::{Align2, Color32, Context, Frame, Id, RichText};
use vplib_scene::{Zone, CATEGORIES};

use crate::ui::{
    category_display_name, parse_srgb_hex, zone_display_name, LibraryBook, WorkspaceAction,
};

/// Persistent UI state for the pulled-book detail card.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct BookDetailState {
    /// Whether the 21-category reassignment list is expanded.
    pub reclassify_open: bool,
    /// Last category hovered/clicked inside the reassignment list (for tests).
    pub pending_category_id: Option<i32>,
}

impl BookDetailState {
    pub fn open_reclassify(&mut self) {
        self.reclassify_open = true;
        self.pending_category_id = None;
    }

    pub fn close_reclassify(&mut self) {
        self.reclassify_open = false;
        self.pending_category_id = None;
    }

    pub fn toggle_reclassify(&mut self) {
        if self.reclassify_open {
            self.close_reclassify();
        } else {
            self.open_reclassify();
        }
    }
}

fn category_color(hex: &str) -> Color32 {
    parse_srgb_hex(hex)
        .map(|[r, g, b]| Color32::from_rgb(r, g, b))
        .unwrap_or_else(|| Color32::from_rgb(210, 160, 105))
}

fn readable_category_color(hex: &str) -> Color32 {
    let rgb = parse_srgb_hex(hex).unwrap_or([210, 160, 105]);
    crate::ui::readable_on_light(rgb)
}

fn preview(text: &str, max_chars: usize) -> String {
    let mut chars = text.chars();
    let preview: String = chars.by_ref().take(max_chars).collect();
    if chars.next().is_some() {
        format!("{preview}…")
    } else {
        preview
    }
}

/// Draws the detailed bibliographic / progress card for the currently pulled
/// book. `ready` enables "开始阅读" once the pull-out animation has completed.
pub fn draw(
    ctx: &Context,
    state: &mut BookDetailState,
    book: Option<&LibraryBook>,
    ready: bool,
    actions: &mut Vec<WorkspaceAction>,
) {
    let Some(book) = book else {
        state.close_reclassify();
        return;
    };

    let color = category_color(&book.color_hex);
    let category_name = category_display_name(book.category_id);
    let hash_preview = preview(book.content_hash.trim(), 18);
    let status_label = book.status_label();

    // Clicking anywhere on the bookshelf outside the card closes the detail
    // window and returns the book to its shelf. The Background-order area sits
    // under the card and every other overlay, so clicks on the card, the top
    // bar or the side panels are handled by those widgets instead.
    let screen = ctx.screen_rect();
    let backdrop = egui::Area::new(Id::new("conilibrary_book_detail_backdrop"))
        .order(egui::Order::Background)
        .fixed_pos(screen.min)
        .show(ctx, |ui| {
            ui.set_min_size(screen.size());
            ui.allocate_response(screen.size(), egui::Sense::click())
        });
    if backdrop.inner.clicked() {
        actions.push(WorkspaceAction::CloseBookDetail);
    }

    egui::Window::new("图书详情")
        .id(Id::new("conilibrary_book_detail"))
        .collapsible(false)
        .resizable(false)
        .movable(false)
        .anchor(Align2::CENTER_CENTER, [0.0, 24.0])
        .default_width(450.0)
        .show(ctx, |ui| {
            ui.set_width(450.0);
            ui.horizontal(|ui| {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.button("关闭  Esc").clicked() {
                        actions.push(WorkspaceAction::CloseBookDetail);
                    }
                });
            });
            let (stripe_rect, _) =
                ui.allocate_exact_size(egui::vec2(ui.available_width(), 5.0), egui::Sense::hover());
            ui.painter().rect_filled(stripe_rect, 2.0, color);

            ui.add_space(4.0);
            ui.label(RichText::new(format!("《{}》", book.title)).size(20.0).strong());
            let author = if book.author.trim().is_empty() {
                "佚名"
            } else {
                book.author.trim()
            };
            ui.label(RichText::new(author).weak());

            Frame::group(ui.style())
                .fill(crate::ui::CARD_BG)
                .show(ui, |ui| {
                    ui.horizontal_wrapped(|ui| {
                        ui.label(
                            RichText::new(format!(
                                "{} 区 · {} · {}",
                                book.zone, canonical_zone_name(&book.zone), category_name
                            ))
                            .color(readable_category_color(&book.color_hex))
                            .strong(),
                        );
                        let (dot_rect, _) = ui.allocate_exact_size(
                            egui::vec2(8.0, 8.0),
                            egui::Sense::hover(),
                        );
                        ui.painter().circle_filled(dot_rect.center(), 4.0, color);
                    });
                });

            egui::Grid::new("conilibrary_book_detail_grid")
                .num_columns(2)
                .spacing([18.0, 6.0])
                .show(ui, |ui| {
                    ui.label(RichText::new("阅读状态").weak());
                    let progress_percent = (book.progress.clamp(0.0, 1.0) * 100.0).round() as i64;
                    ui.label(format!("{status_label} · {progress_percent}%"));
                    ui.end_row();

                    ui.label(RichText::new("阅读锚点").weak());
                    ui.label(format!(
                        "第 {} 章 · 字符偏移 {}",
                        book.chapter_index, book.char_offset
                    ));
                    ui.end_row();

                    ui.label(RichText::new("ISBN").weak());
                    if book.isbn.trim().is_empty() {
                        ui.label(RichText::new("未提供").weak());
                    } else {
                        ui.label(book.isbn.trim());
                    }
                    ui.end_row();

                    ui.label(RichText::new("划线笔记").weak());
                    ui.label(format!("{} 条", book.note_count()));
                    ui.end_row();

                    ui.label(RichText::new("BLAKE3").weak());
                    ui.label(RichText::new(hash_preview).monospace());
                    ui.end_row();

                    ui.label(RichText::new("来源设备").weak());
                    let source = if book.source_device.trim().is_empty() {
                        "本机"
                    } else {
                        book.source_device.trim()
                    };
                    ui.label(source);
                    ui.end_row();

                    ui.label(RichText::new("常用书架").weak());
                    if book.is_pinned {
                        ui.label(
                            RichText::new("已加入").color(readable_category_color(&book.color_hex)),
                        );
                    } else {
                        ui.label(RichText::new("未加入").weak());
                    }
                    ui.end_row();
                });

            if !book.notes.is_empty() {
                ui.separator();
                ui.label(RichText::new("笔记摘录").weak());
                egui::ScrollArea::vertical()
                    .id_salt("conilibrary_book_detail_notes")
                    .max_height(96.0)
                    .show(ui, |ui| {
                        for note in book.notes.iter().take(3) {
                            let text = if !note.note_text.trim().is_empty() {
                                note.note_text.trim().to_owned()
                            } else {
                                note.selected_text.trim().to_owned()
                            };
                            ui.label(format!(
                                "第 {} 章 · {}",
                                note.chapter_index,
                                preview(&text, 48)
                            ));
                        }
                    });
            }

            ui.separator();
            ui.horizontal_wrapped(|ui| {
                let start_button =
                    egui::Button::new(RichText::new("开始阅读").strong().color(Color32::WHITE))
                        .fill(crate::ui::ACCENT);
                if ui
                    .add_enabled(ready, start_button)
                    .on_disabled_hover_text("等待抽书动画完成…")
                    .clicked()
                {
                    actions.push(WorkspaceAction::StartReading {
                        book_id: book.book_id,
                    });
                }

                let reclassify_label = if state.reclassify_open {
                    "收起分类"
                } else {
                    "修改分类"
                };
                if ui.button(reclassify_label).clicked() {
                    state.toggle_reclassify();
                }

                let pin_label = if book.is_pinned {
                    "移出常用书架"
                } else {
                    "加入常用书架"
                };
                if ui.button(pin_label).clicked() {
                    actions.push(WorkspaceAction::TogglePinnedBook {
                        book_id: book.book_id,
                    });
                }

                if ui.button("放回书架").clicked() {
                    actions.push(WorkspaceAction::ReshelveSelectedBook);
                }
            });

            if !ready {
                ui.label(RichText::new("正在将书脊从书架抽出，完成后即可开始阅读。").weak());
            }

            if state.reclassify_open {
                ui.separator();
                ui.label(RichText::new("选择新的固定分类（21 类）").strong());
                egui::ScrollArea::vertical()
                    .id_salt("conilibrary_book_reclassify_list")
                    .max_height(230.0)
                    .show(ui, |ui| {
                        for zone in Zone::ALL {
                            ui.horizontal(|ui| {
                                let (rect, _) = ui.allocate_exact_size(
                                    egui::vec2(8.0, 16.0),
                                    egui::Sense::hover(),
                                );
                                ui.painter().rect_filled(rect, 2.0, category_color(zone.color_hex()));
                                ui.label(
                                    RichText::new(format!(
                                        "{} 区 · {}",
                                        zone.as_str(),
                                        zone_display_name(zone)
                                    ))
                                    .strong()
                                    .color(readable_category_color(zone.color_hex())),
                                );
                            });
                            ui.indent(("reclassify_zone", zone.as_str()), |ui| {
                                for spec in CATEGORIES.iter().filter(|spec| spec.zone == zone) {
                                    let current = book.category_id as u32 == spec.id;
                                    let label = if current {
                                        format!("{}（当前）", spec.name)
                                    } else {
                                        spec.name.to_owned()
                                    };
                                    if ui.selectable_label(current, label).clicked() {
                                        state.pending_category_id = Some(spec.id as i32);
                                        state.close_reclassify();
                                        actions.push(WorkspaceAction::ReclassifyBook {
                                            book_id: book.book_id,
                                            category_id: spec.id as i32,
                                        });
                                    }
                                }
                            });
                        }
                    });
            }
        });
}

fn canonical_zone_name(zone: &str) -> &'static str {
    match zone.trim().to_ascii_uppercase().as_str() {
        "A" => zone_display_name(Zone::A),
        "B" => zone_display_name(Zone::B),
        "C" => zone_display_name(Zone::C),
        "D" => zone_display_name(Zone::D),
        "E" => zone_display_name(Zone::E),
        _ => "未分区",
    }
}
