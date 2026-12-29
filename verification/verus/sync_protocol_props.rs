//! T-FV-06: vplib-sync chunk arithmetic and LWW/tombstone merge proof model.
//!
//! Mirrors:
//! * chunk offset / length arithmetic in
//!   `rust-core/crates/vplib-sync/src/file_transfer.rs` (`FILE_CHUNK_SIZE`,
//!   `index * FILE_CHUNK_SIZE`, last chunk `min(total - offset, CHUNK_SIZE)`);
//! * the UUID-keyed newer-wins pick (`pick_newer_note` / `pick_newer_bookmark`
//!   in `rust-core/crates/vplib-sync/src/merge_engine.rs`), where the tie-break
//!   chain is a total order and tombstones win exact ties.
use vstd::prelude::*;

verus! {

pub const CHUNK_SIZE: u64 = 2 * 1024 * 1024;

/// Chunk offset = `index * CHUNK_SIZE`, no overflow when `index <= u64::MAX / CHUNK_SIZE`.
pub fn chunk_offset(index: u64) -> (offset: u64)
    requires index <= u64::MAX / CHUNK_SIZE,
    ensures offset == index * (CHUNK_SIZE as nat),
{
    proof {
        assert(CHUNK_SIZE > 0);
        assert(index as int * (CHUNK_SIZE as int) <= u64::MAX as int) by (nonlinear_arith)
            requires index <= u64::MAX / CHUNK_SIZE, CHUNK_SIZE > 0;
    }
    index * CHUNK_SIZE
}

/// Length of chunk `index` for a file of `total_size` bytes: the last chunk is
/// exactly the remainder, all earlier chunks are full.
pub fn chunk_len(index: u64, total_size: u64) -> (len: u64)
    requires
        index <= u64::MAX / CHUNK_SIZE,
        index * CHUNK_SIZE < total_size,
    ensures
        len >= 1,
        len <= CHUNK_SIZE,
        index * (CHUNK_SIZE as nat) + len <= total_size,
        len == CHUNK_SIZE || index * (CHUNK_SIZE as nat) + len == total_size,
{
    proof {
        assert(CHUNK_SIZE > 0);
        assert(index as int * (CHUNK_SIZE as int) <= u64::MAX as int) by (nonlinear_arith)
            requires index <= u64::MAX / CHUNK_SIZE, CHUNK_SIZE > 0;
    }
    let offset = index * CHUNK_SIZE;
    let remaining = total_size - offset;
    if remaining < CHUNK_SIZE {
        remaining
    } else {
        CHUNK_SIZE
    }
}

/// Number of chunks for a file of `total_size` bytes (ceil(total / CHUNK)),
/// mirroring the transfer loop that walks chunk indices `0..chunk_count`.
/// Verifies every chunk advances by `chunk_len` and the last chunk ends
/// exactly at `total_size`, so chunks partition the file with no gap/overlap.
pub fn chunk_count(total_size: u64) -> (count: u64)
    requires total_size > 0, total_size < u64::MAX,
    ensures
        count >= 1,
        count as int * (CHUNK_SIZE as int) >= total_size as int,
        (count as int - 1) * (CHUNK_SIZE as int) < total_size as int,
{
    let mut count: u64 = 0;
    let mut offset: u64 = 0;
    while offset < total_size
        invariant
            0 <= count,
            offset <= total_size,
            count <= total_size,
            offset == count * CHUNK_SIZE || offset == total_size,
            count == 0 ==> offset == 0,
            count >= 1 ==> (count as int - 1) * (CHUNK_SIZE as int) < total_size as int,
            count as int * (CHUNK_SIZE as int) >= offset as int,
        decreases total_size - offset,
    {
        let remaining = total_size - offset;
        let len = if remaining < CHUNK_SIZE { remaining } else { CHUNK_SIZE };
        let new_offset = offset + len;
        proof {
            assert(offset == count * (CHUNK_SIZE as int)) by (nonlinear_arith)
                requires
                    offset == total_size || offset == count * (CHUNK_SIZE as int),
                    offset < total_size;
            assert(count < total_size) by (nonlinear_arith)
                requires
                    offset == count * (CHUNK_SIZE as int),
                    offset < total_size,
                    CHUNK_SIZE >= 1;
            assert(count < u64::MAX);
        }
        let new_count = count + 1;
        proof {
            assert(new_count as int == count as int + 1);
            if remaining < CHUNK_SIZE {
                assert(new_offset == total_size);
            } else {
                assert(len == CHUNK_SIZE);
                assert(new_offset == offset + CHUNK_SIZE);
                assert(new_offset == new_count * (CHUNK_SIZE as int)
                    || offset == total_size) by (nonlinear_arith)
                    requires
                        new_offset == offset + CHUNK_SIZE,
                        new_count as int == count as int + 1,
                        offset == count * (CHUNK_SIZE as int);
            }
            if count == 0 {
                assert(offset == 0);
                assert((new_count as int - 1) * (CHUNK_SIZE as int) < total_size as int);
            }
            if offset == total_size {
                assert(false);
            } else {
                assert(count as int * (CHUNK_SIZE as int) == offset as int);
                assert((new_count as int - 1) * (CHUNK_SIZE as int) < total_size as int);
            }
            assert(len <= CHUNK_SIZE);
            assert(new_count as int * (CHUNK_SIZE as int)
                == count as int * (CHUNK_SIZE as int) + (CHUNK_SIZE as int))
                by (nonlinear_arith)
                requires new_count as int == count as int + 1;
            assert(new_count as int * (CHUNK_SIZE as int) >= new_offset as int);
            assert(new_count <= total_size);
        }
        count = new_count;
        offset = new_offset;
    }
    count
}

// ---------------------------------------------------------------------------
// LWW / tombstone merge algebra.
// ---------------------------------------------------------------------------

/// A note/bookmark record reduced to the fields that decide the LWW winner.
#[derive(PartialEq, Eq)]
pub struct Record {
    pub updated_at: nat,
    pub sync_version: nat,
    /// 1 = tombstone (deleted), 0 = alive. Tombstone wins exact ties.
    pub deleted: nat,
    pub book_id: nat,
    pub char_offset: nat,
}

/// Tie-break comparison: returns true when `a` loses to (is older than) `b`.
/// Mirrors `pick_newer_note`'s tie-break chain.
pub open spec fn loses(a: Record, b: Record) -> bool {
    if a.updated_at != b.updated_at {
        a.updated_at < b.updated_at
    } else if a.sync_version != b.sync_version {
        a.sync_version < b.sync_version
    } else if a.deleted != b.deleted {
        // Tombstone (deleted == 1) wins ties.
        a.deleted < b.deleted
    } else if a.book_id != b.book_id {
        a.book_id < b.book_id
    } else {
        a.char_offset < b.char_offset
    }
}

pub open spec fn pick(a: Record, b: Record) -> Record {
    if loses(b, a) { a } else { b }
}

/// `loses` is a strict total order on records (irreflexive, asymmetric,
/// transitive, total), because it is a lexicographic order over naturals.
pub proof fn lemma_loses_strict_total(a: Record, b: Record, c: Record)
    ensures
        !loses(a, a),
        loses(a, b) ==> !loses(b, a),
        loses(a, b) && loses(b, c) ==> loses(a, c),
        a != b ==> (loses(a, b) || loses(b, a)),
{
}

/// Commutativity: `pick(a, b) == pick(b, a)`.
pub proof fn lemma_merge_commutative(a: Record, b: Record)
    ensures pick(a, b) == pick(b, a),
{
    lemma_loses_strict_total(a, b, a);
}

/// Idempotency: merging a record with itself keeps the record.
pub proof fn lemma_merge_idempotent(a: Record)
    ensures pick(a, a) == a,
{
    lemma_loses_strict_total(a, a, a);
}

/// Associativity: `pick(pick(a, b), c) == pick(a, pick(b, c))`, so out-of-order
/// and duplicated sync packets converge to the same record on both devices.
pub proof fn lemma_merge_associative(a: Record, b: Record, c: Record)
    ensures pick(pick(a, b), c) == pick(a, pick(b, c)),
{
    lemma_loses_strict_total(a, b, c);
    lemma_loses_strict_total(b, c, a);
    lemma_loses_strict_total(a, c, b);
}

/// Tombstone safety: when a deleted version is at least as new as an alive
/// version, the merge keeps the tombstone, so deleted notes never resurrect.
pub proof fn lemma_tombstone_not_resurrected(alive: Record, tomb: Record)
    requires
        alive.deleted == 0,
        tomb.deleted == 1,
        alive.updated_at <= tomb.updated_at,
        alive.sync_version == tomb.sync_version,
        alive.book_id == tomb.book_id,
        alive.char_offset == tomb.char_offset,
    ensures
        pick(alive, tomb).deleted == 1,
{
}

} // verus!

fn main() {}
