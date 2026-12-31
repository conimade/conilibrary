//! Sync journal persistence and deterministic MessagePack envelope codec.
//!
//! Every insert/update/soft-delete writes one append-only `sync_log` row.
//! `payload_msgpack` is a named MessagePack map with the exact eight envelope
//! fields and entity snapshot keys produced by Android's `SyncPayloadCodec`
//! (`app/src/main/java/com/vplib/data/db/SyncLogCodec.kt`), so payloads decode
//! on either platform and feed `vplib_sync::merge_engine` losslessly.
//!
//! Deletion is exclusively logical: rows stay in place with `is_deleted = 1`
//! and a `TOMBSTONE` journal entry is appended. No code path in this module
//! physically deletes a row.

use rusqlite::{params, Connection, OptionalExtension};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use vplib_sync::merge_engine::{BookRecord, BookmarkRecord, NoteRecord};

use super::schema::{
    BookEntity, BookmarkEntity, DeviceEntity, NoteEntity, SyncLogEntity,
};
use super::{Database, DbError};

pub const ENTITY_BOOK: &str = "book";
pub const ENTITY_BOOKMARK: &str = "bookmark";
pub const ENTITY_NOTE: &str = "note";
pub const ENTITY_DEVICE: &str = "device";

pub const OPERATION_UPSERT: &str = "UPSERT";
pub const OPERATION_TOMBSTONE: &str = "TOMBSTONE";

const UPSERT_BOOK_SQL: &str = "INSERT INTO books (book_id, title, author, category_id, zone, category_color_hex, spine_width_mm, spine_height_mm, progress, chapter_index, char_offset, status, is_pinned, content_hash, source_device, cover_path, imported_at, updated_at, is_deleted, deleted_at, sync_version, shelf_slot) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19, ?20, ?21, ?22) ON CONFLICT(book_id) DO UPDATE SET title = excluded.title, author = excluded.author, category_id = excluded.category_id, zone = excluded.zone, category_color_hex = excluded.category_color_hex, spine_width_mm = excluded.spine_width_mm, spine_height_mm = excluded.spine_height_mm, progress = excluded.progress, chapter_index = excluded.chapter_index, char_offset = excluded.char_offset, status = excluded.status, is_pinned = excluded.is_pinned, content_hash = excluded.content_hash, source_device = excluded.source_device, cover_path = excluded.cover_path, imported_at = excluded.imported_at, updated_at = excluded.updated_at, is_deleted = excluded.is_deleted, deleted_at = excluded.deleted_at, sync_version = excluded.sync_version, shelf_slot = excluded.shelf_slot";

const UPSERT_BOOKMARK_SQL: &str = "INSERT INTO bookmarks (bookmark_id, book_id, chapter_index, char_offset, excerpt, created_at, updated_at, is_deleted, deleted_at, sync_version) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10) ON CONFLICT(bookmark_id) DO UPDATE SET book_id = excluded.book_id, chapter_index = excluded.chapter_index, char_offset = excluded.char_offset, excerpt = excluded.excerpt, created_at = excluded.created_at, updated_at = excluded.updated_at, is_deleted = excluded.is_deleted, deleted_at = excluded.deleted_at, sync_version = excluded.sync_version";

const UPSERT_NOTE_SQL: &str = "INSERT INTO notes (note_id, book_id, chapter_index, start_char_offset, end_char_offset, style_type, selected_text, note_text, created_at, updated_at, is_deleted, deleted_at, sync_version) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13) ON CONFLICT(note_id) DO UPDATE SET book_id = excluded.book_id, chapter_index = excluded.chapter_index, start_char_offset = excluded.start_char_offset, end_char_offset = excluded.end_char_offset, style_type = excluded.style_type, selected_text = excluded.selected_text, note_text = excluded.note_text, created_at = excluded.created_at, updated_at = excluded.updated_at, is_deleted = excluded.is_deleted, deleted_at = excluded.deleted_at, sync_version = excluded.sync_version";

const UPSERT_DEVICE_SQL: &str = "INSERT INTO devices (device_id, device_name, device_type, ip_address, port, cert_fp, trusted, last_seen_at, updated_at, is_deleted, deleted_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11) ON CONFLICT(device_id) DO UPDATE SET device_name = excluded.device_name, device_type = excluded.device_type, ip_address = excluded.ip_address, port = excluded.port, cert_fp = excluded.cert_fp, trusted = excluded.trusted, last_seen_at = excluded.last_seen_at, updated_at = excluded.updated_at, is_deleted = excluded.is_deleted, deleted_at = excluded.deleted_at";

const INSERT_SYNC_LOG_SQL: &str = "INSERT INTO sync_log (entity_type, entity_id, operation, payload_msgpack, device_id, created_at, synced) VALUES (?1, ?2, ?3, ?4, ?5, ?6, 0)";

/// Journal operation string compatible with Android `SyncPayloadCodec`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SyncOperation {
    Upsert,
    Tombstone,
}

impl SyncOperation {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Upsert => OPERATION_UPSERT,
            Self::Tombstone => OPERATION_TOMBSTONE,
        }
    }

    pub fn from_operation(value: &str) -> Option<Self> {
        match value {
            OPERATION_UPSERT => Some(Self::Upsert),
            OPERATION_TOMBSTONE => Some(Self::Tombstone),
            _ => None,
        }
    }
}

/// Named MessagePack envelope matching Android's `packEnvelope` (8 fields,
/// declared in the exact Kotlin packing order).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SyncEnvelope<T> {
    pub entity_type: String,
    pub entity_id: String,
    pub operation: String,
    pub device_id: String,
    pub updated_at: i64,
    pub logged_at: i64,
    pub is_deleted: bool,
    pub record: T,
}

#[allow(clippy::too_many_arguments)]
fn encode_envelope<T: Serialize>(
    entity_type: &str,
    entity_id: &str,
    operation: SyncOperation,
    device_id: &str,
    updated_at: i64,
    logged_at: i64,
    is_deleted: bool,
    record: &T,
) -> Result<Vec<u8>, DbError> {
    let envelope = SyncEnvelope {
        entity_type: entity_type.to_owned(),
        entity_id: entity_id.to_owned(),
        operation: operation.as_str().to_owned(),
        device_id: device_id.to_owned(),
        updated_at,
        logged_at,
        is_deleted,
        record,
    };
    rmp_serde::to_vec_named(&envelope).map_err(DbError::from)
}

/// Encodes the Android-compatible `book` envelope (`ENTITY_FIELDS = 8`,
/// record map of 21 book columns).
pub fn encode_book_envelope(
    operation: SyncOperation,
    book: &BookEntity,
    device_id: &str,
    logged_at: i64,
) -> Result<Vec<u8>, DbError> {
    encode_envelope(
        ENTITY_BOOK,
        &book.book_id.to_string(),
        operation,
        device_id,
        book.updated_at,
        logged_at,
        book.is_deleted,
        book,
    )
}

