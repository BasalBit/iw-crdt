//! The document: its state, how it is found (pieces by id, by position, by
//! element index), and reading it.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::ops::Range;
use std::sync::Arc;

use crate::changes::ChangeSet;
use crate::error::{Error, Limits};
use crate::id::{DocId, Id, IdRange, PeerId, Stamp};
use crate::op::{Body, Pairs, Vv, no_pairs, no_str, no_str_ref};
use crate::oplog::OpLog;
use crate::pending::Pending;
use crate::registers::{Reg, RegKey, Shown};
use crate::rope::{M, Piece, Rope, Sums};
use crate::sets::{LEAF, Sets};
use crate::txn::Txn;
use crate::undo::{RedoDeletion, UndoLimits, UndoState};
use crate::value::{Expand, MarkRules, Reach, Unit, Value};

/// How a document is set up. Kept by the replica, never in the document.
#[derive(Clone, Debug)]
pub struct DocOptions {
    /// The unit of every position this document's methods take and give, and
    /// of every change it reports.
    pub unit: Unit,
    /// The expand rule of each mark key (written into each mark operation).
    pub marks: MarkRules,
    /// What an input may hold and what may wait.
    pub limits: Limits,
    /// Keep what changed for [`Doc::take_changes`] (off for a server that
    /// only relays: nothing is kept).
    pub record_changes: bool,
    /// How much undo history is kept (1,000 steps and about 32 MiB by default,
    /// the oldest going first).
    pub undo: UndoLimits,
    /// What a redo of a step that deleted deletes again (by default the step repeated:
    /// everything it deleted). Only this replica's redos read it: the deletion a redo makes
    /// names its elements, so replicas with different choices converge.
    pub redo_deletion: RedoDeletion,
}

impl Default for DocOptions {
    fn default() -> DocOptions {
        DocOptions {
            unit: Unit::Utf8,
            marks: MarkRules::new(Expand::After),
            limits: Limits::default(),
            record_changes: true,
            undo: UndoLimits::default(),
            redo_deletion: RedoDeletion::default(),
        }
    }
}

/// A mark operation, as the document keeps it (its key, its value, the version
/// of its writer and the ranges it names are in the log: [`Doc::mark_body`]).
#[derive(Clone, Copy, Debug)]
pub(crate) struct MarkOp {
    pub stamp: Stamp,
    /// The number of its key (equal keys, equal numbers).
    pub key_no: u32,
    /// Its place in the sets of covering operations.
    pub slot: u32,
    /// Its log index.
    pub rec: u32,
    pub rule: Expand,
    pub reach: Reach,
    pub on: bool,
}

impl MarkOp {
    pub fn id(&self) -> Id {
        Id::new(self.stamp.peer, self.stamp.counter)
    }
}

/// What a mark operation says.
pub(crate) struct MarkBody<'a> {
    pub key: &'a Arc<str>,
    pub value: &'a Value,
    pub stops: &'a str,
    pub vv: &'a [(PeerId, u64)],
    pub direct: &'a [IdRange],
}

/// Where an element is now.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Placement {
    /// The visible units before it (where it is, or would be, in the text).
    pub pos: usize,
    /// Whether it is visible.
    pub visible: bool,
    /// Whether its insertion is in force (its making not undone, nor that of what it copies):
    /// `visible` is this and no deletion in force.
    pub inserted: bool,
}

/// A value chosen for an entry of a named map ([`Doc::map_choices`]).
#[derive(Clone, Debug, PartialEq)]
pub struct Choice {
    /// The write.
    pub id: Id,
    /// The value its writer chose.
    pub value: Value,
    /// Whether its writer has taken it back (an undo, not redone).
    pub withdrawn: bool,
}

/// Sizes of a document (for reports; not stable).
#[derive(Clone, Debug, Default)]
pub struct Stats {
    /// Elements, visible or not.
    pub elements: u64,
    /// Visible units in the document's unit.
    pub len: u64,
    /// Pieces of the sequence.
    pub pieces: usize,
    /// Leaves of the sequence.
    pub leaves: usize,
    /// Operations in the op log.
    pub records: u32,
    /// Mark operations.
    pub mark_ops: usize,
    /// Distinct mark sets.
    pub mark_sets: usize,
    /// Nodes of the sets of covering mark operations.
    pub overlay_nodes: usize,
    /// Registers written after their object was made.
    pub registers: usize,
    /// Operations waiting for their causes.
    pub pending: usize,
    /// Steps that can be undone.
    pub undo_steps: usize,
    /// Steps that can be redone.
    pub redo_steps: usize,
    /// About the bytes the steps that can be undone and redone hold.
    pub undo_bytes: usize,
    /// Steps that went past [`UndoLimits`] (the oldest first) and can no longer be undone.
    pub undo_dropped: u64,
    /// The work the order of sections has cost this replica since it was made or loaded: the
    /// elements, pieces and followers a head made read, the followers walked again, the sections
    /// keyed again. A count, not a time, for tests that hold a cost's growth.
    pub section_work: u64,
}

