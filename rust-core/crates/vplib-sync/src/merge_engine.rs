//! T31: Deterministic incremental conflict merge engine (zero-data-loss).
//!
//! Merge rules (see `AGENTS.md` §1.1 / §1.3):
//! * `notes` and `bookmarks` are merged as a **union by UUID**. If the same
//!   UUID exists on both sides, the record with the newer `updated_at` wins;
//!   equal timestamps are broken deterministically (higher `sync_version`,
//!   then tombstone over live, then canonical field order). Deleted rows are
//!   kept as tombstones (`is_deleted = true`), never physically dropped, so a
//!   stale device cannot resurrect deleted annotations on the next sync.
//! * Books with the same non-empty `content_hash` (BLAKE3) are the same file
//!   and merge fields according to the configured [`ProgressPolicy`]. Remote
//!   notes/bookmarks are remapped to the local canonical `book_id` when the two
//!   sides imported the same file under different local ids.
//! * Books that share a title but have different `content_hash` values are
//!   kept as **two copies**; the additional copy is deterministically renamed
//!   to annotate the source device name.
//! * Reading progress policy:
//!   - [`ProgressPolicy::MaxProgress`]: keep the furthest reading position;
//!   - [`ProgressPolicy::LatestReadTime`]: keep the side read most recently;
//!   - [`ProgressPolicy::AskUser`]: when both sides have diverging reading
//!     positions, emit a [`MergeConflict`] (mirrors `SyncConflictDto`) for the
//!     UI to adjudicate, while provisionally keeping the furthest position so
//!     nothing is lost before the user decides.

use std::cmp::Ordering;
use std::collections::{BTreeMap, HashMap, HashSet};

use serde::{Deserialize, Serialize};

/// Reading-progress conflict policy.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ProgressPolicy {
    /// Keep the furthest reading progress.
    MaxProgress,
    /// Keep the side with the most recent reading timestamp.
    LatestReadTime,
    /// Emit a conflict for user adjudication when both sides diverged.
    AskUser,
}

/// Book row mirroring the Room `books` table relevant to syncing.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BookRecord {
    /// Local Room primary key.
    pub book_id: u64,
    /// Book title (duplicates get the source device appended).
    pub title: String,
    /// Author name.
    pub author: String,
    /// One of the 21 fixed category ids.
    pub category_id: u32,
    /// Reading progress percentage `0.0..=100.0`.
    pub progress: f64,
    /// Chapter anchor index.
    pub chapter_index: u32,
    /// Character offset anchor inside the chapter.
    pub char_offset: u32,
    /// `UNREAD` / `READING` / `FINISHED`.
    pub status: String,
    /// BLAKE3 content hash identifying the ebook file.
    pub content_hash: String,
    /// Device that originally imported the file.
    pub source_device: String,
    /// Whether the book is pinned to the central "常用书架".
    pub is_pinned: bool,
    /// Last modification timestamp (Unix milliseconds).
    pub updated_at: u64,
    /// Last reading timestamp (Unix milliseconds).
    pub last_read_time: u64,
    /// Soft-delete marker.
    pub is_deleted: bool,
    /// Soft-delete timestamp.
    pub deleted_at: Option<u64>,
    /// Local optimistic concurrency version.
    pub sync_version: u64,
    /// Persisted manual shelf bay slot (tier-major 0..29), or `None` for auto.
    #[serde(default)]
    pub shelf_slot: Option<u32>,
}

/// Highlight / note row mirroring the Room `notes` table.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NoteRecord {
    /// UUID primary key shared across devices.
    pub note_id: String,
    /// Owning book id.
    pub book_id: u64,
    /// Chapter anchor index.
    pub chapter_index: u32,
    /// Selection start character offset.
    pub start_char_offset: u32,
    /// Selection end character offset.
    pub end_char_offset: u32,
    /// Highlight style (`HIGHLIGHT`, `WAVY`, ...).
    pub style_type: String,
    /// Selected excerpt text.
    pub selected_text: String,
    /// User note body.
    pub note_text: String,
    /// Creation timestamp.
    pub created_at: u64,
    /// Last modification timestamp.
    pub updated_at: u64,
    /// Soft-delete (tombstone) marker.
    pub is_deleted: bool,
    /// Soft-delete timestamp.
    pub deleted_at: Option<u64>,
    /// Local optimistic concurrency version.
    pub sync_version: u64,
}

