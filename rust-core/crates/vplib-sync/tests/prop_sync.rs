//! T-FV-13: Proptest stateful model checks for the sync merge engine and
//! chunked transfer arithmetic (translated from verification/quint/sync_protocol.qnt).

use std::collections::BTreeMap;

use proptest::prelude::*;
use vplib_sync::file_transfer::FILE_CHUNK_SIZE;
use vplib_sync::merge_engine::{
    merge_libraries, BookRecord, BookmarkRecord, LibraryData, NoteRecord, ProgressPolicy,
};

fn configured() -> ProptestConfig {
    ProptestConfig {
        cases: 512,
        max_shrink_iters: 64,
        ..ProptestConfig::default()
    }
}

fn shared_book(progress: f64, chapter: u32, offset: u32, updated_at: u64, last_read: u64) -> BookRecord {
    BookRecord {
        book_id: 1,
        title: "三体".to_string(),
        author: "刘慈欣".to_string(),
        category_id: 3,
        progress,
        chapter_index: chapter,
        char_offset: offset,
        status: if progress >= 100.0 {
            "FINISHED".to_string()
        } else if progress > 0.0 {
            "READING".to_string()
        } else {
            "UNREAD".to_string()
        },
        content_hash: "hash-shared".to_string(),
        source_device: "phone".to_string(),
        is_pinned: false,
        updated_at,
        last_read_time: last_read,
        is_deleted: false,
        deleted_at: None,
        sync_version: 1,
        shelf_slot: None,
    }
}

#[derive(Debug, Clone)]
struct NoteSpec {
    updated_at: u64,
    sync_version: u64,
    is_deleted: bool,
    text: String,
}

fn make_notes(side: &str, specs: &BTreeMap<u8, NoteSpec>) -> Vec<NoteRecord> {
    specs
        .iter()
        .map(|(id, spec)| NoteRecord {
            note_id: format!("uuid-{id}"),
            book_id: 1,
            chapter_index: 1,
            start_char_offset: 10,
            end_char_offset: 20,
            style_type: "HIGHLIGHT".to_string(),
            selected_text: format!("{side}-{}", spec.text),
            note_text: String::new(),
            created_at: 100,
            updated_at: spec.updated_at,
            is_deleted: spec.is_deleted,
            deleted_at: if spec.is_deleted {
                Some(spec.updated_at)
            } else {
                None
            },
            sync_version: spec.sync_version,
        })
        .collect()
}

/// Mirrors `pick_newer_note`'s tie-break order: newer `updated_at`, higher
/// `sync_version`, tombstone over live, newer `deleted_at`, then text.
fn expected_winner(a: &NoteRecord, b: &NoteRecord) -> NoteRecord {
    let ordering = a
        .updated_at
        .cmp(&b.updated_at)
        .then_with(|| a.sync_version.cmp(&b.sync_version))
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
    if ordering.is_lt() {
        b.clone()
    } else {
        a.clone()
    }
}

fn note_spec() -> impl Strategy<Value = NoteSpec> {
    (0u64..4, 1u64..4, any::<bool>(), "[a-z]{1,4}")
        .prop_map(|(updated_at, sync_version, is_deleted, text)| NoteSpec {
            updated_at,
            sync_version,
            is_deleted,
            text,
        })
}

fn note_map() -> impl Strategy<Value = BTreeMap<u8, NoteSpec>> {
    prop::collection::btree_map(0u8..3, note_spec(), 0..3)
}