/// Encodes the Android-compatible `bookmark` envelope (10-column record).
pub fn encode_bookmark_envelope(
    operation: SyncOperation,
    bookmark: &BookmarkEntity,
    device_id: &str,
    logged_at: i64,
) -> Result<Vec<u8>, DbError> {
    encode_envelope(
        ENTITY_BOOKMARK,
        &bookmark.bookmark_id,
        operation,
        device_id,
        bookmark.updated_at,
        logged_at,
        bookmark.is_deleted,
        bookmark,
    )
}

/// Encodes the Android-compatible `note` envelope (13-column record).
pub fn encode_note_envelope(
    operation: SyncOperation,
    note: &NoteEntity,
    device_id: &str,
    logged_at: i64,
) -> Result<Vec<u8>, DbError> {
    encode_envelope(
        ENTITY_NOTE,
        &note.note_id,
        operation,
        device_id,
        note.updated_at,
        logged_at,
        note.is_deleted,
        note,
    )
}

/// Encodes the Android-compatible `device` envelope (11-column record).
pub fn encode_device_envelope(
    operation: SyncOperation,
    device: &DeviceEntity,
    device_id: &str,
    logged_at: i64,
) -> Result<Vec<u8>, DbError> {
    encode_envelope(
        ENTITY_DEVICE,
        &device.device_id,
        operation,
        device_id,
        device.updated_at,
        logged_at,
        device.is_deleted,
        device,
    )
}

fn decode_envelope<T: DeserializeOwned>(bytes: &[u8]) -> Result<SyncEnvelope<T>, DbError> {
    rmp_serde::from_slice(bytes).map_err(DbError::from)
}

fn validate_envelope<T>(
    envelope: SyncEnvelope<T>,
    expected_entity_type: &str,
    expected_entity_id: &str,
    record_updated_at: i64,
    record_is_deleted: bool,
) -> Result<SyncEnvelope<T>, DbError> {
    if envelope.entity_type != expected_entity_type {
        return Err(DbError::Envelope(format!(
            "expected entity_type `{expected_entity_type}`, got `{}`",
            envelope.entity_type
        )));
    }
    if envelope.entity_id != expected_entity_id {
        return Err(DbError::Envelope(format!(
            "expected entity_id `{expected_entity_id}`, got `{}`",
            envelope.entity_id
        )));
    }
    if SyncOperation::from_operation(&envelope.operation).is_none() {
        return Err(DbError::Envelope(format!(
            "unknown sync operation `{}`",
            envelope.operation
        )));
    }
    if envelope.updated_at != record_updated_at
        || envelope.is_deleted != record_is_deleted
    {
        return Err(DbError::Envelope(
            "envelope metadata does not match embedded record".to_owned(),
        ));
    }
    Ok(envelope)
}

/// Decodes and validates a `book` envelope.
pub fn decode_book_envelope(bytes: &[u8]) -> Result<SyncEnvelope<BookEntity>, DbError> {
    let envelope: SyncEnvelope<BookEntity> = decode_envelope(bytes)?;
    let expected_id = envelope.record.book_id.to_string();
    let updated_at = envelope.record.updated_at;
    let is_deleted = envelope.record.is_deleted;
    validate_envelope(
        envelope,
        ENTITY_BOOK,
        &expected_id,
        updated_at,
        is_deleted,
    )
}

/// Decodes and validates a `bookmark` envelope.
pub fn decode_bookmark_envelope(
    bytes: &[u8],
) -> Result<SyncEnvelope<BookmarkEntity>, DbError> {
    let envelope: SyncEnvelope<BookmarkEntity> = decode_envelope(bytes)?;
    let expected_id = envelope.record.bookmark_id.clone();
    let updated_at = envelope.record.updated_at;
    let is_deleted = envelope.record.is_deleted;
    validate_envelope(
        envelope,
        ENTITY_BOOKMARK,
        &expected_id,
        updated_at,
        is_deleted,
    )
}

/// Decodes and validates a `note` envelope.
pub fn decode_note_envelope(bytes: &[u8]) -> Result<SyncEnvelope<NoteEntity>, DbError> {
    let envelope: SyncEnvelope<NoteEntity> = decode_envelope(bytes)?;
    let expected_id = envelope.record.note_id.clone();
    let updated_at = envelope.record.updated_at;
    let is_deleted = envelope.record.is_deleted;
    validate_envelope(envelope, ENTITY_NOTE, &expected_id, updated_at, is_deleted)
}

/// Decodes and validates a `device` envelope.
pub fn decode_device_envelope(bytes: &[u8]) -> Result<SyncEnvelope<DeviceEntity>, DbError> {
    let envelope: SyncEnvelope<DeviceEntity> = decode_envelope(bytes)?;
    let expected_id = envelope.record.device_id.clone();
    let updated_at = envelope.record.updated_at;
    let is_deleted = envelope.record.is_deleted;
    validate_envelope(
        envelope,
        ENTITY_DEVICE,
        &expected_id,
        updated_at,
        is_deleted,
    )
}

fn to_u64(value: i64, field: &str) -> Result<u64, DbError> {
    u64::try_from(value).map_err(|_| {
        DbError::RecordRange(format!("{field} must be non-negative, got {value}"))
    })
}

fn to_u32(value: i32, field: &str) -> Result<u32, DbError> {
    u32::try_from(value).map_err(|_| {
        DbError::RecordRange(format!("{field} must be non-negative, got {value}"))
    })
}

/// Maps a persisted book row to the `vplib-sync` merge record without dropping
/// any synced field. Room v1 has no separate `last_read_time` column, so the
/// book's `updated_at` timestamp is used as the reading-recency anchor.
pub fn book_to_sync_record(book: &BookEntity) -> Result<BookRecord, DbError> {
    let updated_at = to_u64(book.updated_at, "updated_at")?;
    Ok(BookRecord {
        book_id: to_u64(book.book_id, "book_id")?,
        title: book.title.clone(),
        author: book.author.clone(),
        category_id: to_u32(book.category_id, "category_id")?,
        progress: book.progress,
        chapter_index: to_u32(book.chapter_index, "chapter_index")?,
        char_offset: to_u32(book.char_offset, "char_offset")?,
        status: book.status.clone(),
        content_hash: book.content_hash.clone(),
        source_device: book.source_device.clone(),
        is_pinned: book.is_pinned,
        updated_at,
        last_read_time: updated_at,
        is_deleted: book.is_deleted,
        deleted_at: book
            .deleted_at
            .map(|value| to_u64(value, "deleted_at"))
            .transpose()?,
        sync_version: to_u64(book.sync_version, "sync_version")?,
        shelf_slot: book
            .shelf_slot
            .map(|value| to_u32(value, "shelf_slot"))
            .transpose()?,
    })
}

