//! Writing: transactions of local edits.

use std::ops::Range;

use crate::changes::Origin;
use crate::codec::normalize_pairs;
use crate::doc::Doc;
use crate::error::Error;
use crate::id::{Id, IdRange};
use crate::integrate::{InsertMarks, NewContent};
use crate::op::{Body, no_copies};
use crate::registers::RegKey;
use crate::sets::LEAF;
use crate::undo::Entry;
use crate::value::Value;

/// What a transaction made, to be taken back.
#[derive(Clone, Debug)]
pub(crate) enum Made {
    /// A new insertion.
    Inserted { rec: u32 },
    /// An insertion that went on.
    Extended { rec: u32, chars: u64, bytes: usize },
    /// Another operation.
    Op { rec: u32 },
    /// The register the operation before wrote (with what the open group's entry
    /// of it was before: how many writes, what was integrated up to them).
    Wrote(RegKey, Option<(usize, u32)>),
}

/// A transaction under way.
#[derive(Debug, Default)]
pub(crate) struct Txn {
    pub made: Vec<Made>,
    /// What could be redone before it.
    pub redo: Vec<Vec<Entry>>,
    /// This peer's counter, the Lamport time and about the bytes of the changes
    /// not taken before it.
    counter: u64,
    lamport: u64,
    change_cost: usize,
}

/// Local edits, applied at once (each later position counts the earlier
/// edits of the same transaction) and part of one change set and of the open
/// undo group. An edit that fails changes nothing (every edit checks before
/// it writes); the edits before it stay, until [`abort`](Transaction::abort)
/// takes them all back. Dropping a transaction commits it; what another replica
/// wrote and what waited for an element made here is integrated then (a change
/// set of its own, [`Origin::Remote`]).
pub struct Transaction<'a> {
    doc: &'a mut Doc,
    ops: usize,
}

/// What a transaction wrote.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct Commit {
    /// How many edits made something (0: nothing was written).
    pub edits: usize,
}

