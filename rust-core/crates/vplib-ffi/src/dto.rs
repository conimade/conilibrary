//! DTO mappings shared with the UDL contract (`vplib.udl`).
//!
//! UniFFI UDL mode generates the FFI glue from the UDL file, while the Rust
//! definitions live here. Field names and types must mirror the `dictionary`
//! and `enum` declarations in `vplib.udl`.

/// One of the 21 fixed book categories, located in one of the A~E zones.
#[derive(Debug, Clone, PartialEq)]
pub struct CategoryDto {
    pub id: u32,
    pub name: String,
    /// Spatial color zone: one of `A`, `B`, `C`, `D`, `E`.
    pub zone: String,
    pub color_hex: String,
    pub book_count: u32,
}

/// A single book spine rendered in the L2 shelf view.
#[derive(Debug, Clone, PartialEq)]
pub struct BookSpineDto {
    pub id: u64,
    pub title: String,
    pub author: String,
    pub category_id: u32,
    pub category_color_hex: String,
    /// Visual spine thickness in millimetres (18..=55).
    pub spine_width_mm: u32,
    pub spine_height_mm: u32,
    /// `UNREAD` / `READING` / `FINISHED`.
    pub status: String,
    /// Reading progress, 0.0..=100.0.
    pub progress: f64,
    pub is_pinned: bool,
    pub chapter_index: u32,
    pub char_offset: u32,
    pub content_hash: String,
    pub source_device: String,
}

/// A shelf group holding the books of one category in one spatial slot.
#[derive(Debug, Clone, PartialEq)]
pub struct ShelfDto {
    pub id: u64,
    pub category_id: u32,
    pub title: String,
    pub zone: String,
    pub slot_index: u32,
    pub books: Vec<BookSpineDto>,
}

/// Complete library snapshot exposed to the UI layer.
#[derive(Debug, Clone, PartialEq)]
pub struct LibrarySnapshotDto {
    pub device_name: String,
    pub generated_at_ms: u64,
    pub categories: Vec<CategoryDto>,
    pub shelves: Vec<ShelfDto>,
    pub pinned_books: Vec<BookSpineDto>,
}

/// Reader theme definition (parchment / eye-care green / pure-black night...).
#[derive(Debug, Clone, PartialEq)]
pub struct ReaderThemeDto {
    pub id: String,
    pub name: String,
    pub background_hex: String,
    pub foreground_hex: String,
    pub accent_hex: String,
    pub font_size_sp: f64,
    pub line_height: f64,
}

/// A text selection range anchored by chapter index + character offsets.
#[derive(Debug, Clone, PartialEq)]
pub struct TextSelectionDto {
    pub book_id: u64,
    pub chapter_index: u32,
    pub start_char_offset: u32,
    pub end_char_offset: u32,
    pub selected_text: String,
    pub paragraph_text: String,
}

/// One styled inline run resolved from the Rust EPUB/TXT reader engine.
#[derive(Debug, Clone, PartialEq)]
pub struct ReaderInlineSpanDto {
    pub text: String,
    pub bold: bool,
    pub italic: bool,
    pub monospace: bool,
    pub superscript: bool,
    pub subscript: bool,
    pub color_hex: String,
    pub font_size_percent: f64,
}

/// One block-level paragraph/heading/list row laid out by `vplib-reader`.
#[derive(Debug, Clone, PartialEq)]
pub struct ReaderBlockDto {
    pub kind: String,
    pub heading_level: u32,
    pub language: String,
    pub text: String,
    pub spans: Vec<ReaderInlineSpanDto>,
    pub align: String,
    pub font_size_percent: f64,
    pub first_line_indent_em: f64,
    pub left_indent_em: f64,
    pub margin_top_em: f64,
    pub margin_bottom_em: f64,
    pub bold: bool,
    pub italic: bool,
    pub monospace: bool,
    pub char_offset: u64,
    /// CSS box metrics in layout pixels matching `vplib-reader` layout.
    pub padding_top_px: f64,
    pub padding_right_px: f64,
    pub padding_bottom_px: f64,
    pub padding_left_px: f64,
    pub border_left_px: f64,
    /// Image blocks: archive resource `src`, raw encoded image bytes (PNG/JPEG/
    /// GIF/WebP) and the fitted display box in layout pixels.
    pub image_src: String,
    pub image_data: Vec<u8>,
    pub image_width_px: f64,
    pub image_height_px: f64,
}