/// Maps a persisted note row to the `vplib-sync` merge record.
pub fn note_to_sync_record(note: &NoteEntity) -> Result<NoteRecord, DbError> {
    Ok(NoteRecord {
        note_id: note.note_id.clone(),
        book_id: to_u64(note.book_id, "book_id")?,
        chapter_index: to_u32(note.chapter_index, "chapter_index")?,
        start_char_offset: to_u32(note.start_char_offset, "start_char_offset")?,
        end_char_offset: to_u32(note.end_char_offset, "end_char_offset")?,
        style_type: note.style_type.clone(),
        selected_text: note.selected_text.clone(),
        note_text: note.note_text.clone(),
        created_at: to_u64(note.created_at, "created_at")?,
        updated_at: to_u64(note.updated_at, "updated_at")?,
        is_deleted: note.is_deleted,
        deleted_at: note
            .deleted_at
            .map(|value| to_u64(value, "deleted_at"))
            .transpose()?,
        sync_version: to_u64(note.sync_version, "sync_version")?,
    })
}

/// Maps a persisted bookmark row to the `vplib-sync` merge record.
pub fn bookmark_to_sync_record(bookmark: &BookmarkEntity) -> Result<BookmarkRecord, DbError> {
    Ok(BookmarkRecord {
        bookmark_id: bookmark.bookmark_id.clone(),
        book_id: to_u64(bookmark.book_id, "book_id")?,
        chapter_index: to_u32(bookmark.chapter_index, "chapter_index")?,
        char_offset: to_u32(bookmark.char_offset, "char_offset")?,
        excerpt: bookmark.excerpt.clone(),
        created_at: to_u64(bookmark.created_at, "created_at")?,
        updated_at: to_u64(bookmark.updated_at, "updated_at")?,
        is_deleted: bookmark.is_deleted,
        deleted_at: bookmark
            .deleted_at
            .map(|value| to_u64(value, "deleted_at"))
            .transpose()?,
        sync_version: to_u64(bookmark.sync_version, "sync_version")?,
    })
}

fn append_log(
    conn: &Connection,
    entity_type: &str,
    entity_id: &str,
    operation: SyncOperation,
    payload: &[u8],
    device_id: &str,
    created_at: i64,
) -> Result<(), DbError> {
    conn.execute(
        INSERT_SYNC_LOG_SQL,
        params![
            entity_type,
            entity_id,
            operation.as_str(),
            payload,
            device_id,
            created_at
        ],
    )?;
    Ok(())
}

impl Database {
    /// Inserts or updates a book row and appends its `UPSERT` / `TOMBSTONE`
    /// journal entry inside one transaction. Uses `ON CONFLICT DO UPDATE`, so
    /// existing child bookmarks/notes and foreign keys are never disturbed.
    pub fn upsert_book(
        &mut self,
        book: &BookEntity,
        device_id: &str,
        logged_at: i64,
    ) -> Result<(), DbError> {
        let operation = if book.is_deleted {
            SyncOperation::Tombstone
        } else {
            SyncOperation::Upsert
        };
        let payload = encode_book_envelope(operation, book, device_id, logged_at)?;
        let tx = self.conn.transaction()?;
        tx.execute(
            UPSERT_BOOK_SQL,
            params![
                book.book_id,
                book.title,
                book.author,
                book.category_id,
                book.zone,
                book.category_color_hex,
                book.spine_width_mm,
                book.spine_height_mm,
                book.progress,
                book.chapter_index,
                book.char_offset,
                book.status,
                book.is_pinned,
                book.content_hash,
                book.source_device,
                book.cover_path,
                book.imported_at,
                book.updated_at,
                book.is_deleted,
                book.deleted_at,
                book.sync_version,
                book.shelf_slot
            ],
        )?;
        append_log(
            &tx,
            ENTITY_BOOK,
            &book.book_id.to_string(),
            operation,
            &payload,
            device_id,
            logged_at,
        )?;
        tx.commit()?;
        Ok(())
    }

    /// Inserts or updates a bookmark row and its journal entry.
    /// When write deferral is active (ConiReader 2-second debounce), the
    /// mutation is queued and flushed later by `flush_deferred_bookmark_writes`.
    pub fn upsert_bookmark(
        &mut self,
        bookmark: &BookmarkEntity,
        device_id: &str,
        logged_at: i64,
    ) -> Result<(), DbError> {
        if self.defer_bookmark_writes {
            self.pending_bookmark_writes
                .push(super::DeferredBookmarkWrite::Upsert {
                    bookmark: bookmark.clone(),
                    device_id: device_id.to_owned(),
                    logged_at,
                });
            return Ok(());
        }
        self.apply_upsert_bookmark(bookmark, device_id, logged_at)
    }

    pub(super) fn apply_upsert_bookmark(
        &mut self,
        bookmark: &BookmarkEntity,
        device_id: &str,
        logged_at: i64,
    ) -> Result<(), DbError> {
        let operation = if bookmark.is_deleted {
            SyncOperation::Tombstone
        } else {
            SyncOperation::Upsert
        };
        let payload = encode_bookmark_envelope(operation, bookmark, device_id, logged_at)?;
        let tx = self.conn.transaction()?;
        tx.execute(
            UPSERT_BOOKMARK_SQL,
            params![
                bookmark.bookmark_id,
                bookmark.book_id,
                bookmark.chapter_index,
                bookmark.char_offset,
                bookmark.excerpt,
                bookmark.created_at,
                bookmark.updated_at,
                bookmark.is_deleted,
                bookmark.deleted_at,
                bookmark.sync_version
            ],
        )?;
        append_log(
            &tx,
            ENTITY_BOOKMARK,
            &bookmark.bookmark_id,
            operation,
            &payload,
            device_id,
            logged_at,
        )?;
        tx.commit()?;
        Ok(())
    }

    /// Inserts or updates a note row and its journal entry.
    pub fn upsert_note(
        &mut self,
        note: &NoteEntity,
        device_id: &str,
        logged_at: i64,
    ) -> Result<(), DbError> {
        let operation = if note.is_deleted {
            SyncOperation::Tombstone
        } else {
            SyncOperation::Upsert
        };
        let payload = encode_note_envelope(operation, note, device_id, logged_at)?;
        let tx = self.conn.transaction()?;
        tx.execute(
            UPSERT_NOTE_SQL,
            params![
                note.note_id,
                note.book_id,
                note.chapter_index,
                note.start_char_offset,
                note.end_char_offset,
                note.style_type,
                note.selected_text,
                note.note_text,
                note.created_at,
                note.updated_at,
                note.is_deleted,
                note.deleted_at,
                note.sync_version
            ],
        )?;
        append_log(
            &tx,
            ENTITY_NOTE,
            &note.note_id,
            operation,
            &payload,
            device_id,
            logged_at,
        )?;
        tx.commit()?;
        Ok(())
    }

