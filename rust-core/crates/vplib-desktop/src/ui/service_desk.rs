//! Service-desk global search overlay (`Ctrl+F` / L1 service-desk click).
//!
//! Supports live, case-insensitive filtering across title, author, ISBN and
//! persisted notes. Results keep their category colour and a note snippet so
//! the user can pick the right edition before the camera flies to the L2 shelf.

use egui::{Align2, Color32, Context, Id, RichText};
use vplib_scene::CATEGORIES;

use crate::ui::{
    category_display_name, parse_srgb_hex, LibraryBook, LibraryCatalog, WorkspaceAction,
};

/// Maximum result rows rendered in one frame to keep egui layout bounded.
pub const MAX_VISIBLE_SEARCH_HITS: usize = 80;

/// Searchable field filter shown in the service-desk overlay.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SearchField {
    All,
    Title,
    Author,
    Isbn,
    Notes,
}

impl SearchField {
    pub const OPTIONS: [SearchField; 5] = [
        SearchField::All,
        SearchField::Title,
        SearchField::Author,
        SearchField::Isbn,
        SearchField::Notes,
    ];

    pub const fn label(self) -> &'static str {
        match self {
            Self::All => "全部",
            Self::Title => "书名",
            Self::Author => "作者",
            Self::Isbn => "ISBN",
            Self::Notes => "笔记",
        }
    }
}

/// One live search result row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SearchHit {
    pub book_id: i64,
    pub title: String,
    pub author: String,
    pub isbn: String,
    pub category_id: i32,
    pub zone: String,
    pub color_hex: String,
    pub status: String,
    pub matched_field: SearchField,
    pub snippet: Option<String>,
}

/// State of the service-desk search popup.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServiceDeskState {
    pub query: String,
    pub field: SearchField,
    pub focus_requested: bool,
}

impl Default for ServiceDeskState {
    fn default() -> Self {
        Self {
            query: String::new(),
            field: SearchField::All,
            focus_requested: false,
        }
    }
}

impl ServiceDeskState {
    pub fn clear(&mut self) {
        self.query.clear();
        self.field = SearchField::All;
    }

    pub fn open(&mut self) {
        self.query.clear();
        self.field = SearchField::All;
        self.focus_requested = true;
    }

    pub fn close(&mut self) {
        self.focus_requested = false;
    }
}

/// Searches the active catalog in real time. Empty queries list every book so
/// the desktop service desk remains a complete index, not just a filter.
pub fn search_books(
    catalog: &LibraryCatalog,
    query: &str,
    field: SearchField,
) -> Vec<SearchHit> {
    let trimmed = query.trim();
    let query_lower = trimmed.to_lowercase();
    let isbn_needle = normalize_isbn(trimmed);
    let query_is_isbn_like = isbn_needle.len() >= 3
        && !trimmed.is_empty()
        && trimmed
            .chars()
            .all(|c| c.is_ascii_digit() || c.is_ascii_alphabetic() || c == '-' || c == ' ');

    let mut ranked: Vec<(u8, bool, String, i64, SearchHit)> = Vec::new();
    for book in catalog.books() {
        if trimmed.is_empty() {
            ranked.push((
                4,
                book.is_pinned,
                book.title.clone(),
                book.book_id,
                make_hit(book, SearchField::All, None),
            ));
            continue;
        }

        let mut matches: Vec<(u8, SearchField, Option<String>)> = Vec::new();
        let allow = |wanted: SearchField| field == SearchField::All || field == wanted;

        if allow(SearchField::Title) && contains_case_insensitive(&book.title, &query_lower) {
            matches.push((0, SearchField::Title, None));
        }
        if allow(SearchField::Author) && contains_case_insensitive(&book.author, &query_lower) {
            matches.push((1, SearchField::Author, None));
        }
        if allow(SearchField::Isbn) && isbn_matches(&book.isbn, &query_lower, &isbn_needle, query_is_isbn_like)
        {
            matches.push((2, SearchField::Isbn, None));
        }
        if allow(SearchField::Notes) {
            if let Some(snippet) = note_match(book, &query_lower) {
                matches.push((3, SearchField::Notes, Some(snippet)));
            }
        }
        if let Some((priority, matched_field, snippet)) = matches.into_iter().min_by_key(|m| m.0) {
            ranked.push((
                priority,
                book.is_pinned,
                book.title.clone(),
                book.book_id,
                make_hit(book, matched_field, snippet),
            ));
        }
    }

    ranked.sort_by(|a, b| {
        a.0.cmp(&b.0)
            .then_with(|| b.1.cmp(&a.1))
            .then_with(|| a.2.cmp(&b.2))
            .then_with(|| a.3.cmp(&b.3))
    });
    ranked.into_iter().map(|entry| entry.4).collect()
}