/// One paginated page produced by the Rust layout engine.
#[derive(Debug, Clone, PartialEq)]
pub struct ReaderPageDto {
    pub chapter_index: u32,
    pub page_index: u32,
    pub chapter_title: String,
    pub start_char_offset: u32,
    pub end_char_offset: u32,
    pub text: String,
    pub blocks: Vec<ReaderBlockDto>,
}

/// Full paginated book snapshot consumed by the Android Compose reader.
#[derive(Debug, Clone, PartialEq)]
pub struct ReaderBookDto {
    pub title: String,
    pub author: String,
    pub format: String,
    pub error: String,
    pub pages: Vec<ReaderPageDto>,
}

/// A peer discovered on the local network (mDNS or UDP fallback).
#[derive(Debug, Clone, PartialEq)]
pub struct DiscoveredDeviceDto {
    pub device_id: String,
    pub device_name: String,
    pub device_type: String,
    pub ip_address: String,
    pub port: u16,
    pub cert_fp: String,
    pub trusted: bool,
}

/// Synchronization policy chosen by the user.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SyncPolicy {
    FullSync,
    MetadataOnly,
    ManualSelection,
}

/// A conflict that requires user adjudication (e.g. divergent reading progress).
#[derive(Debug, Clone, PartialEq)]
pub struct SyncConflictDto {
    pub book_id: u64,
    pub book_title: String,
    pub field_name: String,
    pub local_value: String,
    pub remote_value: String,
    pub local_device: String,
    pub remote_device: String,
    pub local_updated_at: i64,
    pub remote_updated_at: i64,
}

/// Metadata fed into the hybrid book classifier batch API.
#[derive(Debug, Clone, PartialEq)]
pub struct BookClassificationInputDto {
    pub title: String,
    pub author: String,
    pub publisher: String,
    pub description: String,
    pub subject: String,
    pub toc: Vec<String>,
    pub text_sample: String,
}

/// Result of one hybrid classification call.
#[derive(Debug, Clone, PartialEq)]
pub struct BookClassificationResultDto {
    /// Model taxonomy id (`0..=20`).
    pub category_id: u32,
    /// Existing app/desktop category contract id (`1..=21`).
    pub app_category_id: u32,
    pub confidence: f64,
    /// `rule_journal`, `rule_foreign_original`, `rule_keyword`, `semantic`, `fallback`.
    pub source: String,
}

/// Callback interface implemented on the Kotlin side and invoked by Rust.
/// Callback stream fired when the appearance changes locally or arrives over
/// LAN sync, so host UI and the renderer can hot-update.
pub trait AppearanceChangedCallback: Send + Sync {
    fn on_appearance_changed(&self, config: ReaderAppearanceDto);
}

pub trait LibraryEventCallback: Send + Sync {
    fn on_library_changed(&self);
    fn on_book_selected(&self, book_id: u64);
    fn on_landmark_clicked(&self, landmark_id: String);
    fn on_text_selected(&self, selection: TextSelectionDto);
    fn on_sync_state_changed(&self, state: String, progress: f64);
}

impl TextSelectionDto {
    /// Builds the UniFFI DTO from the reader selection engine payload.
    pub fn from_reader_selection(
        book_id: u64,
        selection: &vplib_reader::ReaderTextSelection,
    ) -> Self {
        Self {
            book_id,
            chapter_index: selection.chapter_index,
            start_char_offset: selection.start_char_offset,
            end_char_offset: selection.end_char_offset,
            selected_text: selection.selected_text.clone(),
            paragraph_text: selection.paragraph_text.clone(),
        }
    }
}

impl ReaderThemeDto {
    /// Default parchment reader theme.
    pub fn parchment_default() -> Self {
        Self {
            id: "parchment".to_string(),
            name: "羊皮纸".to_string(),
            background_hex: "#F5ECD7".to_string(),
            foreground_hex: "#3B2F23".to_string(),
            accent_hex: "#B8860B".to_string(),
            font_size_sp: 18.0,
            line_height: 1.6,
        }
    }
}

impl BookSpineDto {
    /// Deterministic stub book spine used by the T05 contract smoke test.
    pub fn sample() -> Self {
        Self {
            id: 42,
            title: "测试图书".to_string(),
            author: "未知作者".to_string(),
            category_id: 1,
            category_color_hex: "#D97706".to_string(),
            spine_width_mm: 28,
            spine_height_mm: 210,
            status: "READING".to_string(),
            progress: 42.0,
            is_pinned: true,
            chapter_index: 3,
            char_offset: 1024,
            content_hash: "0000000000000000000000000000000000000000000000000000000000000000"
                .to_string(),
            source_device: "vplib-test".to_string(),
        }
    }
}