/// A collaborative rich-text document: one sequence of characters and
/// embedded objects with marks, fields and named maps (crate docs).
pub struct Doc {
    pub(crate) id: DocId,
    pub(crate) peer: PeerId,
    pub(crate) me: u32,
    pub(crate) opts: DocOptions,
    pub(crate) peers: Vec<PeerId>,
    pub(crate) peer_index: HashMap<PeerId, u32>,
    /// Per peer index: its next expected counter.
    pub(crate) vv: Vec<u64>,
    pub(crate) max_lamport: u64,
    /// The yielding writes that are void (FORMAT.md, "Registers": a `FieldYield` below the last one
    /// of its peer in its register that is not void), as their places in the log, ascending. Empty
    /// but for crafted input: a writer's clock and version only grow.
    pub(crate) void_yields: Vec<u32>,
    pub(crate) log: OpLog,
    pub(crate) rope: Rope,
    /// Per peer index: the first counter of each of its pieces, to its leaf.
    pub(crate) ids: Vec<BTreeMap<u64, u32>>,
    /// The marks insertions carry (content-interned; 0 is empty).
    pub(crate) msets: Vec<Pairs>,
    pub(crate) mset_of: HashMap<Pairs, u32>,
    /// The sets of mark operations that cover pieces, by slots.
    pub(crate) sets: Sets,
    /// Slot to mark operation, in blocks of `sets::LEAF`.
    pub(crate) slots: Vec<Vec<u32>>,
    /// Per peer index: the next slot of its current block of slots (a multiple
    /// of the block's size: none left).
    pub(crate) slot_next: Vec<u32>,
    pub(crate) mark_keys: HashMap<Arc<str>, u32>,
    /// How many operations each key has.
    pub(crate) key_ops: Vec<u32>,
    /// The winner of a key in a set of covering operations (`NO_MARK`: none),
    /// while nothing was turned on or off.
    pub(crate) winners: HashMap<(u32, u32), u32>,
    /// Raised when a mark operation is turned on or off.
    pub(crate) mark_epoch: u32,
    /// Per peer index: one past its last mark operation integrated.
    pub(crate) marks_seen: Vec<u64>,
    pub(crate) my_seen: Option<Vv>,
    pub(crate) marks: Vec<MarkOp>,
    pub(crate) mark_of: HashMap<(u32, u64), u32>,
    /// (peer index, counter, log index): the insertions whose left neighbour
    /// or `rv` is that element.
    pub(crate) deps: crate::deps::Deps,
    /// Fields written after their object was made: (peer index, counter, key).
    pub(crate) fields: BTreeMap<(u32, u64, Arc<str>), Reg>,
    /// Entries of the named maps: (map, key).
    pub(crate) maps: BTreeMap<(Arc<str>, Arc<str>), Reg>,
    /// The place registers of heads (the keys of their sections), by (peer index, counter).
    pub(crate) places: BTreeMap<(u32, u64), Reg>,
    /// Sections, keys, positions (`sections.rs`).
    pub(crate) sections: crate::sections::Sections,
    /// Copies (`copies.rs`): a run of elements that are copies, (peer index, first counter),
    /// to its length and the first of the roots it stands for (peer index, counter).
    pub(crate) copied: BTreeMap<(u32, u64), crate::copies::Run>,
    /// The other way: a run of roots, (peer index, first counter), to the copies of it
    /// (length, peer index, first counter).
    pub(crate) copies: BTreeMap<(u32, u64), Vec<crate::copies::Run>>,
    /// Per peer index: the longest run of its roots in `copies`.
    pub(crate) copy_reach: HashMap<u32, u64>,
    /// What copies read (`copies.rs`): a run of sources, (peer index, first counter), to
    /// the copies made of it directly (length, peer index, first counter). A copy reads its
    /// source's own marks and every mark operation its source reads.
    pub(crate) made_of: BTreeMap<(u32, u64), Vec<crate::copies::Run>>,
    /// Per peer index: the longest run of its elements in `made_of`.
    pub(crate) made_reach: HashMap<u32, u64>,
    /// The mark operations a piece that `reads_more` reads (its `overlay`'s and its
    /// source's), by the piece's (peer index, first counter).
    pub(crate) vsets: HashMap<(u32, u64), u32>,
    /// Per peer index: ranges of its counters whose undo counts changed since they
    /// were last settled.
    pub(crate) dirty_counts: Vec<(u32, u64, u64)>,
    /// Deletions made or turned on (1) or off (-1) since they were last settled:
    /// peer index, counters.
    pub(crate) dirty_dels: Vec<(u32, u64, u64, i64)>,
    /// The deletions that are turned off (by log index).
    pub(crate) dels_off: HashSet<u32>,
    /// What these registers show instead of what they hold (while the document is
    /// read without its open group). Boxed so that the field costs one word while it
    /// is `None`, which it is but for the length of such a read.
    #[allow(clippy::box_collection)]
    pub(crate) reading: Option<Box<BTreeMap<RegKey, Shown>>>,
    /// Per peer index: undo counts of counter ranges ever undone, start to
    /// (end, count).
    pub(crate) counts: Vec<BTreeMap<u64, (u64, u64)>>,
    /// Raised by every change of `counts`: what a register was found to show is good while
    /// this is what it was then (`Reg::shown`). Not part of the state.
    pub(crate) count_epoch: u64,
    pub(crate) undo: UndoState,
    pub(crate) pending: Pending,
    pub(crate) changes: Vec<ChangeSet>,
    pub(crate) current: Option<ChangeSet>,
    /// About the bytes of the changes not taken.
    pub(crate) change_cost: usize,
    /// The last change is one of a mark over characters.
    pub(crate) format_goes_on: bool,
    /// Whether changes are recorded now (off while reading without the open
    /// group).
    pub(crate) recording: bool,
    pub(crate) my_vv: Option<Vv>,
    /// What the transaction under way made.
    pub(crate) txn: Option<Box<Txn>>,
}

impl Doc {
    /// An empty document written by `peer`.
    pub fn new(peer: PeerId, id: DocId, options: DocOptions) -> Doc {
        let empty: Pairs = no_pairs();
        let mut d = Doc {
            id,
            peer,
            me: 0,
            opts: options,
            peers: Vec::new(),
            peer_index: HashMap::new(),
            vv: Vec::new(),
            max_lamport: 0,
            void_yields: Vec::new(),
            log: OpLog::new(),
            rope: Rope::new(),
            ids: Vec::new(),
            msets: vec![empty.clone()],
            mset_of: HashMap::from([(empty, 0)]),
            sets: Sets::new(),
            slots: Vec::new(),
            slot_next: Vec::new(),
            mark_keys: HashMap::new(),
            key_ops: Vec::new(),
            winners: HashMap::new(),
            mark_epoch: 0,
            marks_seen: Vec::new(),
            my_seen: None,
            marks: Vec::new(),
            mark_of: HashMap::new(),
            deps: crate::deps::Deps::default(),
            fields: BTreeMap::new(),
            maps: BTreeMap::new(),
            places: BTreeMap::new(),
            sections: crate::sections::Sections::default(),
            copied: BTreeMap::new(),
            copies: BTreeMap::new(),
            copy_reach: HashMap::new(),
            made_of: BTreeMap::new(),
            made_reach: HashMap::new(),
            vsets: HashMap::new(),
            dirty_counts: Vec::new(),
            dirty_dels: Vec::new(),
            dels_off: HashSet::new(),
            reading: None,
            counts: Vec::new(),
            count_epoch: 0,
            undo: UndoState::default(),
            pending: Pending::default(),
            changes: Vec::new(),
            current: None,
            change_cost: 0,
            format_goes_on: false,
            recording: true,
            my_vv: None,
            txn: None,
        };
        d.me = d.peer_idx(peer);
        d
    }

    /// The document's id.
    pub fn id(&self) -> DocId {
        self.id
    }

    /// The peer this replica writes as.
    pub fn peer(&self) -> PeerId {
        self.peer
    }

    /// The options it was made with.
    pub fn options(&self) -> &DocOptions {
        &self.opts
    }

    /// Sets what this replica's later redos of deletions delete again
    /// ([`DocOptions::redo_deletion`]; a redo's deletion names its elements, so replicas with
    /// different choices converge).
    pub fn set_redo_deletion(&mut self, how: RedoDeletion) {
        self.opts.redo_deletion = how;
    }

    pub(crate) fn peer_idx(&mut self, p: PeerId) -> u32 {
        if let Some(i) = self.peer_index.get(&p) {
            return *i;
        }
        let i = self.peers.len() as u32;
        self.peers.push(p);
        self.peer_index.insert(p, i);
        self.vv.push(0);
        self.ids.push(BTreeMap::new());
        self.counts.push(BTreeMap::new());
        self.slot_next.push(0);
        self.marks_seen.push(0);
        i
    }

    pub(crate) fn known_peer(&self, p: PeerId) -> Option<u32> {
        self.peer_index.get(&p).copied()
    }

    pub(crate) fn vv_of(&self, p: PeerId) -> u64 {
        self.known_peer(p).map_or(0, |i| self.vv[i as usize])
    }

    pub(crate) fn has(&self, id: Id) -> bool {
        id.counter < self.vv_of(id.peer)
    }

    pub(crate) fn unit_m(&self) -> M {
        m_of(self.opts.unit)
    }