/// Bookmark row mirroring the Room `bookmarks` table.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BookmarkRecord {
    /// UUID primary key shared across devices.
    pub bookmark_id: String,
    /// Owning book id.
    pub book_id: u64,
    /// Chapter anchor index.
    pub chapter_index: u32,
    /// Character anchor offset.
    pub char_offset: u32,
    /// Bookmark excerpt text.
    pub excerpt: String,
    /// Creation timestamp.
    pub created_at: u64,
    /// Last modification timestamp.
    pub updated_at: u64,
    /// Soft-delete (tombstone) marker.
    pub is_deleted: bool,
    /// Soft-delete timestamp.
    pub deleted_at: Option<u64>,
    /// Local optimistic concurrency version.
    pub sync_version: u64,
}

/// One device's complete merge input.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LibraryData {
    /// Device that owns this snapshot (used in conflict reports).
    pub device_id: String,
    /// Books, including soft-deleted rows.
    pub books: Vec<BookRecord>,
    /// Notes, including tombstones.
    pub notes: Vec<NoteRecord>,
    /// Bookmarks, including tombstones.
    pub bookmarks: Vec<BookmarkRecord>,
}

/// Conflict requiring user adjudication; field-compatible with `SyncConflictDto`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MergeConflict {
    /// Book id on the local side (canonical merged id).
    pub book_id: u64,
    /// Book title for UI display.
    pub book_title: String,
    /// Conflicting field name (`progress`).
    pub field_name: String,
    /// Human-readable local value.
    pub local_value: String,
    /// Human-readable remote value.
    pub remote_value: String,
    /// Local device id.
    pub local_device: String,
    /// Remote device id.
    pub remote_device: String,
    /// Local modification timestamp.
    pub local_updated_at: i64,
    /// Remote modification timestamp.
    pub remote_updated_at: i64,
}

/// Merge statistics for diagnostics and tests.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct MergeStats {
    /// Total notes in the merged result.
    pub notes_total: usize,
    /// Total bookmark rows in the merged result.
    pub bookmarks_total: usize,
    /// Notes that are tombstones in the merged result.
    pub notes_tombstones: usize,
    /// Bookmarks that are tombstones in the merged result.
    pub bookmarks_tombstones: usize,
    /// Books kept as separate copies after a same-title/different-hash collision.
    pub duplicates_renamed: usize,
    /// Conflicts emitted for user adjudication.
    pub conflicts: usize,
}

/// Result of merging a local and remote library snapshot.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MergeResult {
    /// Merged library; `device_id` is the local device id.
    pub merged: LibraryData,
    /// Conflicts requiring user adjudication (empty unless `AskUser`).
    pub conflicts: Vec<MergeConflict>,
    /// Deterministic merge counters.
    pub stats: MergeStats,
}

