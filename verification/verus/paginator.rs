//! T-FV-03: vplib-reader paginator page-interval and kinsoku termination proof model.
//!
//! Mirrors the pure index arithmetic of:
//! * `rust-core/crates/vplib-reader/src/cjk_rules.rs::adjust_break_index`
//!   (clamps the tentative break into `line_start + 1 ..= len`).
//! * `rust-core/crates/vplib-reader/src/layout.rs` pagination loop, where every
//!   page advances the cursor strictly (`start <= end <= total_chars`) and the
//!   loop measure `total - cursor` strictly decreases.
use vstd::prelude::*;

verus! {

/// Model of `adjust_break_index` end clamping. Even in a 1-character-wide line
/// the break index is at least `line_start + 1`, so pagination always advances.
pub open spec fn clamp_break_index_spec(line_start: nat, candidate: nat, len: nat) -> nat {
    let low = line_start + 1;
    let raised = if candidate < low { low } else { candidate };
    if raised > len { len } else { raised }
}

pub proof fn lemma_adjusted_break_advances(line_start: nat, candidate: nat, len: nat)
    requires
        line_start < len,
        candidate <= len,
    ensures
        line_start + 1 <= clamp_break_index_spec(line_start, candidate, len) <= len,
{
}

/// Executable model of the clamp used by `adjust_break_index`'s final
/// `index.clamp(line_start + 1, len)`.
pub fn clamp_break_index(line_start: u64, candidate: u64, len: u64) -> (index: u64)
    requires
        line_start < len,
    ensures
        line_start < index,
        index <= len,
{
    let low = line_start + 1;
    let mut index = if candidate < low { low } else { candidate };
    if index > len {
        index = len;
    }
    index
}

/// One pagination step: the next page start. It is strictly greater than the
/// current cursor (even for 1-char lines / kinsoku fallback) and at most `total`.
pub open spec fn step(cursor: nat, total: nat, max_chars: nat) -> nat {
    if cursor >= total {
        total
    } else {
        let low = cursor + 1;
        let tentative = if cursor + max_chars > total { total } else { cursor + max_chars };
        clamp_break_index_spec(cursor, tentative, total)
    }
}

/// Page interval `[cursor, end)` with `end = step(cursor)`. The interval is
/// non-empty, inside `0..=total`, and adjacent intervals abut exactly (no gap,
/// no overlap) because the next cursor equals the current end.
pub open spec fn interval_valid(cursor: nat, total: nat, max_chars: nat) -> bool {
    cursor < total && max_chars >= 1 ==> cursor < step(cursor, total, max_chars) <= total
}

/// Number of pages remaining from `cursor` to `total`.
pub open spec fn pages_remaining(cursor: nat, total: nat, max_chars: nat) -> nat
    decreases total - cursor,
{
    if cursor >= total {
        0
    } else {
        1 + pages_remaining(step(cursor, total, max_chars), total, max_chars)
    }
}

pub proof fn lemma_step_bounds(cursor: nat, total: nat, max_chars: nat)
    requires cursor < total, max_chars >= 1,
    ensures
        cursor < step(cursor, total, max_chars),
        step(cursor, total, max_chars) <= total,
{
    let low = cursor + 1;
    let tentative = if cursor + max_chars > total { total } else { cursor + max_chars };
    assert(tentative <= total);
    assert(tentative >= low);
}

/// The pagination loop always terminates: cursor strictly increases and the
/// remaining page count is bounded by the remaining character count, which is
/// exactly the `decreases total_chars - cursor` measure of the production loop.
pub proof fn lemma_pagination_terminates(cursor: nat, total: nat, max_chars: nat)
    requires cursor < total, max_chars >= 1,
    ensures
        1 <= pages_remaining(cursor, total, max_chars) <= total - cursor,
    decreases total - cursor,
{
    lemma_step_bounds(cursor, total, max_chars);
    let next = step(cursor, total, max_chars);
    if next < total {
        lemma_pagination_terminates(next, total, max_chars);
    }
}

/// Every page covers a non-empty contiguous slice and the union of all pages
/// reaches `total` with no gap (next page starts exactly at previous page end).
pub proof fn lemma_pages_cover_all(cursor: nat, total: nat, max_chars: nat)
    requires cursor < total, max_chars >= 1,
    ensures
        cursor < step(cursor, total, max_chars),
        step(cursor, total, max_chars) <= total,
        if step(cursor, total, max_chars) < total {
            pages_remaining(step(cursor, total, max_chars), total, max_chars) >= 1
        } else {
            true
        },
    decreases total - cursor,
{
    lemma_step_bounds(cursor, total, max_chars);
    let next = step(cursor, total, max_chars);
    if next < total {
        lemma_pages_cover_all(next, total, max_chars);
    }
}

} // verus!

fn main() {}
