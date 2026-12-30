//! Cross-platform shared data models for V2.0.
//!
//! All timestamps are Unix milliseconds, matching the SQLite/Room schema.
//! Every field carries a serde default so older payloads deserialize without
//! data loss.

use serde::{Deserialize, Serialize};

/// Book metadata shared between the library host, reader host and sync layer.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BookMeta {
    #[serde(default)]
    pub book_id: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub author: String,
    #[serde(default)]
    pub publisher: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub file_path: String,
    #[serde(default)]
    pub cover_path: Option<String>,
    #[serde(default)]
    pub format: String,
    #[serde(default = "default_category_id")]
    pub category_id: i32,
    #[serde(default = "default_zone")]
    pub zone: String,
    #[serde(default = "default_category_color")]
    pub category_color_hex: String,
    #[serde(default = "default_spine_width")]
    pub spine_width_mm: i32,
    #[serde(default = "default_spine_height")]
    pub spine_height_mm: i32,
    #[serde(default)]
    pub progress: f32,
    #[serde(default)]
    pub chapter_index: u32,
    #[serde(default)]
    pub char_offset: u32,
    #[serde(default)]
    pub status: String,
    #[serde(default)]
    pub is_pinned: bool,
    #[serde(default)]
    pub content_hash: String,
    #[serde(default)]
    pub source_device: String,
    #[serde(default)]
    pub imported_at: i64,
    #[serde(default)]
    pub updated_at: i64,
    #[serde(default)]
    pub is_deleted: bool,
    #[serde(default)]
    pub deleted_at: Option<i64>,
    #[serde(default = "default_sync_version")]
    pub sync_version: i64,
}

impl Default for BookMeta {
    fn default() -> Self {
        Self {
            book_id: String::new(),
            title: String::new(),
            author: String::new(),
            publisher: String::new(),
            description: String::new(),
            file_path: String::new(),
            cover_path: None,
            format: String::new(),
            category_id: default_category_id(),
            zone: default_zone(),
            category_color_hex: default_category_color(),
            spine_width_mm: default_spine_width(),
            spine_height_mm: default_spine_height(),
            progress: 0.0,
            chapter_index: 0,
            char_offset: 0,
            status: String::new(),
            is_pinned: false,
            content_hash: String::new(),
            source_device: String::new(),
            imported_at: 0,
            updated_at: 0,
            is_deleted: false,
            deleted_at: None,
            sync_version: default_sync_version(),
        }
    }
}

/// Reading position and progress for a book.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ReadProgress {
    #[serde(default)]
    pub book_id: String,
    #[serde(default)]
    pub progress: f32,
    #[serde(default)]
    pub chapter_index: u32,
    #[serde(default)]
    pub char_offset: u32,
    #[serde(default)]
    pub last_read_at: i64,
    #[serde(default)]
    pub updated_at: i64,
}

impl Default for ReadProgress {
    fn default() -> Self {
        Self {
            book_id: String::new(),
            progress: 0.0,
            chapter_index: 0,
            char_offset: 0,
            last_read_at: 0,
            updated_at: 0,
        }
    }
}

/// Highlight / underline / note anchored to `chapter_index + char_offset`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HighlightNote {
    #[serde(default)]
    pub note_id: String,
    #[serde(default)]
    pub book_id: String,
    #[serde(default)]
    pub chapter_index: u32,
    #[serde(default)]
    pub start_char_offset: u32,
    #[serde(default)]
    pub end_char_offset: u32,
    #[serde(default)]
    pub style_type: String,
    #[serde(default)]
    pub selected_text: String,
    #[serde(default)]
    pub note_text: String,
    #[serde(default)]
    pub created_at: i64,
    #[serde(default)]
    pub updated_at: i64,
    #[serde(default)]
    pub is_deleted: bool,
    #[serde(default)]
    pub deleted_at: Option<i64>,
    #[serde(default = "default_sync_version")]
    pub sync_version: i64,
}

impl Default for HighlightNote {
    fn default() -> Self {
        Self {
            note_id: String::new(),
            book_id: String::new(),
            chapter_index: 0,
            start_char_offset: 0,
            end_char_offset: 0,
            style_type: String::new(),
            selected_text: String::new(),
            note_text: String::new(),
            created_at: 0,
            updated_at: 0,
            is_deleted: false,
            deleted_at: None,
            sync_version: default_sync_version(),
        }
    }
}

/// Reader appearance configuration (parchment default preset).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ReaderThemeConfig {
    #[serde(default = "default_theme_id")]
    pub theme_id: String,
    #[serde(default = "default_paper_style")]
    pub paper_style: String,
    #[serde(default = "default_background")]
    pub background: String,
    #[serde(default = "default_foreground")]
    pub foreground: String,
    #[serde(default = "default_accent")]
    pub accent: String,
    #[serde(default = "default_highlight")]
    pub highlight: String,
    #[serde(default = "default_underline")]
    pub underline: String,
    #[serde(default)]
    pub font_family: Option<String>,
    #[serde(default = "default_font_size")]
    pub font_size_sp: f32,
    #[serde(default = "default_line_height")]
    pub line_height: f32,
}

impl Default for ReaderThemeConfig {
    fn default() -> Self {
        Self {
            theme_id: default_theme_id(),
            paper_style: default_paper_style(),
            background: default_background(),
            foreground: default_foreground(),
            accent: default_accent(),
            highlight: default_highlight(),
            underline: default_underline(),
            font_family: None,
            font_size_sp: default_font_size(),
            line_height: default_line_height(),
        }
    }
}

fn default_category_id() -> i32 {
    1
}

fn default_zone() -> String {
    "A".to_owned()
}

fn default_category_color() -> String {
    "#D97706".to_owned()
}

fn default_spine_width() -> i32 {
    28
}

fn default_spine_height() -> i32 {
    210
}

fn default_sync_version() -> i64 {
    1
}

fn default_theme_id() -> String {
    "parchment".to_owned()
}

fn default_paper_style() -> String {
    "parchment".to_owned()
}

fn default_background() -> String {
    "#F5ECD7".to_owned()
}

fn default_foreground() -> String {
    "#3B2F23".to_owned()
}

fn default_accent() -> String {
    "#B8860B".to_owned()
}

fn default_highlight() -> String {
    "#B8860B45".to_owned()
}

fn default_underline() -> String {
    "#B8860B".to_owned()
}

fn default_font_size() -> f32 {
    18.0
}

fn default_line_height() -> f32 {
    1.6
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_match_v1_contract() {
        let book = BookMeta::default();
        assert_eq!(book.category_id, 1);
        assert_eq!(book.zone, "A");
        assert_eq!(book.spine_width_mm, 28);
        assert_eq!(book.spine_height_mm, 210);
        assert_eq!(book.sync_version, 1);

        let theme = ReaderThemeConfig::default();
        assert_eq!(theme.theme_id, "parchment");
        assert_eq!(theme.font_size_sp, 18.0);
    }

    #[test]
    fn missing_fields_deserialize_with_defaults() {
        let book: BookMeta = serde_json::from_str(r#"{"book_id":"b1","title":"书"}"#).unwrap();
        assert_eq!(book.book_id, "b1");
        assert_eq!(book.category_id, 1);
        assert_eq!(book.sync_version, 1);
    }
}