    /// Inserts or updates a device row and its journal entry.
    pub fn upsert_device(
        &mut self,
        device: &DeviceEntity,
        actor_device_id: &str,
        logged_at: i64,
    ) -> Result<(), DbError> {
        let operation = if device.is_deleted {
            SyncOperation::Tombstone
        } else {
            SyncOperation::Upsert
        };
        let payload = encode_device_envelope(operation, device, actor_device_id, logged_at)?;
        let tx = self.conn.transaction()?;
        tx.execute(
            UPSERT_DEVICE_SQL,
            params![
                device.device_id,
                device.device_name,
                device.device_type,
                device.ip_address,
                device.port,
                device.cert_fp,
                device.trusted,
                device.last_seen_at,
                device.updated_at,
                device.is_deleted,
                device.deleted_at
            ],
        )?;
        append_log(
            &tx,
            ENTITY_DEVICE,
            &device.device_id,
            operation,
            &payload,
            actor_device_id,
            logged_at,
        )?;
        tx.commit()?;
        Ok(())
    }

    /// Logically deletes a book (`is_deleted = 1`, tombstone journal entry).
    /// Returns `true` only when a live row transitioned to deleted.
    pub fn soft_delete_book(
        &mut self,
        book_id: i64,
        device_id: &str,
        now_ms: i64,
    ) -> Result<bool, DbError> {
        let tx = self.conn.transaction()?;
        let existing = tx
            .query_row(
                "SELECT * FROM books WHERE book_id = ?1",
                params![book_id],
                BookEntity::from_row,
            )
            .optional()?;
        let Some(mut book) = existing else {
            return Ok(false);
        };
        if book.is_deleted {
            return Ok(false);
        }
        book.is_deleted = true;
        book.deleted_at = Some(now_ms);
        book.updated_at = now_ms.max(book.updated_at);
        book.sync_version = book.sync_version.saturating_add(1);
        let payload = encode_book_envelope(SyncOperation::Tombstone, &book, device_id, now_ms)?;
        tx.execute(
            UPSERT_BOOK_SQL,
            params![
                book.book_id,
                book.title,
                book.author,
                book.category_id,
                book.zone,
                book.category_color_hex,
                book.spine_width_mm,
                book.spine_height_mm,
                book.progress,
                book.chapter_index,
                book.char_offset,
                book.status,
                book.is_pinned,
                book.content_hash,
                book.source_device,
                book.cover_path,
                book.imported_at,
                book.updated_at,
                book.is_deleted,
                book.deleted_at,
                book.sync_version,
                book.shelf_slot
            ],
        )?;
        append_log(
            &tx,
            ENTITY_BOOK,
            &book.book_id.to_string(),
            SyncOperation::Tombstone,
            &payload,
            device_id,
            now_ms,
        )?;
        tx.commit()?;
        Ok(true)
    }

    /// Logically deletes a bookmark and appends a tombstone journal entry.
    pub fn soft_delete_bookmark(
        &mut self,
        bookmark_id: &str,
        device_id: &str,
        now_ms: i64,
    ) -> Result<bool, DbError> {
        if self.defer_bookmark_writes {
            self.pending_bookmark_writes
                .push(super::DeferredBookmarkWrite::SoftDelete {
                    bookmark_id: bookmark_id.to_owned(),
                    device_id: device_id.to_owned(),
                    now_ms,
                });
            return Ok(true);
        }
        self.apply_soft_delete_bookmark(bookmark_id, device_id, now_ms)
    }

    pub(super) fn apply_soft_delete_bookmark(
        &mut self,
        bookmark_id: &str,
        device_id: &str,
        now_ms: i64,
    ) -> Result<bool, DbError> {
        let tx = self.conn.transaction()?;
        let existing = tx
            .query_row(
                "SELECT * FROM bookmarks WHERE bookmark_id = ?1",
                params![bookmark_id],
                BookmarkEntity::from_row,
            )
            .optional()?;
        let Some(mut bookmark) = existing else {
            return Ok(false);
        };
        if bookmark.is_deleted {
            return Ok(false);
        }
        bookmark.is_deleted = true;
        bookmark.deleted_at = Some(now_ms);
        bookmark.updated_at = now_ms.max(bookmark.updated_at);
        bookmark.sync_version = bookmark.sync_version.saturating_add(1);
        let payload =
            encode_bookmark_envelope(SyncOperation::Tombstone, &bookmark, device_id, now_ms)?;
        tx.execute(
            UPSERT_BOOKMARK_SQL,
            params![
                bookmark.bookmark_id,
                bookmark.book_id,
                bookmark.chapter_index,
                bookmark.char_offset,
                bookmark.excerpt,
                bookmark.created_at,
                bookmark.updated_at,
                bookmark.is_deleted,
                bookmark.deleted_at,
                bookmark.sync_version
            ],
        )?;
        append_log(
            &tx,
            ENTITY_BOOKMARK,
            &bookmark.bookmark_id,
            SyncOperation::Tombstone,
            &payload,
            device_id,
            now_ms,
        )?;
        tx.commit()?;
        Ok(true)
    }

    /// Logically deletes a note and appends a tombstone journal entry.
    pub fn soft_delete_note(
        &mut self,
        note_id: &str,
        device_id: &str,
        now_ms: i64,
    ) -> Result<bool, DbError> {
        let tx = self.conn.transaction()?;
        let existing = tx
            .query_row(
                "SELECT * FROM notes WHERE note_id = ?1",
                params![note_id],
                NoteEntity::from_row,
            )
            .optional()?;
        let Some(mut note) = existing else {
            return Ok(false);
        };
        if note.is_deleted {
            return Ok(false);
        }
        note.is_deleted = true;
        note.deleted_at = Some(now_ms);
        note.updated_at = now_ms.max(note.updated_at);
        note.sync_version = note.sync_version.saturating_add(1);
        let payload = encode_note_envelope(SyncOperation::Tombstone, &note, device_id, now_ms)?;
        tx.execute(
            UPSERT_NOTE_SQL,
            params![
                note.note_id,
                note.book_id,
                note.chapter_index,
                note.start_char_offset,
                note.end_char_offset,
                note.style_type,
                note.selected_text,
                note.note_text,
                note.created_at,
                note.updated_at,
                note.is_deleted,
                note.deleted_at,
                note.sync_version
            ],
        )?;
        append_log(
            &tx,
            ENTITY_NOTE,
            &note.note_id,
            SyncOperation::Tombstone,
            &payload,
            device_id,
            now_ms,
        )?;
        tx.commit()?;
        Ok(true)
    }