    // ----- finding pieces ---------------------------------------------------

    /// The piece that holds element `(p, c)`: its leaf and index.
    pub(crate) fn locate(&self, p: u32, c: u64) -> Option<(u32, usize)> {
        let (_, &leaf) = self.ids.get(p as usize)?.range(..=c).next_back()?;
        let pieces = &self.rope.leaves[leaf as usize].pieces;
        let idx = pieces.iter().position(|x| x.contains(p, c))?;
        Some((leaf, idx))
    }

    pub(crate) fn locate_id(&self, id: Id) -> Option<(u32, usize)> {
        self.locate(self.known_peer(id.peer)?, id.counter)
    }

    pub(crate) fn piece(&self, at: (u32, usize)) -> &Piece {
        &self.rope.leaves[at.0 as usize].pieces[at.1]
    }

    pub(crate) fn piece_mut(&mut self, at: (u32, usize)) -> &mut Piece {
        &mut self.rope.leaves[at.0 as usize].pieces[at.1]
    }

    /// The text of a text piece.
    pub(crate) fn piece_text(&self, p: &Piece) -> &str {
        if p.embed {
            return "";
        }
        match &self.log.get(p.rec).body {
            Body::Text { text, .. } => {
                let s = p.byte_start as usize;
                text.get(s..s + p.bytes as usize).unwrap_or("")
            }
            _ => "",
        }
    }

    /// The measures of the pieces before `at` in its leaf, and of the leaves
    /// before it.
    pub(crate) fn before_piece(&self, at: (u32, usize)) -> Sums {
        let mut s = self.rope.before(at.0);
        for p in &self.rope.leaves[at.0 as usize].pieces[..at.1] {
            s.add(&p.sums());
        }
        s
    }

    /// The element at list index `i` (tombstones counted): its piece and its
    /// offset in it.
    pub(crate) fn at_index(&self, i: u64) -> Option<((u32, usize), u32)> {
        if i >= self.rope.total().elems {
            return None;
        }
        let (leaf, before) = self.rope.seek(M::Elems, i);
        let mut acc = before.elems;
        for (idx, p) in self.rope.leaves[leaf as usize].pieces.iter().enumerate() {
            if i < acc + p.len as u64 {
                return Some(((leaf, idx), (i - acc) as u32));
            }
            acc += p.len as u64;
        }
        None
    }

    /// Units of measure `m` of the first `k` elements of piece `p`.
    pub(crate) fn units_of_first(&self, p: &Piece, k: u32, m: M) -> u64 {
        if k == 0 {
            return 0;
        }
        if k >= p.len {
            return match m {
                M::Elems | M::Chars => p.len as u64,
                M::Utf8 => p.bytes as u64,
                M::Utf16 => p.utf16 as u64,
                M::Embeds => p.embed as u64,
                M::Heads => p.head() as u64,
            };
        }
        match m {
            M::Elems | M::Chars => k as u64,
            M::Embeds | M::Heads => 0,
            M::Utf8 | M::Utf16 => {
                if p.bytes == p.len {
                    return k as u64;
                }
                let t = self.piece_text(p);
                let mut n = 0u64;
                for (i, ch) in t.chars().enumerate() {
                    if i as u32 >= k {
                        break;
                    }
                    n += if m == M::Utf8 {
                        ch.len_utf8() as u64
                    } else {
                        ch.len_utf16() as u64
                    };
                }
                n
            }
        }
    }

    /// Bytes and UTF-16 units of the first `k` characters of a text piece.
    pub(crate) fn split_sizes(&self, p: &Piece, k: u32) -> (u32, u32) {
        if p.bytes == p.len {
            return (k, k);
        }
        let t = self.piece_text(p);
        let mut b = 0u32;
        let mut u = 0u32;
        for (i, ch) in t.chars().enumerate() {
            if i as u32 >= k {
                break;
            }
            b += ch.len_utf8() as u32;
            u += ch.len_utf16() as u32;
        }
        (b, u)
    }

    /// The visible element that holds unit `pos` of measure `m`: its piece,
    /// its offset in the piece, and whether `pos` is the element's first unit.
    pub(crate) fn find_unit(&self, m: M, pos: u64) -> Option<((u32, usize), u32, bool)> {
        if pos >= self.rope.total().get(m) {
            return None;
        }
        let (leaf, before) = self.rope.seek(m, pos);
        let mut acc = before.get(m);
        for (idx, p) in self.rope.leaves[leaf as usize].pieces.iter().enumerate() {
            let s = p.sums().get(m);
            if s == 0 {
                continue;
            }
            if pos < acc + s {
                let u = pos - acc;
                if p.embed || m == M::Chars || m == M::Elems {
                    return Some(((leaf, idx), u as u32, true));
                }
                if m == M::Embeds {
                    return Some(((leaf, idx), 0, true));
                }
                if p.bytes == p.len {
                    return Some(((leaf, idx), u as u32, true));
                }
                let t = self.piece_text(p);
                let mut n = 0u64;
                for (i, ch) in t.chars().enumerate() {
                    let w = if m == M::Utf8 {
                        ch.len_utf8() as u64
                    } else {
                        ch.len_utf16() as u64
                    };
                    if u < n + w {
                        return Some(((leaf, idx), i as u32, u == n));
                    }
                    n += w;
                }
                return None;
            }
            acc += s;
        }
        None
    }

    /// The element right after element `k` of the piece at `at` in the whole
    /// list (visible or not).
    pub(crate) fn next_elem(&self, at: (u32, usize), k: u32) -> Option<Id> {
        let p = self.piece(at);
        if k + 1 < p.len {
            return Some(Id::new(
                self.peers[p.peer as usize],
                p.counter + k as u64 + 1,
            ));
        }
        let leaf = &self.rope.leaves[at.0 as usize];
        if let Some(n) = leaf.pieces.get(at.1 + 1) {
            return Some(Id::new(self.peers[n.peer as usize], n.counter));
        }
        let mut l = self.rope.next(at.0);
        while let Some(li) = l {
            if let Some(n) = self.rope.leaves[li as usize].pieces.first() {
                return Some(Id::new(self.peers[n.peer as usize], n.counter));
            }
            l = self.rope.next(li);
        }
        None
    }

    /// The first element of the whole list.
    pub(crate) fn first_elem(&self) -> Option<Id> {
        for &l in self.rope.order() {
            if let Some(n) = self.rope.leaves[l as usize].pieces.first() {
                return Some(Id::new(self.peers[n.peer as usize], n.counter));
            }
        }
        None
    }

    pub(crate) fn elem_id(&self, at: (u32, usize), k: u32) -> Id {
        let p = self.piece(at);
        Id::new(self.peers[p.peer as usize], p.counter + k as u64)
    }