impl Doc {
    /// Starts a transaction.
    pub fn transact(&mut self) -> Transaction<'_> {
        self.begin_changes(Origin::Local);
        self.txn = Some(Box::new(Txn {
            made: Vec::new(),
            redo: Vec::new(),
            counter: self.vv[self.me as usize],
            lamport: self.max_lamport,
            change_cost: self.change_cost,
        }));
        Transaction { doc: self, ops: 0 }
    }

    /// Notes what the transaction under way made.
    pub(crate) fn made(&mut self, m: Made) {
        if let Some(t) = &mut self.txn {
            t.made.push(m);
        }
    }

    /// Where the transaction under way stands: what it made so far, and this peer's counter.
    pub(crate) fn txn_mark(&self) -> (usize, u64) {
        (
            self.txn.as_ref().map_or(0, |t| t.made.len()),
            self.vv[self.me as usize],
        )
    }

    /// Takes back what the transaction under way made since `mark` (an edit that fails after it
    /// wrote, as a move whose pins were written: it changes nothing).
    pub(crate) fn take_back_to(&mut self, mark: (usize, u64)) {
        let Some(t) = &mut self.txn else {
            return;
        };
        let tail = t.made.split_off(mark.0.min(t.made.len()));
        let was = self.recording;
        self.recording = false;
        self.take_back_made(tail);
        self.open_group_back(mark.1);
        self.settle_sections();
        self.recording = was;
    }

    /// Takes back everything a transaction made, last first. Nothing of it was
    /// exported: a transaction borrows the document.
    fn take_back(&mut self, t: Txn) {
        let was = self.recording;
        self.recording = false;
        self.take_back_made(t.made);
        self.open_group_back(t.counter);
        // The sections where their keys now sort.
        self.settle_sections();
        if !t.redo.is_empty() {
            self.undo.redo = t.redo;
        }
        self.max_lamport = t.lamport;
        self.change_cost = t.change_cost;
        self.recording = was;
    }

    /// Takes back what was made, last first.
    fn take_back_made(&mut self, made: Vec<Made>) {
        let me = self.me;
        for m in made.into_iter().rev() {
            match m {
                Made::Inserted { rec } => {
                    let op = self.log.get(rec);
                    let (first, end) = (op.id.counter, op.end());
                    let (left, rv) = match &op.body {
                        Body::Text { left, rv, .. } | Body::Embed { left, rv, .. } => (*left, *rv),
                        _ => (None, None),
                    };
                    let mut held = Vec::new();
                    if self.is_head_ref((me, first)) {
                        // Its section back where its key sorts first (a move of it later in the
                        // transaction, taken back already, may have shown it elsewhere): the
                        // text after the head is then the text of the section it was cut from,
                        // where it goes with the head.
                        self.settle_sections();
                        held = self.head_gone((me, first));
                    }
                    self.remove_elements(first, end);
                    self.left_of_gone(held);
                    self.forget_copies(me, first, end);
                    for id in [left, rv].into_iter().flatten() {
                        if let Some(q) = self.known_peer(id.peer) {
                            self.deps.remove(q, id.counter, rec);
                        }
                    }
                    self.log.pop(me);
                    self.vv[me as usize] = first;
                }
                Made::Extended { rec, chars, bytes } => {
                    let end = self.log.get(rec).end();
                    // (Before the text goes: the pieces are cut by it.)
                    self.remove_elements(end - chars, end);
                    let op = self.log.get_mut(rec);
                    if let Body::Text { text, len, .. } = &mut op.body {
                        *len -= chars as u32;
                        let n = text.len() - bytes;
                        *text = text[..n].into();
                    }
                    self.vv[me as usize] = end - chars;
                }
                Made::Op { rec } => {
                    let op = self.log.get(rec);
                    let first = op.id.counter;
                    let targets = match &op.body {
                        Body::Delete { targets, .. } => Some(targets.clone()),
                        _ => None,
                    };
                    let is_mark = matches!(op.body, Body::Mark(_));
                    let moved = matches!(op.body, Body::Move(_));
                    if targets.is_some() {
                        self.unnote_repeats(rec);
                        if self.sections.head_dels.last() == Some(&rec) {
                            self.sections.head_dels.pop();
                        }
                    }
                    if let Some(t) = targets {
                        self.note_deletion(&t, false);
                        self.settle_deletions();
                    }
                    if is_mark {
                        self.remove_last_mark(first);
                    }
                    if moved && self.sections.moved.contains(&rec) {
                        self.unnote_links(rec);
                    }
                    if moved && self.sections.moved.remove(&rec) {
                        // (Its choices went with the writes taken back before it.)
                        self.unplace_positions(rec);
                    }
                    self.log.pop(me);
                    self.vv[me as usize] = first;
                }
                Made::Wrote(key, before) => {
                    self.unwrite_reg(&key);
                    self.open_entry_back(&key, before);
                }
            }
        }
    }

    /// Removes this peer's elements `from .. to` (which nothing names any more)
    /// from the sequence.
    fn remove_elements(&mut self, from: u64, to: u64) {
        let me = self.me;
        for c in self.pieces_in(me, from, to) {
            if let Some(at) = self.locate(me, c) {
                self.rope.remove(at.0, at.1);
                self.ids[me as usize].remove(&c);
                self.vsets.remove(&(me, c));
            }
        }
    }

    /// Removes this peer's mark operation `counter`, the last one integrated.
    fn remove_last_mark(&mut self, counter: u64) {
        let me = self.me;
        let Some(m) = self.mark_of.remove(&(me, counter)) else {
            return;
        };
        let slot = self.marks[m as usize].slot;
        for (q, s, e) in self.read_by(m) {
            for at in self.pieces_overlapping(q, s, e) {
                let p = *self.piece(at);
                let reads = self.vset_of(&p);
                let mut without = |set: u32| {
                    let mut list = self.sets.list(set);
                    list.retain(|x| *x != slot);
                    self.sets.of(&list)
                };
                let (ov, rs) = (without(p.overlay), without(reads));
                self.piece_mut(at).overlay = ov;
                self.set_vset(at, rs);
            }
        }
        self.key_ops[self.marks[m as usize].key_no as usize] -= 1;
        self.marks.pop();
        self.slots[(slot / LEAF) as usize].pop();
        self.slot_next[me as usize] = slot;
        self.mark_epoch = self.mark_epoch.wrapping_add(1);
        self.winners.clear();
        self.marks_seen[me as usize] = self
            .marks
            .iter()
            .rev()
            .find(|x| x.stamp.peer == self.peer)
            .map_or(0, |x| x.stamp.counter + 1);
    }
}

