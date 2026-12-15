//! Making operations and integrating them: insertions (local placement and
//! the YjsMod scan, FugueMax's order), deletions, marks (an operation's
//! direct elements, and the elements typed concurrently that its rule
//! reaches), fields and map entries (last writer wins), and undo counts.

use std::cmp::Reverse;
use std::collections::{BinaryHeap, HashMap, HashSet};
use std::sync::Arc;

use crate::changes::{Change, Content};
use crate::codec::normalize_pairs;
use crate::doc::{Doc, MarkOp};
use crate::error::{Error, LimitKind};
use crate::id::{Id, IdRange, MAX_ID};
use crate::op::{
    Body, Copies, EmbedParts, Ins, MoveOp, Op, Pairs, SetMark, UndoTarget, Vv, no_pairs, no_str,
    no_vv, normalize_ranges, vv_get,
};
use crate::registers::{RegEntry, RegKey};
use crate::rope::{M, Piece};
use crate::sections::{LEND, LPos};
use crate::sets::LEAF;
use crate::txn::Made;
use crate::value::{Expand, Reach, Value};

/// The most elements a piece holds (a position inside a long piece of text
/// that is not ASCII is found by reading it).
const PIECE_MAX: u32 = 4096;

/// The most bytes typing that goes on keeps in one operation (and never more
/// than a text may have, or the document could not be loaded again).
const RUN_MAX: usize = 16 << 10;

/// Where a walk over what a mark operation covers begins (`Doc::walk_from`): its
/// direct ranges (peer index, start and end counter), and the insertions to visit
/// from there, in the log's order (log index, the counter from which).
type WalkStart = (Vec<(u32, u64, u64)>, BinaryHeap<Reverse<(u32, u64)>>);

/// The marks of inserted content.
#[derive(Clone, Copy, Debug)]
pub enum InsertMarks<'a> {
    /// What the marks around it give it by their expand rules (a key that
    /// grows at its end: the value before; at its start: the value after;
    /// at neither: the value both sides share; at both: the value before,
    /// else after). The marks are written into the insertion.
    Inherit,
    /// Exactly these marks and no other (`Null` values are no mark). The
    /// marks are written into the insertion, so its writer's choice stands
    /// whatever another writer later undoes or redoes.
    Exact(&'a [(&'a str, Value)]),
}

/// Whether a mark operation with `rule` that covers the left neighbour of typed
/// text (`l`) or its right one (`r`), and that its writer had not seen, covers it
/// (an embed: only with both, `Doc::reached`).
fn reaches(rule: Expand, l: bool, r: bool) -> bool {
    match rule {
        Expand::After => l,
        Expand::Before => r,
        Expand::None => l && r,
        Expand::Both => l || r,
    }
}

/// Whether text with these neighbours and marks goes on in the insertion
/// `op` (typed right after its last character).
/// (A text with copies never goes on, and is never gone on from.)
fn goes_on(op: &Op, right: Option<Id>, rv: Option<Id>, seen: &Vv, marks: &Pairs) -> bool {
    match &op.body {
        Body::Text {
            right: r0,
            rv: rv0,
            ins,
            ..
        } => {
            let (s0, m0) = (&ins.seen, &ins.marks);
            ins.copies.is_empty()
                && *r0 == right
                && *rv0 == rv
                && (Arc::ptr_eq(s0, seen) || **s0 == **seen)
                && *m0 == *marks
        }
        _ => false,
    }
}

pub(crate) enum NewContent<'a> {
    Text(&'a str),
    Embed(Pairs),
    /// An embed that is the head of a section (`sections.rs`).
    Head(Pairs),
}

impl Doc {
    pub(crate) fn local_vv(&mut self) -> Vv {
        if let Some(v) = &self.my_vv {
            return v.clone();
        }
        let mut v: Vec<(crate::id::PeerId, u64)> = self
            .peers
            .iter()
            .enumerate()
            .filter(|(i, _)| *i as u32 != self.me)
            .map(|(i, p)| (*p, self.vv[i]))
            .filter(|(_, c)| *c > 0)
            .collect();
        v.sort_by_key(|x| x.0);
        let v: Vv = if v.is_empty() { no_vv() } else { v.into() };
        self.my_vv = Some(v.clone());
        v
    }

    /// For each other peer one past its last mark operation this replica has:
    /// what an insertion made now is typed after, as far as marks go.
    pub(crate) fn local_seen(&mut self) -> Vv {
        if let Some(v) = &self.my_seen {
            return v.clone();
        }
        let mut v: Vec<(crate::id::PeerId, u64)> = self
            .peers
            .iter()
            .enumerate()
            .filter(|(i, _)| *i as u32 != self.me)
            .map(|(i, p)| (*p, self.marks_seen[i]))
            .filter(|(_, c)| *c > 0)
            .collect();
        v.sort_by_key(|x| x.0);
        let v: Vv = if v.is_empty() { no_vv() } else { v.into() };
        self.my_seen = Some(v.clone());
        v
    }

    pub(crate) fn next_lamport(&mut self, n: u64) -> u64 {
        let l = (self.max_lamport + 1).min(MAX_ID + 1 - n);
        self.max_lamport = self.max_lamport.max(l + n - 1);
        l
    }

    pub(crate) fn key(&self, k: &str) -> Arc<str> {
        Arc::from(k)
    }

    pub(crate) fn check_key(&self, k: &str) -> Result<(), Error> {
        if k.len() > self.opts.limits.max_key_bytes {
            return Err(Error::Limit(LimitKind::KeyBytes));
        }
        Ok(())
    }

    pub(crate) fn check_value(&self, v: &Value) -> Result<(), Error> {
        let n = match v {
            Value::Str(s) => s.len(),
            Value::Bytes(b) => b.len(),
            _ => 0,
        };
        if n > self.opts.limits.max_string_bytes {
            return Err(Error::Limit(LimitKind::StringBytes));
        }
        Ok(())
    }

    /// The marks text typed between `v` and `w` inherits.
    fn inherit(&self, v: Option<(u32, usize)>, w: Option<(u32, usize)>) -> Pairs {
        let none = self.marks_of(0, 0);
        let lv = v.map_or(none.clone(), |at| self.marks_of_piece(self.piece(at)));
        let rw = w.map_or(none, |at| self.marks_of_piece(self.piece(at)));
        let mut keys: Vec<&str> = lv.iter().chain(rw.iter()).map(|(k, _)| k).collect();
        keys.sort_unstable();
        keys.dedup();
        let mut out = Vec::new();
        for k in keys {
            let a = lv.get(k);
            let b = rw.get(k);
            let v = match self.opts.marks.expand_of(k) {
                Expand::After => a,
                Expand::Before => b,
                Expand::None => (a == b).then_some(a).flatten(),
                Expand::Both => a.or(b),
            };
            if let Some(v) = v {
                out.push((self.key(k), v.clone()));
            }
        }
        if out.is_empty() {
            return no_pairs();
        }
        out.into()
    }

    /// A local insertion at visible position `pos`: right after the visible
    /// element before it, before any tombstone that follows it.
    pub(crate) fn local_insert(
        &mut self,
        pos: usize,
        content: NewContent<'_>,
        marks: InsertMarks<'_>,
        copies: Copies,
    ) -> Result<Id, Error> {
        let m = self.unit_m();
        let len = self.len();
        if pos > len {
            return Err(Error::OutOfRange { pos, len });
        }
        let w = if pos < len {
            let (at, k, exact) = self
                .find_unit(m, pos as u64)
                .ok_or(Error::OutOfRange { pos, len })?;
            if !exact {
                return Err(Error::NotABoundary { pos });
            }
            Some((at, k))
        } else {
            None
        };
        let v = if pos > 0 {
            let (at, k, _) = self
                .find_unit(m, pos as u64 - 1)
                .ok_or(Error::OutOfRange { pos, len })?;
            Some((at, k))
        } else {
            None
        };
        self.insert_placed(pos, v, v, w, content, marks, copies)
    }

    /// A local insertion right after element `after` in the list, whatever its state (visible,
    /// deleted, its insertion undone); `None`: at the start of the list. Its origins are `after`
    /// (`left`), the element after it in the list (`right`) and the first visible element after
    /// the place in the order shown (`rv`): a choice of origins any writer can make, which every
    /// replica integrates as it integrates an insertion whose `left` was deleted meanwhile. It is
    /// shown right after `after` in its section, wherever that section is shown.
    pub(crate) fn local_insert_after(
        &mut self,
        after: Option<Id>,
        content: NewContent<'_>,
        marks: InsertMarks<'_>,
    ) -> Result<Id, Error> {
        let Some(after) = after else {
            return self.local_insert(0, content, marks, crate::op::no_copies());
        };
        let m = self.unit_m();
        let at = self.locate_id(after).ok_or(Error::UnknownElement(after))?;
        let p = *self.piece(at);
        let k = (after.counter - p.counter) as u32;
        let before = self.before_piece(at).get(m);
        let pos = (before
            + if p.visible() {
                self.units_of_first(&p, k + 1, m)
            } else {
                0
            }) as usize;
        let len = self.len();
        let w = if pos < len {
            let (wat, wk, _) = self
                .find_unit(m, pos as u64)
                .ok_or(Error::OutOfRange { pos, len })?;
            Some((wat, wk))
        } else {
            None
        };
        let shown_before = if pos > 0 {
            let (vat, vk, _) = self
                .find_unit(m, pos as u64 - 1)
                .ok_or(Error::OutOfRange { pos, len })?;
            Some((vat, vk))
        } else {
            None
        };
        self.insert_placed(
            pos,
            Some((at, k)),
            shown_before,
            w,
            content,
            marks,
            crate::op::no_copies(),
        )
    }