    /// Splits the piece at `at` before its element `k` (0 < k < len): the
    /// second half goes right after it. Returns where the second half is.
    pub(crate) fn split_piece(&mut self, at: (u32, usize), k: u32) -> (u32, usize) {
        let p = *self.piece(at);
        let (b, u) = if p.embed {
            (0, 0)
        } else {
            self.split_sizes(&p, k)
        };
        let mut right = p;
        right.counter = p.counter + k as u64;
        right.len = p.len - k;
        right.byte_start = p.byte_start + b;
        right.bytes = p.bytes - b;
        right.utf16 = p.utf16 - u;
        {
            let left = self.piece_mut(at);
            left.len = k;
            left.bytes = b;
            left.utf16 = u;
        }
        if p.reads_more
            && let Some(&v) = self.vsets.get(&(p.peer, p.counter))
        {
            self.vsets.insert((p.peer, right.counter), v);
        }
        self.place_piece(at.0, at.1 + 1, right)
    }

    /// Inserts a piece at `idx` of `leaf`, keeping the id index right.
    pub(crate) fn place_piece(&mut self, leaf: u32, idx: usize, piece: Piece) -> (u32, usize) {
        let peer = piece.peer;
        let counter = piece.counter;
        let (place, split) = self.rope.insert(leaf, idx, piece);
        if let Some(new) = split {
            let moved: Vec<(u32, u64)> = self.rope.leaves[new as usize]
                .pieces
                .iter()
                .map(|p| (p.peer, p.counter))
                .collect();
            for (pp, c) in moved {
                self.ids[pp as usize].insert(c, new);
            }
        }
        self.ids[peer as usize].insert(counter, place.0);
        place
    }

    /// Makes element `(p, c)` the first of its piece (splitting it). Nothing
    /// when it is no element.
    pub(crate) fn boundary(&mut self, p: u32, c: u64) {
        if let Some(at) = self.locate(p, c) {
            let piece = *self.piece(at);
            if c > piece.counter {
                self.split_piece(at, (c - piece.counter) as u32);
            }
        }
    }

    /// The first counters of the pieces that hold the elements of `p` in
    /// `start .. end`, each piece made to lie wholly inside the range.
    pub(crate) fn pieces_in(&mut self, p: u32, start: u64, end: u64) -> Vec<u64> {
        if start >= end || p as usize >= self.ids.len() {
            return Vec::new();
        }
        self.boundary(p, start);
        self.boundary(p, end);
        self.ids[p as usize]
            .range(start..end)
            .map(|(c, _)| *c)
            .collect()
    }

    // ----- mark sets ----------------------------------------------------------

    pub(crate) fn intern_mset(&mut self, set: Pairs) -> u32 {
        if let Some(i) = self.mset_of.get(&set) {
            return *i;
        }
        let i = self.msets.len() as u32;
        self.msets.push(set.clone());
        self.mset_of.insert(set, i);
        i
    }

    /// The mark operation at `slot`.
    pub(crate) fn mark_at(&self, slot: u32) -> u32 {
        self.slots[(slot / LEAF) as usize][(slot % LEAF) as usize]
    }

