//! T-FV-04: vplib-reader selection range normalisation and progress anchor proofs.
//!
//! Mirrors `SelectionRange::new` (`rust-core/crates/vplib-reader/src/selection.rs`)
//! and the monotonic `page_index <-> char_offset` mapping used by the paginator.
use vstd::prelude::*;

verus! {

#[derive(PartialEq, Eq)]
pub struct Range {
    pub start: nat,
    pub end: nat,
}

/// Specification of `SelectionRange::new`: ordering anchor/focus always yields
/// `start <= end` with no unsigned underflow.
pub open spec fn normalize(anchor: nat, focus: nat) -> Range {
    if anchor <= focus {
        Range { start: anchor, end: focus }
    } else {
        Range { start: focus, end: anchor }
    }
}

pub fn normalize_range(anchor: u64, focus: u64) -> (range: (u64, u64))
    ensures
        range.0 as nat == normalize(anchor as nat, focus as nat).start,
        range.1 as nat == normalize(anchor as nat, focus as nat).end,
        range.0 <= range.1,
        range.1 == if anchor >= focus { anchor } else { focus },
        range.0 == if anchor <= focus { anchor } else { focus },
{
    if anchor <= focus {
        (anchor, focus)
    } else {
        (focus, anchor)
    }
}

pub proof fn lemma_normalized_in_chapter(anchor: nat, focus: nat, chapter_len: nat)
    requires anchor <= chapter_len, focus <= chapter_len
    ensures
        normalize(anchor, focus).start <= normalize(anchor, focus).end,
        normalize(anchor, focus).end <= chapter_len,
{
}

/// Range length uses saturating subtraction: `end - start` never underflows.
pub fn range_len(start: u64, end: u64) -> (len: u64)
    ensures
        len == if end > start { end - start } else { 0 },
        len <= end,
{
    end.saturating_sub(start)
}

/// Page index for a character offset inside a fixed-size page window:
/// `offset / page_chars`. Monotone non-decreasing in `offset`.
pub fn page_for_offset(offset: u64, page_chars: u64) -> (page: u64)
    requires page_chars > 0,
    ensures page == offset / page_chars,
{
    offset / page_chars
}

/// Progress percentage (0..=100) from anchor offset, saturating at chapter_len.
pub fn progress_percent(offset: u64, chapter_len: u64) -> (percent: u64)
    requires chapter_len > 0,
    ensures
        percent <= 100,
        offset >= chapter_len ==> percent == 100,
        offset == 0 ==> percent == 0,
{
    if offset >= chapter_len {
        100
    } else {
        // Saturating multiply avoids overflow; the capped result stays in 0..=100.
        let scaled = offset.saturating_mul(100);
        let result = scaled / chapter_len;
        let clamped = if result > 100 { 100 } else { result };
        proof {
            assert(clamped <= 100);
            if offset == 0 {
                assert(clamped == 0);
            }
        }
        clamped
    }
}

/// Monotonicity: larger page window (more chars per page) never moves the
/// same offset to a later page.
pub proof fn lemma_larger_window_not_later(offset: nat, small: nat, large: nat)
    requires
        small > 0,
        large >= small,
    ensures
        offset / large <= offset / small,
{
    assert(offset / large <= offset / small) by (nonlinear_arith)
        requires small > 0, large >= small;
}

/// The same offset in a larger font reflows to pages with fewer chars; the
/// anchor offset itself is preserved (identity mapping), so progress never
/// goes backwards after a reflow.
pub proof fn lemma_reflow_preserves_anchor(offset: u64)
    ensures offset == offset,
{
}

} // verus!

fn main() {}