    /// An insertion right after element `v` of the list (`None`: at its start), shown at visible
    /// position `pos`; `shown_before` and `w` are the visible elements before and after the place
    /// in the order shown (what inherited marks are read from; `w` is the insertion's `rv`).
    #[allow(clippy::too_many_arguments)]
    fn insert_placed(
        &mut self,
        pos: usize,
        v: Option<((u32, usize), u32)>,
        shown_before: Option<((u32, usize), u32)>,
        w: Option<((u32, usize), u32)>,
        content: NewContent<'_>,
        marks: InsertMarks<'_>,
        copies: Copies,
    ) -> Result<Id, Error> {
        let m = self.unit_m();
        let (n, bytes, utf16, embed) = match &content {
            NewContent::Text(t) => {
                // (A text's bytes and characters are counted in a `u32`: past 4 GiB only with a
                // `max_string_bytes` raised that far.)
                if t.len() > self.opts.limits.max_string_bytes || u32::try_from(t.len()).is_err() {
                    return Err(Error::Limit(LimitKind::StringBytes));
                }
                (
                    t.chars().count() as u64,
                    t.len() as u32,
                    t.encode_utf16().count() as u32,
                    false,
                )
            }
            NewContent::Embed(f) | NewContent::Head(f) => {
                if f.len() > self.opts.limits.max_fields {
                    return Err(Error::Limit(LimitKind::Fields));
                }
                for (k, x) in f.iter() {
                    self.check_key(k)?;
                    self.check_value(x)?;
                }
                (1, 1, 1, true)
            }
        };
        // A head takes the positions of the key of the section it is made in (that of the
        // element before it): it is shown right after the part it is cut from (DESIGN.md).
        let prefix = match &content {
            NewContent::Head(_) => {
                let p = match v {
                    Some((at, _)) => match self.section_of_piece(at) {
                        Some(h) => self.key_prefix(h).to_prefix(),
                        None => crate::op::no_prefix(),
                    },
                    None => crate::op::no_prefix(),
                };
                if p.len() + 1 > crate::sections::MAX_KEY {
                    return Err(Error::Limit(LimitKind::KeyDepth));
                }
                Some(p)
            }
            _ => None,
        };
        if self.vv[self.me as usize] + n > MAX_ID + 1 {
            return Err(Error::Limit(LimitKind::Counter));
        }
        let explicit_pairs: Pairs = match marks {
            InsertMarks::Inherit => self.inherit(shown_before.map(|x| x.0), w.map(|x| x.0)),
            InsertMarks::Exact(list) => {
                for (k, x) in list {
                    self.check_key(k)?;
                    self.check_value(x)?;
                }
                normalize_pairs(
                    list.iter().map(|(k, x)| (self.key(k), x.clone())).collect(),
                    true,
                )
            }
        };
        if explicit_pairs.len() > self.opts.limits.max_fields {
            return Err(Error::Limit(LimitKind::Fields));
        }
        let left = v.map(|(at, k)| self.elem_id(at, k));
        // The element after `left` in the list (which is the order shown but where a section
        // left its place: `sections.rs`).
        let right = match v {
            Some((at, k)) => self.list_next_elem(at, k),
            None => self.list_first_elem(),
        };
        let rv = w.map(|(at, k)| self.elem_id(at, k));
        let explicit = self.intern_mset(explicit_pairs.clone());
        let seen = self.local_seen();
        let counter = self.vv[self.me as usize];
        let id = Id::new(self.peer, counter);

        // Typing goes on in this peer's last operation when it continues it: also
        // when others' operations came between, as long as none of them was a
        // mark (the operation's `seen` says which marks its writer had).
        let mut extended = false;
        if let (NewContent::Text(t), Some((vat, vk))) = (&content, v)
            && copies.is_empty()
            && let Some(last) = self.log.last_of(self.me)
        {
            let vp = *self.piece(vat);
            let op = self.log.get(last);
            if vp.rec == last
                && vp.peer == self.me
                && vk + 1 == vp.len
                && vp.visible()
                && op.end() == counter
                && vp.end() == counter
                && goes_on(op, right, rv, &seen, &explicit_pairs)
                && self.run_takes(op, t.len())
            {
                let op = self.log.get_mut(last);
                if let Body::Text { text, len, .. } = &mut op.body {
                    // (A run holds at most `RUN_MAX` bytes.)
                    *len += n as u32;
                    // (One allocation the size of the text: the log keeps no room to spare.)
                    let mut s = std::mem::take(text).into_string();
                    s.reserve_exact(t.len());
                    s.push_str(t);
                    *text = s.into_boxed_str();
                }
                self.made(Made::Extended {
                    rec: last,
                    chars: n,
                    bytes: t.len(),
                });
                if vp.len + n as u32 <= PIECE_MAX {
                    let p = self.piece_mut(vat);
                    p.len += n as u32;
                    p.bytes += bytes;
                    p.utf16 += utf16;
                    self.rope.refresh(vat.0);
                } else {
                    let mut p = vp;
                    p.counter = counter;
                    p.len = n as u32;
                    p.byte_start = vp.byte_start + vp.bytes;
                    p.bytes = bytes;
                    p.utf16 = utf16;
                    let at = self.place_piece(vat.0, vat.1 + 1, p);
                    self.cap_piece(at);
                }
                let last_lamport = self.log.get(last).lamport + self.log.get(last).len() - 1;
                self.max_lamport = self.max_lamport.max(last_lamport);
                extended = true;
            }
        }
        if !extended {
            let lamport = self.next_lamport(n);
            let ins = self.shared_ins(crate::op::ins(seen, explicit_pairs, copies));
            let body = match content {
                NewContent::Text(t) => Body::Text {
                    // (A text's bytes are counted in a `u32` already, `bytes` above.)
                    len: n as u32,
                    left,
                    right,
                    rv,
                    ins,
                    text: t.into(),
                },
                NewContent::Embed(fields) => Body::Embed {
                    left,
                    right,
                    rv,
                    ins,
                    parts: Box::new(EmbedParts { fields, head: None }),
                },
                NewContent::Head(fields) => Body::Embed {
                    left,
                    right,
                    rv,
                    ins,
                    parts: Box::new(EmbedParts {
                        fields,
                        head: prefix.clone(),
                    }),
                },
            };
            let op = Op { id, lamport, body };
            let rec = self.log.push(self.me, op);
            self.made(Made::Inserted { rec });
            let place = match v {
                None => (self.rope.first(), 0),
                Some((at, k)) => {
                    let p = *self.piece(at);
                    if k + 1 < p.len {
                        self.split_piece(at, k + 1)
                    } else {
                        (at.0, at.1 + 1)
                    }
                }
            };
            let piece = Piece {
                peer: self.me,
                counter,
                len: n as u32,
                rec,
                // (A head's piece is marked there: an embed has no text.)
                byte_start: if prefix.is_some() {
                    crate::rope::HEAD
                } else {
                    0
                },
                bytes,
                utf16,
                embed,
                ins_on: true,
                src_on: true,
                dels: 0,
                explicit,
                overlay: 0,
                reads_more: false,
            };
            let at = self.place_piece(place.0, place.1, piece);
            self.cap_piece(at);
            self.add_deps(left, rv, rec);
            self.note_copies(rec, counter);
            if prefix.is_some() {
                self.head_made((self.me, counter));
                self.settle_sections();
            }
        }
        self.vv[self.me as usize] = counter + n;
        self.undo_record_ops(counter, n);
        if self.recording() {
            let content = match &self.log.get(self.log.last_of(self.me).unwrap_or(0)).body {
                Body::Text { text, .. } => Content::Text {
                    elems: IdRange::new(id, n),
                    text: text[text.len() - bytes as usize..].to_string(),
                },
                _ => Content::Embed { id },
            };
            let len = match m {
                M::Utf8 => bytes as usize,
                M::Utf16 => utf16 as usize,
                _ => n as usize,
            };
            self.push_change(Change::Insert {
                at: pos,
                len,
                content,
            });
        }
        Ok(id)
    }

    /// Whether the run of typing `op` takes `bytes` more.
    /// The parts of this peer's last insertion when they are `made`'s (a run of insertions
    /// holds one allocation of them), else `made`.
    fn shared_ins(&self, made: Ins) -> Ins {
        if let Some(last) = self.log.last_of(self.me)
            && let Body::Text { ins, .. } | Body::Embed { ins, .. } = &self.log.get(last).body
            && (Arc::ptr_eq(ins, &made) || **ins == *made)
        {
            return ins.clone();
        }
        made
    }

    fn run_takes(&self, op: &Op, bytes: usize) -> bool {
        match &op.body {
            Body::Text { text, .. } => {
                text.len() + bytes <= RUN_MAX.min(self.opts.limits.max_string_bytes)
                    && op.lamport + op.len() < MAX_ID / 2
            }
            _ => false,
        }
    }

    /// Cuts a piece longer than a piece should be.
    fn cap_piece(&mut self, at: (u32, usize)) {
        let mut at = at;
        while self.piece(at).len > PIECE_MAX {
            at = self.split_piece(at, PIECE_MAX);
        }
    }

    /// `deps` as it must be, read from the log: the left neighbour and `rv` of every insertion
    /// that was placed (an inert one has no element), in order (`check_invariants`).
    pub(crate) fn deps_from_the_log(&self) -> Vec<(u32, u64, u32)> {
        let mut out = Vec::new();
        for rec in 0..self.log.len() {
            let op = self.log.get(rec);
            let (left, rv) = match &op.body {
                Body::Text { left, rv, .. } | Body::Embed { left, rv, .. } => (*left, *rv),
                _ => continue,
            };
            if self.locate_id(op.id).is_none() {
                continue;
            }
            for id in [left, rv].into_iter().flatten() {
                if let Some(q) = self.known_peer(id.peer) {
                    out.push((q, id.counter, rec));
                }
            }
        }
        out.sort_unstable();
        out.dedup();
        out
    }

    pub(crate) fn add_deps(&mut self, left: Option<Id>, rv: Option<Id>, rec: u32) {
        for id in [left, rv].into_iter().flatten() {
            if let Some(q) = self.known_peer(id.peer) {
                self.deps.insert(q, id.counter, rec);
            }
        }
    }

