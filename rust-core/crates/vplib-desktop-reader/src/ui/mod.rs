//! ConiReader desktop UI helpers.
//!
//! V2.0 ConiReader hosts only the reader view; the 3D library workspace lives
//! in `vplib-desktop-lib`.

pub mod appearance_panel;
pub mod paths;
pub mod reader_hud;

use std::time::{SystemTime, UNIX_EPOCH};

use crate::db::{BookEntity, Database, DbError};

/// Current Unix timestamp in milliseconds.
pub fn unix_time_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis().min(i64::MAX as u128) as i64)
        .unwrap_or(0)
}

/// Persists reading progress/status for `book_id` into the shared SQLite
/// database (soft-update of the existing row, never deleting annotations).
///
/// The reader host calls this after the 2-second debounce window, on book
/// switch and on window close.
pub fn persist_reading_progress(
    database: &mut Database,
    device_id: &str,
    book_id: i64,
    chapter_index: i32,
    char_offset: i32,
    progress_value: f64,
    now_ms: i64,
) -> Result<BookEntity, DbError> {
    let mut entity = database
        .load_book(book_id)?
        .ok_or_else(|| DbError::InvalidDatabase(format!("book {book_id} not found")))?;
    if entity.is_deleted {
        return Err(DbError::InvalidDatabase(format!("book {book_id} deleted")));
    }
    let progress = if progress_value.is_finite() {
        progress_value.clamp(0.0, 1.0)
    } else {
        0.0
    };
    let status = if progress >= 0.999 {
        "FINISHED"
    } else {
        "READING"
    };
    entity.progress = progress;
    entity.chapter_index = chapter_index.max(0);
    entity.char_offset = char_offset.max(0);
    entity.status = status.to_owned();
    entity.updated_at = now_ms;
    entity.sync_version = entity.sync_version.max(1).saturating_add(1);
    database.upsert_book(&entity, device_id, now_ms)?;
    Ok(entity)
}