/// Merges `local` and `remote` deterministically without dropping tombstones.
pub fn merge_libraries(
    local: &LibraryData,
    remote: &LibraryData,
    policy: ProgressPolicy,
) -> MergeResult {
    let mut merged_books: Vec<BookRecord> = Vec::new();
    let mut conflicts: Vec<MergeConflict> = Vec::new();
    let mut stats = MergeStats::default();
    let mut remote_id_remap: HashMap<u64, u64> = HashMap::new();
    let mut consumed_remote: HashSet<usize> = HashSet::new();

    // 1. Local books, merged with any remote book sharing the same content hash.
    for local_book in &local.books {
        let matching_remote = remote.books.iter().enumerate().find(|(index, remote_book)| {
            !consumed_remote.contains(index)
                && !local_book.content_hash.is_empty()
                && remote_book.content_hash == local_book.content_hash
        });
        if let Some((remote_index, remote_book)) = matching_remote {
            consumed_remote.insert(remote_index);
            let merged_book = merge_same_book(
                local_book,
                remote_book,
                policy,
                &local.device_id,
                &remote.device_id,
                &mut conflicts,
            );
            if remote_book.book_id != merged_book.book_id {
                remote_id_remap.insert(remote_book.book_id, merged_book.book_id);
            }
            merged_books.push(merged_book);
        } else {
            merged_books.push(local_book.clone());
        }
    }

    // 2. Remaining remote books: either new files or same-title different-hash copies.
    for (remote_index, remote_book) in remote.books.iter().enumerate() {
        if consumed_remote.contains(&remote_index) {
            continue;
        }
        let same_title_different_hash = merged_books.iter().any(|existing| {
            existing.title == remote_book.title
                && existing.content_hash != remote_book.content_hash
        });
        let same_id_different_hash = merged_books.iter().any(|existing| {
            existing.book_id == remote_book.book_id
                && existing.content_hash != remote_book.content_hash
        });
        if same_title_different_hash || same_id_different_hash {
            let mut duplicate = remote_book.clone();
            if merged_books
                .iter()
                .any(|existing| existing.book_id == duplicate.book_id)
            {
                duplicate.book_id = merged_books
                    .iter()
                    .map(|book| book.book_id)
                    .max()
                    .unwrap_or(0)
                    + 1;
            }
            duplicate.title = rename_duplicate_title(
                &remote_book.title,
                &remote_book.source_device,
                remote_book.book_id,
            );
            if duplicate.book_id != remote_book.book_id {
                remote_id_remap.insert(remote_book.book_id, duplicate.book_id);
            }
            stats.duplicates_renamed += 1;
            merged_books.push(duplicate);
        } else {
            merged_books.push(remote_book.clone());
        }
    }

    // 3. Union notes / bookmarks by UUID, remapping remote book ids if needed.
    let remapped_remote_notes: Vec<NoteRecord> = remote
        .notes
        .iter()
        .map(|note| {
            let mut copy = note.clone();
            if let Some(new_book_id) = remote_id_remap.get(&note.book_id) {
                copy.book_id = *new_book_id;
            }
            copy
        })
        .collect();
    let remapped_remote_bookmarks: Vec<BookmarkRecord> = remote
        .bookmarks
        .iter()
        .map(|bookmark| {
            let mut copy = bookmark.clone();
            if let Some(new_book_id) = remote_id_remap.get(&bookmark.book_id) {
                copy.book_id = *new_book_id;
            }
            copy
        })
        .collect();

    let merged_notes = merge_notes(&local.notes, &remapped_remote_notes);
    let merged_bookmarks = merge_bookmarks(&local.bookmarks, &remapped_remote_bookmarks);

    stats.notes_total = merged_notes.len();
    stats.bookmarks_total = merged_bookmarks.len();
    stats.notes_tombstones = merged_notes.iter().filter(|note| note.is_deleted).count();
    stats.bookmarks_tombstones = merged_bookmarks
        .iter()
        .filter(|bookmark| bookmark.is_deleted)
        .count();
    stats.conflicts = conflicts.len();

    MergeResult {
        merged: LibraryData {
            device_id: local.device_id.clone(),
            books: merged_books,
            notes: merged_notes,
            bookmarks: merged_bookmarks,
        },
        conflicts,
        stats,
    }
}

/// Appends the source device annotation to an extra copy of a same-title book.
pub fn rename_duplicate_title(title: &str, source_device: &str, book_id: u64) -> String {
    let device = source_device.trim();
    let label = if device.is_empty() {
        format!("副本 #{book_id}")
    } else {
        format!("来源：{device} #{book_id}")
    };
    format!("{title}（{label}）")
}

