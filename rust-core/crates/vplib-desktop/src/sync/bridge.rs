//! Pure database <-> sync bridge: converts SQLite rows (including tombstones)
//! into `vplib-sync` records, merges remote snapshots with the project's
//! conflict-free merge engine, and applies only changed rows while reporting
//! affected books/categories for incremental 3D shelf refresh.

use std::collections::{BTreeMap, HashMap, HashSet};

use vplib_sync::merge_engine::{
    merge_libraries, BookRecord, BookmarkRecord, LibraryData, MergeResult, NoteRecord,
    ProgressPolicy,
};
use vplib_sync::quic_control::{SyncJournal, SyncLogEntry, SyncOperation as JournalOperation};

use crate::db::schema::{BookEntity, BookmarkEntity, NoteEntity};
use crate::db::sync_dao::{
    book_to_sync_record, bookmark_to_sync_record, decode_book_envelope, decode_bookmark_envelope,
    decode_note_envelope, encode_book_envelope, note_to_sync_record, SyncOperation,
    ENTITY_BOOK, ENTITY_BOOKMARK, ENTITY_NOTE, OPERATION_TOMBSTONE, OPERATION_UPSERT,
};
use crate::db::{Database, DbError};

/// Counters plus affected graph identifiers produced by applying a merged
/// library snapshot into SQLite.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ApplyReport {
    pub books_changed: usize,
    pub notes_changed: usize,
    pub bookmarks_changed: usize,
    pub affected_book_ids: Vec<i64>,
    pub affected_category_ids: Vec<i32>,
}

/// One merged sync outcome (applied provisionally for `AskUser` conflicts).
#[derive(Debug, Clone, PartialEq)]
pub struct SyncApplyOutcome {
    pub report: ApplyReport,
    pub merge: MergeResult,
}

/// Parsed reading position embedded in a `MergeConflict` value string.
#[derive(Debug, Clone, PartialEq)]
pub struct ReadingPosition {
    pub progress: f64,
    pub chapter_index: i32,
    pub char_offset: i32,
    pub status: String,
}

fn to_i64(value: u64, field: &str) -> Result<i64, DbError> {
    i64::try_from(value)
        .map_err(|_| DbError::RecordRange(format!("{field} exceeds i64: {value}")))
}

fn to_i32(value: u32, field: &str) -> Result<i32, DbError> {
    i32::try_from(value)
        .map_err(|_| DbError::RecordRange(format!("{field} exceeds i32: {value}")))
}

fn category_visuals(category_id: u32) -> (String, String) {
    match vplib_scene::CATEGORIES
        .iter()
        .find(|spec| spec.id as u32 == category_id)
    {
        Some(spec) => (
            spec.zone.as_str().to_owned(),
            spec.color_hex().to_owned(),
        ),
        None => ("A".to_owned(), "#D97706".to_owned()),
    }
}

/// Desktop SQLite/UI stores progress as a `0.0..=1.0` fraction, while the
/// shared Android/`vplib-sync` wire contract uses `0.0..=100.0` percentages.
fn local_progress_to_sync(progress: f64) -> f64 {
    if progress.is_finite() {
        (progress * 100.0).clamp(0.0, 100.0)
    } else {
        0.0
    }
}

fn sync_progress_to_local(progress: f64) -> f64 {
    if progress.is_finite() {
        (progress / 100.0).clamp(0.0, 1.0)
    } else {
        0.0
    }
}

/// Loads every book row including soft-deleted tombstones.
pub fn load_all_books(db: &Database) -> Result<Vec<BookEntity>, DbError> {
    let mut stmt = db
        .connection()
        .prepare("SELECT * FROM books ORDER BY book_id ASC")?;
    let rows = stmt.query_map([], BookEntity::from_row)?;
    let mut books = Vec::new();
    for row in rows {
        books.push(row?);
    }
    Ok(books)
}

/// Loads every note row including soft-deleted tombstones.
pub fn load_all_notes(db: &Database) -> Result<Vec<NoteEntity>, DbError> {
    let mut stmt = db
        .connection()
        .prepare("SELECT * FROM notes ORDER BY note_id ASC")?;
    let rows = stmt.query_map([], NoteEntity::from_row)?;
    let mut notes = Vec::new();
    for row in rows {
        notes.push(row?);
    }
    Ok(notes)
}

