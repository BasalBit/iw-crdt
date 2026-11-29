//! Errors and limits.

use std::fmt;

use crate::id::{DocId, Id};

/// Bytes that cannot be read: where and what. Nothing was changed.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct DecodeError {
    /// The byte offset in the input.
    pub offset: usize,
    /// What was wrong.
    pub what: &'static str,
}

impl fmt::Display for DecodeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} at byte {}", self.what, self.offset)
    }
}

/// Which limit an input or a value would pass.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum LimitKind {
    /// One update or snapshot is larger than `Limits::max_input_bytes`.
    InputBytes,
    /// Operations waiting for their causes would pass `max_pending_ops`.
    PendingOps,
    /// What they hold would pass `max_pending_bytes`.
    PendingBytes,
    /// A text or a string or bytes value is larger than `max_string_bytes`.
    StringBytes,
    /// A key or a map name is larger than `max_key_bytes`.
    KeyBytes,
    /// An embedded object would get more than `max_fields` fields, or content
    /// more than `max_fields` marks.
    Fields,
    /// An operation's Lamport time is more than `max_lamport_ahead` past
    /// everything this replica holds.
    Lamport,
    /// A peer's counter would pass 2^53.
    Counter,
    /// A move would give a section a key of more components than the format allows (64: a
    /// constant of format 3, the same for every replica, not a setting).
    KeyDepth,
}

/// What an input may hold and what may wait. The defaults suit a document
/// the size of a long book and a server that relays it. An edit is refused by
/// the same limits the decoder has, so what a replica took it can load again
/// (with the limits it had; give every replica of a document the same).
#[derive(Clone, Debug)]
pub struct Limits {
    /// One update given to [`import`](crate::Doc::import) (256 MiB). A snapshot
    /// given to [`from_snapshot`](crate::Doc::from_snapshot) is the caller's
    /// own choice: check its length first where that matters.
    pub max_input_bytes: usize,
    /// Operations waiting for their causes (100,000).
    pub max_pending_ops: usize,
    /// About the bytes they hold in memory (64 MiB).
    pub max_pending_bytes: usize,
    /// One text insertion, one string or bytes value (16 MiB).
    pub max_string_bytes: usize,
    /// A mark key, a field key, a map name or key (1 KiB).
    pub max_key_bytes: usize,
    /// Fields given to one new embedded object, and marks given to inserted
    /// content (1,024).
    pub max_fields: usize,
    /// What [`take_changes`](crate::Doc::take_changes) may hold until it is
    /// called, about (32 MiB): past it the changes not taken become one
    /// [`Change::Reset`](crate::Change::Reset).
    pub max_change_bytes: usize,
    /// How far past the largest Lamport time this replica holds an imported
    /// operation's may be, the operations of its update counted (no limit). An
    /// update with one farther ahead is refused whole. For a server: a writer
    /// that pushes the clock to its end (2^53 - 1) makes every later write of
    /// other peers tie there, where peer ids decide. Not for a client, which
    /// must take what the server took.
    pub max_lamport_ahead: u64,
}

impl Default for Limits {
    fn default() -> Limits {
        Limits {
            max_input_bytes: 256 << 20,
            max_pending_ops: 100_000,
            max_pending_bytes: 64 << 20,
            max_string_bytes: 16 << 20,
            max_key_bytes: 1024,
            max_fields: 1024,
            max_change_bytes: 32 << 20,
            max_lamport_ahead: u64::MAX,
        }
    }
}

/// An error of this crate. Every method that returns one changed nothing.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Error {
    /// A position past the end (`len` is the length in the unit used).
    OutOfRange {
        /// The position.
        pos: usize,
        /// The length.
        len: usize,
    },
    /// A UTF-8 or UTF-16 position inside a character.
    NotABoundary {
        /// The position.
        pos: usize,
    },
    /// The element is not an embedded object.
    NotAnEmbed(Id),
    /// The element is not the head of a section, or a move names it twice, or moves a section
    /// before itself.
    NotAHead(Id),
    /// The element is not in this document (yet).
    UnknownElement(Id),
    /// Bytes that cannot be read.
    Decode(DecodeError),
    /// An update or snapshot of a newer format version.
    UnsupportedFormat {
        /// Its version.
        version: u64,
    },
    /// An update or snapshot of another document.
    WrongDocument {
        /// This document's id.
        expected: DocId,
        /// The input's.
        found: DocId,
    },
    /// With `ImportPolicy::RejectIfPending`: an operation of the input would
    /// have to wait for this id.
    WouldWait {
        /// The first id it lacks.
        missing: Id,
    },
    /// An operation that is not the one of its id this replica has: two writers
    /// used one peer id, or one went on from a state older than what it had sent.
    /// The document forked; the update was refused whole.
    Conflict(Id),
    /// An input, the operations waiting, or a value would pass a limit.
    Limit(LimitKind),
    /// A snapshot whose checksum does not match (a damaged file).
    Damaged,
    /// A peer id of 2^53 or more.
    InvalidPeer(u64),
    /// An insertion of copies names another number of elements than it inserts.
    CopiesDiffer {
        /// The elements inserted.
        inserted: u64,
        /// The elements named as what they copy.
        named: u64,
    },
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::OutOfRange { pos, len } => {
                write!(f, "position {pos} out of range (length {len})")
            }
            Error::NotABoundary { pos } => write!(f, "position {pos} is inside a character"),
            Error::NotAnEmbed(id) => write!(f, "element {id} is not an embedded object"),
            Error::NotAHead(id) => write!(
                f,
                "element {id} is not the head of a section that can be moved there"
            ),
            Error::UnknownElement(id) => write!(f, "element {id} is not in the document"),
            Error::Decode(e) => write!(f, "cannot read the input: {e}"),
            Error::UnsupportedFormat { version } => {
                write!(f, "format version {version} is newer than this crate reads")
            }
            Error::WrongDocument { expected, found } => write!(
                f,
                "an update of document {:x}, not of {:x}",
                found.get(),
                expected.get()
            ),
            Error::WouldWait { missing } => {
                write!(
                    f,
                    "the update would wait for {missing}, which has not arrived"
                )
            }
            Error::Conflict(id) => write!(
                f,
                "another operation {id} is known (two writers with one peer id)"
            ),
            Error::Limit(k) => write!(f, "a limit would be passed: {k:?}"),
            Error::Damaged => f.write_str("the snapshot is damaged (its checksum does not match)"),
            Error::InvalidPeer(p) => write!(f, "peer id {p} is not below 2^53"),
            Error::CopiesDiffer { inserted, named } => write!(
                f,
                "{inserted} elements inserted as copies of {named} elements"
            ),
        }
    }
}

impl std::error::Error for Error {}

impl From<DecodeError> for Error {
    fn from(e: DecodeError) -> Error {
        Error::Decode(e)
    }
}