fn merge_same_book(
    local: &BookRecord,
    remote: &BookRecord,
    policy: ProgressPolicy,
    local_device: &str,
    remote_device: &str,
    conflicts: &mut Vec<MergeConflict>,
) -> BookRecord {
    // Tombstone handling for the book row itself: newer deletion wins, with
    // tombstone winning exact timestamp ties.
    let tombstone_winner = if local.is_deleted && remote.is_deleted {
        Some(pick_newer_book_raw(local, remote))
    } else if local.is_deleted && local.updated_at >= remote.updated_at {
        Some(local)
    } else if remote.is_deleted && remote.updated_at >= local.updated_at {
        Some(remote)
    } else {
        None
    };
    if let Some(tombstone) = tombstone_winner {
        return tombstone.clone();
    }

    let metadata_source = if remote.updated_at > local.updated_at {
        remote
    } else if local.updated_at > remote.updated_at {
        local
    } else if remote.sync_version > local.sync_version {
        remote
    } else {
        local
    };

    let reading_source = match policy {
        ProgressPolicy::MaxProgress => pick_max_progress(local, remote),
        ProgressPolicy::LatestReadTime => pick_latest_read_time(local, remote),
        ProgressPolicy::AskUser => {
            let local_has_progress = local.progress > 0.0
                || local.chapter_index > 0
                || local.char_offset > 0
                || local.status == "FINISHED";
            let remote_has_progress = remote.progress > 0.0
                || remote.chapter_index > 0
                || remote.char_offset > 0
                || remote.status == "FINISHED";
            let differs = (local.progress - remote.progress).abs() > 1e-9
                || local.chapter_index != remote.chapter_index
                || local.char_offset != remote.char_offset
                || local.status != remote.status;
            if local_has_progress && remote_has_progress && differs {
                conflicts.push(MergeConflict {
                    book_id: local.book_id,
                    book_title: metadata_source.title.clone(),
                    field_name: "progress".to_string(),
                    local_value: format_reading_position(local),
                    remote_value: format_reading_position(remote),
                    local_device: local_device.to_string(),
                    remote_device: remote_device.to_string(),
                    local_updated_at: local.updated_at as i64,
                    remote_updated_at: remote.updated_at as i64,
                });
            }
            // Provisional choice keeps the furthest progress so nothing is lost
            // until the user resolves the conflict.
            pick_max_progress(local, remote)
        }
    };

    BookRecord {
        book_id: local.book_id,
        title: metadata_source.title.clone(),
        author: metadata_source.author.clone(),
        category_id: metadata_source.category_id,
        progress: reading_source.progress,
        chapter_index: reading_source.chapter_index,
        char_offset: reading_source.char_offset,
        status: reading_source.status.clone(),
        content_hash: metadata_source.content_hash.clone(),
        source_device: if !local.source_device.trim().is_empty() {
            local.source_device.clone()
        } else {
            remote.source_device.clone()
        },
        is_pinned: local.is_pinned || remote.is_pinned,
        updated_at: local.updated_at.max(remote.updated_at),
        last_read_time: local.last_read_time.max(remote.last_read_time),
        is_deleted: false,
        deleted_at: None,
        sync_version: local.sync_version.max(remote.sync_version),
        shelf_slot: metadata_source
            .shelf_slot
            .or(local.shelf_slot)
            .or(remote.shelf_slot),
    }
}

fn format_reading_position(book: &BookRecord) -> String {
    format!(
        "progress={:.2}%;chapter={};offset={};status={}",
        book.progress, book.chapter_index, book.char_offset, book.status
    )
}

fn pick_max_progress<'a>(local: &'a BookRecord, remote: &'a BookRecord) -> &'a BookRecord {
    let ordering = local
        .progress
        .total_cmp(&remote.progress)
        .then_with(|| local.updated_at.cmp(&remote.updated_at))
        .then_with(|| local.last_read_time.cmp(&remote.last_read_time))
        .then_with(|| local.sync_version.cmp(&remote.sync_version))
        .then_with(|| local.chapter_index.cmp(&remote.chapter_index))
        .then_with(|| local.char_offset.cmp(&remote.char_offset))
        .then_with(|| local.status.cmp(&remote.status))
        .then_with(|| local.source_device.cmp(&remote.source_device));
    if ordering == Ordering::Less {
        remote
    } else {
        local
    }
}

fn pick_latest_read_time<'a>(local: &'a BookRecord, remote: &'a BookRecord) -> &'a BookRecord {
    let ordering = local
        .last_read_time
        .cmp(&remote.last_read_time)
        .then_with(|| local.updated_at.cmp(&remote.updated_at))
        .then_with(|| local.progress.total_cmp(&remote.progress))
        .then_with(|| local.chapter_index.cmp(&remote.chapter_index))
        .then_with(|| local.char_offset.cmp(&remote.char_offset))
        .then_with(|| local.status.cmp(&remote.status))
        .then_with(|| local.sync_version.cmp(&remote.sync_version))
        .then_with(|| local.source_device.cmp(&remote.source_device));
    if ordering == Ordering::Less {
        remote
    } else {
        local
    }
}