/// Loads every bookmark row including soft-deleted tombstones.
pub fn load_all_bookmarks(db: &Database) -> Result<Vec<BookmarkEntity>, DbError> {
    let mut stmt = db
        .connection()
        .prepare("SELECT * FROM bookmarks ORDER BY bookmark_id ASC")?;
    let rows = stmt.query_map([], BookmarkEntity::from_row)?;
    let mut bookmarks = Vec::new();
    for row in rows {
        bookmarks.push(row?);
    }
    Ok(bookmarks)
}

/// Builds a complete local [`LibraryData`] snapshot from SQLite, retaining
/// tombstones so deleted annotations can never be resurrected by a stale peer.
pub fn load_local_library(db: &Database) -> Result<LibraryData, DbError> {
    let mut books = Vec::new();
    for book in load_all_books(db)? {
        let mut record = book_to_sync_record(&book)?;
        record.progress = local_progress_to_sync(record.progress);
        books.push(record);
    }
    let mut notes = Vec::new();
    for note in load_all_notes(db)? {
        notes.push(note_to_sync_record(&note)?);
    }
    let mut bookmarks = Vec::new();
    for bookmark in load_all_bookmarks(db)? {
        bookmarks.push(bookmark_to_sync_record(&bookmark)?);
    }
    Ok(LibraryData {
        device_id: String::new(),
        books,
        notes,
        bookmarks,
    })
}

/// Rebuilds the QUIC `SyncJournal` from the persistent `sync_log` table.
///
/// Local-origin rows are appended in storage order so their origin sequence is
/// monotonic; foreign-origin rows (if any were imported) are merged with their
/// stored origin log id. Returns the journal plus the database ids of local
/// rows still waiting to be delivered (`synced = 0`).
pub fn build_sync_journal(
    db: &Database,
    local_device_id: &str,
) -> Result<(SyncJournal, Vec<i64>), DbError> {
    let mut journal = SyncJournal::new(local_device_id);
    let mut unsynced_local = Vec::new();
    for row in db.load_sync_log()? {
        let operation = match row.operation.as_str() {
            OPERATION_UPSERT => JournalOperation::Upsert,
            OPERATION_TOMBSTONE => JournalOperation::Tombstone,
            other => {
                return Err(DbError::Envelope(format!(
                    "unknown sync_log operation `{other}`"
                )))
            }
        };
        if row.device_id == local_device_id {
            let payload = if row.entity_type == ENTITY_BOOK {
                // Local `sync_log` payloads store the desktop fraction; normalize
                // to the Android-compatible percentage before putting it on wire.
                let mut envelope = decode_book_envelope(&row.payload_msgpack)?;
                envelope.record.progress = local_progress_to_sync(envelope.record.progress);
                let sync_op = if row.operation == OPERATION_TOMBSTONE {
                    SyncOperation::Tombstone
                } else {
                    SyncOperation::Upsert
                };
                encode_book_envelope(
                    sync_op,
                    &envelope.record,
                    &envelope.device_id,
                    envelope.logged_at,
                )?
            } else {
                row.payload_msgpack
            };
            journal.append(
                row.entity_type,
                row.entity_id,
                operation,
                payload,
                u64::try_from(row.created_at.max(0)).unwrap_or(0),
            );
            if !row.synced {
                unsynced_local.push(row.log_id);
            }
        } else {
            let entry = SyncLogEntry {
                log_id: u64::try_from(row.log_id).unwrap_or(0),
                entity_type: row.entity_type,
                entity_id: row.entity_id,
                operation,
                payload: row.payload_msgpack,
                device_id: row.device_id,
                created_at: u64::try_from(row.created_at.max(0)).unwrap_or(0),
            };
            journal
                .merge_remote(&[entry])
                .map_err(|err| DbError::Envelope(err.to_string()))?;
        }
    }
    Ok((journal, unsynced_local))
}

/// Marks every unsynced local-origin `sync_log` row as delivered without
/// deleting history (rows stay append-only for idempotent replay/relay).
pub fn mark_local_log_synced(
    db: &mut Database,
    local_device_id: &str,
) -> Result<usize, DbError> {
    let ids: Vec<i64> = db
        .load_sync_log()?
        .into_iter()
        .filter(|entry| !entry.synced && entry.device_id == local_device_id)
        .map(|entry| entry.log_id)
        .collect();
    if ids.is_empty() {
        return Ok(0);
    }
    db.mark_sync_log_synced(&ids)
}

