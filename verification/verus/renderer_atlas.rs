//! T-FV-05 (part 1): vplib-renderer shelf-packing atlas bounds proof model.
//!
//! Mirrors `SpineAtlas::allocate_rect` in
//! `rust-core/crates/vplib-renderer/src/atlas.rs`:
//! * reuse a free segment `(seg_x, seg_w)` inside an existing row, then advance
//!   the segment cursor by `width`;
//! * otherwise append a new row at `next_y` and advance `next_y` by `height`.
//! New rectangles stay inside `0..size` and never overlap earlier rectangles.
use vstd::prelude::*;

verus! {

#[derive(PartialEq, Eq, Clone, Copy)]
pub struct Rect {
    pub x: u64,
    pub y: u64,
    pub w: u64,
    pub h: u64,
}

pub open spec fn in_bounds(r: Rect, size: nat) -> bool {
    r.x as int + r.w as int <= size && r.y as int + r.h as int <= size
}

pub open spec fn disjoint(a: Rect, b: Rect) -> bool {
    a.x as int + a.w as int <= b.x as int
        || b.x as int + b.w as int <= a.x as int
        || a.y as int + a.h as int <= b.y as int
        || b.y as int + b.h as int <= a.y as int
}

/// A rectangle carved from a free segment of an existing row. Requires the
/// allocation to fit inside the segment and the row to lie inside the atlas.
pub fn alloc_from_segment(
    seg_x: u64,
    seg_w: u64,
    row_y: u64,
    row_h: u64,
    width: u64,
    height: u64,
    size: u64,
) -> (rect: Rect)
    requires
        width <= seg_w,
        seg_x + seg_w <= size,
        row_y + row_h <= size,
        row_y + height <= size,
        height <= row_h,
    ensures
        rect.x == seg_x,
        rect.y == row_y,
        rect.w == width,
        rect.h == height,
        in_bounds(rect, size as nat),
        seg_x + width <= size,
{
    Rect { x: seg_x, y: row_y, w: width, h: height }
}

/// A rectangle carved as a brand new row at `next_y`. Every previously
/// allocated row ends at or before `next_y`, so the new row cannot overlap.
pub fn alloc_new_row(
    next_y: u64,
    width: u64,
    height: u64,
    size: u64,
) -> (rect: Rect)
    requires
        next_y + height <= size,
        width <= size,
        height >= 1,
    ensures
        rect.x == 0,
        rect.y == next_y,
        rect.w == width,
        rect.h == height,
        in_bounds(rect, size as nat),
{
    Rect { x: 0, y: next_y, w: width, h: height }
}

/// Row packing appends rows top to bottom; a new row starting at `next_y`
/// is disjoint from any earlier rectangle that ends at or above `next_y`.
pub proof fn lemma_new_row_disjoint(prev: Rect, new_row: Rect, next_y: nat)
    requires
        prev.y as int + prev.h as int <= next_y,
        new_row.y as int == next_y,
    ensures
        disjoint(prev, new_row),
{
}

/// Allocation within one row keeps a monotone cursor: a later rectangle starts
/// at or after the end of every earlier rectangle in the same row.
pub proof fn lemma_same_row_disjoint(prev: Rect, next: Rect)
    requires
        prev.x as int + prev.w as int <= next.x as int,
    ensures
        disjoint(prev, next),
{
}

} // verus!

fn main() {}