    /// The element ranges of the visible units `range`.
    pub(crate) fn visible_ranges(
        &self,
        range: std::ops::Range<usize>,
    ) -> Result<Vec<IdRange>, Error> {
        let mut out = Vec::new();
        for c in self.chunks_in(range)? {
            match c {
                crate::doc::Chunk::Text { first, text, .. } => {
                    out.push(IdRange::new(first, text.chars().count() as u64))
                }
                crate::doc::Chunk::Embed { id, .. } => out.push(IdRange::new(id, 1)),
            }
        }
        Ok(normalize_ranges(out))
    }

    pub(crate) fn local_delete(&mut self, range: std::ops::Range<usize>) -> Result<(), Error> {
        let targets = self.visible_ranges(range)?;
        if targets.is_empty() {
            return Ok(());
        }
        // (A deletion pins nothing. A link holds only while its head is hidden, so no
        // shown section follows.)
        let lamport = self.next_lamport(1);
        let counter = self.vv[self.me as usize];
        let op = Op {
            id: Id::new(self.peer, counter),
            lamport,
            body: Body::Delete {
                targets: targets.into(),
                repeats: crate::op::no_prefix(),
            },
        };
        self.integrate(op, true);
        self.undo_record_ops(counter, 1);
        Ok(())
    }

    /// The elements from the first to the last of the visible units `range`,
    /// with `deleted` the deleted ones between included.
    fn elements_in(
        &self,
        range: std::ops::Range<usize>,
        deleted: bool,
    ) -> Result<Vec<IdRange>, Error> {
        let len = self.len();
        if range.start > range.end || range.end > len {
            return Err(Error::OutOfRange {
                pos: range.end,
                len,
            });
        }
        if range.is_empty() {
            return Ok(Vec::new());
        }
        let m = self.unit_m();
        for pos in [range.start, range.end] {
            if pos < len && !self.find_unit(m, pos as u64).is_some_and(|x| x.2) {
                return Err(Error::NotABoundary { pos });
            }
        }
        let gone = Error::OutOfRange {
            pos: range.end,
            len,
        };
        let (mut at, mut k, _) = self.find_unit(m, range.start as u64).ok_or(gone.clone())?;
        let (last, lk, _) = self.find_unit(m, range.end as u64 - 1).ok_or(gone)?;
        let mut out = Vec::new();
        loop {
            let p = self.piece(at);
            let end = if at == last { lk + 1 } else { p.len };
            if deleted || p.visible() {
                out.push(IdRange::new(self.elem_id(at, k), (end - k) as u64));
            }
            if at == last {
                break;
            }
            k = 0;
            match self.next_piece(at) {
                Some(n) => at = n,
                None => break,
            }
        }
        Ok(normalize_ranges(out))
    }

    pub(crate) fn local_mark(
        &mut self,
        range: std::ops::Range<usize>,
        key: &str,
        value: Value,
    ) -> Result<(), Error> {
        self.check_key(key)?;
        self.check_key(self.opts.marks.stops())?;
        self.check_value(&value)?;
        let reach = self.opts.marks.reach();
        let direct = self.elements_in(range, reach == Reach::Inside)?;
        if direct.is_empty() {
            return Ok(());
        }
        let vv = self.local_vv();
        let lamport = self.next_lamport(1);
        let counter = self.vv[self.me as usize];
        let op = Op {
            id: Id::new(self.peer, counter),
            lamport,
            body: Body::Mark(Box::new(SetMark {
                key: self.key(key),
                value,
                rule: self.opts.marks.expand_of(key),
                reach,
                stops: match self.opts.marks.stops() {
                    "" => no_str(),
                    s => Arc::from(s),
                },
                vv,
                direct: direct.into(),
            })),
        };
        self.integrate(op, true);
        self.undo_record_ops(counter, 1);
        Ok(())
    }

    /// Writes registers as one change, in the open group: the first leads, the others
    /// are its parameters (`RegEntry::lead`).
    pub(crate) fn local_regs(&mut self, regs: Vec<(RegKey, Value)>) {
        self.local_regs_as(regs, false);
    }

    /// As [`local_regs`], each write a yielding choice when `yielding` (a field's).
    pub(crate) fn local_regs_as(&mut self, regs: Vec<(RegKey, Value)>, yielding: bool) {
        let lead = regs.first().map(|r| r.0.clone());
        for (i, (key, value)) in regs.into_iter().enumerate() {
            let old = self.reg_state(&key);
            let old_at = self.shown_stamp(&key);
            let stood = self.stands(&key, old.1);
            let first = self.reg(&key).map_or(0, |r| r.writes.len() as u32);
            let before = self.open_entry(&key).map(|e| (e.ops.len(), e.seen));
            let write = if yielding {
                crate::op::Write::Yielding {
                    value,
                    seen: Box::new(self.local_vv()),
                }
            } else {
                crate::op::Write::Choice(value)
            };
            let counter = self.write_reg(&key, write);
            self.made(Made::Wrote(key.clone(), before));
            let seen = self.reg(&key).map_or(0, |r| r.writes.len() as u32);
            self.undo_record_reg(RegEntry {
                key,
                old,
                stood,
                old_at,
                ops: vec![counter],
                first,
                seen,
                lead: lead.clone().filter(|_| i > 0),
            });
        }
    }

    /// A local move of the sections of `heads` to `to` (the move rule, `Doc::plan_move`): one
    /// `Move`, one register entry of the open group a head, what each showed before for its undo.
    pub(crate) fn local_move(
        &mut self,
        heads: &[Id],
        to: crate::sections::Destination,
    ) -> Result<(), Error> {
        // Checked before anything is written: a move refused writes no pin.
        self.plan_move(heads, to)?;
        // FORMAT 4: the undone splits derived from a section this move takes that are shown in
        // another paragraph than the one they were cut from, and the sections following a head it
        // names that are shown in another paragraph than that head (with their own followers),
        // stay where they are shown: each is pinned first, the last shown first, by a move of it
        // alone to right before the section shown after it.
        let pins = self.followers_to_pin(heads);
        if pins.is_empty() {
            let (links, releases, causes) = self.links_of_move(heads);
            return self.local_move_one(heads, to, links, releases, causes);
        }
        let mark = self.txn_mark();
        for (f, follower) in pins {
            let to_f = match self.next_section(Some(f)) {
                Some(n) => crate::sections::Destination::Before(n),
                None => crate::sections::Destination::End,
            };
            // (A pin of an undone split is a plain move of it alone, tag 13: it releases nothing. A
            // pin of a section that follows releases its links, those its writer has seen.)
            let releases = if follower {
                self.links_to_release(f)
            } else {
                Vec::new()
            };
            let r = self.local_move_one(&[f], to_f, Vec::new(), releases, Vec::new());
            if let Err(e) = r {
                self.take_back_to(mark);
                return Err(e);
            }
        }
        let (links, releases, causes) = self.links_of_move(heads);
        if let Err(e) = self.local_move_one(heads, to, links, releases, causes) {
            self.take_back_to(mark);
            return Err(e);
        }
        Ok(())
    }

    /// FORMAT 4: which heads of a move a writer links (each hidden, its text shown right after
    /// the head named before it), and for each head it names and does not link, the linked
    /// choices of that head it has seen and that no release it has seen takes (released).
    fn links_of_move(&self, heads: &[Id]) -> (Vec<u32>, Vec<Id>, Vec<crate::op::Prefix>) {
        let mut links = Vec::new();
        let mut causes = Vec::new();
        let seen: Vec<usize> = (1..heads.len())
            .filter(|&i| self.links_as_seen(heads[i - 1], heads[i]))
            .collect();
        // (What hides each now, asked for all of them in one pass: a hidden head always has a cause.)
        let asked: Vec<Id> = seen.iter().map(|&i| heads[i]).collect();
        for (&i, cs) in seen.iter().zip(self.causes_of_many(&asked)) {
            #[cfg(debug_assertions)]
            assert_eq!(
                cs,
                self.causes_of(heads[i]),
                "the causes asked at once are the causes asked one by one"
            );
            if cs.is_empty() {
                continue;
            }
            links.push(i as u32);
            causes.push(cs.into());
        }
        let mut releases = Vec::new();
        for (i, h) in heads.iter().enumerate() {
            if links.binary_search(&(i as u32)).is_err() {
                releases.extend(self.links_to_release(*h));
            }
        }
        // A section that follows a section this move takes (a head it names, or an undone split
        // that goes with one), by a link in force, and that the move does not name is not taken:
        // the move releases its links (those its writer has seen), and it stands where its own
        // place puts it, as it would without links.
        for f in self.followers_left_by_move(heads) {
            releases.extend(self.links_to_release(f));
        }
        releases.sort_unstable();
        releases.dedup();
        (links, releases, causes)
    }

    fn local_move_one(
        &mut self,
        heads: &[Id],
        to: crate::sections::Destination,
        links: Vec<u32>,
        releases: Vec<Id>,
        causes: Vec<crate::op::Prefix>,
    ) -> Result<(), Error> {
        let (prefix, gap, left, right) = self.plan_move(heads, to)?;
        let k = heads.len() as u64;
        let me = self.me;
        if self.vv[me as usize] + k > MAX_ID + 1 {
            return Err(Error::Limit(LimitKind::Counter));
        }
        let keys: Vec<RegKey> = heads
            .iter()
            .map(|h| RegKey::Place {
                peer: self.known_peer(h.peer).expect("a head is known"),
                counter: h.counter,
            })
            .collect();
        type Before = (
            crate::registers::Shown,
            Option<crate::id::Stamp>,
            bool,
            u32,
            Option<(usize, u32)>,
        );
        let before: Vec<Before> = keys
            .iter()
            .map(|key| {
                let old = self.reg_state(key);
                let old_at = self.shown_stamp(key);
                let stood = self.stands(key, old.1);
                let first = self.reg(key).map_or(0, |r| r.writes.len() as u32);
                let open = self.open_entry(key).map(|e| (e.ops.len(), e.seen));
                (old, old_at, stood, first, open)
            })
            .collect();
        let counter = self.vv[me as usize];
        let id = Id::new(self.peer, counter);
        let lamport = self.next_lamport(k);
        let op = Op {
            id,
            lamport,
            body: Body::Move(Box::new(MoveOp {
                order: crate::op::head_order(heads),
                heads: heads.into(),
                prefix,
                gap,
                left,
                right,
                links: links.into(),
                releases: releases.into(),
                causes: causes.into(),
            })),
        };
        self.integrate(op, true);
        for (i, (key, (old, old_at, stood, first, open))) in
            keys.into_iter().zip(before).enumerate()
        {
            self.made(Made::Wrote(key.clone(), open));
            let seen = self.reg(&key).map_or(0, |r| r.writes.len() as u32);
            self.undo_record_reg(RegEntry {
                key,
                old,
                stood,
                old_at,
                ops: vec![counter + i as u64],
                first,
                seen,
                lead: None,
            });
        }
        Ok(())
    }

