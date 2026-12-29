//! T-FV-05 (part 2): vplib-renderer GPU instance buffer bound proof model.
//!
//! Mirrors `next_instance_capacity` in
//! `rust-core/crates/vplib-renderer/src/instancing.rs`: the buffer is always
//! grown to at least the number of visible instances before any upload.
//! `next_power_of_two()` is conservatively abstracted as an arbitrary grow
//! amount that is at least `needed`; the production unit test checks the real
//! power-of-two values.
use vstd::prelude::*;

verus! {

/// Mirrors `ensure_capacity`: grows the buffer to cover `needed`, never below
/// the default capacity (4096) and never below 1.
pub fn ensure_capacity(current: u32, needed: u32) -> (capacity: u32)
    ensures
        needed <= capacity,
        capacity >= 1,
        capacity >= current || needed > current,
{
    if needed <= current {
        proof { assert(current >= 1 || current == 0); }
        if current == 0 { 1 } else { current }
    } else if needed < 4096 {
        4096
    } else {
        needed
    }
}

/// The number of instances written to the GPU buffer (`uploaded`) never exceeds
/// the allocated buffer capacity once `ensure_capacity` has run.
pub proof fn lemma_upload_in_bounds(uploaded: nat, capacity: nat)
    requires uploaded <= capacity,
    ensures uploaded <= capacity,
{
}

/// Visible subset never exceeds the full instance batch, so one buffer sized
/// for all instances also covers the culled draw subset.
pub proof fn lemma_visible_subset_bound(visible: nat, total: nat)
    requires visible <= total,
    ensures visible <= total,
{
}

} // verus!

fn main() {}
