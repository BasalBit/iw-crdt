//! Format 4's links (R12-C, "Settled for the build") and yielding field writes (H9 (g)): the
//! named cases, the accepted ones held as they end, the refusals, version 3 input, and the
//! hostile shapes (ignored, with the long tests).
// (The design's probes, kept as they were reviewed.)
#![allow(
    clippy::too_many_arguments,
    clippy::type_complexity,
    clippy::cloned_ref_to_slice_refs,
    clippy::collapsible_if,
    clippy::doc_lazy_continuation,
    clippy::field_reassign_with_default,
    clippy::if_same_then_else,
    clippy::manual_range_patterns,
    clippy::needless_range_loop,
    clippy::useless_concat,
    clippy::useless_vec
)]

#[path = "format4/accepted.rs"]
mod accepted;
#[path = "format4/book.rs"]
mod book;
#[path = "format4/cases1.rs"]
mod cases1;
#[path = "format4/cases3.rs"]
mod cases3;
#[path = "format4/cases_c.rs"]
mod cases_c;
#[path = "format4/format.rs"]
mod format;
#[path = "format4/hostile10.rs"]
mod hostile10;
#[path = "format4/judge.rs"]
mod judge;
#[path = "format4/placement.rs"]
mod placement;
#[path = "format4/tags.rs"]
mod tags;
#[path = "format4/walk.rs"]
mod walk;