fn pick_newer_book_raw<'a>(local: &'a BookRecord, remote: &'a BookRecord) -> &'a BookRecord {
    let ordering = local
        .updated_at
        .cmp(&remote.updated_at)
        .then_with(|| local.sync_version.cmp(&remote.sync_version))
        .then_with(|| local.is_deleted.cmp(&remote.is_deleted))
        .then_with(|| {
            local
                .deleted_at
                .unwrap_or(0)
                .cmp(&remote.deleted_at.unwrap_or(0))
        })
        .then_with(|| local.progress.total_cmp(&remote.progress))
        .then_with(|| local.chapter_index.cmp(&remote.chapter_index))
        .then_with(|| local.char_offset.cmp(&remote.char_offset))
        .then_with(|| local.status.cmp(&remote.status));
    if ordering == Ordering::Less {
        remote
    } else {
        local
    }
}

fn merge_notes(local: &[NoteRecord], remote: &[NoteRecord]) -> Vec<NoteRecord> {
    let mut by_id: BTreeMap<String, NoteRecord> = BTreeMap::new();
    for note in local.iter().chain(remote.iter()) {
        by_id
            .entry(note.note_id.clone())
            .and_modify(|existing| *existing = pick_newer_note(existing, note))
            .or_insert_with(|| note.clone());
    }
    by_id.into_values().collect()
}

fn merge_bookmarks(
    local: &[BookmarkRecord],
    remote: &[BookmarkRecord],
) -> Vec<BookmarkRecord> {
    let mut by_id: BTreeMap<String, BookmarkRecord> = BTreeMap::new();
    for bookmark in local.iter().chain(remote.iter()) {
        by_id
            .entry(bookmark.bookmark_id.clone())
            .and_modify(|existing| *existing = pick_newer_bookmark(existing, bookmark))
            .or_insert_with(|| bookmark.clone());
    }
    by_id.into_values().collect()
}

fn pick_newer_note(a: &NoteRecord, b: &NoteRecord) -> NoteRecord {
    let ordering = a
        .updated_at
        .cmp(&b.updated_at)
        .then_with(|| a.sync_version.cmp(&b.sync_version))
        // Tombstone wins exact timestamp/version ties.
        .then_with(|| a.is_deleted.cmp(&b.is_deleted))
        .then_with(|| a.deleted_at.unwrap_or(0).cmp(&b.deleted_at.unwrap_or(0)))
        .then_with(|| a.book_id.cmp(&b.book_id))
        .then_with(|| a.chapter_index.cmp(&b.chapter_index))
        .then_with(|| a.start_char_offset.cmp(&b.start_char_offset))
        .then_with(|| a.end_char_offset.cmp(&b.end_char_offset))
        .then_with(|| a.style_type.cmp(&b.style_type))
        .then_with(|| a.selected_text.cmp(&b.selected_text))
        .then_with(|| a.note_text.cmp(&b.note_text))
        .then_with(|| a.created_at.cmp(&b.created_at));
    if ordering == Ordering::Less {
        b.clone()
    } else {
        a.clone()
    }
}