    /// Logically deletes a paired device entry and appends a tombstone entry.
    pub fn soft_delete_device(
        &mut self,
        target_device_id: &str,
        actor_device_id: &str,
        now_ms: i64,
    ) -> Result<bool, DbError> {
        let tx = self.conn.transaction()?;
        let existing = tx
            .query_row(
                "SELECT * FROM devices WHERE device_id = ?1",
                params![target_device_id],
                DeviceEntity::from_row,
            )
            .optional()?;
        let Some(mut device) = existing else {
            return Ok(false);
        };
        if device.is_deleted {
            return Ok(false);
        }
        device.is_deleted = true;
        device.deleted_at = Some(now_ms);
        device.updated_at = now_ms.max(device.updated_at);
        let payload =
            encode_device_envelope(SyncOperation::Tombstone, &device, actor_device_id, now_ms)?;
        tx.execute(
            UPSERT_DEVICE_SQL,
            params![
                device.device_id,
                device.device_name,
                device.device_type,
                device.ip_address,
                device.port,
                device.cert_fp,
                device.trusted,
                device.last_seen_at,
                device.updated_at,
                device.is_deleted,
                device.deleted_at
            ],
        )?;
        append_log(
            &tx,
            ENTITY_DEVICE,
            &device.device_id,
            SyncOperation::Tombstone,
            &payload,
            actor_device_id,
            now_ms,
        )?;
        tx.commit()?;
        Ok(true)
    }

    /// Loads a book row (including soft-deleted tombstones).
    pub fn load_book(&self, book_id: i64) -> Result<Option<BookEntity>, DbError> {
        self.conn
            .query_row(
                "SELECT * FROM books WHERE book_id = ?1",
                params![book_id],
                BookEntity::from_row,
            )
            .optional()
            .map_err(Into::into)
    }

    /// Loads a bookmark row (including soft-deleted tombstones).
    pub fn load_bookmark(&self, bookmark_id: &str) -> Result<Option<BookmarkEntity>, DbError> {
        self.conn
            .query_row(
                "SELECT * FROM bookmarks WHERE bookmark_id = ?1",
                params![bookmark_id],
                BookmarkEntity::from_row,
            )
            .optional()
            .map_err(Into::into)
    }

    /// Loads a note row (including soft-deleted tombstones).
    pub fn load_note(&self, note_id: &str) -> Result<Option<NoteEntity>, DbError> {
        self.conn
            .query_row(
                "SELECT * FROM notes WHERE note_id = ?1",
                params![note_id],
                NoteEntity::from_row,
            )
            .optional()
            .map_err(Into::into)
    }

    /// Loads a device row (including soft-deleted tombstones).
    pub fn load_device(&self, device_id: &str) -> Result<Option<DeviceEntity>, DbError> {
        self.conn
            .query_row(
                "SELECT * FROM devices WHERE device_id = ?1",
                params![device_id],
                DeviceEntity::from_row,
            )
            .optional()
            .map_err(Into::into)
    }

    /// Loads all active (non-deleted) book rows, newest imports first,
    /// mirroring Android `BookDao.getActiveBooks`.
    pub fn load_books(&self) -> Result<Vec<BookEntity>, DbError> {
        let mut stmt = self.conn.prepare(
            "SELECT * FROM books WHERE is_deleted = 0 ORDER BY imported_at DESC, book_id ASC",
        )?;
        let rows = stmt.query_map([], BookEntity::from_row)?;
        let mut books = Vec::new();
        for row in rows {
            books.push(row?);
        }
        Ok(books)
    }

    /// Streams the most recently read active books (at most `limit`) using a
    /// single indexed SQL query. Rows are yielded in recency order without
    /// loading the whole library into memory.
    pub fn load_recent_books_streaming<F>(
        &self,
        limit: usize,
        mut on_book: F,
    ) -> Result<(), DbError>
    where
        F: FnMut(BookEntity),
    {
        let mut stmt = self.conn.prepare(
            "SELECT * FROM books \
             WHERE is_deleted = 0 \
               AND (status = 'READING' OR status = 'FINISHED' OR progress > 0.0) \
             ORDER BY updated_at DESC, book_id ASC \
             LIMIT ?1",
        )?;
        let rows = stmt.query_map([limit as i64], BookEntity::from_row)?;
        for row in rows {
            on_book(row?);
        }
        Ok(())
    }

    /// Loads every book row including soft-deleted tombstones, used by the
    /// importer to guarantee duplicate content is never re-inserted.
    pub fn load_all_books_including_deleted(&self) -> Result<Vec<BookEntity>, DbError> {
        let mut stmt = self
            .conn
            .prepare("SELECT * FROM books ORDER BY book_id ASC")?;
        let rows = stmt.query_map([], BookEntity::from_row)?;
        let mut books = Vec::new();
        for row in rows {
            books.push(row?);
        }
        Ok(books)
    }

    /// Loads all active (non-deleted) note rows, newest update first.
    pub fn load_notes(&self) -> Result<Vec<NoteEntity>, DbError> {
        let mut stmt = self.conn.prepare(
            "SELECT * FROM notes WHERE is_deleted = 0 ORDER BY updated_at DESC, note_id ASC",
        )?;
        let rows = stmt.query_map([], NoteEntity::from_row)?;
        let mut notes = Vec::new();
        for row in rows {
            notes.push(row?);
        }
        Ok(notes)
    }

    /// Loads every active bookmark ordered by most recently updated.
    pub fn load_bookmarks(&self) -> Result<Vec<BookmarkEntity>, DbError> {
        let mut stmt = self.conn.prepare(
            "SELECT * FROM bookmarks WHERE is_deleted = 0 ORDER BY updated_at DESC, bookmark_id ASC",
        )?;
        let rows = stmt.query_map([], BookmarkEntity::from_row)?;
        let mut bookmarks = Vec::new();
        for row in rows {
            bookmarks.push(row?);
        }
        Ok(bookmarks)
    }

    /// Loads the append-only sync journal ordered by insertion sequence.
    pub fn load_sync_log(&self) -> Result<Vec<SyncLogEntity>, DbError> {
        let mut stmt = self
            .conn
            .prepare("SELECT * FROM sync_log ORDER BY log_id ASC")?;
        let rows = stmt.query_map([], SyncLogEntity::from_row)?;
        let mut entries = Vec::new();
        for row in rows {
            entries.push(row?);
        }
        Ok(entries)
    }