    pub(crate) fn field_key(&self, embed: Id, key: &str) -> Result<RegKey, Error> {
        self.check_key(key)?;
        let at = self.locate_id(embed).ok_or(Error::UnknownElement(embed))?;
        if !self.piece(at).embed {
            return Err(Error::NotAnEmbed(embed));
        }
        Ok(RegKey::Field {
            peer: self.piece(at).peer,
            counter: embed.counter,
            key: self.key(key),
        })
    }

    pub(crate) fn map_key(&self, map: &str, key: &str) -> Result<RegKey, Error> {
        self.check_key(map)?;
        self.check_key(key)?;
        Ok(RegKey::Map {
            map: self.key(map),
            key: self.key(key),
        })
    }

    // ----- integration ---------------------------------------------------------

    /// Integrates a ready operation (its causes are integrated; its counter is
    /// the next of its peer). `local`: made here, and settled at once; what
    /// arrives is settled when all of an import is integrated
    /// ([`Doc::settle`]).
    pub(crate) fn integrate(&mut self, op: Op, local: bool) {
        let p = self.peer_idx(op.id.peer);
        debug_assert_eq!(op.id.counter, self.vv[p as usize]);
        self.vv[p as usize] = op.end();
        self.max_lamport = self.max_lamport.max(op.lamport + op.len() - 1);
        if p != self.me {
            self.my_vv = None;
        }
        let tag = op.tag();
        if tag == 1 && !local {
            self.integrate_text(p, op);
            return;
        }
        let rec = self.log.push(p, op);
        if local {
            self.made(Made::Op { rec });
        }
        match tag {
            2 => self.integrate_insert(rec, 0),
            3 | 17 => {
                let targets = match &self.log.get(rec).body {
                    Body::Delete { targets, .. } => targets.to_vec(),
                    _ => Vec::new(),
                };
                self.note_deletion(&targets, true);
                // FORMAT 4: the roots it repeats, and whether it names a head (a writer finds the
                // deletions that hide a head among those).
                self.note_repeats(rec);
                if self.names_a_head(&targets) {
                    self.sections.head_dels.push(rec);
                }
            }
            4 => self.integrate_mark(rec, local),
            5 | 6 | 8 | 9 | 14 | 15 => self.integrate_reg(rec),
            7 => self.integrate_undo(rec),
            13 | 16 => self.integrate_move(rec),
            _ => {}
        }
        if local {
            self.settle();
        }
        self.sweep_sets();
    }

    // ----- settling ------------------------------------------------------------
    //
    // Whether an element is visible and a mark is on depends on the undo counts and
    // on the deletions in force, and nothing of an integration depends on that. So an import notes what changed and
    // settles it once at its end: an update that deletes a whole document, or
    // turns an operation on and off, a thousand times costs its operations and
    // one pass over the document.

    /// Notes one more (or one less) deletion in force of every element of
    /// `targets`.
    pub(crate) fn note_deletion(&mut self, targets: &[IdRange], add: bool) {
        for r in targets {
            if let Some(q) = self.known_peer(r.start.peer) {
                let by = if add { 1 } else { -1 };
                self.dirty_dels.push((q, r.start.counter, r.end(), by));
            }
        }
    }

    /// Brings the pieces and the marks up to date with the undo counts and
    /// deletions noted.
    pub(crate) fn settle(&mut self) {
        if !self.dirty_counts.is_empty() {
            let mut ranges = std::mem::take(&mut self.dirty_counts);
            ranges.sort_unstable();
            let mut merged: Vec<(u32, u64, u64)> = Vec::with_capacity(ranges.len());
            for (q, a, b) in ranges {
                match merged.last_mut() {
                    Some(l) if l.0 == q && a <= l.2 => l.2 = l.2.max(b),
                    _ => merged.push((q, a, b)),
                }
            }
            for (q, a, b) in merged {
                self.settle_counts(q, a, b);
            }
        }
        self.settle_deletions();
        self.settle_sections();
    }

    /// The operations of peer `q` in counters `a .. b`, whose undo counts changed.
    fn settle_counts(&mut self, q: u32, a: u64, b: u64) {
        for r in self.log.range(q, a, b) {
            let op = self.log.get(r);
            let (s, e) = (a.max(op.id.counter), b.min(op.end()));
            let first = op.id.counter;
            match op.tag() {
                1 | 2 => {
                    for (s, e, n) in self.count_segments(q, s, e) {
                        self.set_inserted(q, s, e, n % 2 == 0);
                    }
                }
                3 | 17 => {
                    let on = self.count_at(q, first).is_multiple_of(2);
                    let changed = match on {
                        true => self.dels_off.remove(&r),
                        false => self.dels_off.insert(r),
                    };
                    if changed {
                        let Body::Delete { targets, .. } = &self.log.get(r).body else {
                            continue;
                        };
                        let targets = targets.clone();
                        self.note_deletion(&targets, on);
                    }
                }
                4 => {
                    let on = self.count_at(q, first).is_multiple_of(2);
                    if let Some(&mi) = self.mark_of.get(&(q, first)) {
                        self.set_mark_on(mi, on);
                    }
                }
                // (A register shows its last write, withdrawn or not.)
                _ => {}
            }
        }
    }

    /// Turns the insertions of the elements `s .. e` of peer `q` on or off.
    fn set_inserted(&mut self, q: u32, s: u64, e: u64, on: bool) {
        for st in self.pieces_in(q, s, e) {
            let Some(at) = self.locate(q, st) else {
                continue;
            };
            if self.piece(at).ins_on == on {
                continue;
            }
            let was = self.piece(at).visible();
            if was && self.recording() {
                self.change_visible(at, false);
            }
            self.piece_mut(at).ins_on = on;
            self.rope.refresh(at.0);
            if !was && self.piece(at).visible() && self.recording() {
                self.change_visible(at, true);
            }
            // A head's key may be derived while its insertion is off (`sections.rs`).
            if self.piece(at).head() {
                let p = *self.piece(at);
                self.section_dirty((p.peer, p.counter));
                self.note_off_cut((p.peer, p.counter));
            }
        }
        // What was copied of them follows (DESIGN.md, "Copies").
        self.copies_follow(q, s, e, on);
    }

    /// The deletions noted: how many more (or fewer) of them each element has,
    /// all of them together.
    pub(crate) fn settle_deletions(&mut self) {
        let mut noted = std::mem::take(&mut self.dirty_dels);
        if noted.is_empty() {
            return;
        }
        // FORMAT 4: a linked head named by a deletion noted, whatever the net change (one
        // deletion going and another coming changes what hides it, not how many do): found by a
        // range of ids in the ordered set of those heads, never by a pass over the pieces. (A
        // target walk reads no deletion.)
        if !self.sections.linked_heads.is_empty() {
            let mut hs: Vec<crate::sections::HeadRef> = Vec::new();
            for &(q, a, b, _) in &noted {
                hs.extend(self.sections.linked_heads.range((q, a)..(q, b)).copied());
            }
            for h in hs {
                self.section_dirty(h);
            }
        }
        noted.sort_unstable();
        let disjoint = noted
            .windows(2)
            .all(|w| w[0].0 != w[1].0 || w[0].2 <= w[1].1);
        if disjoint {
            for (q, a, b, d) in noted {
                self.add_deletions(q, a, b, d);
            }
            return;
        }
        // Where the number of deletions changes, per peer.
        let mut edges: Vec<(u32, u64, i64)> = Vec::with_capacity(2 * noted.len());
        for (q, a, b, d) in noted {
            edges.push((q, a, d));
            edges.push((q, b, -d));
        }
        edges.sort_unstable();
        let mut now = 0i64;
        for i in 0..edges.len() {
            let (q, at, d) = edges[i];
            now += d;
            if let Some(&(nq, next, _)) = edges.get(i + 1)
                && nq == q
                && next > at
                && now != 0
            {
                self.add_deletions(q, at, next, now);
            }
        }
    }

    /// `by` more deletions of the elements `a .. b` of peer `q`.
    fn add_deletions(&mut self, q: u32, a: u64, b: u64, by: i64) {
        for s in self.pieces_in(q, a, b) {
            let Some(at) = self.locate(q, s) else {
                continue;
            };
            let p = *self.piece(at);
            let dels = (p.dels as i64 + by).clamp(0, u32::MAX as i64) as u32;
            let (was, is) = (p.visible(), p.ins_on && p.src_on && dels == 0);
            if was && !is && self.recording() {
                self.change_visible(at, false);
            }
            self.piece_mut(at).dels = dels;
            if was == is {
                continue;
            }
            self.rope.refresh(at.0);
            if is && self.recording() {
                self.change_visible(at, true);
            }
        }
    }