fn pick_newer_bookmark(a: &BookmarkRecord, b: &BookmarkRecord) -> BookmarkRecord {
    let ordering = a
        .updated_at
        .cmp(&b.updated_at)
        .then_with(|| a.sync_version.cmp(&b.sync_version))
        .then_with(|| a.is_deleted.cmp(&b.is_deleted))
        .then_with(|| a.deleted_at.unwrap_or(0).cmp(&b.deleted_at.unwrap_or(0)))
        .then_with(|| a.book_id.cmp(&b.book_id))
        .then_with(|| a.chapter_index.cmp(&b.chapter_index))
        .then_with(|| a.char_offset.cmp(&b.char_offset))
        .then_with(|| a.excerpt.cmp(&b.excerpt))
        .then_with(|| a.created_at.cmp(&b.created_at));
    if ordering == Ordering::Less {
        b.clone()
    } else {
        a.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn book(
        book_id: u64,
        title: &str,
        content_hash: &str,
        source_device: &str,
    ) -> BookRecord {
        BookRecord {
            book_id,
            title: title.to_string(),
            author: "刘慈欣".to_string(),
            category_id: 3,
            progress: 0.0,
            chapter_index: 0,
            char_offset: 0,
            status: "UNREAD".to_string(),
            content_hash: content_hash.to_string(),
            source_device: source_device.to_string(),
            is_pinned: false,
            updated_at: 1000,
            last_read_time: 0,
            is_deleted: false,
            deleted_at: None,
            sync_version: 1,
            shelf_slot: None,
        }
    }

    fn note(note_id: &str, book_id: u64, text: &str, updated_at: u64) -> NoteRecord {
        NoteRecord {
            note_id: note_id.to_string(),
            book_id,
            chapter_index: 2,
            start_char_offset: 100,
            end_char_offset: 120,
            style_type: "HIGHLIGHT".to_string(),
            selected_text: text.to_string(),
            note_text: String::new(),
            created_at: 100,
            updated_at,
            is_deleted: false,
            deleted_at: None,
            sync_version: 1,
        }
    }

    fn bookmark(
        bookmark_id: &str,
        book_id: u64,
        updated_at: u64,
        is_deleted: bool,
    ) -> BookmarkRecord {
        BookmarkRecord {
            bookmark_id: bookmark_id.to_string(),
            book_id,
            chapter_index: 1,
            char_offset: 512,
            excerpt: "旧书签".to_string(),
            created_at: 50,
            updated_at,
            is_deleted,
            deleted_at: if is_deleted { Some(updated_at) } else { None },
            sync_version: 1,
        }
    }

    #[test]
    fn composite_offline_conflict_loses_no_annotations_or_tombstones() {
        // Shared book modified on both sides while offline.
        let mut local_book = book(7, "三体", "hash-santi", "phone");
        local_book.progress = 42.0;
        local_book.chapter_index = 3;
        local_book.char_offset = 1200;
        local_book.status = "READING".to_string();
        local_book.updated_at = 1000;
        // Phone was read most recently (2500 > tablet's 1500), even though its
        // progress percentage is lower.
        local_book.last_read_time = 2500;

        let mut remote_book = book(7, "三体", "hash-santi", "phone");
        remote_book.progress = 68.5;
        remote_book.chapter_index = 5;
        remote_book.char_offset = 2400;
        remote_book.status = "READING".to_string();
        remote_book.updated_at = 2000;
        remote_book.last_read_time = 1500;
        remote_book.is_pinned = true;

        let local = LibraryData {
            device_id: "phone".to_string(),
            books: vec![local_book],
            notes: vec![
                // shared highlight, older version on both sides
                note("uuid-shared", 7, "旧划线", 500),
                // new highlight created offline on the phone
                note("uuid-local-new", 7, "手机端新划线", 1100),
                // note deleted on phone later than remote edit (tombstone wins)
                NoteRecord {
                    is_deleted: true,
                    deleted_at: Some(1800),
                    updated_at: 1800,
                    ..note("uuid-deleted-local", 7, "被删除的旧笔记", 700)
                },
            ],
            bookmarks: vec![
                bookmark("uuid-old-bm", 7, 600, false),
                bookmark("uuid-local-bm", 7, 900, false),
            ],
        };

        let remote = LibraryData {
            device_id: "tablet".to_string(),
            books: vec![remote_book],
            notes: vec![
                note("uuid-shared", 7, "旧划线", 500),
                // new highlight created offline on the tablet
                note("uuid-remote-new", 7, "平板端新划线", 2100),
                // remote edited the deleted note earlier than the phone deletion
                note("uuid-deleted-local", 7, "平板端旧修改", 900),
            ],
            bookmarks: vec![
                // old bookmark soft-deleted on the tablet while offline
                bookmark("uuid-old-bm", 7, 1500, true),
            ],
        };

        // ---- MaxProgress keeps furthest progress and every annotation. ----
        let max_result = merge_libraries(&local, &remote, ProgressPolicy::MaxProgress);
        assert!(max_result.conflicts.is_empty());
        let merged_book = max_result
            .merged
            .books
            .iter()
            .find(|book| book.content_hash == "hash-santi")
            .expect("merged book");
        assert_eq!(merged_book.progress, 68.5);
        assert_eq!(merged_book.chapter_index, 5);
        assert_eq!(merged_book.char_offset, 2400);
        assert!(merged_book.is_pinned, "pinning is sticky across devices");

        let note_ids: Vec<&str> = max_result
            .merged
            .notes
            .iter()
            .map(|note| note.note_id.as_str())
            .collect();
        assert_eq!(
            note_ids,
            vec![
                "uuid-deleted-local",
                "uuid-local-new",
                "uuid-remote-new",
                "uuid-shared"
            ]
        );
        // Both newly added offline highlights survive.
        assert!(note_ids.contains(&"uuid-local-new"));
        assert!(note_ids.contains(&"uuid-remote-new"));
        // Phone's newer tombstone is respected; no physical deletion happened.
        let deleted_note = max_result
            .merged
            .notes
            .iter()
            .find(|note| note.note_id == "uuid-deleted-local")
            .expect("tombstone retained");
        assert!(deleted_note.is_deleted);
        assert_eq!(deleted_note.deleted_at, Some(1800));
        assert_eq!(max_result.stats.notes_total, 4);
        assert_eq!(max_result.stats.notes_tombstones, 1);

        // Old bookmark deleted offline stays as tombstone; new local bookmark remains.
        let old_bm = max_result
            .merged
            .bookmarks
            .iter()
            .find(|bm| bm.bookmark_id == "uuid-old-bm")
            .expect("tombstone bookmark retained");
        assert!(old_bm.is_deleted);
        assert_eq!(old_bm.deleted_at, Some(1500));
        let new_bm = max_result
            .merged
            .bookmarks
            .iter()
            .find(|bm| bm.bookmark_id == "uuid-local-bm")
            .expect("local bookmark retained");
        assert!(!new_bm.is_deleted);
        assert_eq!(max_result.stats.bookmarks_total, 2);
        assert_eq!(max_result.stats.bookmarks_tombstones, 1);

        // Idempotent and deterministic: merging again changes nothing.
        let again = merge_libraries(&local, &remote, ProgressPolicy::MaxProgress);
        assert_eq!(again, max_result);

        // ---- LatestReadTime picks the side read more recently (phone). ----
        let latest = merge_libraries(&local, &remote, ProgressPolicy::LatestReadTime);
        let latest_book = latest
            .merged
            .books
            .iter()
            .find(|book| book.content_hash == "hash-santi")
            .expect("merged book");
        assert_eq!(latest_book.progress, 42.0);
        assert_eq!(latest_book.chapter_index, 3);
        assert_eq!(latest_book.char_offset, 1200);
        // Annotations still merge identically regardless of progress policy.
        assert_eq!(latest.merged.notes, max_result.merged.notes);
        assert_eq!(latest.merged.bookmarks, max_result.merged.bookmarks);

        // ---- AskUser emits a SyncConflictDto-compatible conflict. ----
        let ask = merge_libraries(&local, &remote, ProgressPolicy::AskUser);
        assert_eq!(ask.conflicts.len(), 1);
        let conflict = &ask.conflicts[0];
        assert_eq!(conflict.book_id, 7);
        assert_eq!(conflict.book_title, "三体");
        assert_eq!(conflict.field_name, "progress");
        assert!(conflict.local_value.contains("42.00"));
        assert!(conflict.remote_value.contains("68.50"));
        assert_eq!(conflict.local_device, "phone");
        assert_eq!(conflict.remote_device, "tablet");
        assert_eq!(conflict.local_updated_at, 1000);
        assert_eq!(conflict.remote_updated_at, 2000);
        // Provisional merged value keeps furthest progress; annotations intact.
        let ask_book = ask
            .merged
            .books
            .iter()
            .find(|book| book.content_hash == "hash-santi")
            .expect("merged book");
        assert_eq!(ask_book.progress, 68.5);
        assert_eq!(ask.merged.notes.len(), 4);
        assert_eq!(ask.merged.bookmarks.len(), 2);
        assert_eq!(ask.stats.conflicts, 1);
    }

    #[test]
    fn same_title_different_content_hash_keeps_both_copies_with_source_device() {
        let local = LibraryData {
            device_id: "phone".to_string(),
            books: vec![book(1, "深入理解计算机系统", "hash-cn", "phone")],
            notes: vec![note("note-local", 1, "中文版划线", 300)],
            bookmarks: vec![],
        };
        let mut remote_book = book(2, "深入理解计算机系统", "hash-en", "tablet");
        remote_book.author = "Randal E. Bryant".to_string();
        let remote = LibraryData {
            device_id: "tablet".to_string(),
            books: vec![remote_book],
            notes: vec![note("note-remote", 2, "英文版划线", 400)],
            bookmarks: vec![],
        };

        let result = merge_libraries(&local, &remote, ProgressPolicy::MaxProgress);
        assert_eq!(result.merged.books.len(), 2);
        assert_eq!(result.stats.duplicates_renamed, 1);
        let hashes: HashSet<&str> = result
            .merged
            .books
            .iter()
            .map(|book| book.content_hash.as_str())
            .collect();
        assert!(hashes.contains("hash-cn"));
        assert!(hashes.contains("hash-en"));
        let local_copy = result
            .merged
            .books
            .iter()
            .find(|book| book.content_hash == "hash-cn")
            .expect("local copy");
        assert_eq!(local_copy.title, "深入理解计算机系统");
        let renamed_copy = result
            .merged
            .books
            .iter()
            .find(|book| book.content_hash == "hash-en")
            .expect("remote copy");
        assert_ne!(renamed_copy.title, "深入理解计算机系统");
        assert!(renamed_copy.title.contains("tablet"));
        assert_eq!(renamed_copy.book_id, 2);
        // Both annotation sets are preserved and still reference their own copy.
        assert!(result
            .merged
            .notes
            .iter()
            .any(|note| note.note_id == "note-local" && note.book_id == 1));
        assert!(result
            .merged
            .notes
            .iter()
            .any(|note| note.note_id == "note-remote" && note.book_id == 2));
    }

    #[test]
    fn same_content_hash_remaps_remote_book_id_and_later_live_edit_beats_tombstone() {
        let local = LibraryData {
            device_id: "phone".to_string(),
            books: vec![book(10, "活着", "hash-huozhe", "phone")],
            notes: vec![],
            bookmarks: vec![bookmark("bm-shared", 10, 100, false)],
        };
        let remote = LibraryData {
            device_id: "tablet".to_string(),
            books: vec![book(99, "活着", "hash-huozhe", "phone")],
            notes: vec![note("note-remote", 99, "平板划线", 500)],
            // Tombstone older than the local live edit loses to the newer live row.
            bookmarks: vec![bookmark("bm-shared", 99, 50, true)],
        };

        let result = merge_libraries(&local, &remote, ProgressPolicy::MaxProgress);
        assert_eq!(result.merged.books.len(), 1);
        assert_eq!(result.merged.books[0].book_id, 10);
        // Remote note was remapped from book id 99 to canonical local id 10.
        let remapped_note = result
            .merged
            .notes
            .iter()
            .find(|note| note.note_id == "note-remote")
            .expect("remote note");
        assert_eq!(remapped_note.book_id, 10);
        // Newer live bookmark (100) beats older tombstone (50).
        let merged_bm = result
            .merged
            .bookmarks
            .iter()
            .find(|bm| bm.bookmark_id == "bm-shared")
            .expect("bookmark");
        assert!(!merged_bm.is_deleted);
        assert_eq!(merged_bm.book_id, 10);

        // Equal timestamps: tombstone wins deterministically.
        let live_tie = bookmark("bm-tie", 10, 200, false);
        let tomb_tie = bookmark("bm-tie", 10, 200, true);
        let merged_tie = pick_newer_bookmark(&live_tie, &tomb_tie);
        assert!(merged_tie.is_deleted);
        let merged_tie_reversed = pick_newer_bookmark(&tomb_tie, &live_tie);
        assert!(merged_tie_reversed.is_deleted);
    }
}