/// Decodes remote journal entries into a deduplicated remote library snapshot.
/// Device rows are validated/ignored here; trust is managed by pairing.
pub fn remote_entries_to_library(
    entries: &[SyncLogEntry],
    peer_device_id: &str,
) -> Result<LibraryData, DbError> {
    let mut books: BTreeMap<u64, BookRecord> = BTreeMap::new();
    let mut notes: BTreeMap<String, NoteRecord> = BTreeMap::new();
    let mut bookmarks: BTreeMap<String, BookmarkRecord> = BTreeMap::new();

    for entry in entries {
        match entry.entity_type.as_str() {
            ENTITY_BOOK => {
                let envelope = decode_book_envelope(&entry.payload)?;
                let record = book_to_sync_record(&envelope.record)?;
                books.insert(record.book_id, record);
            }
            ENTITY_NOTE => {
                let envelope = decode_note_envelope(&entry.payload)?;
                let record = note_to_sync_record(&envelope.record)?;
                notes.insert(record.note_id.clone(), record);
            }
            ENTITY_BOOKMARK => {
                let envelope = decode_bookmark_envelope(&entry.payload)?;
                let record = bookmark_to_sync_record(&envelope.record)?;
                bookmarks.insert(record.bookmark_id.clone(), record);
            }
            _ => {}
        }
    }

    Ok(LibraryData {
        device_id: peer_device_id.to_owned(),
        books: books.into_values().collect(),
        notes: notes.into_values().collect(),
        bookmarks: bookmarks.into_values().collect(),
    })
}

fn book_entity_from_record(
    record: &BookRecord,
    existing: Option<&BookEntity>,
    now_ms: i64,
) -> Result<BookEntity, DbError> {
    let category_id = to_i32(record.category_id, "category_id")?;
    let mut entity = existing.cloned().unwrap_or_default();
    if existing.is_none() {
        entity.imported_at = if record.updated_at > 0 {
            to_i64(record.updated_at, "updated_at")?
        } else {
            now_ms
        };
    }
    if existing.map(|book| book.category_id != category_id).unwrap_or(true) {
        let (zone, color) = category_visuals(record.category_id);
        entity.zone = zone;
        entity.category_color_hex = color;
    }
    entity.book_id = to_i64(record.book_id, "book_id")?;
    entity.title = record.title.clone();
    entity.author = record.author.clone();
    entity.category_id = category_id;
    entity.progress = sync_progress_to_local(record.progress);
    entity.chapter_index = to_i32(record.chapter_index, "chapter_index")?;
    entity.char_offset = to_i32(record.char_offset, "char_offset")?;
    entity.status = record.status.clone();
    entity.is_pinned = record.is_pinned;
    entity.content_hash = record.content_hash.clone();
    entity.source_device = record.source_device.clone();
    entity.updated_at = to_i64(record.updated_at, "updated_at")?;
    entity.is_deleted = record.is_deleted;
    entity.deleted_at = record
        .deleted_at
        .map(|value| to_i64(value, "deleted_at"))
        .transpose()?;
    entity.sync_version = to_i64(record.sync_version.max(1), "sync_version")?;
    entity.shelf_slot = record
        .shelf_slot
        .map(|value| to_i32(value, "shelf_slot"))
        .transpose()?;
    Ok(entity)
}

fn note_entity_from_record(
    record: &NoteRecord,
    existing: Option<&NoteEntity>,
) -> Result<NoteEntity, DbError> {
    let mut entity = existing.cloned().unwrap_or_default();
    entity.note_id = record.note_id.clone();
    entity.book_id = to_i64(record.book_id, "book_id")?;
    entity.chapter_index = to_i32(record.chapter_index, "chapter_index")?;
    entity.start_char_offset = to_i32(record.start_char_offset, "start_char_offset")?;
    entity.end_char_offset = to_i32(record.end_char_offset, "end_char_offset")?;
    entity.style_type = record.style_type.clone();
    entity.selected_text = record.selected_text.clone();
    entity.note_text = record.note_text.clone();
    entity.created_at = to_i64(record.created_at, "created_at")?;
    entity.updated_at = to_i64(record.updated_at, "updated_at")?;
    entity.is_deleted = record.is_deleted;
    entity.deleted_at = record
        .deleted_at
        .map(|value| to_i64(value, "deleted_at"))
        .transpose()?;
    entity.sync_version = to_i64(record.sync_version.max(1), "sync_version")?;
    Ok(entity)
}