proptest! {
    #![proptest_config(configured())]

    /// LWW merge by UUID is order-independent, idempotent and keeps the
    /// newest/tombstone version for every shared UUID.
    #[test]
    fn note_merge_is_convergent_and_preserves_tombstones(
        local_notes in note_map(),
        remote_notes in note_map(),
        local_progress in 0.0f64..100.0,
        remote_progress in 0.0f64..100.0,
        local_updated in 0u64..4,
        remote_updated in 0u64..4,
    ) {
        let local = LibraryData {
            device_id: "phone".to_string(),
            books: vec![shared_book(local_progress, 1, 10, local_updated, 100)],
            notes: make_notes("local", &local_notes),
            bookmarks: Vec::<BookmarkRecord>::new(),
        };
        let remote = LibraryData {
            device_id: "tablet".to_string(),
            books: vec![shared_book(remote_progress, 2, 20, remote_updated, 200)],
            notes: make_notes("remote", &remote_notes),
            bookmarks: Vec::new(),
        };

        let ab = merge_libraries(&local, &remote, ProgressPolicy::MaxProgress);
        let ba = merge_libraries(&remote, &local, ProgressPolicy::MaxProgress);

        // 1. Union of UUIDs, no note lost or physically dropped.
        let mut expected_ids: Vec<String> = local_notes
            .keys()
            .chain(remote_notes.keys())
            .map(|id| format!("uuid-{id}"))
            .collect();
        expected_ids.sort();
        expected_ids.dedup();
        let ab_ids: Vec<String> = ab.merged.notes.iter().map(|n| n.note_id.clone()).collect();
        prop_assert_eq!(&ab_ids, &expected_ids);

        // 2. Each UUID holds exactly the newer/tombstone-wins record.
        for merged_note in &ab.merged.notes {
            let local_version = local.notes.iter().find(|n| n.note_id == merged_note.note_id);
            let remote_version = remote.notes.iter().find(|n| n.note_id == merged_note.note_id);
            let expected = match (local_version, remote_version) {
                (Some(l), Some(r)) => expected_winner(l, r),
                (Some(l), None) => l.clone(),
                (None, Some(r)) => r.clone(),
                (None, None) => unreachable!(),
            };
            prop_assert_eq!(merged_note, &expected);
        }

        // 3. Commutativity: merging A+B and B+A yields the same notes.
        prop_assert_eq!(&ab.merged.notes, &ba.merged.notes);

        // 4. Idempotency: re-merging the converged result changes nothing.
        let again = merge_libraries(&ab.merged, &ab.merged, ProgressPolicy::MaxProgress);
        prop_assert_eq!(&again.merged.notes, &ab.merged.notes);
        prop_assert_eq!(again.merged.books.len(), 1);
        prop_assert_eq!(
            again.merged.books[0].progress,
            ab.merged.books[0].progress
        );
        prop_assert_eq!(
            again.merged.books[0].chapter_index,
            ab.merged.books[0].chapter_index
        );

        // 5. Tombstone safety: a deleted version at least as new as the alive
        //    version (with equal sync_version) never resurrects.
        for (id, local_spec) in &local_notes {
            if local_spec.is_deleted {
                if let Some(remote_spec) = remote_notes.get(id) {
                    if !remote_spec.is_deleted
                        && local_spec.updated_at >= remote_spec.updated_at
                        && local_spec.sync_version == remote_spec.sync_version
                    {
                        let merged = ab
                            .merged
                            .notes
                            .iter()
                            .find(|n| n.note_id == format!("uuid-{id}"))
                            .unwrap();
                        prop_assert!(merged.is_deleted);
                    }
                }
            }
        }
    }
}

#[test]
fn chunk_arithmetic_is_contiguous_and_covers_file() {
    for total in [
        0u64,
        1,
        FILE_CHUNK_SIZE - 1,
        FILE_CHUNK_SIZE,
        FILE_CHUNK_SIZE + 1,
        3 * FILE_CHUNK_SIZE + 17,
        5 * FILE_CHUNK_SIZE,
    ] {
        let mut offset = 0u64;
        let mut count = 0u64;
        while offset < total {
            let len = (total - offset).min(FILE_CHUNK_SIZE);
            assert!(len >= 1 && len <= FILE_CHUNK_SIZE);
            // chunk_index * CHUNK_SIZE must equal offset without overflow.
            let index = offset / FILE_CHUNK_SIZE;
            assert_eq!(index.checked_mul(FILE_CHUNK_SIZE), Some(offset));
            offset += len;
            count += 1;
        }
        assert_eq!(offset, total);
        if total > 0 {
            assert_eq!(count, total.div_ceil(FILE_CHUNK_SIZE));
        } else {
            assert_eq!(count, 0);
        }
    }
}
