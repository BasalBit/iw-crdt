//! A collaborative rich-text CRDT.
//!
//! A document is **one sequence** of characters and embedded objects. Text
//! carries **marks** (bold, a link, a comment: any key with a value), each key
//! with an expand rule chosen by the user (Peritext's before, after, both or
//! none), so that what a mark does at its edges under concurrent typing is
//! decided by the rule and by what each writer saw, never by which peer has
//! the larger id. An embedded object (a paragraph marker, an image, a mention)
//! is one unit of the sequence with a map of fields, each a last-writer-wins
//! register; the document also has named maps of last-writer-wins registers.
//! Each peer can undo and redo its own changes while others type in the same
//! paragraph. Replicas meet by version vectors and binary updates, delivered in
//! any order, more than once, or as a batch; snapshots store the whole state;
//! cursors are positions that survive other people's edits; and a document
//! says what changed in a form an editor can apply.
//!
//! The design (the API, the algorithms, the binary format, the guarantees and
//! the limits) is `DESIGN.md` beside this crate; the format is `FORMAT.md`;
//! what it promises and what it does not is in the README.
//!
//! Positions are counted in one unit chosen per document ([`Unit`]): UTF-8
//! bytes, UTF-16 code units or Unicode scalar values, an embedded object being
//! one unit in each.
//!
//! ```
//! use iw_crdt::{Doc, DocId, DocOptions, InsertMarks, PeerId, Value};
//!
//! let id = DocId::random();
//! let mut a = Doc::new(PeerId::new(1).unwrap(), id, DocOptions::default());
//! {
//!     let mut t = a.transact();
//!     t.insert(0, "Hello", InsertMarks::Exact(&[("bold", Value::Bool(true))])).unwrap();
//! }
//! let mut b = Doc::from_snapshot(PeerId::new(2).unwrap(), DocOptions::default(), &a.snapshot()).unwrap();
//! b.transact().insert(5, ", world", InsertMarks::Inherit).unwrap();
//! let update = b.export_since(&a.version());
//! a.import(&update).unwrap();
//! assert_eq!(a.text(), "Hello, world");
//! assert_eq!(b.text(), a.text());
//! ```

// (The library forbids unsafe code; its unit tests deny it, but for the counting allocator of
// the memory probe, `mem_probe`.)
#![cfg_attr(not(test), forbid(unsafe_code))]
#![cfg_attr(test, deny(unsafe_code))]
#![warn(missing_docs)]

mod changes;
mod codec;
mod copies;
mod cursor;
mod deps;
mod doc;
mod error;
mod id;
mod integrate;
mod labels;
#[cfg(test)]
#[allow(unsafe_code)]
mod mem_probe;
mod op;
mod oplog;
mod pending;
mod registers;
mod rope;
mod sections;
mod sets;
mod sync;
mod txn;
mod undo;
mod value;

/// The README's example, run as a test.
#[cfg(doctest)]
#[doc = include_str!("../README.md")]
struct ReadmeDoctests;

pub use changes::{Change, ChangeSet, Content, Origin};
pub use cursor::{Assoc, Cursor};
pub use doc::{Choice, Chunk, Chunks, Doc, DocOptions, MarkSetId, Marks, Placement, Stats};
pub use error::{DecodeError, Error, LimitKind, Limits};
pub use id::{DocId, Id, IdRange, PeerId, VersionVector};
pub use integrate::InsertMarks;
pub use sections::Destination;
pub use sync::{BytesJob, ImportPolicy, Imported, PendingInfo, UpdateInfo, update_info};
pub use txn::{Commit, Transaction};
pub use undo::{RedoDeletion, UndoLimits};
pub use value::{Expand, MarkRules, Reach, Unit, Value};