fn bookmark_entity_from_record(
    record: &BookmarkRecord,
    existing: Option<&BookmarkEntity>,
) -> Result<BookmarkEntity, DbError> {
    let mut entity = existing.cloned().unwrap_or_default();
    entity.bookmark_id = record.bookmark_id.clone();
    entity.book_id = to_i64(record.book_id, "book_id")?;
    entity.chapter_index = to_i32(record.chapter_index, "chapter_index")?;
    entity.char_offset = to_i32(record.char_offset, "char_offset")?;
    entity.excerpt = record.excerpt.clone();
    entity.created_at = to_i64(record.created_at, "created_at")?;
    entity.updated_at = to_i64(record.updated_at, "updated_at")?;
    entity.is_deleted = record.is_deleted;
    entity.deleted_at = record
        .deleted_at
        .map(|value| to_i64(value, "deleted_at"))
        .transpose()?;
    entity.sync_version = to_i64(record.sync_version.max(1), "sync_version")?;
    Ok(entity)
}

/// Applies `merged` into SQLite by upserting only rows whose content changed.
/// Every changed row still flows through `Database::upsert_*`, so a local
/// journal entry is recorded for downstream peers; unchanged local rows and
/// existing tombstones are left untouched.
pub fn apply_merged_library(
    db: &mut Database,
    local_device_id: &str,
    merged: &LibraryData,
    now_ms: i64,
) -> Result<ApplyReport, DbError> {
    let mut report = ApplyReport::default();
    let mut affected_books: HashSet<i64> = HashSet::new();
    let mut affected_categories: HashSet<i32> = HashSet::new();

    let mut current_books: HashMap<i64, BookEntity> = load_all_books(db)?
        .into_iter()
        .map(|book| (book.book_id, book))
        .collect();
    let mut known_book_ids: HashSet<i64> = current_books.keys().copied().collect();

    for record in &merged.books {
        let target = book_entity_from_record(record, current_books.get(&to_i64(record.book_id, "book_id")?), now_ms)?;
        let changed = current_books.get(&target.book_id) != Some(&target);
        known_book_ids.insert(target.book_id);
        if changed {
            if let Some(previous) = current_books.get(&target.book_id) {
                if previous.category_id != target.category_id {
                    affected_categories.insert(previous.category_id);
                    affected_categories.insert(target.category_id);
                } else {
                    affected_categories.insert(target.category_id);
                }
            } else {
                affected_categories.insert(target.category_id);
            }
            db.upsert_book(&target, local_device_id, now_ms)?;
            report.books_changed += 1;
            affected_books.insert(target.book_id);
            if target.is_deleted {
                // Deleted books only affect the shelf layout and not the
                // category statistics; keep both category ids marked above.
            }
            current_books.insert(target.book_id, target);
        }
    }

    let current_notes: HashMap<String, NoteEntity> = load_all_notes(db)?
        .into_iter()
        .map(|note| (note.note_id.clone(), note))
        .collect();
    let mut current_notes = current_notes;
    for record in &merged.notes {
        let existing = current_notes.get(&record.note_id);
        let target = note_entity_from_record(record, existing)?;
        if !known_book_ids.contains(&target.book_id) {
            // Orphan annotation: skip instead of violating SQLite FOREIGN KEY.
            continue;
        }
        let changed = existing != Some(&target);
        if changed {
            db.upsert_note(&target, local_device_id, now_ms)?;
            report.notes_changed += 1;
            affected_books.insert(target.book_id);
            if let Some(book) = current_books.get(&target.book_id) {
                if !book.is_deleted {
                    affected_categories.insert(book.category_id);
                }
            }
            current_notes.insert(target.note_id.clone(), target);
        }
    }

    let mut current_bookmarks: HashMap<String, BookmarkEntity> = load_all_bookmarks(db)?
        .into_iter()
        .map(|bookmark| (bookmark.bookmark_id.clone(), bookmark))
        .collect();
    for record in &merged.bookmarks {
        let existing = current_bookmarks.get(&record.bookmark_id);
        let target = bookmark_entity_from_record(record, existing)?;
        if !known_book_ids.contains(&target.book_id) {
            continue;
        }
        let changed = existing != Some(&target);
        if changed {
            db.upsert_bookmark(&target, local_device_id, now_ms)?;
            report.bookmarks_changed += 1;
            affected_books.insert(target.book_id);
            if let Some(book) = current_books.get(&target.book_id) {
                if !book.is_deleted {
                    affected_categories.insert(book.category_id);
                }
            }
            current_bookmarks.insert(target.bookmark_id.clone(), target);
        }
    }

    let mut affected_book_ids: Vec<i64> = affected_books.into_iter().collect();
    affected_book_ids.sort_unstable();
    let mut affected_category_ids: Vec<i32> = affected_categories.into_iter().collect();
    affected_category_ids.sort_unstable();
    report.affected_book_ids = affected_book_ids;
    report.affected_category_ids = affected_category_ids;
    Ok(report)
}