/// Builds the deterministic stub snapshot returned by `test_snapshot()`.
pub fn test_snapshot() -> LibrarySnapshotDto {
    let book = BookSpineDto::sample();
    let category = CategoryDto {
        id: 1,
        name: "文学与小说".to_string(),
        zone: "A".to_string(),
        color_hex: "#D97706".to_string(),
        book_count: 1,
    };
    let shelf = ShelfDto {
        id: 100,
        category_id: category.id,
        title: category.name.clone(),
        zone: category.zone.clone(),
        slot_index: 0,
        books: vec![book.clone()],
    };
    LibrarySnapshotDto {
        device_name: "vplib-test-device".to_string(),
        generated_at_ms: 0,
        categories: vec![category],
        shelves: vec![shelf],
        pinned_books: vec![book],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_snapshot_is_deterministic_and_complete() {
        let snapshot = test_snapshot();
        assert_eq!(snapshot, test_snapshot());
        assert_eq!(snapshot.categories.len(), 1);
        assert_eq!(snapshot.shelves.len(), 1);
        assert_eq!(snapshot.shelves[0].books.len(), 1);
        assert_eq!(snapshot.pinned_books.len(), 1);

        let book = &snapshot.pinned_books[0];
        assert_eq!(book.id, 42);
        assert_eq!(book.status, "READING");
        assert!((18..=55).contains(&book.spine_width_mm));
        assert!((0.0..=100.0).contains(&book.progress));
        assert_eq!(snapshot.shelves[0].books[0], *book);
    }

    #[test]
    fn reader_theme_default_is_valid() {
        let theme = ReaderThemeDto::parchment_default();
        assert_eq!(theme.id, "parchment");
        assert!(theme.background_hex.starts_with('#'));
        assert!(theme.foreground_hex.starts_with('#'));
        assert!(theme.accent_hex.starts_with('#'));
        assert!(theme.font_size_sp > 0.0);
        assert!(theme.line_height > 1.0);
    }

    #[test]
    fn sync_policy_has_three_variants() {
        let policies = [
            SyncPolicy::FullSync,
            SyncPolicy::MetadataOnly,
            SyncPolicy::ManualSelection,
        ];
        assert_eq!(policies.len(), 3);
    }
}

// ---------------------------------------------------------------------------
// V2.2 reader appearance DTOs (three-way decoupled paper/text/texture)
// ---------------------------------------------------------------------------

/// Three-way decoupled reader appearance configuration.
#[derive(Debug, Clone, PartialEq)]
pub struct ReaderAppearanceDto {
    pub paper_color_preset: Option<String>,
    pub paper_color_hex: String,
    pub custom_paper_history: Vec<String>,
    pub text_color_preset: Option<String>,
    pub text_color_hex: String,
    pub custom_text_history: Vec<String>,
    pub paper_texture_id: String,
    pub texture_intensity: f64,
    pub texture_scale: f64,
    pub updated_at_ms: i64,
}

/// Built-in paper color preset swatch.
#[derive(Debug, Clone, PartialEq)]
pub struct PaperColorPresetDto {
    pub id: String,
    pub name_zh: String,
    pub hex: String,
}

/// Built-in text color preset swatch.
#[derive(Debug, Clone, PartialEq)]
pub struct TextColorPresetDto {
    pub id: String,
    pub name_zh: String,
    pub hex: String,
}

/// Quick combination preset filling all three dimensions at once.
#[derive(Debug, Clone, PartialEq)]
pub struct QuickAppearancePresetDto {
    pub id: String,
    pub name_zh: String,
    pub paper_color_preset: String,
    pub paper_color_hex: String,
    pub text_color_preset: String,
    pub text_color_hex: String,
    pub paper_texture_id: String,
    pub texture_intensity: f64,
    pub texture_scale: f64,
}

/// WCAG contrast check report with one-click text color suggestion.
#[derive(Debug, Clone, PartialEq)]
pub struct AppearanceContrastReportDto {
    pub paper_hex: String,
    pub text_hex: String,
    pub ratio: f64,
    pub is_low_contrast: bool,
    pub meets_aa: bool,
    pub suggested_text_hex: String,
}