    /// Integrates another replica's text: a run that goes on (a peer's typing
    /// that arrives a keystroke at a time) goes on in the log, too.
    fn integrate_text(&mut self, p: u32, op: Op) {
        let prev = self.log.last_of(p).filter(|&r| {
            let last = self.log.get(r);
            let Body::Text {
                len: _,
                left,
                right,
                rv,
                ins,
                text,
            } = &op.body
            else {
                return false;
            };
            let (seen, marks) = (&ins.seen, &ins.marks);
            ins.copies.is_empty()
                && last.end() == op.id.counter
                && *left == Some(Id::new(op.id.peer, op.id.counter - 1))
                && last.lamport + last.len() <= op.lamport
                && goes_on(last, *right, *rv, seen, marks)
                && self.run_takes(last, text.len())
        });
        let (rec, skip) = match prev {
            Some(r) => {
                let n = op.len();
                let last = self.log.get_mut(r);
                let skip = last.len();
                if let (Body::Text { text, len, .. }, Body::Text { text: t, .. }) =
                    (&mut last.body, &op.body)
                {
                    // (A run holds at most `RUN_MAX` bytes.)
                    *len += n as u32;
                    let mut s = std::mem::take(text).into_string();
                    s.reserve_exact(t.len());
                    s.push_str(t);
                    *text = s.into_boxed_str();
                }
                (r, skip)
            }
            None => (self.log.push(p, op), 0),
        };
        self.integrate_insert(rec, skip);
        self.sweep_sets();
    }

    /// The list place of the left origin of a piece's first element (`None`: the start).
    fn origin_left_lp(&self, p: &Piece) -> Option<LPos> {
        let op = self.log.get(p.rec);
        let left = if p.counter == op.id.counter {
            match &op.body {
                Body::Text { left, .. } | Body::Embed { left, .. } => *left,
                _ => None,
            }
        } else {
            Some(Id::new(op.id.peer, p.counter - 1))
        };
        left.and_then(|id| self.lp_of(id))
    }

    /// The list place of a piece's right origin (`LEND`: the end).
    fn origin_right_lp(&self, p: &Piece) -> LPos {
        match &self.log.get(p.rec).body {
            Body::Text { right, .. } | Body::Embed { right, .. } => match right {
                None => LEND,
                Some(id) => self.lp_of(*id).unwrap_or(LEND),
            },
            _ => LEND,
        }
    }

    /// YjsMod's integration (FugueMax's order): where an element with these
    /// origins goes, as a place in the list (FORMAT.md's scan; the list's order is the
    /// rope's until a section leaves its place, `sections.rs`). Only elements concurrent
    /// with it are scanned, a piece at a time. An origin is compared by its id first, and
    /// by its place only when the ids differ (in a run of siblings they mostly do not, or
    /// the right origin is the next element).
    fn scan(
        &self,
        left: Option<LPos>,
        right: LPos,
        origins: (Option<Id>, Option<Id>),
        new: Id,
    ) -> LPos {
        let mut i = self.lp_after(left);
        if i == LEND || i >= right {
            return i;
        }
        let Some((mut at, mut k)) = self.at_lp(i) else {
            return i;
        };
        let mut dest = i;
        let mut scanning = false;
        loop {
            if !scanning {
                dest = i;
            }
            if i == LEND || i >= right {
                break;
            }
            let p = *self.piece(at);
            let op = self.log.get(p.rec);
            let (o_left, o_right) = match &op.body {
                Body::Text { left, right, .. } | Body::Embed { left, right, .. } => (*left, *right),
                _ => (None, None),
            };
            let next = self.list_next_piece(at);
            // The place after the piece (the start of the next section in the list when it
            // ends its own).
            let end = self.lp_norm((i.0, i.1 - k as u64 + p.len as u64));
            let o_left = if p.counter + k as u64 > op.id.counter {
                Some(Id::new(op.id.peer, p.counter + k as u64 - 1))
            } else {
                o_left
            };
            let ol: Option<LPos> = if k > 0 {
                Some((i.0, i.1 - 1))
            } else if o_left == origins.0 {
                left
            } else {
                o_left.and_then(|id| self.lp_of(id))
            };
            if ol < left {
                break;
            }
            if ol == left {
                let or = if o_right == origins.1 {
                    right
                } else if o_right.is_some() && o_right == next.map(|n| self.elem_id(n, 0)) {
                    end
                } else {
                    o_right.map_or(LEND, |id| self.lp_of(id).unwrap_or(LEND))
                };
                if or < right {
                    scanning = true;
                } else if or == right {
                    let oid = self.elem_id(at, k);
                    if (new.peer, new.counter) < (oid.peer, oid.counter) {
                        break;
                    }
                    scanning = false;
                } else {
                    scanning = false;
                }
            }
            // The rest of the piece is typed after its own first element: it goes
            // with it.
            if end >= right {
                i = right;
                continue;
            }
            i = end;
            k = 0;
            match next {
                Some(n) => at = n,
                None => {
                    // The end of the list.
                    if !scanning {
                        dest = i;
                    }
                    break;
                }
            }
        }
        dest
    }

    /// The piece after the one at `at` in the rope.
    pub(crate) fn next_piece(&self, at: (u32, usize)) -> Option<(u32, usize)> {
        if at.1 + 1 < self.rope.leaves[at.0 as usize].pieces.len() {
            return Some((at.0, at.1 + 1));
        }
        let mut l = self.rope.next(at.0);
        while let Some(li) = l {
            if !self.rope.leaves[li as usize].pieces.is_empty() {
                return Some((li, 0));
            }
            l = self.rope.next(li);
        }
        None
    }

    pub(crate) fn insert_at_index(&mut self, dest: u64, piece: Piece) -> (u32, usize) {
        match self.at_index(dest) {
            None => {
                let last = self.rope.last();
                let n = self.rope.leaves[last as usize].pieces.len();
                self.place_piece(last, n, piece)
            }
            Some((at, k)) => {
                let at = if k > 0 { self.split_piece(at, k) } else { at };
                self.place_piece(at.0, at.1, piece)
            }
        }
    }

    /// Places the elements of operation `rec` from its `skip`-th on.
    fn integrate_insert(&mut self, rec: u32, skip: u64) {
        let op = self.log.get(rec);
        let id = Id::new(op.id.peer, op.id.counter + skip);
        let n = op.len() - skip;
        let (first, right, rv, seen, marks, embed, byte_start, bytes, utf16) = match &op.body {
            Body::Text {
                len: _,
                left,
                right,
                rv,
                ins,
                text,
            } => {
                let (seen, marks) = (&ins.seen, &ins.marks);
                let at = match skip {
                    0 => 0,
                    k => text
                        .char_indices()
                        .nth(k as usize)
                        .map_or(text.len(), |x| x.0),
                };
                let t = &text[at..];
                (
                    *left,
                    *right,
                    *rv,
                    seen.clone(),
                    marks.clone(),
                    false,
                    at as u32,
                    t.len() as u32,
                    t.encode_utf16().count() as u32,
                )
            }
            Body::Embed {
                left,
                right,
                rv,
                ins,
                ..
            } => (
                *left,
                *right,
                *rv,
                ins.seen.clone(),
                ins.marks.clone(),
                true,
                0,
                1,
                1,
            ),
            _ => return,
        };
        // A head whose positions all exist and are few enough; else a plain embed (FORMAT.md,
        // version 3: the same on every replica).
        let head = match &op.body {
            Body::Embed { parts, .. } if parts.head.is_some() => {
                let prefix = parts.head.as_ref().map_or(&[][..], |p| &p[..]);
                prefix.len() < crate::sections::MAX_KEY
                    && prefix.iter().all(|x| {
                        self.known_peer(x.peer)
                            .is_some_and(|q| self.sections.positions.contains_key(&(q, x.counter)))
                    })
            }
            _ => false,
        };
        let left = match skip {
            0 => first,
            _ => Some(Id::new(id.peer, id.counter - 1)),
        };
        let p = self.peer_idx(id.peer);
        // Every reference must be an element, else the operation is inert.
        let mut locs = [None, None, None];
        for (i, r) in [left, right, rv].into_iter().enumerate() {
            if let Some(r) = r {
                match self.locate_id(r) {
                    Some(at) => locs[i] = Some(at),
                    None => return,
                }
            }
        }
        let left_lp: Option<LPos> = left.and_then(|l| self.lp_of(l));
        let right_lp: LPos = right.map_or(LEND, |r| self.lp_of(r).unwrap_or(LEND));
        if left_lp >= Some(right_lp) {
            return;
        }
        // Origins no writer of this crate makes (section 8 of DESIGN.md): the
        // right origin's own left origin, or the left origin's own right
        // origin, strictly between the two.
        if let Some(at) = locs[1] {
            let rp = *self.piece(at);
            let rk = right.map_or(0, |r| r.counter - rp.counter);
            let ol = if rk > 0 {
                Some((right_lp.0, right_lp.1 - 1))
            } else {
                self.origin_left_lp(&rp)
            };
            if ol > left_lp && ol < Some(right_lp) {
                return;
            }
        }
        if let Some(at) = locs[0] {
            let lp = *self.piece(at);
            let or = self.origin_right_lp(&lp);
            if Some(or) > left_lp && or < right_lp {
                return;
            }
        }
        let dest = self.scan(left_lp, right_lp, (left, right), id);
        let explicit = self.intern_mset(marks);
        let parts = self.arriving_overlay(rec, id.counter, &seen, left, rv);
        let overlay = parts[0].1;
        let ins_on = self.count_at(p, id.counter).is_multiple_of(2);
        let piece = Piece {
            peer: p,
            counter: id.counter,
            len: n as u32,
            rec,
            // (A head's piece is marked there: an embed has no text.)
            byte_start: if head { crate::rope::HEAD } else { byte_start },
            bytes,
            utf16,
            embed,
            ins_on,
            src_on: true,
            dels: 0,
            explicit,
            overlay,
            reads_more: false,
        };
        // A run that goes on is the piece before it, longer, when nothing stands
        // between and their states agree.
        let joined = skip > 0
            && parts.len() == 1
            && dest == self.lp_after(left_lp)
            && locs[0].is_some_and(|at| {
                let l = *self.piece(at);
                let joins = l.rec == rec
                    && l.end() == id.counter
                    && l.ins_on == ins_on
                    && l.src_on
                    && l.dels == 0
                    && l.overlay == overlay
                    && !l.reads_more
                    && l.explicit == explicit
                    && l.len + n as u32 <= PIECE_MAX;
                if joins {
                    let l = self.piece_mut(at);
                    l.len += n as u32;
                    l.bytes += bytes;
                    l.utf16 += utf16;
                    self.rope.refresh(at.0);
                }
                joins
            });
        if joined {
            if ins_on
                && self.recording()
                && let Some(at) = locs[0]
            {
                // Only what is new of the piece.
                let l = *self.piece(at);
                let k = (id.counter - l.counter) as u32;
                let m = self.unit_m();
                let pos = self.before_piece(at).get(m) + self.units_of_first(&l, k, m);
                let len = match m {
                    M::Utf8 => bytes as usize,
                    M::Utf16 => utf16 as usize,
                    _ => n as usize,
                };
                let t = self.piece_text(&l);
                let text = t[t.len() - bytes as usize..].to_string();
                self.push_change(Change::Insert {
                    at: pos as usize,
                    len,
                    content: Content::Text {
                        elems: IdRange::new(id, n),
                        text,
                    },
                });
            }
            return;
        }
        let at = self.insert_at_lp(dest, piece);
        if head {
            self.head_made((p, id.counter));
        }
        if skip == 0 {
            self.add_deps(left, rv, rec);
        }
        self.cap_piece(at);
        for w in parts.windows(2) {
            for st in self.pieces_in(p, w[0].0, w[1].0) {
                if let Some(at) = self.locate(p, st) {
                    self.piece_mut(at).overlay = w[1].1;
                }
            }
        }
        // An operation turned off in part (its undo came first) has pieces of
        // its own for the parts.
        let end = id.counter + n;
        for (a, b, count) in self.count_segments(p, id.counter, end) {
            if (count % 2 == 0) != ins_on {
                for st in self.pieces_in(p, a, b) {
                    if let Some(at) = self.locate(p, st) {
                        self.piece_mut(at).ins_on = !ins_on;
                        self.rope.refresh(at.0);
                    }
                }
            }
        }
        // What it copies (a copy of a root that is off is off).
        self.note_copies(rec, id.counter);
        if self.recording() {
            let mut c = id.counter;
            while c < end {
                let Some(at) = self.locate(p, c) else { break };
                if self.piece(at).visible() {
                    self.change_visible(at, true);
                }
                c = self.piece(at).end();
            }
        }
    }