    /// Marks journal rows as delivered to peers. Rows are never deleted; the
    /// append-only journal keeps its history for idempotent replay.
    pub fn mark_sync_log_synced(&mut self, log_ids: &[i64]) -> Result<usize, DbError> {
        let tx = self.conn.transaction()?;
        let mut changed = 0usize;
        for log_id in log_ids {
            changed += tx.execute(
                "UPDATE sync_log SET synced = 1 WHERE log_id = ?1 AND synced = 0",
                params![log_id],
            )?;
        }
        tx.commit()?;
        Ok(changed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use vplib_sync::merge_engine::{merge_libraries, LibraryData, ProgressPolicy};

    fn sample_book(book_id: i64) -> BookEntity {
        BookEntity {
            book_id,
            title: "Rust 程序设计语言".to_owned(),
            author: "Steve Klabnik / Carol Nichols".to_owned(),
            category_id: 13,
            zone: "D".to_owned(),
            category_color_hex: "#7C3AED".to_owned(),
            spine_width_mm: 34,
            spine_height_mm: 210,
            progress: 37.5,
            chapter_index: 4,
            char_offset: 1200,
            status: "READING".to_owned(),
            is_pinned: true,
            content_hash: format!("blake3-book-{book_id}"),
            source_device: "desktop-coni".to_owned(),
            cover_path: Some(format!("covers/{book_id}.webp")),
            imported_at: 1_700_000_000_123,
            updated_at: 1_700_000_100_456,
            is_deleted: false,
            deleted_at: None,
            sync_version: 3,
            shelf_slot: Some(7),
        }
    }

    fn sample_bookmark(book_id: i64) -> BookmarkEntity {
        BookmarkEntity {
            bookmark_id: "bm-7b9f7c2e-4d3a-4f6e-9b7f-0c5d4e3a2b1c".to_owned(),
            book_id,
            chapter_index: 4,
            char_offset: 1188,
            excerpt: "所有权系统是 Rust 最独特的特性".to_owned(),
            created_at: 1_700_000_050_000,
            updated_at: 1_700_000_060_000,
            is_deleted: false,
            deleted_at: None,
            sync_version: 2,
        }
    }

    fn sample_note(book_id: i64) -> NoteEntity {
        NoteEntity {
            note_id: "note-2f8d7a6c-3b9e-4c5d-8a7b-1e2f3a4b5c6d".to_owned(),
            book_id,
            chapter_index: 4,
            start_char_offset: 1188,
            end_char_offset: 1210,
            style_type: "WAVY".to_owned(),
            selected_text: "所有权系统是 Rust 最独特的特性".to_owned(),
            note_text: "重点关注借用规则".to_owned(),
            created_at: 1_700_000_070_000,
            updated_at: 1_700_000_080_000,
            is_deleted: false,
            deleted_at: None,
            sync_version: 2,
        }
    }

    fn sample_device() -> DeviceEntity {
        DeviceEntity {
            device_id: "android-pixel-9".to_owned(),
            device_name: "Pixel 9 Pro".to_owned(),
            device_type: "ANDROID".to_owned(),
            ip_address: "192.168.1.42".to_owned(),
            port: 4433,
            cert_fp: "ab".repeat(32),
            trusted: true,
            last_seen_at: 1_700_000_090_000,
            updated_at: 1_700_000_090_000,
            is_deleted: false,
            deleted_at: None,
        }
    }

    fn setup_db() -> (tempfile::TempDir, Database) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("ConiLibrary").join("library.db");
        let db = Database::open(&path).unwrap();
        (dir, db)
    }

    #[test]
    fn json_map_envelope_has_exact_android_field_names() {
        let book = sample_book(9001);
        let bytes =
            encode_book_envelope(SyncOperation::Upsert, &book, "desktop-coni", 1_700_000_101_000)
                .unwrap();
        // MessagePack map with 8 entries (fixmap 0x88) matching ENVELOPE_FIELDS.
        assert_eq!(bytes[0], 0x88);
        let value: serde_json::Value = rmp_serde::from_slice(&bytes).unwrap();
        let object = value.as_object().unwrap();
        let mut keys: Vec<&str> = object.keys().map(String::as_str).collect();
        keys.sort_unstable();
        assert_eq!(
            keys,
            vec![
                "device_id",
                "entity_id",
                "entity_type",
                "is_deleted",
                "logged_at",
                "operation",
                "record",
                "updated_at",
            ]
        );
        assert_eq!(object["entity_type"], "book");
        assert_eq!(object["entity_id"], "9001");
        assert_eq!(object["operation"], "UPSERT");
        assert_eq!(object["device_id"], "desktop-coni");
        let record = object["record"].as_object().unwrap();
        assert_eq!(record.len(), 22);
        assert_eq!(record["book_id"], 9001);
        assert_eq!(record["title"], "Rust 程序设计语言");
        assert_eq!(record["category_id"], 13);
        assert_eq!(record["progress"], 37.5);
        assert_eq!(record["cover_path"], "covers/9001.webp");
        assert_eq!(record["shelf_slot"], 7);

        let mut no_cover = sample_book(9002);
        no_cover.cover_path = None;
        no_cover.shelf_slot = None;
        let bytes = encode_book_envelope(SyncOperation::Upsert, &no_cover, "desktop-coni", 7).unwrap();
        let value: serde_json::Value = rmp_serde::from_slice(&bytes).unwrap();
        assert!(value["record"]["cover_path"].is_null());
        assert!(value["record"]["deleted_at"].is_null());
        assert!(value["record"]["shelf_slot"].is_null());

        // Encoding is deterministic for identical input.
        let again = encode_book_envelope(SyncOperation::Upsert, &no_cover, "desktop-coni", 7).unwrap();
        assert_eq!(bytes, again);
    }

    #[test]
    fn upserts_append_journal_rows_with_roundtrippable_envelopes() {
        let (_dir, mut db) = setup_db();
        let book = sample_book(9001);
        let bookmark = sample_bookmark(9001);
        let note = sample_note(9001);
        let device = sample_device();
        db.upsert_book(&book, "desktop-coni", 1_700_000_101_000).unwrap();
        db.upsert_bookmark(&bookmark, "desktop-coni", 1_700_000_102_000)
            .unwrap();
        db.upsert_note(&note, "desktop-coni", 1_700_000_103_000)
            .unwrap();
        db.upsert_device(&device, "desktop-coni", 1_700_000_104_000)
            .unwrap();

        let log = db.load_sync_log().unwrap();
        assert_eq!(log.len(), 4);
        for (entry, (entity_type, entity_id, created_at)) in log.iter().zip([
            (ENTITY_BOOK, "9001".to_owned(), 1_700_000_101_000),
            (ENTITY_BOOKMARK, bookmark.bookmark_id.clone(), 1_700_000_102_000),
            (ENTITY_NOTE, note.note_id.clone(), 1_700_000_103_000),
            (ENTITY_DEVICE, device.device_id.clone(), 1_700_000_104_000),
        ]) {
            assert_eq!(entry.entity_type, entity_type);
            assert_eq!(entry.entity_id, entity_id);
            assert_eq!(entry.operation, OPERATION_UPSERT);
            assert_eq!(entry.device_id, "desktop-coni");
            assert_eq!(entry.created_at, created_at);
            assert!(!entry.synced);
            assert_eq!(entry.payload_msgpack[0], 0x88);
        }

        let book_env = decode_book_envelope(&log[0].payload_msgpack).unwrap();
        assert_eq!(book_env.operation, "UPSERT");
        assert_eq!(book_env.logged_at, 1_700_000_101_000);
        assert_eq!(book_env.updated_at, book.updated_at);
        assert_eq!(book_env.record, book);

        let bookmark_env = decode_bookmark_envelope(&log[1].payload_msgpack).unwrap();
        assert_eq!(bookmark_env.record, bookmark);
        let note_env = decode_note_envelope(&log[2].payload_msgpack).unwrap();
        assert_eq!(note_env.record, note);
        let device_env = decode_device_envelope(&log[3].payload_msgpack).unwrap();
        assert_eq!(device_env.record, device);

        assert_eq!(db.load_book(9001).unwrap(), Some(book));
        assert_eq!(
            db.load_bookmark(&bookmark.bookmark_id).unwrap(),
            Some(bookmark)
        );
        assert_eq!(db.load_note(&note.note_id).unwrap(), Some(note));
        assert_eq!(db.load_device(&device.device_id).unwrap(), Some(device));

        let ids: Vec<i64> = log.iter().map(|entry| entry.log_id).collect();
        assert_eq!(db.mark_sync_log_synced(&ids[..2]).unwrap(), 2);
        let log = db.load_sync_log().unwrap();
        assert!(log[0].synced && log[1].synced && !log[2].synced && !log[3].synced);
        assert_eq!(db.mark_sync_log_synced(&ids[..2]).unwrap(), 0);
        assert_eq!(db.load_sync_log().unwrap().len(), 4);
    }

    #[test]
    fn payloads_decode_losslessly_into_vplib_sync_merge_inputs() {
        let (_dir, mut db) = setup_db();
        let mut book = sample_book(9001);
        book.updated_at = 1_700_000_500_000;
        db.upsert_book(&book, "desktop-coni", 1_700_000_500_000).unwrap();

        let bookmark = sample_bookmark(9001);
        db.upsert_bookmark(&bookmark, "desktop-coni", 1_700_000_501_000)
            .unwrap();
        let note = sample_note(9001);
        db.upsert_note(&note, "desktop-coni", 1_700_000_502_000)
            .unwrap();

        // Soft-delete the note; the journal must carry a tombstone envelope
        // that still renders as a lossless `NoteRecord` for vplib-sync.
        assert!(db
            .soft_delete_note(&note.note_id, "desktop-coni", 1_700_000_600_000)
            .unwrap());
        assert!(db
            .soft_delete_bookmark(&bookmark.bookmark_id, "desktop-coni", 1_700_000_601_000)
            .unwrap());

        let log = db.load_sync_log().unwrap();
        let mut books = Vec::new();
        let mut notes = Vec::new();
        let mut bookmarks = Vec::new();
        for entry in &log {
            match entry.entity_type.as_str() {
                ENTITY_BOOK => {
                    let env = decode_book_envelope(&entry.payload_msgpack).unwrap();
                    assert_eq!(env.operation, entry.operation);
                    assert_eq!(env.logged_at, entry.created_at);
                    assert_eq!(env.device_id, entry.device_id);
                    let record = book_to_sync_record(&env.record).unwrap();
                    assert_eq!(record.title, book.title);
                    assert_eq!(record.progress, book.progress);
                    assert_eq!(record.chapter_index, 4);
                    assert_eq!(record.char_offset, 1200);
                    assert_eq!(record.sync_version, 3);
                    assert_eq!(record.is_deleted, false);
                    books.push(record);
                }
                ENTITY_NOTE => {
                    let env = decode_note_envelope(&entry.payload_msgpack).unwrap();
                    assert_eq!(env.operation, entry.operation);
                    assert_eq!(env.is_deleted, env.record.is_deleted);
                    if env.record.is_deleted {
                        assert_eq!(env.operation, "TOMBSTONE");
                        assert_eq!(env.record.deleted_at, Some(1_700_000_600_000));
                        assert_eq!(env.record.sync_version, 3);
                    }
                    assert_eq!(env.record.selected_text, note.selected_text);
                    assert_eq!(env.record.note_text, note.note_text);
                    notes.push(note_to_sync_record(&env.record).unwrap());
                }
                ENTITY_BOOKMARK => {
                    let env = decode_bookmark_envelope(&entry.payload_msgpack).unwrap();
                    assert_eq!(env.operation, entry.operation);
                    assert_eq!(env.is_deleted, env.record.is_deleted);
                    if env.record.is_deleted {
                        assert_eq!(env.operation, "TOMBSTONE");
                        assert_eq!(env.record.deleted_at, Some(1_700_000_601_000));
                        assert_eq!(env.record.sync_version, 3);
                    }
                    assert_eq!(env.record.excerpt, bookmark.excerpt);
                    bookmarks.push(bookmark_to_sync_record(&env.record).unwrap());
                }
                other => panic!("unexpected entity type {other}"),
            }
        }
        assert_eq!(bookmarks.len(), 2);
        assert_eq!(notes.len(), 2);
        assert!(bookmarks[1].is_deleted);
        assert!(notes[1].is_deleted);
        // Only the latest tombstone state per entity feeds a sync snapshot.
        let local = LibraryData {
            device_id: "desktop-coni".to_owned(),
            books,
            notes: notes[notes.len() - 1..].to_vec(),
            bookmarks: bookmarks[bookmarks.len() - 1..].to_vec(),
        };
        assert_eq!(local.notes.len(), 1);
        assert!(local.notes[0].is_deleted);
        assert!(local.bookmarks[0].is_deleted);
        let remote = LibraryData {
            device_id: "android-pixel-9".to_owned(),
            books: Vec::new(),
            notes: Vec::new(),
            bookmarks: Vec::new(),
        };
        let merged = merge_libraries(&local, &remote, ProgressPolicy::MaxProgress);
        assert_eq!(merged.merged.books, local.books);
        assert_eq!(merged.merged.notes, local.notes);
        assert_eq!(merged.merged.bookmarks, local.bookmarks);
        assert_eq!(merged.stats.notes_tombstones, 1);
        assert_eq!(merged.stats.bookmarks_tombstones, 1);
        assert!(merged.conflicts.is_empty());
    }

    #[test]
    fn soft_deletes_keep_rows_and_emit_one_tombstone_log_each() {
        let (_dir, mut db) = setup_db();
        let book = sample_book(9001);
        let bookmark = sample_bookmark(9001);
        let note = sample_note(9001);
        let device = sample_device();
        db.upsert_book(&book, "desktop-coni", 1_700_000_101_000).unwrap();
        db.upsert_bookmark(&bookmark, "desktop-coni", 1_700_000_102_000)
            .unwrap();
        db.upsert_note(&note, "desktop-coni", 1_700_000_103_000)
            .unwrap();
        db.upsert_device(&device, "desktop-coni", 1_700_000_104_000)
            .unwrap();
        assert_eq!(db.load_sync_log().unwrap().len(), 4);

        // Updating a book must preserve child rows (ON CONFLICT DO UPDATE).
        let mut renamed = book.clone();
        renamed.title = "Rust 程序设计语言（第2版）".to_owned();
        renamed.updated_at = 1_700_000_200_000;
        renamed.sync_version = 4;
        db.upsert_book(&renamed, "desktop-coni", 1_700_000_200_000)
            .unwrap();
        assert_eq!(db.load_sync_log().unwrap().len(), 5);
        assert_eq!(
            db.load_note(&note.note_id).unwrap().unwrap().note_id,
            note.note_id
        );

        let now = 1_700_000_700_000;
        assert!(db.soft_delete_book(9001, "desktop-coni", now).unwrap());
        assert!(!db.soft_delete_book(9001, "desktop-coni", now + 1).unwrap());
        let deleted_book = db.load_book(9001).unwrap().unwrap();
        assert!(deleted_book.is_deleted);
        assert_eq!(deleted_book.deleted_at, Some(now));
        assert_eq!(deleted_book.sync_version, 5);
        assert_eq!(deleted_book.title, renamed.title);

        assert!(db
            .soft_delete_bookmark(&bookmark.bookmark_id, "desktop-coni", now)
            .unwrap());
        assert!(!db
            .soft_delete_bookmark(&bookmark.bookmark_id, "desktop-coni", now + 1)
            .unwrap());
        let deleted_bookmark = db.load_bookmark(&bookmark.bookmark_id).unwrap().unwrap();
        assert!(deleted_bookmark.is_deleted);
        assert_eq!(deleted_bookmark.deleted_at, Some(now));
        assert_eq!(deleted_bookmark.sync_version, 3);

        assert!(db
            .soft_delete_note(&note.note_id, "desktop-coni", now)
            .unwrap());
        assert!(!db.soft_delete_note(&note.note_id, "desktop-coni", now + 1).unwrap());
        let deleted_note = db.load_note(&note.note_id).unwrap().unwrap();
        assert!(deleted_note.is_deleted);
        assert_eq!(deleted_note.deleted_at, Some(now));
        assert_eq!(deleted_note.sync_version, 3);

        assert!(db
            .soft_delete_device(&device.device_id, "desktop-coni", now)
            .unwrap());
        assert!(!db
            .soft_delete_device(&device.device_id, "desktop-coni", now + 1)
            .unwrap());
        let deleted_device = db.load_device(&device.device_id).unwrap().unwrap();
        assert!(deleted_device.is_deleted);
        assert_eq!(deleted_device.deleted_at, Some(now));
        assert_eq!(deleted_device.device_name, device.device_name);

        assert!(!db.soft_delete_book(424242, "desktop-coni", now).unwrap());
        assert!(!db
            .soft_delete_bookmark("missing", "desktop-coni", now)
            .unwrap());
        assert!(!db.soft_delete_note("missing", "desktop-coni", now).unwrap());
        assert!(!db
            .soft_delete_device("missing", "desktop-coni", now)
            .unwrap());

        let log = db.load_sync_log().unwrap();
        // 4 initial upserts + 1 rename upsert + 4 tombstones, idempotent
        // delete retries append nothing.
        assert_eq!(log.len(), 9);
        let tombstones: Vec<&SyncLogEntity> = log
            .iter()
            .filter(|entry| entry.operation == OPERATION_TOMBSTONE)
            .collect();
        assert_eq!(tombstones.len(), 4);
        for entry in tombstones {
            let (entity_type, operation, record_is_deleted) = match entry.entity_type.as_str() {
                ENTITY_BOOK => {
                    let env = decode_book_envelope(&entry.payload_msgpack).unwrap();
                    (ENTITY_BOOK, env.operation, env.record.is_deleted)
                }
                ENTITY_BOOKMARK => {
                    let env = decode_bookmark_envelope(&entry.payload_msgpack).unwrap();
                    (ENTITY_BOOKMARK, env.operation, env.record.is_deleted)
                }
                ENTITY_NOTE => {
                    let env = decode_note_envelope(&entry.payload_msgpack).unwrap();
                    (ENTITY_NOTE, env.operation, env.record.is_deleted)
                }
                ENTITY_DEVICE => {
                    let env = decode_device_envelope(&entry.payload_msgpack).unwrap();
                    (ENTITY_DEVICE, env.operation, env.record.is_deleted)
                }
                other => panic!("unexpected entity type {other}"),
            };
            assert_eq!(entity_type, entry.entity_type);
            assert_eq!(operation, "TOMBSTONE");
            assert!(record_is_deleted);
            assert_eq!(entry.created_at, now);
            assert!(!entry.synced);
        }
    }

    #[test]
    fn foreign_keys_are_enforced_and_block_orphan_children() {
        let (_dir, mut db) = setup_db();
        let mut orphan = sample_note(55555);
        orphan.note_id = "note-orphan".to_owned();
        let error = db
            .upsert_note(&orphan, "desktop-coni", 1_700_000_000_000)
            .unwrap_err();
        assert!(matches!(error, DbError::Sqlite(_)), "unexpected error: {error}");
        assert!(db.load_note("note-orphan").unwrap().is_none());
        assert!(db.load_sync_log().unwrap().is_empty());

        let book = sample_book(55555);
        db.upsert_book(&book, "desktop-coni", 1_700_000_000_000)
            .unwrap();
        db.upsert_note(&orphan, "desktop-coni", 1_700_000_000_001)
            .unwrap();
        assert_eq!(db.load_note("note-orphan").unwrap().unwrap().book_id, 55555);
    }

    #[test]
    fn decode_rejects_tampered_envelope_metadata() {
        let book = sample_book(9001);
        let bytes =
            encode_book_envelope(SyncOperation::Upsert, &book, "desktop-coni", 1_700_000_101_000)
                .unwrap();
        let mut wrong_type: SyncEnvelope<BookEntity> = rmp_serde::from_slice(&bytes).unwrap();
        wrong_type.entity_type = ENTITY_NOTE.to_owned();
        let encoded = rmp_serde::to_vec_named(&wrong_type).unwrap();
        let error = decode_book_envelope(&encoded).unwrap_err();
        assert!(matches!(error, DbError::Envelope(_)));

        let mut wrong_id: SyncEnvelope<BookEntity> = rmp_serde::from_slice(&bytes).unwrap();
        wrong_id.entity_id = "12345".to_owned();
        let encoded = rmp_serde::to_vec_named(&wrong_id).unwrap();
        assert!(matches!(
            decode_book_envelope(&encoded),
            Err(DbError::Envelope(_))
        ));

        let mut wrong_flag: SyncEnvelope<BookEntity> = rmp_serde::from_slice(&bytes).unwrap();
        wrong_flag.is_deleted = true;
        let encoded = rmp_serde::to_vec_named(&wrong_flag).unwrap();
        assert!(matches!(
            decode_book_envelope(&encoded),
            Err(DbError::Envelope(_))
        ));

        assert!(matches!(
            decode_book_envelope(&[0xc1]),
            Err(DbError::Decode(_))
        ));
    }
}