/// Loads the local snapshot, merges `remote` according to `policy` (including
/// tombstones and same-title duplicate handling), and applies the merged
/// result. `AskUser` conflicts are applied provisionally using max progress
/// until the user adjudicates them.
pub fn sync_with_remote_library(
    db: &mut Database,
    local_device_id: &str,
    policy: ProgressPolicy,
    remote: LibraryData,
    now_ms: i64,
) -> Result<SyncApplyOutcome, DbError> {
    let mut local = load_local_library(db)?;
    local.device_id = local_device_id.to_owned();
    let mut merge = merge_libraries(&local, &remote, policy);
    // `merge_engine` renders progress with two decimals for compact conflict
    // display; rewrite the textual positions with full precision so user
    // adjudication restores the exact reading anchor instead of a rounded one.
    for conflict in &mut merge.conflicts {
        if conflict.field_name != "progress" {
            continue;
        }
        let local_book = local
            .books
            .iter()
            .find(|book| book.book_id == conflict.book_id);
        let remote_book = local_book.and_then(|local_book| {
            remote
                .books
                .iter()
                .find(|book| book.book_id == conflict.book_id)
                .or_else(|| {
                    remote.books.iter().find(|book| {
                        !local_book.content_hash.is_empty()
                            && book.content_hash == local_book.content_hash
                    })
                })
        });
        if let Some(local_book) = local_book {
            conflict.local_value = format_conflict_position(local_book);
        }
        if let Some(remote_book) = remote_book {
            conflict.remote_value = format_conflict_position(remote_book);
        }
    }
    let report = apply_merged_library(db, local_device_id, &merge.merged, now_ms)?;
    Ok(SyncApplyOutcome { report, merge })
}

/// Builds one conflict value in the shared `progress=0.0..=100.0%` wire format
/// using six decimal places so adjudication restores exact anchors.
fn format_conflict_position(book: &BookRecord) -> String {
    format!(
        "progress={:.6}%;chapter={};offset={};status={}",
        book.progress, book.chapter_index, book.char_offset, book.status
    )
}

/// Parses `progress=37.50%;chapter=4;offset=1200;status=READING` produced by
/// `vplib_sync::merge_engine` into the desktop `0.0..=1.0` progress fraction.
pub fn parse_conflict_position(value: &str) -> Option<ReadingPosition> {
    let mut progress: Option<f64> = None;
    let mut chapter_index: Option<i32> = None;
    let mut char_offset: Option<i32> = None;
    let mut status: Option<String> = None;
    for part in value.split(';') {
        let (key, raw) = part.trim().split_once('=')?;
        let raw = raw.trim();
        match key.trim() {
            "progress" => {
                progress = Some(raw.trim_end_matches('%').trim().parse::<f64>().ok()?);
            }
            "chapter" => {
                chapter_index = Some(raw.parse::<i32>().ok()?);
            }
            "offset" => {
                char_offset = Some(raw.parse::<i32>().ok()?);
            }
            "status" => {
                status = Some(raw.to_owned());
            }
            _ => {}
        }
    }
    let percent = progress?;
    if !percent.is_finite() {
        return None;
    }
    Some(ReadingPosition {
        progress: (percent / 100.0).clamp(0.0, 1.0),
        chapter_index: chapter_index?,
        char_offset: char_offset?,
        status: status.unwrap_or_else(|| "READING".to_owned()),
    })
}