    /// A move: its positions in its gap's list and its choices of its heads' keys, or nothing
    /// when it is without effect (FORMAT.md, version 3: a head that is no head, a gap that is
    /// no head, positions that do not exist, keys past the depth, origins without effect).
    fn integrate_move(&mut self, rec: u32) {
        let op = self.log.get(rec);
        let Body::Move(m) = &op.body else {
            return;
        };
        let (heads, prefix, gap) = (&m.heads, &m.prefix, &m.gap);
        let is_pos = |d: &Doc, x: &Id| {
            d.known_peer(x.peer)
                .is_some_and(|q| d.sections.positions.contains_key(&(q, x.counter)))
        };
        let heads_ok = heads.iter().all(|h| {
            self.known_peer(h.peer)
                .is_some_and(|q| self.is_head_ref((q, h.counter)))
        });
        let deep = prefix.len() + 2 > crate::sections::MAX_KEY;
        if !heads_ok || deep || !prefix.iter().all(|x| is_pos(self, x)) {
            return;
        }
        let Some(g) = self.gap_of(*gap) else {
            return;
        };
        if !self.place_positions(g, rec) {
            return;
        }
        self.sections.moved.insert(rec);
        self.integrate_reg(rec);
        self.note_links(rec);
    }

    /// The mark operations that cover an arriving insertion (the elements of
    /// `rec` from counter `from` on) typed between `left` and `rv`: those that
    /// cover its neighbours, are not in its past and whose rule its neighbours
    /// satisfy. The set of each part, with where the part ends (one part, but
    /// where a mark stops inside it).
    fn arriving_overlay(
        &mut self,
        rec: u32,
        from: u64,
        seen: &Vv,
        left: Option<Id>,
        rv: Option<Id>,
    ) -> Vec<(u64, u32)> {
        let end = self.log.get(rec).end();
        let peer = self.log.get(rec).id.peer;
        let set_of = |d: &Doc, id: Option<Id>| {
            id.and_then(|id| d.locate_id(id))
                .map_or(0, |at| d.piece(at).overlay)
        };
        let (lo, ro) = (set_of(self, left), set_of(self, rv));
        if lo == 0 && ro == 0 {
            return vec![(end, 0)];
        }
        let mut cand: Vec<u32> = self.sets.list(lo);
        if ro != lo {
            cand.extend(self.sets.list(ro));
            cand.sort_unstable();
            cand.dedup();
        }
        // Each with where it ends.
        let mut to: Vec<(u32, u64)> = Vec::with_capacity(cand.len());
        for s in cand {
            let m = self.mark_at(s);
            let mo = self.marks[m as usize];
            if mo.stamp.peer == peer || vv_get(seen, mo.stamp.peer) > mo.stamp.counter {
                continue;
            }
            let (cl, cr) = (self.carries(left, m), self.carries(rv, m));
            let e = self.reached(rec, from, &mo, cl, cr);
            if e > from {
                to.push((s, e));
            }
        }
        let mut cuts: Vec<u64> = to.iter().map(|x| x.1).filter(|e| *e < end).collect();
        cuts.push(end);
        cuts.sort_unstable();
        cuts.dedup();
        cuts.into_iter()
            .map(|cut| {
                let slots: Vec<u32> = to.iter().filter(|x| x.1 >= cut).map(|x| x.0).collect();
                (cut, self.sets.of(&slots))
            })
            .collect()
    }

    /// A change of visibility of the piece at `at` (already made), recorded.
    pub(crate) fn change_visible(&mut self, at: (u32, usize), now_visible: bool) {
        let p = *self.piece(at);
        let m = self.unit_m();
        let pos = self.before_piece(at).get(m) as usize;
        let len = match m {
            M::Utf8 => p.bytes as usize,
            M::Utf16 => p.utf16 as usize,
            _ => p.len as usize,
        };
        let id = Id::new(self.peers[p.peer as usize], p.counter);
        if now_visible {
            let content = if p.embed {
                Content::Embed { id }
            } else {
                Content::Text {
                    elems: IdRange::new(id, p.len as u64),
                    text: self.piece_text(&p).to_string(),
                }
            };
            self.push_change(Change::Insert {
                at: pos,
                len,
                content,
            });
        } else {
            self.push_change(Change::Delete {
                at: pos,
                len,
                elems: IdRange::new(id, p.len as u64),
            });
        }
    }

    /// A slot for a mark operation of peer `p` (its slots come in blocks of its
    /// own, so that sets which differ in one peer's operations share the rest).
    fn take_slot(&mut self, p: u32) -> u32 {
        let next = &mut self.slot_next[p as usize];
        if next.is_multiple_of(LEAF) {
            *next = self.slots.len() as u32 * LEAF;
            self.slots.push(Vec::new());
        }
        let s = *next;
        *next += 1;
        s
    }

    fn integrate_mark(&mut self, rec: u32, local: bool) {
        let op = self.log.get(rec);
        let (key, rule, reach, direct) = match &op.body {
            Body::Mark(m) => (m.key.clone(), m.rule, m.reach, m.direct.clone()),
            _ => return,
        };
        let id = op.id;
        let stamp = op.stamp();
        let p = self.peer_idx(id.peer);
        let m = self.marks.len() as u32;
        let on = self.count_at(p, id.counter).is_multiple_of(2);
        let n = self.mark_keys.len() as u32;
        let key_no = *self.mark_keys.entry(key).or_insert(n);
        if key_no as usize == self.key_ops.len() {
            self.key_ops.push(0);
        }
        self.key_ops[key_no as usize] += 1;
        let slot = self.take_slot(p);
        self.slots[(slot / LEAF) as usize].push(m);
        self.marks.push(MarkOp {
            stamp,
            key_no,
            slot,
            rec,
            rule,
            reach,
            on,
        });
        self.mark_of.insert((p, id.counter), m);
        self.marks_seen[p as usize] = id.counter + 1;
        if p != self.me {
            self.my_seen = None;
        }
        let mut memo: HashMap<u32, u32> = HashMap::new();
        for r in &direct {
            let Some(q) = self.known_peer(r.start.peer) else {
                continue;
            };
            for s in self.pieces_in(q, r.start.counter, r.end()) {
                self.cover_piece(q, s, m, &mut memo);
            }
        }
        if !local {
            self.cover_concurrent(m, &mut memo);
        }
    }

    /// Adds mark operation `m` to the piece of `(q, s)`: it covers it, so the piece and
    /// the copies made of it read it.
    fn cover_piece(&mut self, q: u32, s: u64, m: u32, memo: &mut HashMap<u32, u32>) {
        let Some(at) = self.locate(q, s) else {
            return;
        };
        let piece = *self.piece(at);
        let slot = self.marks[m as usize].slot;
        let ov = match memo.get(&piece.overlay) {
            Some(x) => *x,
            None => {
                let x = self.sets.with(piece.overlay, slot);
                memo.insert(piece.overlay, x);
                x
            }
        };
        if ov == piece.overlay {
            return;
        }
        let was = self.vset_of(&piece);
        self.piece_mut(at).overlay = ov;
        let mut work = Vec::new();
        let mut vmemo = HashMap::new();
        self.read_one(at, was, m, &mut vmemo, &mut work);
        self.read_on(work, m, &mut vmemo);
    }

    /// The pieces of `work` read mark operation `m` (what they are copies of reads it): so do
    /// the copies made of them, and theirs (DESIGN.md, "Copies").
    fn read_on(&mut self, mut work: Vec<(u32, u64, u64)>, m: u32, memo: &mut HashMap<u32, u32>) {
        while let Some((q, a, b)) = work.pop() {
            for st in self.pieces_in(q, a, b) {
                if let Some(at) = self.locate(q, st) {
                    let was = self.vset_of(self.piece(at));
                    self.read_one(at, was, m, memo, &mut work);
                }
            }
        }
    }