    /// What mark operation `mo` says.
    pub(crate) fn mark_body(&self, mo: &MarkOp) -> MarkBody<'_> {
        static NO_VALUE: Value = Value::Null;
        match &self.log.get(mo.rec).body {
            Body::Mark(m) => MarkBody {
                key: &m.key,
                value: &m.value,
                stops: &m.stops,
                vv: &m.vv,
                direct: &m.direct,
            },
            // (It is one: `rec` is where `integrate_mark` found it.)
            _ => MarkBody {
                key: no_str_ref(),
                value: &NO_VALUE,
                stops: "",
                vv: &[],
                direct: &[],
            },
        }
    }

    /// The marks a piece reads as: its own, with each key that an enabled
    /// covering operation sets taken from the latest of them.
    pub(crate) fn marks_of(&self, explicit: u32, overlay: u32) -> Marks<'_> {
        let own = &self.msets[explicit as usize];
        if overlay == 0 {
            return Marks {
                id: MarkSetId(explicit, 0, 0, 0),
                set: MarkList::Own(own),
            };
        }
        // The winners, by key.
        let mut won: Vec<(u32, &MarkOp)> = Vec::new();
        self.sets.each(overlay, &mut |slot| {
            let mo = &self.marks[self.mark_at(slot) as usize];
            if !mo.on {
                return;
            }
            match won.binary_search_by_key(&mo.key_no, |x| x.0) {
                Ok(i) => {
                    if mo.stamp > won[i].1.stamp {
                        won[i].1 = mo;
                    }
                }
                Err(i) => won.insert(i, (mo.key_no, mo)),
            }
        });
        let mut list: Vec<(&str, &Value)> = own
            .iter()
            .filter(|(k, _)| {
                !self
                    .mark_keys
                    .get(k)
                    .is_some_and(|n| won.binary_search_by_key(n, |x| x.0).is_ok())
            })
            .map(|(k, v)| (&**k, v))
            .chain(
                won.iter()
                    .map(|(_, m)| self.mark_body(m))
                    .filter(|m| !m.value.is_null())
                    .map(|m| (&**m.key, m.value)),
            )
            .collect();
        list.sort_unstable_by_key(|x| x.0);
        Marks {
            id: MarkSetId(explicit, overlay, self.sets.generation, self.mark_epoch),
            set: MarkList::Made(list),
        }
    }

    pub(crate) fn marks_of_piece(&self, p: &Piece) -> Marks<'_> {
        self.marks_of(p.explicit, self.vset_of(p))
    }

    /// The mark operations piece `p`'s values are read from (a set of slots): those that
    /// cover it, and for a copy those its source reads.
    pub(crate) fn vset_of(&self, p: &Piece) -> u32 {
        match p.reads_more {
            true => self
                .vsets
                .get(&(p.peer, p.counter))
                .copied()
                .unwrap_or(p.overlay),
            false => p.overlay,
        }
    }

    /// The piece at `at` reads the mark operations of `set` (which holds its `overlay`'s).
    pub(crate) fn set_vset(&mut self, at: (u32, usize), set: u32) {
        let p = *self.piece(at);
        if set == p.overlay {
            if p.reads_more {
                self.vsets.remove(&(p.peer, p.counter));
                self.piece_mut(at).reads_more = false;
            }
            return;
        }
        self.vsets.insert((p.peer, p.counter), set);
        self.piece_mut(at).reads_more = true;
    }

    /// The enabled operation on key `key_no` with the largest stamp among those
    /// of `overlay` for which `skip` is false.
    pub(crate) fn winner_without(
        &self,
        overlay: u32,
        key_no: u32,
        skip: impl Fn(u32) -> bool,
    ) -> Option<u32> {
        let mut best: Option<u32> = None;
        self.sets.each(overlay, &mut |slot| {
            let m = self.mark_at(slot);
            let mo = &self.marks[m as usize];
            if mo.on
                && mo.key_no == key_no
                && !skip(m)
                && best.is_none_or(|b| mo.stamp > self.marks[b as usize].stamp)
            {
                best = Some(m);
            }
        });
        best
    }

    /// [`winner_without`](Doc::winner_without) skipping none, remembered.
    pub(crate) fn winner(&mut self, overlay: u32, key_no: u32) -> Option<u32> {
        if overlay == 0 {
            return None;
        }
        if let Some(w) = self.winners.get(&(overlay, key_no)) {
            return (*w != NO_MARK).then_some(*w);
        }
        let w = self.winner_without(overlay, key_no, |_| false);
        self.remember_winner(overlay, key_no, w);
        w
    }

    pub(crate) fn remember_winner(&mut self, overlay: u32, key_no: u32, w: Option<u32>) {
        if self.winners.len() > 1 << 16 {
            self.winners.clear();
        }
        self.winners.insert((overlay, key_no), w.unwrap_or(NO_MARK));
    }

    /// The value of a key on a piece, given its winner.
    pub(crate) fn value_by(&self, explicit: u32, key: &str, winner: Option<u32>) -> Value {
        match winner {
            Some(m) => self.mark_body(&self.marks[m as usize]).value.clone(),
            None => pairs_get(&self.msets[explicit as usize], key)
                .cloned()
                .unwrap_or(Value::Null),
        }
    }

    /// Frees the sets of covering operations no piece has any more, when there
    /// are many.
    pub(crate) fn sweep_sets(&mut self) {
        if !self.sets.wants_sweep() {
            return;
        }
        let pieces = self
            .rope
            .leaves
            .iter_mut()
            .flat_map(|l| l.pieces.iter_mut());
        let overlays = pieces.map(|p| &mut p.overlay);
        self.sets.sweep(overlays.chain(self.vsets.values_mut()));
        self.winners.clear();
    }

    // ----- reading ------------------------------------------------------------

    /// The visible length in the document's unit.
    pub fn len(&self) -> usize {
        self.rope.total().get(self.unit_m()) as usize
    }

    /// Whether nothing is visible.
    pub fn is_empty(&self) -> bool {
        self.rope.total().chars == 0
    }

    /// The visible length in `unit`.
    pub fn len_in(&self, unit: Unit) -> usize {
        self.rope.total().get(m_of(unit)) as usize
    }

    /// A position in one unit as a position in another (`NotABoundary` inside
    /// a character, `OutOfRange` past the end).
    pub fn convert(&self, pos: usize, from: Unit, to: Unit) -> Result<usize, Error> {
        let len = self.len_in(from);
        if pos > len {
            return Err(Error::OutOfRange { pos, len });
        }
        if pos == len {
            return Ok(self.len_in(to));
        }
        let (at, k, exact) = self
            .find_unit(m_of(from), pos as u64)
            .ok_or(Error::OutOfRange { pos, len })?;
        if !exact {
            return Err(Error::NotABoundary { pos });
        }
        let p = *self.piece(at);
        Ok((self.before_piece(at).get(m_of(to)) + self.units_of_first(&p, k, m_of(to))) as usize)
    }

    pub(crate) fn chunk_of(&self, at: (u32, usize), pos: usize, k0: u32, k1: u32) -> Chunk<'_> {
        let p = self.piece(at);
        let marks = self.marks_of_piece(p);
        if p.embed {
            return Chunk::Embed {
                pos,
                id: Id::new(self.peers[p.peer as usize], p.counter),
                marks,
            };
        }
        let t = self.piece_text(p);
        let (a, b) = if k0 == 0 && k1 == p.len {
            (0, t.len())
        } else {
            (
                self.units_of_first(p, k0, M::Utf8) as usize,
                self.units_of_first(p, k1, M::Utf8) as usize,
            )
        };
        Chunk::Text {
            pos,
            first: Id::new(self.peers[p.peer as usize], p.counter + k0 as u64),
            text: &t[a..b],
            marks,
        }
    }

    /// The visible content in order, one chunk per piece (adjacent chunks may
    /// have equal marks: compare [`Marks::set`]).
    pub fn chunks(&self) -> Chunks<'_> {
        Chunks {
            doc: self,
            rank: 0,
            idx: 0,
            pos: 0,
        }
    }

    /// The chunks of the visible units `range` (cut at its ends).
    pub fn chunks_in(&self, range: Range<usize>) -> Result<Vec<Chunk<'_>>, Error> {
        let len = self.len();
        if range.start > range.end || range.end > len {
            return Err(Error::OutOfRange {
                pos: range.end,
                len,
            });
        }
        let mut out = Vec::new();
        if range.is_empty() {
            return Ok(out);
        }
        let m = self.unit_m();
        let (at, k, exact) = self
            .find_unit(m, range.start as u64)
            .ok_or(Error::OutOfRange {
                pos: range.start,
                len,
            })?;
        if !exact {
            return Err(Error::NotABoundary { pos: range.start });
        }
        let mut pos = range.start;
        let mut k0 = k;
        let order = self.rope.order();
        let mut rank = order.iter().position(|&l| l == at.0).unwrap_or(0);
        let mut idx = at.1;
        while pos < range.end && rank < order.len() {
            let leaf = order[rank];
            let pieces = &self.rope.leaves[leaf as usize].pieces;
            if idx >= pieces.len() {
                rank += 1;
                idx = 0;
                continue;
            }
            let p = &pieces[idx];
            if !p.visible() {
                idx += 1;
                k0 = 0;
                continue;
            }
            let rest = self.units_of_first(p, p.len, m) - self.units_of_first(p, k0, m);
            let want = (range.end - pos) as u64;
            let k1 = if rest <= want {
                p.len
            } else {
                // Cut inside: the element whose first unit is at `want`.
                let mut k1 = k0;
                let mut u = 0u64;
                let t = self.piece_text(p);
                if p.embed {
                    k1 = 1;
                } else {
                    for ch in t.chars().skip(k0 as usize) {
                        let w = match m {
                            M::Utf8 => ch.len_utf8() as u64,
                            M::Utf16 => ch.len_utf16() as u64,
                            _ => 1,
                        };
                        if u + w > want {
                            break;
                        }
                        u += w;
                        k1 += 1;
                    }
                    if u != want {
                        return Err(Error::NotABoundary { pos: range.end });
                    }
                }
                k1
            };
            if k1 > k0 {
                out.push(self.chunk_of((leaf, idx), pos, k0, k1));
                pos += (self.units_of_first(p, k1, m) - self.units_of_first(p, k0, m)) as usize;
            }
            idx += 1;
            k0 = 0;
        }
        Ok(out)
    }

    /// The visible text, an embed as U+FFFC.
    pub fn text(&self) -> String {
        let mut s = String::with_capacity(self.rope.total().utf8 as usize);
        for c in self.chunks() {
            match c {
                Chunk::Text { text, .. } => s.push_str(text),
                Chunk::Embed { .. } => s.push('\u{FFFC}'),
            }
        }
        s
    }

    /// The marks of the unit at `pos` (`OutOfRange` at the end).
    pub fn marks_at(&self, pos: usize) -> Result<Marks<'_>, Error> {
        let len = self.len();
        let (at, _, _) = self
            .find_unit(self.unit_m(), pos as u64)
            .ok_or(Error::OutOfRange { pos, len })?;
        Ok(self.marks_of_piece(self.piece(at)))
    }

    /// The element of the unit at `pos`. O(log n).
    pub fn elem_at(&self, pos: usize) -> Result<Id, Error> {
        let len = self.len();
        let (at, k, _) = self
            .find_unit(self.unit_m(), pos as u64)
            .ok_or(Error::OutOfRange { pos, len })?;
        Ok(self.elem_id(at, k))
    }

    /// Where element `elem` is now: the visible units before it, and whether
    /// it is visible. `None` for an id that is no element here. O(log n).
    pub fn position_of(&self, elem: Id) -> Option<Placement> {
        let at = self.locate_id(elem)?;
        let p = *self.piece(at);
        let k = (elem.counter - p.counter) as u32;
        let m = self.unit_m();
        let before = self.before_piece(at).get(m);
        let within = if p.visible() {
            self.units_of_first(&p, k, m)
        } else {
            0
        };
        Some(Placement {
            pos: (before + within) as usize,
            visible: p.visible(),
            inserted: p.ins_on && p.src_on,
        })
    }

    /// Whether an element is an embedded object (`None`: not an element here).
    pub fn is_embed(&self, elem: Id) -> Option<bool> {
        Some(self.piece(self.locate_id(elem)?).embed)
    }

    /// How many embeds that are no heads of sections the list holds, whatever their state now
    /// (deleted, their insertion undone): a function of the operations integrated, the same on
    /// every replica that has them, and it never goes down (an element stays in the list).
    /// Every embed inserted with `insert_head` and its kin is a head, every other one is plain.
    /// O(1).
    pub fn plain_embeds(&self) -> u64 {
        self.log.plain_embeds()
    }

    /// Visible embeds.
    pub fn embed_count(&self) -> usize {
        self.rope.total().embeds as usize
    }

    /// How many visible embeds come before element `elem`. O(log n).
    pub fn embed_rank(&self, elem: Id) -> Option<usize> {
        let at = self.locate_id(elem)?;
        Some(self.before_piece(at).embeds as usize)
    }

    /// The `k`-th visible embed (from 0) and its position. O(log n).
    pub fn nth_embed(&self, k: usize) -> Option<(Id, usize)> {
        if k >= self.embed_count() {
            return None;
        }
        let (leaf, before) = self.rope.seek(M::Embeds, k as u64);
        let mut acc = before.embeds;
        let mut pos = before.get(self.unit_m());
        for (idx, p) in self.rope.leaves[leaf as usize].pieces.iter().enumerate() {
            let s = p.sums();
            if p.embed && p.visible() {
                if acc == k as u64 {
                    return Some((self.elem_id((leaf, idx), 0), pos as usize));
                }
                acc += 1;
            }
            pos += s.get(self.unit_m());
        }
        None
    }

    /// How many visible embeds lie before position `pos`.
    pub fn embeds_before(&self, pos: usize) -> usize {
        if pos == 0 {
            return 0;
        }
        let m = self.unit_m();
        let total = self.rope.total();
        if pos as u64 >= total.get(m) {
            return total.embeds as usize;
        }
        let Some((at, _, _)) = self.find_unit(m, pos as u64 - 1) else {
            return total.embeds as usize;
        };
        let p = self.piece(at);
        (self.before_piece(at).embeds + (p.embed && p.visible()) as u64) as usize
    }

    /// The last visible embed before position `pos`, with its position.
    pub fn embed_before(&self, pos: usize) -> Option<(Id, usize)> {
        let n = self.embeds_before(pos);
        n.checked_sub(1).and_then(|k| self.nth_embed(k))
    }

    /// The first fields of embed `embed` (as its operation made it).
    pub(crate) fn initial_fields(&self, p: u32, c: u64) -> Option<&Pairs> {
        let rec = self.log.find(p, c)?;
        match &self.log.get(rec).body {
            Body::Embed { parts, .. } => Some(&parts.fields),
            _ => None,
        }
    }

    /// A field of an embed: the value of its last write (`Null` included); `None`
    /// when it was never written (or an undo put that back).
    pub fn field(&self, embed: Id, key: &str) -> Option<Value> {
        let p = self.known_peer(embed.peer)?;
        let k = RegKey::Field {
            peer: p,
            counter: embed.counter,
            key: Arc::from(key),
        };
        self.reg_value(&k, self.reg(&k)).cloned()
    }

    /// The operation that chose the value of a field of an embed (as
    /// [`map_source`](Doc::map_source) for an entry of a named map). `None`: nobody's (never
    /// written, or what it was before any write).
    pub fn field_source(&self, embed: Id, key: &str) -> Option<Id> {
        let p = self.known_peer(embed.peer)?;
        self.reg_state(&RegKey::Field {
            peer: p,
            counter: embed.counter,
            key: Arc::from(key),
        })
        .1
    }

    /// The embeds whose field `key` has been written (whatever it shows now), sorted by id. O(the
    /// fields written in the document), not O(its embeds): for a field that few embeds get.
    pub fn embeds_with_field(&self, key: &str) -> Vec<Id> {
        let mut out: Vec<Id> = self
            .fields
            .keys()
            .filter(|(_, _, k)| &**k == key)
            .map(|(p, c, _)| Id::new(self.peers[*p as usize], *c))
            .collect();
        out.sort_by_key(|id| (id.peer, id.counter));
        out
    }

    /// Every field of an embed, sorted by key.
    pub fn fields(&self, embed: Id) -> Vec<(Arc<str>, Value)> {
        let Some(p) = self.known_peer(embed.peer) else {
            return Vec::new();
        };
        let mut out: BTreeMap<Arc<str>, Value> = BTreeMap::new();
        if let Some(f) = self.initial_fields(p, embed.counter) {
            for (k, v) in f.iter() {
                out.insert(k.clone(), v.clone());
            }
        }
        let lo: (u32, u64, Arc<str>) = (p, embed.counter, no_str());
        for ((pp, c, k), r) in self.fields.range(lo..) {
            if *pp != p || *c != embed.counter {
                break;
            }
            let key = RegKey::Field {
                peer: p,
                counter: embed.counter,
                key: k.clone(),
            };
            match self.reg_value(&key, Some(r)) {
                Some(v) => {
                    out.insert(k.clone(), v.clone());
                }
                None => {
                    out.remove(k);
                }
            }
        }
        out.into_iter().collect()
    }

    /// The written entries of the maps, from those of `map` on.
    fn entries_from(
        &self,
        map: Arc<str>,
    ) -> impl Iterator<Item = (&Arc<str>, &Arc<str>, &Value)> + '_ {
        self.maps
            .range((map, no_str())..)
            .filter_map(move |((m, k), r)| {
                let v = if self.reading.is_some() {
                    let key = RegKey::Map {
                        map: m.clone(),
                        key: k.clone(),
                    };
                    self.reg_value(&key, Some(r))
                } else {
                    self.map_value(r)
                };
                v.map(|v| (m, k, v))
            })
    }

    fn map_key_of(&self, map: &str, key: &str) -> RegKey {
        RegKey::Map {
            map: Arc::from(map),
            key: Arc::from(key),
        }
    }

    /// An entry of a named map.
    pub fn map_get(&self, map: &str, key: &str) -> Option<Value> {
        let k = self.map_key_of(map, key);
        self.reg_value(&k, self.reg(&k)).cloned()
    }

    /// The operation that chose the value of an entry of a named map: the one that
    /// wrote it, also where an undo put the value back. `None`: nobody's (no such
    /// entry, or what it was before any write).
    pub fn map_source(&self, map: &str, key: &str) -> Option<Id> {
        self.reg_state(&self.map_key_of(map, key)).1
    }

    /// The values chosen for an entry of a named map (each a write its writer made, not one an
    /// undo or a redo made to show another value), sorted by id: who chose it, what, and whether
    /// its writer has taken it back since (undone, and not redone). The same on every replica
    /// that has integrated the same operations. For an editor that asks who made what an entry
    /// stands for (a container another person put something in, after its maker undid making it).
    pub fn map_choices(&self, map: &str, key: &str) -> Vec<Choice> {
        let Some(r) = self.reg(&self.map_key_of(map, key)) else {
            return Vec::new();
        };
        let mut out: Vec<Choice> = r
            .writes
            .iter()
            .filter_map(|&rec| {
                let op = self.log.get(rec);
                match &op.body {
                    Body::MapSet {
                        write: crate::op::Write::Choice(v),
                        ..
                    } => Some(Choice {
                        id: op.id,
                        value: v.clone(),
                        withdrawn: self.is_off(op.id),
                    }),
                    _ => None,
                }
            })
            .collect();
        out.sort_by_key(|c| (c.id.peer, c.id.counter));
        out
    }

    /// The peers that wrote an entry of a named map (a choice, or an undo's or a redo's
    /// write), as far as this replica has integrated, sorted.
    pub fn map_writers(&self, map: &str) -> Vec<PeerId> {
        let mut out: Vec<PeerId> = Vec::new();
        for (_, r) in self
            .maps
            .range((Arc::<str>::from(map), no_str())..)
            .take_while(|((m, _), _)| &**m == map)
        {
            for &rec in &r.writes {
                let p = self.log.get(rec).id.peer;
                if !out.contains(&p) {
                    out.push(p);
                }
            }
        }
        out.sort();
        out
    }

    /// Every entry of a named map, sorted by key.
    pub fn map_entries(&self, map: &str) -> Vec<(Arc<str>, Value)> {
        self.entries_from(Arc::from(map))
            .take_while(|(m, _, _)| &***m == map)
            .map(|(_, k, v)| (k.clone(), v.clone()))
            .collect()
    }

    /// The names of the maps that have entries.
    pub fn map_names(&self) -> Vec<Arc<str>> {
        let mut out: Vec<Arc<str>> = Vec::new();
        for (m, _, _) in self.entries_from(no_str()) {
            if out.last() != Some(m) {
                out.push(m.clone());
            }
        }
        out
    }

    /// A 64-bit digest of what the document shows (the content with its marks,
    /// the embeds' fields, the maps, and the ids of the elements shown): the same on replicas that hold the same
    /// document. Two replicas of one version with two digests have forked (two
    /// writers with one peer id, an operation crafted to do it), which nothing
    /// else says. A fork that shows nothing different yet (its operations differ
    /// only in text deleted since, or a value written over since) has one digest
    /// until something shows the difference. Not a cryptographic hash. O(n).
    pub fn digest(&self) -> u64 {
        let mut h = Digest(0xcbf2_9ce4_8422_2325);
        // Runs of equal marks are one, however the replica holds them.
        let mut last: Option<Vec<(&str, &Value)>> = None;
        for c in self.chunks() {
            let marks: Vec<(&str, &Value)> = match &c {
                Chunk::Text { marks, .. } | Chunk::Embed { marks, .. } => marks.iter().collect(),
            };
            if last.as_ref() != Some(&marks) {
                h.byte(1);
                for (k, v) in &marks {
                    h.text(k);
                    h.value(v);
                }
                h.byte(2);
                last = Some(marks);
            }
            match c {
                Chunk::Text { text, .. } => text.bytes().for_each(|b| h.byte(b)),
                Chunk::Embed { id, .. } => {
                    h.byte(3);
                    for (k, v) in self.fields(id) {
                        h.text(&k);
                        h.value(&v);
                    }
                    h.byte(4);
                }
            }
        }
        for (name, k, v) in self.entries_from(no_str()) {
            h.byte(5);
            h.text(name);
            h.text(k);
            h.value(v);
        }
        // The ids of what is shown, in order, as runs of consecutive ids (so however the replica
        // holds its pieces): two replicas that hold one operation of an id each, whose documents
        // differ only in which element is shown, are told apart too (0.2.0).
        let mut run: Option<(u64, u64, u64)> = None;
        let flush = |h: &mut Digest, r: (u64, u64, u64)| {
            h.byte(6);
            for x in [r.0, r.1, r.2] {
                x.to_le_bytes().iter().for_each(|b| h.byte(*b));
            }
        };
        for &l in self.rope.order() {
            for p in &self.rope.leaves[l as usize].pieces {
                if !p.visible() {
                    continue;
                }
                let peer = self.peers[p.peer as usize].get();
                match &mut run {
                    Some((q, c, n)) if *q == peer && *c + *n == p.counter => *n += p.len as u64,
                    _ => {
                        if let Some(r) = run.take() {
                            flush(&mut h, r);
                        }
                        run = Some((peer, p.counter, p.len as u64));
                    }
                }
            }
        }
        if let Some(r) = run {
            flush(&mut h, r);
        }
        h.0
    }

    /// Sizes (for reports).
    pub fn stats(&self) -> Stats {
        let total = self.rope.total();
        Stats {
            elements: total.elems,
            len: total.get(self.unit_m()),
            pieces: self
                .rope
                .order()
                .iter()
                .map(|&l| self.rope.leaves[l as usize].pieces.len())
                .sum(),
            leaves: self.rope.leaf_count(),
            records: self.log.len(),
            mark_ops: self.marks.len(),
            mark_sets: self.msets.len(),
            overlay_nodes: self.sets.nodes(),
            registers: self.fields.len() + self.maps.len() + self.places.len(),
            pending: self.pending.len(),
            undo_steps: self.undo.steps(),
            redo_steps: self.undo.redo.len(),
            undo_bytes: self.undo.bytes(),
            undo_dropped: self.undo.dropped(),
            section_work: self.sections.work,
        }
    }

    /// The engine's own invariants (the sums and the tree, the id index, every
    /// piece's marks against its own and its covering operations', the
    /// pending operations none of which is ready). O(n).
    pub fn check_invariants(&self) -> Result<(), String> {
        self.rope.check()?;
        if self.deps.all() != self.deps_from_the_log() {
            return Err(
                "the insertions by their neighbours (deps) are not those of the log".into(),
            );
        }
        let mut seen = 0u64;
        for &l in self.rope.order() {
            for (idx, p) in self.rope.leaves[l as usize].pieces.iter().enumerate() {
                seen += p.len as u64;
                if p.len == 0 {
                    return Err("an empty piece".into());
                }
                match self.locate(p.peer, p.counter) {
                    Some(at) if at == (l, idx) => {}
                    other => {
                        return Err(format!(
                            "piece {}@{} is found at {other:?}, not at ({l}, {idx})",
                            p.counter, p.peer
                        ));
                    }
                }
                let op = self.log.get(p.rec);
                if op.id.peer != self.peers[p.peer as usize]
                    || p.counter < op.id.counter
                    || p.end() > op.end()
                {
                    return Err(format!(
                        "piece {}@{} is not in its operation",
                        p.counter, p.peer
                    ));
                }
                let on = self.count_at(p.peer, p.counter).is_multiple_of(2);
                if on != p.ins_on {
                    return Err(format!(
                        "piece {}@{}: its insertion state is stale",
                        p.counter, p.peer
                    ));
                }
            }
        }
        if seen != self.rope.total().elems {
            return Err("the element count is wrong".into());
        }
        if !(self.dirty_counts.is_empty() && self.dirty_dels.is_empty()) {
            return Err("something is not settled".into());
        }
        self.check_deletions()?;
        self.check_copies()?;
        for mo in &self.marks {
            if mo.on != !self.is_off(mo.id()) {
                return Err(format!("mark operation {}: its state is stale", mo.id()));
            }
        }
        self.check_registers()?;
        self.check_sections()?;
        self.pending.check(self)?;
        Ok(())
    }

    /// Every piece's deletions, counted again from the log.
    fn check_deletions(&self) -> Result<(), String> {
        let mut edges: Vec<(u32, u64, i64)> = Vec::new();
        for rec in 0..self.log.len() {
            let op = self.log.get(rec);
            let Body::Delete { targets, .. } = &op.body else {
                continue;
            };
            let on = !self.is_off(op.id);
            if on == self.dels_off.contains(&rec) {
                return Err(format!("deletion {}: its state is stale", op.id));
            }
            for t in targets.iter().filter(|_| on) {
                if let Some(q) = self.known_peer(t.start.peer) {
                    edges.push((q, t.start.counter, 1));
                    edges.push((q, t.end(), -1));
                }
            }
        }
        edges.sort_unstable();
        let mut at: HashMap<u32, BTreeMap<u64, i64>> = HashMap::new();
        let mut now = 0;
        for (q, c, d) in edges {
            now += d;
            at.entry(q).or_default().insert(c, now);
        }
        for leaf in &self.rope.leaves {
            for p in &leaf.pieces {
                let map = at.get(&p.peer);
                let dels = map
                    .and_then(|m| m.range(..=p.counter).next_back())
                    .map_or(0, |x| *x.1);
                let cut =
                    map.is_some_and(|m| m.range(p.counter + 1..p.end()).any(|(_, n)| *n != dels));
                if dels != p.dels as i64 || cut {
                    return Err(format!(
                        "piece {}@{}: {} deletions, and the log has {dels}",
                        p.counter, p.peer, p.dels
                    ));
                }
            }
        }
        Ok(())
    }
}