fn make_hit(
    book: &LibraryBook,
    matched_field: SearchField,
    snippet: Option<String>,
) -> SearchHit {
    SearchHit {
        book_id: book.book_id,
        title: book.title.clone(),
        author: book.author.clone(),
        isbn: book.isbn.clone(),
        category_id: book.category_id,
        zone: book.zone.clone(),
        color_hex: book.color_hex.clone(),
        status: book.status.clone(),
        matched_field,
        snippet,
    }
}

fn contains_case_insensitive(haystack: &str, needle_lower: &str) -> bool {
    !needle_lower.is_empty() && haystack.to_lowercase().contains(needle_lower)
}

fn normalize_isbn(value: &str) -> String {
    value
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}

fn isbn_matches(
    isbn: &str,
    query_lower: &str,
    isbn_needle: &str,
    query_is_isbn_like: bool,
) -> bool {
    if isbn.trim().is_empty() {
        return false;
    }
    if contains_case_insensitive(isbn, query_lower) {
        return true;
    }
    query_is_isbn_like && normalize_isbn(isbn).contains(isbn_needle)
}

fn note_match(book: &LibraryBook, query_lower: &str) -> Option<String> {
    let note = book.notes.iter().find(|note| {
        contains_case_insensitive(&note.selected_text, query_lower)
            || contains_case_insensitive(&note.note_text, query_lower)
    })?;
    let text = if !note.note_text.trim().is_empty() {
        note.note_text.trim()
    } else {
        note.selected_text.trim()
    };
    Some(make_snippet(text, 56))
}

fn make_snippet(text: &str, max_chars: usize) -> String {
    let mut chars = text.chars();
    let snippet: String = chars.by_ref().take(max_chars).collect();
    if chars.next().is_some() {
        format!("{snippet}…")
    } else {
        snippet
    }
}

/// Fixed body width of the service-desk search window so long result rows can
/// never stretch the window across the whole screen.
pub const SERVICE_DESK_WIDTH: f32 = 640.0;
/// Maximum visible height of the scrollable result list.
pub const SERVICE_DESK_RESULTS_MAX_HEIGHT: f32 = 360.0;

fn truncate_chars(text: &str, max_chars: usize) -> String {
    let mut chars = text.chars();
    let truncated: String = chars.by_ref().take(max_chars).collect();
    if chars.next().is_some() {
        format!("{truncated}…")
    } else {
        truncated
    }
}