    /// The piece at `at`, which read the mark operations of `was`, reads `m` too: recorded as
    /// a change of its value where it shows one; the copies made of its elements are put on
    /// `work` (what read it already has copies that read it).
    fn read_one(
        &mut self,
        at: (u32, usize),
        was: u32,
        m: u32,
        memo: &mut HashMap<u32, u32>,
        work: &mut Vec<(u32, u64, u64)>,
    ) {
        let slot = self.marks[m as usize].slot;
        let vs = match memo.get(&was) {
            Some(x) => *x,
            None => {
                let x = self.sets.with(was, slot);
                memo.insert(was, x);
                x
            }
        };
        if vs == was {
            return;
        }
        self.set_vset(at, vs);
        let piece = *self.piece(at);
        if !self.made_of.is_empty() {
            work.extend(self.copies_reading(m, piece.peer, piece.counter, piece.end()));
        }
        if !piece.visible() || !self.recording() {
            return;
        }
        let MarkOp {
            key_no, on, stamp, ..
        } = self.marks[m as usize];
        // (The first operation of its key has nothing to win against.)
        let before = match self.key_ops[key_no as usize] {
            1 => None,
            _ => self.winner(was, key_no),
        };
        let wins = on && before.is_none_or(|w| stamp > self.marks[w as usize].stamp);
        self.remember_winner(vs, key_no, if wins { Some(m) } else { before });
        if wins {
            let body = self.mark_body(&self.marks[m as usize]);
            let (key, new) = (body.key.clone(), body.value.clone());
            let old = self.value_by(piece.explicit, &key, before);
            if old != new {
                self.change_format(at, key, new);
            }
        }
    }

    /// Records that mark `key` has another value on the piece at `at`.
    fn change_format(&mut self, at: (u32, usize), key: Arc<str>, value: Value) {
        let p = *self.piece(at);
        let m = self.unit_m();
        let pos = self.before_piece(at).get(m) as usize;
        let len = match m {
            M::Utf8 => p.bytes as usize,
            M::Utf16 => p.utf16 as usize,
            _ => p.len as usize,
        };
        let c = Change::Format {
            at: pos,
            len,
            elems: IdRange::new(
                Id::new(self.peers[p.peer as usize], p.counter),
                p.len as u64,
            ),
            key,
            value,
        };
        self.push_change_of(c, !p.embed);
    }

    /// Whether mark operation `m` reaches through the element `id` what is
    /// inserted beside it: it covers it, and does not stop at it.
    fn carries(&self, id: Option<Id>, m: u32) -> bool {
        let Some(id) = id else { return false };
        let Some(at) = self.locate_id(id) else {
            return false;
        };
        let mo = &self.marks[m as usize];
        self.sets.has(self.piece(at).overlay, mo.slot) && !self.stops_at(id, at, mo)
    }

    /// Whether mark operation `mo` ends at the element `id` (which it may cover).
    fn stops_at(&self, id: Id, at: (u32, usize), mo: &MarkOp) -> bool {
        let p = self.piece(at);
        if p.embed {
            return mo.reach == Reach::Seen;
        }
        let stops = self.mark_body(mo).stops;
        if stops.is_empty() {
            return false;
        }
        let t = self.piece_text(p);
        let k = (id.counter - p.counter) as usize;
        let c = if p.bytes == p.len {
            t.as_bytes().get(k).map(|b| *b as char)
        } else {
            t.chars().nth(k)
        };
        c.is_some_and(|c| stops.contains(c))
    }

    /// Where a mark that stops at `stops`, coming from the left into the text of
    /// operation `rec` at counter `from`, ends: after the first of them (covered
    /// itself), or at the end.
    fn reach_in(&self, rec: u32, from: u64, stops: &str) -> u64 {
        let op = self.log.get(rec);
        match &op.body {
            Body::Text { text, .. } if !stops.is_empty() => text
                .chars()
                .enumerate()
                .skip((from - op.id.counter) as usize)
                .find(|(_, c)| stops.contains(*c))
                .map_or(op.end(), |(i, _)| op.id.counter + i as u64 + 1),
            _ => op.end(),
        }
    }

    /// What of the elements `s .. end` of insertion `rec` a mark operation whose
    /// rule and stops these are covers, coming from its neighbours (`l`, `r`:
    /// it reaches through them): up to here (`s`: nothing).
    fn reached(&self, rec: u32, s: u64, mo: &MarkOp, l: bool, r: bool) -> u64 {
        let op = self.log.get(rec);
        if op.tag() == 2 {
            // No mark grows over an embed (a block somebody added after a bold
            // one): it takes the marks it is strictly inside.
            let inside = mo.reach == Reach::Inside && l && r;
            return if inside { op.end() } else { s };
        }
        if !reaches(mo.rule, l, r) {
            return s;
        }
        if r && matches!(mo.rule, Expand::Before | Expand::Both) {
            return op.end();
        }
        self.reach_in(rec, s, self.mark_body(mo).stops)
    }

    fn push_dependents(&self, q: u32, s: u64, e: u64, heap: &mut BinaryHeap<Reverse<(u32, u64)>>) {
        for r in self.deps.range(q, s, e) {
            heap.push(Reverse((r, 0)));
        }
    }

    /// Where a walk over what mark operation `m` covers begins: its direct
    /// ranges, and the insertions typed beside them (or going on past what its
    /// writer had of them).
    fn walk_from(&self, m: u32) -> WalkStart {
        let mo = &self.marks[m as usize];
        let body = self.mark_body(mo);
        let mp = self.known_peer(mo.stamp.peer);
        let mut direct_at: Vec<(u32, u64, u64)> = Vec::new();
        let mut heap = BinaryHeap::new();
        for r in body.direct {
            let Some(q) = self.known_peer(r.start.peer) else {
                continue;
            };
            let (s, e) = (r.start.counter, r.end());
            direct_at.push((q, s, e));
            self.push_dependents(q, s, e, &mut heap);
            if Some(q) != mp
                && e == vv_get(body.vv, r.start.peer)
                && let Some(r) = self.log.find(q, e)
                && self.log.get(r).id.counter < e
            {
                heap.push(Reverse((r, e)));
            }
        }
        (direct_at, heap)
    }

    /// The part of insertion `r`, from counter `from` on, that mark operation
    /// `m`'s writer had not seen and whose writer had not seen `m`: its peer
    /// index, its counters, and its two neighbours.
    #[allow(clippy::type_complexity)]
    fn concurrent_part(
        &self,
        m: u32,
        r: u32,
        from: u64,
    ) -> Option<(u32, u64, u64, Option<Id>, Option<Id>)> {
        let mo = &self.marks[m as usize];
        let op = self.log.get(r);
        let (left, rv, seen) = match &op.body {
            Body::Text { left, rv, ins, .. } | Body::Embed { left, rv, ins, .. } => {
                (*left, *rv, &ins.seen)
            }
            _ => return None,
        };
        if op.id.peer == mo.stamp.peer || vv_get(seen, mo.stamp.peer) > mo.stamp.counter {
            return None;
        }
        let vv = self.mark_body(mo).vv;
        let s = from.max(vv_get(vv, op.id.peer)).max(op.id.counter);
        if s >= op.end() {
            return None;
        }
        let l = if s == op.id.counter {
            left
        } else {
            Some(Id::new(op.id.peer, s - 1))
        };
        Some((self.known_peer(op.id.peer)?, s, op.end(), l, rv))
    }

    /// Covers the elements integrated before mark operation `m` that its writer
    /// had not seen and its rule reaches: a walk from its direct elements
    /// through the insertions typed next to covered elements, in the log's
    /// order (in which an insertion comes after its neighbours), so that each is
    /// decided once its two neighbours are.
    fn cover_concurrent(&mut self, m: u32, memo: &mut HashMap<u32, u32>) {
        let (_, mut heap) = self.walk_from(m);
        let mut done: HashSet<(u32, u64)> = HashSet::new();
        while let Some(Reverse((r, from))) = heap.pop() {
            let Some((q, s, e, l, rv)) = self.concurrent_part(m, r, from) else {
                continue;
            };
            debug_assert_eq!(e, self.log.get(r).end());
            if !done.insert((r, s)) {
                continue;
            }
            let (cl, cr) = (self.carries(l, m), self.carries(rv, m));
            let to = self.reached(r, s, &self.marks[m as usize], cl, cr);
            if to == s {
                continue;
            }
            for st in self.pieces_in(q, s, to) {
                self.cover_piece(q, st, m, memo);
            }
            self.push_dependents(q, s, to, &mut heap);
        }
    }

    /// The elements mark operation `m` covers, as (peer index, counters): the
    /// same walk, over what the pieces say.
    pub(crate) fn covered_now(&self, m: u32) -> Vec<(u32, u64, u64)> {
        let slot = self.marks[m as usize].slot;
        let (mut out, mut heap) = self.walk_from(m);
        let mut done: HashSet<(u32, u64)> = HashSet::new();
        while let Some(Reverse((r, from))) = heap.pop() {
            let Some((q, s, e, ..)) = self.concurrent_part(m, r, from) else {
                continue;
            };
            // The pieces from `s` on that have it (all, or up to a stop).
            let mut to = s;
            while to < e
                && let Some(at) = self.locate(q, to)
                && self.sets.has(self.piece(at).overlay, slot)
            {
                to = self.piece(at).end();
            }
            let to = to.min(e);
            if to == s || !done.insert((r, s)) {
                continue;
            }
            out.push((q, s, to));
            self.push_dependents(q, s, to, &mut heap);
        }
        out
    }

    // ----- undo counts ------------------------------------------------------------