pub(crate) fn m_of(u: Unit) -> M {
    match u {
        Unit::Utf8 => M::Utf8,
        Unit::Utf16 => M::Utf16,
        Unit::Char => M::Chars,
    }
}

pub(crate) fn pairs_get<'a>(p: &'a [(Arc<str>, Value)], key: &str) -> Option<&'a Value> {
    p.binary_search_by(|(k, _)| (**k).cmp(key))
        .ok()
        .map(|i| &p[i].1)
}

/// The non-null marks of a piece, borrowed from the document.
#[derive(Clone, Debug)]
pub struct Marks<'a> {
    id: MarkSetId,
    set: MarkList<'a>,
}

#[derive(Clone, Debug)]
enum MarkList<'a> {
    /// What the insertion carries.
    Own(&'a [(Arc<str>, Value)]),
    /// With what covers it, sorted by key.
    Made(Vec<(&'a str, &'a Value)>),
}

impl<'a> Marks<'a> {
    /// Equal ids, equal marks, for the life of the document (an id is never
    /// given to other marks), so a consumer may cache what it made of a mark
    /// set by this id. Equal marks need not have equal ids, and an undo of a
    /// mark gives new ids to every set made of mark operations.
    pub fn set(&self) -> MarkSetId {
        self.id
    }

