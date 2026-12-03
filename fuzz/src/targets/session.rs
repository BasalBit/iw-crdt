//! Whole sessions of three replicas, read from the fuzzer's bytes: every operation of the
//! public API (text, embeds, heads, writing after any element, copies, deletions, marks, fields,
//! maps, moves of sections, transactions committed and aborted, undo, redo, groups), delivery
//! late, repeated, partial, in batches and out of order, reloads in another unit, cursors. After
//! every step the replica is whole and its change sets give its text; at full delivery all
//! three show the same and load back from their snapshots.

use crate::check;
use crate::plan::{Plan, Run};

/// The input as libFuzzer's typed targets read it (`arbitrary_take_rest` of a plan and the
/// bytes after it), so that a corpus keeps its meaning.
pub fn run(data: &[u8]) {
    let u = arbitrary::Unstructured::new(data);
    let Ok((plan, _)) = <(Plan, &[u8]) as arbitrary::Arbitrary>::arbitrary_take_rest(u) else {
        return;
    };
    check::run("session", &plan, data, |plan| {
        Run::plan(plan, true);
    });
}