impl Transaction<'_> {
    /// Inserts text at visible position `pos` (in the document's unit). An
    /// empty text does nothing.
    pub fn insert(&mut self, pos: usize, text: &str, marks: InsertMarks<'_>) -> Result<(), Error> {
        if text.is_empty() {
            let len = self.doc.len();
            if pos > len {
                return Err(Error::OutOfRange { pos, len });
            }
            return Ok(());
        }
        self.doc
            .local_insert(pos, NewContent::Text(text), marks, no_copies())?;
        self.ops += 1;
        Ok(())
    }

    /// Inserts text at `pos` as a copy of the elements of `of`, in order (as many as `text`
    /// has characters): an editor's move of text, whose old elements it deletes. A copy is
    /// shown only while the insertion of what it copies (followed back to the first one, the
    /// typing) is on: an undo of that typing hides it, and its redo shows it again
    /// (DESIGN.md, "Copies"). Every element named must be in the document (deleted or not).
    pub fn insert_copy(
        &mut self,
        pos: usize,
        text: &str,
        marks: InsertMarks<'_>,
        of: &[IdRange],
    ) -> Result<(), Error> {
        let copies = self.doc.copy_runs(text.chars().count() as u64, of)?;
        if text.is_empty() {
            let len = self.doc.len();
            if pos > len {
                return Err(Error::OutOfRange { pos, len });
            }
            return Ok(());
        }
        self.doc
            .local_insert(pos, NewContent::Text(text), marks, copies)?;
        self.ops += 1;
        Ok(())
    }

    /// Inserts one embedded object with its fields at `pos`; returns its id.
    pub fn insert_embed(
        &mut self,
        pos: usize,
        fields: &[(&str, Value)],
        marks: InsertMarks<'_>,
    ) -> Result<Id, Error> {
        let f = normalize_pairs(
            fields
                .iter()
                .map(|(k, v)| (std::sync::Arc::from(*k), v.clone()))
                .collect(),
            false,
        );
        let id = self
            .doc
            .local_insert(pos, NewContent::Embed(f), marks, no_copies())?;
        self.ops += 1;
        Ok(id)
    }

    /// Inserts one embedded object with its fields at `pos` as the **head of a section**; returns
    /// its id. The section is the head and the elements after it in the list up to the next head
    /// (whatever their states), and is shown right after the part of the section it is made in
    /// (its key takes that section's positions). A section is moved by
    /// [`move_sections`](Transaction::move_sections); what is typed into it, deleted, undone or
    /// styled in it goes where it goes. A head is an embed in every other respect.
    pub fn insert_head(
        &mut self,
        pos: usize,
        fields: &[(&str, Value)],
        marks: InsertMarks<'_>,
    ) -> Result<Id, Error> {
        let f = normalize_pairs(
            fields
                .iter()
                .map(|(k, v)| (std::sync::Arc::from(*k), v.clone()))
                .collect(),
            false,
        );
        let id = self
            .doc
            .local_insert(pos, NewContent::Head(f), marks, no_copies())?;
        self.ops += 1;
        Ok(id)
    }

    /// Inserts text right after element `after` in the list, whatever its state (visible,
    /// deleted, its insertion undone); `None`: at the start of the list. What is written there is
    /// in the section of `after` (right after it, before the tombstones that follow it) and is
    /// shown where that section is shown: to write at the start of a section whose head is
    /// deleted, so that what is written stays in that section and moves with it. Its origins are
    /// `after`, the element after it in the list and the first visible element after the place
    /// (FORMAT.md, "What a writer does"); the marks are read as [`insert`](Transaction::insert)
    /// reads them, from the visible elements around the place. An empty text does nothing.
    /// `Error::UnknownElement` for an id that is no element here.
    pub fn insert_after(
        &mut self,
        after: Option<Id>,
        text: &str,
        marks: InsertMarks<'_>,
    ) -> Result<(), Error> {
        if let Some(a) = after
            && self.doc.locate_id(a).is_none()
        {
            return Err(Error::UnknownElement(a));
        }
        if text.is_empty() {
            return Ok(());
        }
        self.doc
            .local_insert_after(after, NewContent::Text(text), marks)?;
        self.ops += 1;
        Ok(())
    }

    /// Inserts one embedded object with its fields right after element `after` in the list
    /// (see [`insert_after`](Transaction::insert_after)); returns its id.
    pub fn insert_embed_after(
        &mut self,
        after: Option<Id>,
        fields: &[(&str, Value)],
        marks: InsertMarks<'_>,
    ) -> Result<Id, Error> {
        let f = normalize_pairs(
            fields
                .iter()
                .map(|(k, v)| (std::sync::Arc::from(*k), v.clone()))
                .collect(),
            false,
        );
        let id = self
            .doc
            .local_insert_after(after, NewContent::Embed(f), marks)?;
        self.ops += 1;
        Ok(id)
    }

    /// Inserts the head of a section right after element `after` in the list (see
    /// [`insert_after`](Transaction::insert_after) and [`insert_head`](Transaction::insert_head));
    /// returns its id. Its section takes the elements after it in the list up to the next head:
    /// made right after a deleted head, it takes that head's whole run.
    pub fn insert_head_after(
        &mut self,
        after: Option<Id>,
        fields: &[(&str, Value)],
        marks: InsertMarks<'_>,
    ) -> Result<Id, Error> {
        let f = normalize_pairs(
            fields
                .iter()
                .map(|(k, v)| (std::sync::Arc::from(*k), v.clone()))
                .collect(),
            false,
        );
        let id = self
            .doc
            .local_insert_after(after, NewContent::Head(f), marks)?;
        self.ops += 1;
        Ok(id)
    }

    /// Shows the sections of `heads`, in that order, right before the section of the head `to`
    /// names (or after every section): one operation, one step of undo, which writes the key of
    /// each section and nothing else. Nothing is copied: what is typed into a section while it
    /// moves goes with it, two people who move one section at once leave it at one place (the
    /// later move's), and an undo of the move takes it back by the rule of every register
    /// (DESIGN.md, "Sections and moves"). `Error::NotAHead` for an element that is no head, a
    /// head named twice or `to` among `heads`; `Error::Limit(LimitKind::KeyDepth)` past the
    /// format's depth (a move into the run of sections split from one moved section, nested
    /// sixty times). No head: nothing is done.
    pub fn move_sections(&mut self, heads: &[Id], to: crate::Destination) -> Result<(), Error> {
        if heads.is_empty() {
            return Ok(());
        }
        self.doc.local_move(heads, to)?;
        self.ops += 1;
        Ok(())
    }

    /// Inserts one embedded object at `pos` as a copy of the element `of` (see
    /// [`insert_copy`](Transaction::insert_copy)), with its own first fields; returns its id.
    pub fn insert_embed_copy(
        &mut self,
        pos: usize,
        fields: &[(&str, Value)],
        marks: InsertMarks<'_>,
        of: Id,
    ) -> Result<Id, Error> {
        let copies = self.doc.copy_runs(1, &[IdRange::new(of, 1)])?;
        let f = normalize_pairs(
            fields
                .iter()
                .map(|(k, v)| (std::sync::Arc::from(*k), v.clone()))
                .collect(),
            false,
        );
        let id = self
            .doc
            .local_insert(pos, NewContent::Embed(f), marks, copies)?;
        self.ops += 1;
        Ok(id)
    }

    /// Deletes the visible units `range`.
    pub fn delete(&mut self, range: Range<usize>) -> Result<(), Error> {
        if range.is_empty() {
            let len = self.doc.len();
            if range.start > len {
                return Err(Error::OutOfRange {
                    pos: range.start,
                    len,
                });
            }
            return Ok(());
        }
        self.doc.local_delete(range)?;
        self.ops += 1;
        Ok(())
    }

    /// Sets (or with `Null` clears) a mark over the visible units of `range`:
    /// the operation names the elements visible there now.
    pub fn mark(&mut self, range: Range<usize>, key: &str, value: Value) -> Result<(), Error> {
        if range.is_empty() {
            return Ok(());
        }
        self.doc.local_mark(range, key, value)?;
        self.ops += 1;
        Ok(())
    }

    /// Writes a field of an embedded object.
    pub fn set_field(&mut self, embed: Id, key: &str, value: Value) -> Result<(), Error> {
        self.set_fields(embed, &[(key, value)])
    }

    /// Writes several fields of an embedded object as one change: the first leads and
    /// the others are its parameters (a kind and its level). An undo that leaves the
    /// first to another replica's change leaves the others with it, and the undo that
    /// puts the first back puts them back. No field: nothing is written.
    pub fn set_fields(&mut self, embed: Id, fields: &[(&str, Value)]) -> Result<(), Error> {
        let mut regs = Vec::with_capacity(fields.len());
        for (k, v) in fields {
            self.doc.check_value(v)?;
            regs.push((self.doc.field_key(embed, k)?, v.clone()));
        }
        self.ops += (!regs.is_empty()) as usize;
        self.doc.local_regs(regs);
        Ok(())
    }

    /// Writes a field of an embedded object as a choice that yields: it does not show while a
    /// write of that field that this replica has not integrated now stands, unless that write
    /// yields too (FORMAT.md, "Registers"). For a value that must not win over a concurrent clear.
    pub fn set_field_yielding(&mut self, embed: Id, key: &str, value: Value) -> Result<(), Error> {
        self.doc.check_value(&value)?;
        let reg = self.doc.field_key(embed, key)?;
        self.ops += 1;
        self.doc.local_regs_as(vec![(reg, value)], true);
        Ok(())
    }

    /// Writes an entry of a named map.
    pub fn map_set(&mut self, map: &str, key: &str, value: Value) -> Result<(), Error> {
        self.map_set_all(map, &[(key, value)])
    }

    /// Writes several entries of a named map as one change: the first leads and the
    /// others are its parameters (see [`set_fields`](Transaction::set_fields)).
    pub fn map_set_all(&mut self, map: &str, entries: &[(&str, Value)]) -> Result<(), Error> {
        let mut regs = Vec::with_capacity(entries.len());
        for (k, v) in entries {
            self.doc.check_value(v)?;
            regs.push((self.doc.map_key(map, k)?, v.clone()));
        }
        self.ops += (!regs.is_empty()) as usize;
        self.doc.local_regs(regs);
        Ok(())
    }

    /// The document as it is now (reads inside a transaction).
    pub fn doc(&self) -> &Doc {
        self.doc
    }

    /// Ends the transaction.
    pub fn commit(self) -> Commit {
        Commit { edits: self.ops }
    }

    /// Takes every edit of this transaction back: the document, its version,
    /// what can be undone and redone and the changes to be taken are what they
    /// were before it.
    pub fn abort(self) {
        self.doc.current = None;
        if let Some(t) = self.doc.txn.take() {
            self.doc.take_back(*t);
        }
    }
}

impl Drop for Transaction<'_> {
    fn drop(&mut self) {
        self.doc.txn = None;
        self.doc.end_changes();
        self.doc.wake_own();
    }
}