/// User adjudication for one conflict: overwrites the book's reading position
/// with the chosen side and records a fresh local journal entry so the
/// decision propagates on the next sync.
pub fn apply_reading_position(
    db: &mut Database,
    device_id: &str,
    book_id: i64,
    position: &ReadingPosition,
    now_ms: i64,
) -> Result<Option<i32>, DbError> {
    let Some(mut book) = db.load_book(book_id)? else {
        return Ok(None);
    };
    if book.is_deleted {
        return Ok(None);
    }
    if position.progress.is_finite() {
        book.progress = position.progress;
    }
    book.chapter_index = position.chapter_index.max(0);
    book.char_offset = position.char_offset.max(0);
    book.status = position.status.clone();
    book.updated_at = now_ms;
    book.sync_version = book.sync_version.max(1).saturating_add(1);
    db.upsert_book(&book, device_id, now_ms)?;
    Ok(Some(book.category_id))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::sync_dao::{encode_book_envelope, encode_note_envelope};
    use crate::db::Database;
    use crate::importer::EbookFormat;
    use vplib_sync::merge_engine::ProgressPolicy;

    fn setup_db() -> (tempfile::TempDir, Database) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("ConiLibrary").join("library.db");
        let db = Database::open(&path).unwrap();
        (dir, db)
    }

    fn sample_book(book_id: i64) -> BookEntity {
        BookEntity {
            book_id,
            title: "Rust 程序设计语言".to_owned(),
            author: "Steve Klabnik".to_owned(),
            category_id: 13,
            zone: "D".to_owned(),
            category_color_hex: "#7C3AED".to_owned(),
            spine_width_mm: 34,
            spine_height_mm: 210,
            progress: 0.375,
            chapter_index: 4,
            char_offset: 1200,
            status: "READING".to_owned(),
            is_pinned: true,
            content_hash: "a".repeat(64),
            source_device: "windows-desktop".to_owned(),
            cover_path: Some("covers/1.webp".to_owned()),
            imported_at: 1_700_000_000_000,
            updated_at: 1_700_000_100_000,
            is_deleted: false,
            deleted_at: None,
            sync_version: 2,
            shelf_slot: Some(4),
        }
    }

    fn sample_note(note_id: &str, book_id: i64) -> NoteEntity {
        NoteEntity {
            note_id: note_id.to_owned(),
            book_id,
            chapter_index: 4,
            start_char_offset: 1188,
            end_char_offset: 1210,
            style_type: "HIGHLIGHT".to_owned(),
            selected_text: "所有权系统".to_owned(),
            note_text: "重点".to_owned(),
            created_at: 1_700_000_050_000,
            updated_at: 1_700_000_060_000,
            is_deleted: false,
            deleted_at: None,
            sync_version: 1,
        }
    }

    #[test]
    fn remote_snapshot_merges_books_progress_notes_and_tombstones_zero_loss() {
        let (_dir, mut db) = setup_db();
        let device_id = "windows-desktop";
        let book = sample_book(9001);
        db.upsert_book(&book, device_id, 1_700_000_100_000).unwrap();
        let note = sample_note("note-local", 9001);
        db.upsert_note(&note, device_id, 1_700_000_060_000).unwrap();

        // Remote device: same content hash (same file) with further progress
        // (wire percentages: 80.0%) and a new highlight, plus a second distinct
        // file sharing the title.
        let mut remote_book = BookRecord {
            book_id: 9001,
            title: book.title.clone(),
            author: book.author.clone(),
            category_id: 13,
            progress: 80.0,
            chapter_index: 8,
            char_offset: 2400,
            status: "READING".to_owned(),
            content_hash: book.content_hash.clone(),
            source_device: "android-pixel".to_owned(),
            is_pinned: false,
            updated_at: 1_700_000_200_000,
            last_read_time: 1_700_000_200_000,
            is_deleted: false,
            deleted_at: None,
            sync_version: 3,
            shelf_slot: Some(4),
        };
        let remote_note = NoteRecord {
            note_id: "note-remote".to_owned(),
            book_id: 9001,
            chapter_index: 8,
            start_char_offset: 2000,
            end_char_offset: 2040,
            style_type: "WAVY".to_owned(),
            selected_text: "生命周期".to_owned(),
            note_text: "远端笔记".to_owned(),
            created_at: 1_700_000_150_000,
            updated_at: 1_700_000_200_000,
            is_deleted: false,
            deleted_at: None,
            sync_version: 1,
        };
        let remote_dup = BookRecord {
            book_id: 7777,
            title: book.title.clone(),
            author: "其他版本".to_owned(),
            category_id: 13,
            progress: 10.0,
            chapter_index: 0,
            char_offset: 0,
            status: "UNREAD".to_owned(),
            content_hash: "b".repeat(64),
            source_device: "android-pixel".to_owned(),
            is_pinned: false,
            updated_at: 1_700_000_210_000,
            last_read_time: 0,
            is_deleted: false,
            deleted_at: None,
            sync_version: 1,
            shelf_slot: None,
        };
        // Exercise content hash lookup: remote first book shares hash.
        let _ = &mut remote_book;
        let remote = LibraryData {
            device_id: "android-pixel".to_owned(),
            books: vec![remote_book, remote_dup],
            notes: vec![remote_note],
            bookmarks: Vec::new(),
        };
        let outcome = sync_with_remote_library(
            &mut db,
            device_id,
            ProgressPolicy::MaxProgress,
            remote,
            1_700_000_300_000,
        )
        .unwrap();
        assert_eq!(outcome.merge.stats.duplicates_renamed, 1);
        assert_eq!(outcome.report.books_changed, 2);
        assert_eq!(outcome.report.notes_changed, 1);
        assert!(outcome.report.affected_book_ids.contains(&9001));
        assert!(outcome.report.affected_category_ids.contains(&13));

        let merged_book = db.load_book(9001).unwrap().unwrap();
        assert!((merged_book.progress - 0.8).abs() < 1e-9);
        assert_eq!(merged_book.chapter_index, 8);
        assert_eq!(merged_book.char_offset, 2400);
        assert!(merged_book.is_pinned, "pinned union preserves local pin");
        assert!(db.load_note("note-local").unwrap().is_some());
        assert!(db.load_note("note-remote").unwrap().is_some());

        let dup_row = load_all_books(&db)
            .unwrap()
            .into_iter()
            .find(|row| row.content_hash == "b".repeat(64))
            .expect("duplicate title with different hash is kept");
        assert!(dup_row.title.contains("来源"), "duplicate gets source label");
    }

    #[test]
    fn journal_roundtrip_decodes_remote_entries_and_marks_local_rows_synced() {
        let (_dir, mut db) = setup_db();
        let book = sample_book(9001);
        db.upsert_book(&book, "windows-desktop", 1_700_000_100_000)
            .unwrap();
        let note = sample_note("note-a", 9001);
        db.upsert_note(&note, "windows-desktop", 1_700_000_060_000)
            .unwrap();

        let (journal, unsynced) = build_sync_journal(&db, "windows-desktop").unwrap();
        assert_eq!(journal.len(), 2);
        assert_eq!(unsynced.len(), 2);
        // Wire payloads normalize desktop fractions (0.375) to Android's
        // percentage contract (37.5%) while the SQLite row stays untouched.
        let wire_book = journal
            .entries()
            .find(|entry| entry.entity_type == ENTITY_BOOK)
            .expect("book journal entry");
        let decoded_wire = decode_book_envelope(&wire_book.payload).unwrap();
        assert!((decoded_wire.record.progress - 37.5).abs() < 1e-9);
        assert!((db.load_book(9001).unwrap().unwrap().progress - 0.375).abs() < 1e-9);

        // Build a remote envelope (wire percentages) and decode it as a
        // received journal entry.
        let mut remote_book_entity = book.clone();
        remote_book_entity.progress = 80.0;
        let remote_book = encode_book_envelope(
            crate::db::sync_dao::SyncOperation::Upsert,
            &remote_book_entity,
            "android-pixel",
            1_700_000_200_000,
        )
        .unwrap();
        let remote_note = encode_note_envelope(
            crate::db::sync_dao::SyncOperation::Upsert,
            &note,
            "android-pixel",
            1_700_000_200_000,
        )
        .unwrap();
        let entries = vec![
            SyncLogEntry {
                log_id: 1,
                entity_type: ENTITY_BOOK.to_owned(),
                entity_id: "9001".to_owned(),
                operation: JournalOperation::Upsert,
                payload: remote_book,
                device_id: "android-pixel".to_owned(),
                created_at: 1_700_000_200_000,
            },
            SyncLogEntry {
                log_id: 2,
                entity_type: ENTITY_NOTE.to_owned(),
                entity_id: "note-a".to_owned(),
                operation: JournalOperation::Upsert,
                payload: remote_note,
                device_id: "android-pixel".to_owned(),
                created_at: 1_700_000_200_000,
            },
        ];
        let library = remote_entries_to_library(&entries, "android-pixel").unwrap();
        assert_eq!(library.books.len(), 1);
        assert_eq!(library.notes.len(), 1);
        assert_eq!(library.books[0].book_id, 9001);
        assert!((library.books[0].progress - 80.0).abs() < 1e-9);

        let synced = mark_local_log_synced(&mut db, "windows-desktop").unwrap();
        assert_eq!(synced, 2);
        assert_eq!(mark_local_log_synced(&mut db, "windows-desktop").unwrap(), 0);
        // Rows are still retained in the append-only journal.
        assert_eq!(db.load_sync_log().unwrap().len(), 2);
    }

    #[test]
    fn ask_user_conflicts_parse_and_apply_chosen_side() {
        let (_dir, mut db) = setup_db();
        let device_id = "windows-desktop";
        let book = sample_book(9001);
        db.upsert_book(&book, device_id, 1_700_000_100_000).unwrap();
        let mut remote_book = book_to_sync_record(&book).unwrap();
        remote_book.progress = 80.0;
        remote_book.chapter_index = 8;
        remote_book.char_offset = 2400;
        remote_book.updated_at = 1_700_000_200_000;
        remote_book.last_read_time = 1_700_000_200_000;
        remote_book.sync_version = 3;
        let remote = LibraryData {
            device_id: "android-pixel".to_owned(),
            books: vec![remote_book],
            notes: Vec::new(),
            bookmarks: Vec::new(),
        };
        let outcome = sync_with_remote_library(
            &mut db,
            device_id,
            ProgressPolicy::AskUser,
            remote,
            1_700_000_300_000,
        )
        .unwrap();
        assert_eq!(outcome.merge.conflicts.len(), 1);
        let conflict = &outcome.merge.conflicts[0];
        assert_eq!(conflict.book_id, 9001);
        assert_eq!(conflict.field_name, "progress");
        let local = parse_conflict_position(&conflict.local_value).unwrap();
        let remote_pos = parse_conflict_position(&conflict.remote_value).unwrap();
        assert!((local.progress - 0.375).abs() < 1e-9);
        assert!((remote_pos.progress - 0.8).abs() < 1e-9);
        assert_eq!(remote_pos.chapter_index, 8);

        // Provisional merge kept max progress; adjudicating local restores it.
        let local_pos = parse_conflict_position(&conflict.local_value).unwrap();
        let category = apply_reading_position(&mut db, device_id, 9001, &local_pos, 1_700_000_400_000)
            .unwrap();
        assert_eq!(category, Some(13));
        let restored = db.load_book(9001).unwrap().unwrap();
        assert!((restored.progress - 0.375).abs() < 1e-9);
        assert_eq!(restored.chapter_index, 4);
        assert_eq!(restored.char_offset, 1200);
        // New local journal entry appended for downstream propagation.
        let log = db.load_sync_log().unwrap();
        assert_eq!(log.len(), 3);
        assert!(!log[2].synced);
    }

    #[test]
    fn download_destination_format_detection_defaults_to_managed_paths() {
        // Guard: importer format helper stays usable from the sync file fetch.
        let dir = tempfile::tempdir().unwrap();
        let path = crate::importer::managed_book_path(
            dir.path(),
            &"a".repeat(64),
            EbookFormat::Epub,
        );
        assert!(path.ends_with(format!("{}.epub", "a".repeat(64))));
    }
}
