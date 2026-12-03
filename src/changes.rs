//! What changed, for an editor to apply: one change set per transaction,
//! undo, redo or import, each a sequential delta (every change's position is
//! in the state after the changes before it), in the document's unit.

use std::sync::Arc;

use crate::doc::Doc;
use crate::id::{Id, IdRange};
use crate::value::Value;

/// Where a change set came from.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Origin {
    /// A local transaction.
    Local,
    /// An undo of this replica's.
    Undo,
    /// A redo of this replica's.
    Redo,
    /// An import.
    Remote,
}

/// What became visible.
#[derive(Clone, PartialEq, Debug)]
pub enum Content {
    /// Characters (their ids are consecutive from `elems.start`).
    Text {
        /// Their ids.
        elems: IdRange,
        /// The characters.
        text: String,
    },
    /// An embedded object.
    Embed {
        /// Its id.
        id: Id,
    },
}

/// One change.
#[derive(Clone, PartialEq, Debug)]
pub enum Change {
    /// Content became visible at `at` (an insertion, an undone deletion, a
    /// redone insertion). Its marks are read from the document.
    Insert {
        /// Where.
        at: usize,
        /// Its length in units.
        len: usize,
        /// What.
        content: Content,
    },
    /// `len` units at `at` became invisible.
    Delete {
        /// Where.
        at: usize,
        /// How many units.
        len: usize,
        /// Which elements.
        elems: IdRange,
    },
    /// The value of mark `key` became `value` (`Null`: no mark) over `len`
    /// visible units at `at`.
    Format {
        /// Where.
        at: usize,
        /// How many units.
        len: usize,
        /// Which elements.
        elems: IdRange,
        /// The mark.
        key: Arc<str>,
        /// Its value now.
        value: Value,
    },
    /// A field of an embedded object may have another value, or the same value by another
    /// write.
    Field {
        /// The object.
        embed: Id,
        /// The field.
        key: Arc<str>,
    },
    /// An entry of a named map may have another value, or the same value by another write
    /// (`Doc::map_source`).
    Map {
        /// The map.
        map: Arc<str>,
        /// The entry.
        key: Arc<str>,
    },
    /// The `len` visible units at `from` were taken out and put back at `to` (counted without
    /// them): a section shown at another place (a move, its undo or redo, an import of one, a
    /// section whose key changed with what it follows). The same elements, marks and fields.
    Move {
        /// Where they were.
        from: usize,
        /// How many units.
        len: usize,
        /// Where they are, in the text without them.
        to: usize,
        /// The head of the section they are (visible or not).
        head: Id,
    },
    /// Too much changed to keep (`Limits::max_change_bytes`), or many sections
    /// moved at once: anything may have another value, read the whole document
    /// again. It stands for every change not taken yet, and for every change
    /// taken with it, also those after it (in its set or in a later one: a move
    /// of many sections records the changes that follow it): apply none of them.
    Reset,
}

impl Change {
    /// About the bytes it holds.
    fn cost(&self) -> usize {
        64 + match self {
            Change::Insert {
                content: Content::Text { text, .. },
                ..
            } => text.len(),
            _ => 0,
        }
    }
}

/// The changes of one transaction, undo, redo or import, in order.
#[derive(Clone, PartialEq, Debug)]
pub struct ChangeSet {
    /// Where they came from.
    pub origin: Origin,
    /// The changes.
    pub changes: Vec<Change>,
}

impl Doc {
    /// What changed since the last call: one set per transaction, undo, redo
    /// or import, in order (none when `DocOptions::record_changes` is off).
    /// Changes are kept until taken, up to `Limits::max_change_bytes`: past that
    /// one set with one [`Change::Reset`] stands for all of them.
    pub fn take_changes(&mut self) -> Vec<ChangeSet> {
        self.end_changes();
        self.change_cost = 0;
        std::mem::take(&mut self.changes)
    }

    pub(crate) fn begin_changes(&mut self, origin: Origin) {
        self.end_changes();
        if self.opts.record_changes {
            self.current = Some(ChangeSet {
                origin,
                changes: Vec::new(),
            });
        }
    }

    pub(crate) fn end_changes(&mut self) {
        if let Some(c) = self.current.take()
            && !c.changes.is_empty()
        {
            if c.changes == [Change::Reset] {
                self.changes.clear();
            }
            self.changes.push(c);
        }
    }

    pub(crate) fn recording(&self) -> bool {
        self.recording && self.current.is_some()
    }

    pub(crate) fn push_change(&mut self, c: Change) {
        self.push_change_of(c, false);
    }

    /// `text`: a change of a mark over characters, which goes on in one change
    /// with the next characters' (never over an embed).
    pub(crate) fn push_change_of(&mut self, c: Change, text: bool) {
        if !self.recording {
            return;
        }
        let goes_on = std::mem::replace(&mut self.format_goes_on, text) && text;
        let Some(cur) = &mut self.current else {
            return;
        };
        if self.change_cost > self.opts.limits.max_change_bytes {
            // A Reset stands for it already.
            return;
        }
        if goes_on
            && let (
                Some(Change::Format {
                    at: a0,
                    len: l0,
                    elems: e0,
                    key: k0,
                    value: v0,
                }),
                Change::Format {
                    at,
                    len,
                    elems,
                    key,
                    value,
                },
            ) = (cur.changes.last_mut(), &c)
            && *at == *a0 + *l0
            && elems.start.peer == e0.start.peer
            && elems.start.counter == e0.end()
            && key == k0
            && value == v0
        {
            *l0 += len;
            e0.len += elems.len;
            return;
        }
        self.change_cost += c.cost();
        cur.changes.push(c);
        if self.change_cost > self.opts.limits.max_change_bytes {
            // (What was not taken before goes when the set ends: a transaction
            // that is abandoned leaves it.)
            cur.changes = vec![Change::Reset];
        }
    }
}
