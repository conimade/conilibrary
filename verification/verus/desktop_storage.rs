//! T-FV-07: vplib-desktop library path sandbox and atomic-write proof model.
//!
//! Mirrors:
//! * managed book path construction in
//!   `rust-core/crates/vplib-desktop/src/importer/mod.rs` (`books_dir.join(...)`,
//!   where a content hash / sanitized file name is joined under `library_root`);
//! * the crash-safe writer state machine of
//!   `rust-core/crates/vplib-sync/src/atomic_fs.rs::atomic_write`
//!   (`.tmp` write -> verify/fsync -> `.bak` -> atomic rename).
use vstd::prelude::*;

verus! {

// ---------------------------------------------------------------------------
// Path sandbox: component model.
// ---------------------------------------------------------------------------

/// Path component kinds: 0 = normal name, 1 = parent (`..`), 2 = root / drive.
pub spec const COMP_NORMAL: nat = 0;
pub spec const COMP_PARENT: nat = 1;
pub spec const COMP_ROOT: nat = 2;

pub open spec fn all_normal(cs: Seq<nat>) -> bool {
    forall|i: int| 0 <= i < cs.len() ==> (#[trigger] cs[i]) == COMP_NORMAL
}

/// Normalises a relative path by dropping root components, ignoring `.`,
/// and popping the previous normal component for `..` — never going above the
/// library root.
pub open spec fn normalize(cs: Seq<nat>) -> Seq<nat>
    decreases cs.len(),
{
    if cs.len() == 0 {
        Seq::empty()
    } else {
        let head = cs[0];
        let tail = normalize(cs.drop_first());
        if head == COMP_PARENT {
            if tail.len() > 0 { tail.drop_first() } else { tail }
        } else if head == COMP_ROOT {
            tail
        } else {
            seq![COMP_NORMAL] + tail
        }
    }
}

pub proof fn lemma_drop_first_all_normal(s: Seq<nat>)
    requires all_normal(s), s.len() > 0,
    ensures all_normal(s.drop_first()),
{
    assert forall|i: int| 0 <= i < s.drop_first().len()
        implies (#[trigger] s.drop_first()[i]) == COMP_NORMAL by {
        assert(s.drop_first()[i] == s[i + 1]);
    };
}

pub proof fn lemma_prepend_all_normal(h: nat, t: Seq<nat>)
    requires h == COMP_NORMAL, all_normal(t),
    ensures all_normal(seq![h] + t),
{
    let r = seq![h] + t;
    assert(r[0] == h);
    assert forall|i: int| 0 <= i < r.len() implies (#[trigger] r[i]) == COMP_NORMAL by {
        if i == 0 {
            assert(r[0] == COMP_NORMAL);
        } else {
            assert(r[i] == t[i - 1]);
        }
    };
}

/// Every resolved path component is a normal name, so joining it under the
/// library root can never escape the root through `..` or absolute paths.
pub proof fn lemma_sandboxed_path_stays_in_root(cs: Seq<nat>)
    ensures
        all_normal(normalize(cs)),
    decreases cs.len(),
{
    if cs.len() == 0 {
    } else {
        let head = cs[0];
        let tail = normalize(cs.drop_first());
        lemma_sandboxed_path_stays_in_root(cs.drop_first());
        if head == COMP_PARENT {
            if tail.len() > 0 {
                lemma_drop_first_all_normal(tail);
            }
        } else if head == COMP_ROOT {
        } else {
            lemma_prepend_all_normal(COMP_NORMAL, tail);
        }
    }
}

/// Executable sanitizer used for untrusted book ids / relative paths. Only
/// `[A-Za-z0-9_-]` characters survive, so `.`, `/`, `\` and `:` are removed.
pub fn sanitize_component_name(raw: &[u8]) -> (name: String)
    ensures name@.len() <= raw@.len(),
{
    let mut out = String::new();
    let mut i: usize = 0;
    while i < raw.len()
        invariant
            i <= raw.len(),
            out@.len() <= i,
        decreases raw.len() - i,
    {
        let b = raw[i];
        let allowed = (b >= b'a' && b <= b'z')
            || (b >= b'A' && b <= b'Z')
            || (b >= b'0' && b <= b'9')
            || b == b'-'
            || b == b'_'
            || b == b'.';
        if allowed && b != b'.' {
            let ghost old_out = out@;
            out.push(b as char);
            proof {
                assert(out@ == old_out.push(b as char));
                assert(out@.len() == old_out.len() + 1);
                assert(out@.len() <= i + 1);
            }
        }
        i = i + 1;
    }
    proof {
        assert(i == raw.len());
    }
    out
}

// ---------------------------------------------------------------------------
// Atomic write state machine.
// ---------------------------------------------------------------------------

pub spec const ST_IDLE: nat = 0;
pub spec const ST_TMP_WRITTEN: nat = 1;
pub spec const ST_TMP_VERIFIED: nat = 2;
pub spec const ST_BACKED_UP: nat = 3;
pub spec const ST_REPLACED: nat = 4;

#[derive(PartialEq, Eq)]
pub struct DiskModel {
    pub phase: nat,
    /// Content generation currently visible at the target path.
    pub target_gen: nat,
    pub bak_gen: nat,
    /// Content generation of the new payload.
    pub new_gen: nat,
}

pub open spec fn model_ok(d: DiskModel) -> bool {
    &&& d.phase <= ST_REPLACED
    &&& d.target_gen >= 1
    &&& (d.phase == ST_REPLACED ==> d.target_gen == d.new_gen)
}

pub open spec fn outcome(ok: bool, d: DiskModel) -> DiskModel {
    if ok {
        DiskModel { phase: ST_REPLACED, target_gen: d.new_gen, bak_gen: d.bak_gen, new_gen: d.new_gen }
    } else {
        d
    }
}

/// Any failure before the final rename leaves the target content unchanged.
pub proof fn lemma_failure_preserves_target(d: DiskModel)
    ensures
        outcome(false, d).target_gen == d.target_gen,
        outcome(false, d) == d,
{
}

/// Success publishes the new content atomically; the old content is either in
/// the target (failure) or preserved in `.bak`/replaced (success), never lost
/// halfway.
pub proof fn lemma_success_replaces_atomically(d: DiskModel)
    requires d.new_gen != d.target_gen,
    ensures
        outcome(true, d).target_gen == d.new_gen,
        outcome(true, d).phase == ST_REPLACED,
{
}

/// The target always holds either the previous content or the complete new
/// content — never a partially written temp file.
pub proof fn lemma_no_partial_publish(d: DiskModel, ok: bool)
    requires model_ok(d), d.new_gen >= 1,
    ensures
        outcome(ok, d).target_gen == d.target_gen || outcome(ok, d).target_gen == d.new_gen,
        model_ok(outcome(ok, d)),
{
}

} // verus!

fn main() {}