    pub(crate) fn count_at(&self, q: u32, c: u64) -> u64 {
        self.counts
            .get(q as usize)
            .and_then(|m| m.range(..=c).next_back())
            .filter(|(_, (e, _))| c < *e)
            .map_or(0, |(_, (_, n))| *n)
    }

    /// The counts over `a .. b`, in segments that cover it (0 where none).
    pub(crate) fn count_segments(&self, q: u32, a: u64, b: u64) -> Vec<(u64, u64, u64)> {
        let mut out = Vec::new();
        let Some(map) = self.counts.get(q as usize) else {
            return vec![(a, b, 0)];
        };
        let mut c = a;
        if let Some((_, &(e, n))) = map.range(..=a).next_back()
            && a < e
        {
            let end = e.min(b);
            out.push((a, end, n));
            c = end;
        }
        if c < b {
            for (&s, &(e, n)) in map.range(c..b) {
                if s > c {
                    out.push((c, s, 0));
                }
                let end = e.min(b);
                out.push((s, end, n));
                c = end;
            }
        }
        if c < b {
            out.push((c, b, 0));
        }
        out
    }

    fn set_counts(&mut self, q: u32, a: u64, b: u64, n: u64) {
        // (What registers were found to show may change with it: `Reg::shown`.)
        self.count_epoch += 1;
        let map = &mut self.counts[q as usize];
        if let Some((&s, &(e, x))) = map.range(..a).next_back()
            && e > a
        {
            map.insert(s, (a, x));
            if e > b {
                map.insert(b, (e, x));
            }
        }
        let starts: Vec<u64> = map.range(a..b).map(|(s, _)| *s).collect();
        for s in starts {
            if let Some((e, x)) = map.remove(&s)
                && e > b
            {
                map.insert(b, (e, x));
            }
        }
        map.insert(a, (b, n));
    }

    fn integrate_undo(&mut self, rec: u32) {
        let op = self.log.get(rec);
        let targets = match &op.body {
            Body::Undo { targets } => targets.clone(),
            _ => return,
        };
        let q = self.peer_idx(op.id.peer);
        // A register shows its latest write that stands: those whose choices this turns
        // off or on may show another value.
        let mut flips: Vec<(u64, u64)> = Vec::new();
        for t in targets {
            for (a, b, old) in self.count_segments(q, t.counter, t.counter + t.len) {
                let new = old.max(t.count);
                if new != old && old % 2 != new % 2 {
                    flips.push((a, b));
                }
            }
        }
        let regs = self.registers_of(q, &flips);
        let was: Vec<crate::registers::Shown> = regs.iter().map(|k| self.reg_state(k)).collect();
        // FORMAT 4: a link or a release turned off or on.
        self.dirty_linking(q, &flips);
        let op = self.log.get(rec);
        let targets = match &op.body {
            Body::Undo { targets } => targets.clone(),
            _ => return,
        };
        for t in targets {
            for (a, b, old) in self.count_segments(q, t.counter, t.counter + t.len) {
                let new = old.max(t.count);
                if new == old {
                    continue;
                }
                self.set_counts(q, a, b, new);
                if old % 2 != new % 2 {
                    self.dirty_counts.push((q, a, b));
                }
            }
        }
        self.regs_changed(&regs, &was);
    }

    /// Turns the operations of peer `q` in counters `a .. b` off or on again for
    /// a moment (what their undo counts say stays): registers excepted.
    pub(crate) fn toggle(&mut self, q: u32, a: u64, b: u64, on: bool) {
        for r in self.log.range(q, a, b) {
            let op = self.log.get(r);
            let (s, e) = (a.max(op.id.counter), b.min(op.end()));
            let first = op.id.counter;
            match op.tag() {
                1 | 2 => self.set_inserted(q, s, e, on),
                3 | 17 => {
                    if let Body::Delete { targets, .. } = &op.body {
                        let targets = targets.clone();
                        self.note_deletion(&targets, on);
                    }
                }
                4 => {
                    if let Some(&mi) = self.mark_of.get(&(q, first)) {
                        self.set_mark_on(mi, on);
                    }
                }
                _ => {}
            }
        }
        self.settle_deletions();
    }

    pub(crate) fn set_mark_on(&mut self, mi: u32, on: bool) {
        if self.marks[mi as usize].on == on {
            return;
        }
        if !self.recording() {
            self.marks[mi as usize].on = on;
            self.mark_epoch = self.mark_epoch.wrapping_add(1);
            self.winners.clear();
            return;
        }
        let covered = self.read_by(mi);
        let mo = self.marks[mi as usize];
        let (key, key_no) = (self.mark_body(&mo).key.clone(), mo.key_no);
        // What each piece shows before; then the same after.
        let mut before: Vec<(u32, u64, Value)> = Vec::new();
        for (q, s, e) in covered {
            for st in self.pieces_in(q, s, e) {
                let Some(at) = self.locate(q, st) else {
                    continue;
                };
                let p = *self.piece(at);
                if p.visible() {
                    let w = self.winner(self.vset_of(&p), key_no);
                    before.push((q, st, self.value_by(p.explicit, &key, w)));
                }
            }
        }
        self.marks[mi as usize].on = on;
        self.mark_epoch = self.mark_epoch.wrapping_add(1);
        self.winners.clear();
        for (q, st, old) in before {
            let Some(at) = self.locate(q, st) else {
                continue;
            };
            let p = *self.piece(at);
            let w = self.winner(self.vset_of(&p), key_no);
            let new = self.value_by(p.explicit, &key, w);
            if new != old {
                self.change_format(at, key.clone(), new);
            }
        }
    }

    /// One `Undo` operation of this peer: each range's count raised by one
    /// (odd: off; even: on again).
    pub(crate) fn local_undo_op(&mut self, mut ranges: Vec<(u64, u64)>) {
        let me = self.me;
        ranges.sort_unstable();
        let mut merged: Vec<(u64, u64)> = Vec::with_capacity(ranges.len());
        for (c, len) in ranges {
            match merged.last_mut() {
                Some(l) if c <= l.0 + l.1 => l.1 = l.1.max(c + len - l.0),
                _ => merged.push((c, len)),
            }
        }
        let mut targets = Vec::new();
        for (c, len) in merged {
            for (a, b, n) in self.count_segments(me, c, c + len) {
                targets.push(UndoTarget {
                    counter: a,
                    len: b - a,
                    count: (n + 1).min(MAX_ID),
                });
            }
        }
        if targets.is_empty() {
            return;
        }
        let lamport = self.next_lamport(1);
        let counter = self.vv[me as usize];
        let op = Op {
            id: Id::new(self.peer, counter),
            lamport,
            body: Body::Undo {
                targets: targets.into(),
            },
        };
        self.integrate(op, true);
    }

    /// Which mark operations cover each element, computed naively from the
    /// definition (DESIGN.md 4.5 and 0) over the whole op log, against what the
    /// pieces hold: for the crate's tests (O(marks x elements)).
    #[doc(hidden)]
    pub fn check_marks_naively(&self) -> Result<(), String> {
        for mo in self.marks.iter() {
            let (me, vv) = (mo.id(), self.mark_body(mo).vv);
            let rec = self
                .known_peer(me.peer)
                .and_then(|p| self.log.find(p, me.counter));
            let Some(Body::Mark(m)) = rec.map(|r| &self.log.get(r).body) else {
                return Err("a mark operation that is not in the log".into());
            };
            let direct = &m.direct;
            let in_past = |id: Id| {
                if id.peer == me.peer {
                    id.counter < me.counter
                } else {
                    id.counter < vv_get(vv, id.peer)
                }
            };
            let mut covered: HashSet<Id> = HashSet::new();
            for i in 0..self.log.len() {
                let op = self.log.get(i);
                let (left, rv, seen) = match &op.body {
                    Body::Text { left, rv, ins, .. } | Body::Embed { left, rv, ins, .. } => {
                        (*left, *rv, &ins.seen)
                    }
                    _ => continue,
                };
                if self.locate_id(op.id).is_none() {
                    continue;
                }
                let after = op.id.peer == me.peer && op.id.counter > me.counter
                    || vv_get(seen, me.peer) > me.counter;
                for k in 0..op.len() {
                    let id = Id::new(op.id.peer, op.id.counter + k);
                    let is = if in_past(id) {
                        direct.iter().any(|r| r.contains(id))
                    } else if after {
                        false
                    } else {
                        let l = if k == 0 {
                            left
                        } else {
                            Some(Id::new(op.id.peer, op.id.counter + k - 1))
                        };
                        let holds = |id: Option<Id>| {
                            id.is_some_and(|id| {
                                covered.contains(&id)
                                    && !self
                                        .locate_id(id)
                                        .is_some_and(|at| self.stops_at(id, at, mo))
                            })
                        };
                        let embed = matches!(op.body, Body::Embed { .. });
                        match embed {
                            true => mo.reach == Reach::Inside && holds(l) && holds(rv),
                            false => reaches(mo.rule, holds(l), holds(rv)),
                        }
                    };
                    if is {
                        covered.insert(id);
                    }
                    let Some(at) = self.locate_id(id) else {
                        continue;
                    };
                    let has = self.sets.has(self.piece(at).overlay, mo.slot);
                    if has != is {
                        return Err(format!(
                            "mark operation {} ({} {:?}) over element {id}: the pieces say {has}, the definition {is}",
                            me,
                            self.mark_body(mo).key,
                            mo.rule
                        ));
                    }
                }
            }
        }
        self.check_reads_naively()
    }

    /// The pieces of `q` that hold elements of `s .. e`, without splitting.
    pub(crate) fn pieces_overlapping(&self, q: u32, s: u64, e: u64) -> Vec<(u32, usize)> {
        let mut out = Vec::new();
        if let Some(at) = self.locate(q, s) {
            out.push(at);
        }
        if let Some(ids) = self.ids.get(q as usize) {
            for (&c, _) in ids.range(s + 1..e) {
                if let Some(at) = self.locate(q, c)
                    && self.piece(at).counter == c
                {
                    out.push(at);
                }
            }
        }
        out
    }
}