/// Renders the floating service-desk window. `open` is the top-level overlay
/// flag; direct field edits mutate `state` so filtering is live on every frame.
pub fn draw(
    ctx: &Context,
    open: bool,
    state: &mut ServiceDeskState,
    catalog: &LibraryCatalog,
    actions: &mut Vec<WorkspaceAction>,
) {
    if !open {
        return;
    }

    egui::Window::new("服务台检索")
        .id(Id::new("conilibrary_service_desk"))
        .order(egui::Order::Foreground)
        .collapsible(false)
        .resizable(false)
        .movable(false)
        .anchor(Align2::CENTER_TOP, [0.0, 92.0])
        .default_width(SERVICE_DESK_WIDTH)
        .min_width(SERVICE_DESK_WIDTH)
        .max_width(SERVICE_DESK_WIDTH)
        .show(ctx, |ui| {
            ui.set_width(SERVICE_DESK_WIDTH);
            ui.horizontal(|ui| {
                ui.label("检索范围");
                for option in SearchField::OPTIONS {
                    if ui
                        .selectable_label(state.field == option, option.label())
                        .clicked()
                    {
                        state.field = option;
                    }
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.button("关闭  Esc").clicked() {
                        actions.push(WorkspaceAction::CloseServiceDesk);
                    }
                });
            });

            let response = ui.add(
                egui::TextEdit::singleline(&mut state.query)
                    .hint_text("输入书名、作者、ISBN 或笔记关键词…")
                    .desired_width((SERVICE_DESK_WIDTH - 32.0).max(120.0)),
            );
            if state.focus_requested {
                response.request_focus();
                state.focus_requested = false;
            }

            let hits = search_books(catalog, &state.query, state.field);
            ui.horizontal_wrapped(|ui| {
                if state.query.trim().is_empty() {
                    ui.label(format!("馆藏共 {} 本", hits.len()));
                } else {
                    ui.label(format!("匹配 {} 本", hits.len()));
                }
                ui.label("· 点击结果后立即打开对应分类书架并高亮书脊");
            });
            ui.separator();

            if hits.is_empty() {
                ui.label("没有找到匹配的图书，试试书名、作者、ISBN 或笔记关键词。");
                return;
            }

            egui::ScrollArea::vertical()
                .id_salt("conilibrary_service_desk_results")
                .auto_shrink([false, true])
                .max_height(SERVICE_DESK_RESULTS_MAX_HEIGHT)
                .show(ui, |ui| {
                    for hit in hits.iter().take(MAX_VISIBLE_SEARCH_HITS) {
                        let color = parse_srgb_hex(&hit.color_hex)
                            .map(|[r, g, b]| Color32::from_rgb(r, g, b))
                            .unwrap_or_else(|| Color32::from_rgb(210, 160, 105));
                        ui.horizontal_wrapped(|ui| {
                            let (rect, _) =
                                ui.allocate_exact_size(egui::vec2(7.0, 20.0), egui::Sense::hover());
                            ui.painter().rect_filled(rect, 2.0, color);

                            let zone_label = CATEGORIES
                                .iter()
                                .find(|spec| spec.id as i32 == hit.category_id)
                                .map(|spec| {
                                    format!(
                                        "{}区 · {}",
                                        spec.zone.as_str(),
                                        category_display_name(hit.category_id)
                                    )
                                })
                                .unwrap_or_else(|| format!("{}区", hit.zone));
                            let title = truncate_chars(&format!("《{}》", hit.title), 34);
                            if ui
                                .selectable_label(false, RichText::new(title).strong())
                                .clicked()
                            {
                                actions.push(WorkspaceAction::SelectSearchHit {
                                    book_id: hit.book_id,
                                });
                            }
                            let author = if hit.author.trim().is_empty() {
                                "佚名".to_owned()
                            } else {
                                truncate_chars(hit.author.trim(), 16)
                            };
                            ui.label(RichText::new(author).weak());
                            ui.label(RichText::new(zone_label).weak());
                            if !hit.isbn.trim().is_empty() {
                                ui.label(
                                    RichText::new(format!(
                                        "ISBN {}",
                                        truncate_chars(hit.isbn.trim(), 20)
                                    ))
                                    .weak(),
                                );
                            }
                            if hit.matched_field == SearchField::Notes {
                                ui.label(
                                    RichText::new("笔记命中")
                                        .color(crate::ui::readable_on_light([color.r(), color.g(), color.b()])),
                                );
                            }
                        });
                        if let Some(snippet) = &hit.snippet {
                            ui.indent(("search_snippet", hit.book_id), |ui| {
                                ui.label(
                                    RichText::new(format!(
                                        "笔记：{}",
                                        truncate_chars(snippet, 52)
                                    ))
                                    .weak(),
                                );
                            });
                        }
                        ui.separator();
                    }
                    if hits.len() > MAX_VISIBLE_SEARCH_HITS {
                        ui.label(format!(
                            "仅显示前 {MAX_VISIBLE_SEARCH_HITS} 条，共 {} 条匹配；请输入更精确的关键词。",
                            hits.len()
                        ));
                    }
                });
        });
}