    /// The value of `key`.
    pub fn get(&self, key: &str) -> Option<&'a Value> {
        match &self.set {
            MarkList::Own(s) => pairs_get(s, key),
            MarkList::Made(v) => v
                .binary_search_by(|(k, _)| (*k).cmp(key))
                .ok()
                .map(|i| v[i].1),
        }
    }

    /// How many.
    pub fn len(&self) -> usize {
        match &self.set {
            MarkList::Own(s) => s.len(),
            MarkList::Made(v) => v.len(),
        }
    }

    fn nth(&self, i: usize) -> (&'a str, &'a Value) {
        match &self.set {
            MarkList::Own(s) => (&*s[i].0, &s[i].1),
            MarkList::Made(v) => v[i],
        }
    }

    /// Every mark, sorted by key.
    pub fn iter(&self) -> impl Iterator<Item = (&'a str, &'a Value)> + '_ {
        (0..self.len()).map(|i| self.nth(i))
    }

    /// Whether there is none.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

/// The identity of a set of marks (see [`Marks::set`]).
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct MarkSetId(u32, u32, u32, u32);

/// FNV-1a.
struct Digest(u64);

impl Digest {
    fn byte(&mut self, b: u8) {
        self.0 = (self.0 ^ b as u64).wrapping_mul(0x0000_0100_0000_01b3);
    }

    fn text(&mut self, s: &str) {
        s.bytes().for_each(|b| self.byte(b));
        self.byte(0xff);
    }

    fn value(&mut self, v: &Value) {
        let (tag, bytes): (u8, &[u8]) = match v {
            Value::Null => (0, &[]),
            Value::Bool(b) => (1, &[*b as u8]),
            Value::Int(i) => (2, &i.to_le_bytes()),
            Value::Float(f) => (3, &f.to_bits().to_le_bytes()),
            Value::Str(s) => (4, s.as_bytes()),
            Value::Bytes(b) => (5, b),
        };
        self.byte(tag);
        bytes.iter().for_each(|b| self.byte(*b));
        self.byte(0xff);
    }
}

/// No winner.
const NO_MARK: u32 = u32::MAX;

/// A run of visible content.
#[derive(Clone, Debug)]
pub enum Chunk<'a> {
    /// Characters with one set of marks.
    Text {
        /// Where it starts.
        pos: usize,
        /// The id of its first character (the others follow in counter order).
        first: Id,
        /// The characters.
        text: &'a str,
        /// Their marks.
        marks: Marks<'a>,
    },
    /// An embedded object.
    Embed {
        /// Where it is.
        pos: usize,
        /// Its id (what `set_field` and `fields` name it by).
        id: Id,
        /// Its marks.
        marks: Marks<'a>,
    },
}

/// The chunks of a document, in order (see [`Doc::chunks`]).
pub struct Chunks<'a> {
    doc: &'a Doc,
    rank: usize,
    idx: usize,
    pos: usize,
}

impl<'a> Iterator for Chunks<'a> {
    type Item = Chunk<'a>;

    fn next(&mut self) -> Option<Chunk<'a>> {
        let order = self.doc.rope.order();
        loop {
            let leaf = *order.get(self.rank)?;
            let pieces = &self.doc.rope.leaves[leaf as usize].pieces;
            if self.idx >= pieces.len() {
                self.rank += 1;
                self.idx = 0;
                continue;
            }
            let p = &pieces[self.idx];
            let at = (leaf, self.idx);
            self.idx += 1;
            if !p.visible() {
                continue;
            }
            let c = self.doc.chunk_of(at, self.pos, 0, p.len);
            self.pos += p.sums().get(self.doc.unit_m()) as usize;
            return Some(c);
        }
    }
}
