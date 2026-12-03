//! Sections and moves (DESIGN.md, "Sections and moves"; FORMAT.md, version 3).
//!
//! A **head** is an embed inserted as one; a **section** is a head and the elements after it in
//! the list up to the next head, whatever their states (the elements before every head are the
//! **first section**). The document shows the first section, then the sections in the order of
//! their **keys**, each section's elements in the list's order. A key is a few **positions**
//! (elements of a list of their own per gap, made only by moves) and the section's own head;
//! it is the value of the head's **place register** (`RegKey::Place`), whose writes are the
//! choices of `Move`s and the backs of undos (`KeyBack`), with the rule of every register.
//! With no write standing a head shows its **initial key** (its `Head`'s positions and itself),
//! and while its insertion is off, if it was cut from a section's text (its insertion's `right`
//! is no head), the **derived** one: the positions of the key of the section it was cut from (the
//! one that holds its insertion's `left`), then itself.
//!
//! **In memory the rope holds the order shown**: every position the crate takes and gives is
//! one of the order shown. The list's order is needed by the scan of an insertion alone: while
//! no section has left its place the rope is the list; after that each section has a label in
//! the list's order (`ListOrder`), and a place in the list is a section's label and an element's
//! offset in its section (`LPos`).

use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};

use crate::changes::Change;
use crate::doc::Doc;
use crate::id::Id;
use crate::labels::Labels;
use crate::op::{Body, Prefix, no_prefix};
use crate::registers::RegKey;
use crate::rope::{M, Piece};

/// The most components a key has: 63 positions and its head. A constant of the format, the
/// same for every reader and every writer: a `Head` whose prefix holds more positions is a plain
/// embed, a `Move` whose keys would hold more components has no effect, and a writer refuses.
pub(crate) const MAX_KEY: usize = 64;

/// A head (or any element), by peer index and counter.
pub(crate) type HeadRef = (u32, u64);

/// The positions of the key a head shows: a run kept once and shared (a `Head`'s prefix, a
/// `Move`'s, the key of the section a derived key comes from) and, for a move's choice, the
/// position the move made for the head after it. The keys of the heads of one move share the
/// move's prefix: a move of `k` heads keeps `k` keys of a few words each, never `k` copies of
/// its prefix (no input makes a move large beyond its bytes).
#[derive(Clone, Debug)]
pub(crate) struct KeyPrefix {
    base: Prefix,
    last: Option<Id>,
}

impl KeyPrefix {
    /// The run `base` alone.
    pub(crate) fn of(base: Prefix) -> KeyPrefix {
        KeyPrefix { base, last: None }
    }

    /// No position (the key is its head alone).
    pub(crate) fn none() -> KeyPrefix {
        KeyPrefix::of(no_prefix())
    }

    pub(crate) fn len(&self) -> usize {
        self.base.len() + usize::from(self.last.is_some())
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// The `i`-th position.
    pub(crate) fn get(&self, i: usize) -> Option<Id> {
        match self.base.get(i) {
            Some(id) => Some(*id),
            None if i == self.base.len() => self.last,
            None => None,
        }
    }

    pub(crate) fn iter(&self) -> impl Iterator<Item = Id> + '_ {
        self.base.iter().copied().chain(self.last)
    }

    /// The positions as one run (a new `Head`'s prefix): shared when there is no last one.
    pub(crate) fn to_prefix(&self) -> Prefix {
        match self.last {
            None => self.base.clone(),
            Some(_) => self.iter().collect::<Vec<Id>>().into(),
        }
    }
}

impl PartialEq for KeyPrefix {
    fn eq(&self, other: &KeyPrefix) -> bool {
        self.len() == other.len() && self.iter().eq(other.iter())
    }
}

/// A gap: the place right before a head in the list, or the end of the list (`None`).
pub(crate) type Gap = Option<HeadRef>;

/// A place in the list: a section's label (0: the first section) and an element's offset in
/// the section. While the rope is the list, the label is 0 and the offset the element's index.
pub(crate) type LPos = (u64, u64);

/// The end of the list.
pub(crate) const LEND: LPos = (u64::MAX, 0);

/// Past so many sections to place again at once, the whole order is checked and made anew.
const MANY: usize = 32;

/// The order of the sections in the list: a label per head, ascending in the list's order
/// (`Labels`: a head made anywhere, also one after another at one place, labels a few others
/// again, never every head).
#[derive(Clone, Debug, Default)]
pub(crate) struct ListOrder {
    pub label: HashMap<HeadRef, u64>,
    pub by_label: Labels<HeadRef>,
}

impl ListOrder {
    /// The heads in the list's order.
    fn of(heads: &[HeadRef]) -> ListOrder {
        let mut o = ListOrder::default();
        let label = &mut o.label;
        o.by_label.insert_after(None, heads, |h, l| {
            label.insert(h, l);
        });
        o
    }

    fn remove(&mut self, h: HeadRef) {
        if let Some(l) = self.label.remove(&h) {
            self.by_label.remove(l);
        }
    }

    /// Gives `h` a label right after `prev` (`None`: the first section).
    fn insert_after(&mut self, prev: Option<HeadRef>, h: HeadRef) {
        let lo = prev.and_then(|p| self.label.get(&p).copied());
        let label = &mut self.label;
        self.by_label.insert_after(lo, &[h], |x, l| {
            label.insert(x, l);
        });
    }
}

/// One position of a gap's list, with its origins (what its scan compares).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct PosEntry {
    pub id: Id,
    pub left: Option<Id>,
    pub right: Option<Id>,
}

/// What a document keeps of its sections.
#[derive(Clone, Debug, Default)]
pub(crate) struct Sections {
    /// The list's order of the sections, built when one first leaves its place in the list
    /// (`None`: the rope is the list).
    pub order: Option<Box<ListOrder>>,
    /// The positions of the key each head shows, where there are any (absent: none).
    pub keys: HashMap<HeadRef, KeyPrefix>,
    /// The positions of each gap, in the order of their list, each under a label that ascends
    /// with it (`Labels`: a position put anywhere labels a few others again, never the whole
    /// list, so that moves into one gap, each before the last one, cost in proportion to them).
    pub gaps: HashMap<Gap, Labels<PosEntry>>,
    /// Every position (peer index, counter): its gap and its label in the gap's list.
    pub positions: HashMap<HeadRef, (Gap, u64)>,
    /// Heads whose sections may have to be placed again (their keys changed, or they are new).
    pub dirty: Vec<HeadRef>,
    /// The heads whose insertion is off and that were cut from a section's text: those whose
    /// keys may be derived from the section they were cut from.
    pub off_cut: HashSet<HeadRef>,
    /// For each head of `off_cut`, the section that holds its `left` now (`left_section`), and
    /// the other way: for each section, the heads of `off_cut` whose `left` it holds. A head's
    /// way back starts there (`origin_section`), so the undone heads a change of a section can
    /// reach are found among a few, never by a pass over every undone head of the document
    /// (they are kept for good). Kept as heads are made, taken back and turned off or on.
    pub off_cut_left: HashMap<HeadRef, Option<HeadRef>>,
    pub off_cut_by_left: HashMap<Option<HeadRef>, HashSet<HeadRef>>,
    /// The moves whose positions exist (log indices): their choices are writes of their heads'
    /// place registers.
    pub moved: HashSet<u32>,
}

/// A component of a key, as it compares: (the label of its gap or head; past every label for
/// the end, 0 for a position and 1 for a head, the label of a position in its gap's list).
type Comp = (u64, u8, u64);

/// Where a move puts its sections.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Destination {
    /// Right before the section of this head.
    Before(Id),
    /// After every section.
    End,
}

impl Doc {
    // ----- heads and sections in the rope (the order shown) ------------------------------

    /// The `k`-th head in the order shown (from 0).
    pub(crate) fn nth_head(&self, k: u64) -> Option<HeadRef> {
        if k >= self.rope.total().heads {
            return None;
        }
        let (leaf, before) = self.rope.seek(M::Heads, k);
        let mut acc = before.heads;
        for p in &self.rope.leaves[leaf as usize].pieces {
            if p.head() {
                if acc == k {
                    return Some((p.peer, p.counter));
                }
                acc += 1;
            }
        }
        None
    }

    /// How many heads are shown before head `h`.
    pub(crate) fn head_rank(&self, h: HeadRef) -> Option<u64> {
        let at = self.locate(h.0, h.1)?;
        Some(self.before_piece(at).heads)
    }

    /// Whether `h` is a head.
    pub(crate) fn is_head_ref(&self, h: HeadRef) -> bool {
        self.locate(h.0, h.1)
            .is_some_and(|at| self.piece(at).head())
    }

    /// The section of the piece at `at` (`None`: the first section).
    pub(crate) fn section_of_piece(&self, at: (u32, usize)) -> Option<HeadRef> {
        let p = self.piece(at);
        if p.head() {
            return Some((p.peer, p.counter));
        }
        let before = self.before_piece(at).heads;
        before.checked_sub(1).and_then(|k| self.nth_head(k))
    }

    /// Where a section begins in the rope, in elements.
    fn section_start(&self, sec: Option<HeadRef>) -> u64 {
        match sec {
            None => 0,
            Some(h) => self
                .locate(h.0, h.1)
                .map_or(0, |at| self.before_piece(at).elems),
        }
    }

    /// The rank of the head after a section in the order shown.
    fn rank_after(&self, sec: Option<HeadRef>) -> u64 {
        match sec {
            None => 0,
            Some(h) => self.head_rank(h).map_or(u64::MAX, |r| r + 1),
        }
    }

    /// Where a section ends in the rope, in elements.
    fn section_end_index(&self, sec: Option<HeadRef>) -> u64 {
        match self.nth_head(self.rank_after(sec)) {
            Some(n) => self.section_start(Some(n)),
            None => self.rope.total().elems,
        }
    }

    /// Whether any element of section `h` is visible.
    pub(crate) fn section_visible(&self, h: HeadRef) -> bool {
        let Some(at) = self.locate(h.0, h.1) else {
            return false;
        };
        let before = self.before_piece(at).chars;
        let after = match self.nth_head(self.rank_after(Some(h))) {
            Some(n) => self
                .locate(n.0, n.1)
                .map_or(before, |at| self.before_piece(at).chars),
            None => self.rope.total().chars,
        };
        after > before
    }

    /// The section after `sec` in the list (`None` for `sec`: after the first section).
    pub(crate) fn list_next_section(&self, sec: Option<HeadRef>) -> Option<HeadRef> {
        match &self.sections.order {
            Some(o) => {
                let l = sec.map_or(0, |h| o.label.get(&h).copied().unwrap_or(u64::MAX));
                o.by_label.after(l).next().map(|(_, h)| h)
            }
            None => self.nth_head(self.rank_after(sec)),
        }
    }

    /// The element after element `k` of the piece at `at` in the list (`right` of an
    /// insertion made right after it).
    pub(crate) fn list_next_elem(&self, at: (u32, usize), k: u32) -> Option<Id> {
        if self.sections.order.is_none() {
            return self.next_elem(at, k);
        }
        let p = *self.piece(at);
        if k + 1 < p.len {
            return Some(Id::new(
                self.peers[p.peer as usize],
                p.counter + k as u64 + 1,
            ));
        }
        if let Some(n) = self.next_piece(at)
            && !self.piece(n).head()
        {
            return Some(self.elem_id(n, 0));
        }
        let next = self.list_next_section(self.section_of_piece(at))?;
        Some(Id::new(self.peers[next.0 as usize], next.1))
    }

    /// The first element of the list.
    pub(crate) fn list_first_elem(&self) -> Option<Id> {
        let first = self.first_elem()?;
        if self.sections.order.is_none() {
            return Some(first);
        }
        let at = self.locate_id(first)?;
        if !self.piece(at).head() {
            return Some(first);
        }
        let h = self.list_next_section(None)?;
        Some(Id::new(self.peers[h.0 as usize], h.1))
    }

    // ----- places in the list, for the scan of an insertion ---------------------------------

    fn label_of(&self, sec: Option<HeadRef>) -> u64 {
        match (sec, &self.sections.order) {
            (None, _) => 0,
            (Some(h), Some(o)) => o.label.get(&h).copied().unwrap_or(0),
            // (While the rope is the list, the head's own place.)
            (Some(h), None) => self.section_start(Some(h)) + 1,
        }
    }

    /// The list place of element `k` of the piece at `at`.
    pub(crate) fn lp_at(&self, at: (u32, usize), k: u32) -> LPos {
        let idx = self.before_piece(at).elems + k as u64;
        if self.sections.order.is_none() {
            return (0, idx);
        }
        let sec = self.section_of_piece(at);
        (self.label_of(sec), idx - self.section_start(sec))
    }

    /// The list place of element `id` (`None`: no element).
    pub(crate) fn lp_of(&self, id: Id) -> Option<LPos> {
        let at = self.locate_id(id)?;
        let k = (id.counter - self.piece(at).counter) as u32;
        Some(self.lp_at(at, k))
    }

    fn section_by_label(&self, l: u64) -> Option<HeadRef> {
        self.sections.order.as_ref().and_then(|o| o.by_label.get(l))
    }

    /// `lp` if it is an element's place; the start of the next section in the list when it is
    /// the end of its own; `LEND` past the last.
    pub(crate) fn lp_norm(&self, lp: LPos) -> LPos {
        if lp == LEND {
            return LEND;
        }
        if self.sections.order.is_none() {
            return if lp.1 >= self.rope.total().elems {
                LEND
            } else {
                lp
            };
        }
        let mut lp = lp;
        loop {
            let sec = match lp.0 {
                0 => None,
                l => match self.section_by_label(l) {
                    Some(h) => Some(h),
                    None => return LEND,
                },
            };
            let len = self.section_end_index(sec) - self.section_start(sec);
            if lp.1 < len {
                return lp;
            }
            match self.list_next_section(sec) {
                Some(n) => lp = (self.label_of(Some(n)), 0),
                None => return LEND,
            }
        }
    }

    /// The first place after `left` (`None`: the start of the list).
    pub(crate) fn lp_after(&self, left: Option<LPos>) -> LPos {
        match left {
            None => self.lp_norm((0, 0)),
            Some(l) if l == LEND => LEND,
            Some(l) => self.lp_norm((l.0, l.1 + 1)),
        }
    }

    /// The element at list place `lp`.
    pub(crate) fn at_lp(&self, lp: LPos) -> Option<((u32, usize), u32)> {
        if lp == LEND {
            return None;
        }
        if self.sections.order.is_none() {
            return self.at_index(lp.1);
        }
        let sec = match lp.0 {
            0 => None,
            l => Some(self.section_by_label(l)?),
        };
        self.at_index(self.section_start(sec) + lp.1)
    }

    /// The piece after the one at `at` in the list.
    pub(crate) fn list_next_piece(&self, at: (u32, usize)) -> Option<(u32, usize)> {
        let n = self.next_piece(at);
        if self.sections.order.is_none() {
            return n;
        }
        if let Some(n) = n
            && !self.piece(n).head()
        {
            return Some(n);
        }
        let next = self.list_next_section(self.section_of_piece(at))?;
        self.locate(next.0, next.1)
    }

    /// Where the rope ends a section: the place of the head shown after it.
    fn rope_end_of(&self, sec: Option<HeadRef>) -> (u32, usize) {
        match self.nth_head(self.rank_after(sec)) {
            Some(n) => self.locate(n.0, n.1).expect("a head is an element"),
            None => {
                let last = self.rope.last();
                (last, self.rope.leaves[last as usize].pieces.len())
            }
        }
    }

    /// Places a new piece at list place `dest` (an insertion that goes before the element at
    /// `dest`): right after the element before it in the list, which is where it is in the
    /// order shown too (in the same section).
    pub(crate) fn insert_at_lp(&mut self, dest: LPos, piece: Piece) -> (u32, usize) {
        if self.sections.order.is_none() {
            let total = self.rope.total().elems;
            return self.insert_at_index(if dest == LEND { total } else { dest.1 }, piece);
        }
        let place = if dest == (0, 0) {
            // Before every element of the list: the start of the first section, which is shown
            // first.
            (self.rope.first(), 0)
        } else if dest != LEND && dest.1 > 0 {
            let (at, k) = self
                .at_lp((dest.0, dest.1 - 1))
                .expect("a place inside a section is an element");
            let p = *self.piece(at);
            if k + 1 < p.len {
                self.split_piece(at, k + 1)
            } else {
                (at.0, at.1 + 1)
            }
        } else {
            // Before a section's head (or at the end of the list): at the end of the section
            // before it in the list.
            let o = self.sections.order.as_ref().expect("checked");
            let before = if dest == LEND {
                o.by_label.last().map(|(_, h)| h)
            } else {
                o.by_label.before(dest.0).map(|(_, h)| h)
            };
            self.rope_end_of(before)
        };
        self.place_piece(place.0, place.1, piece)
    }

    // ----- keys -----------------------------------------------------------------------------

    /// The `Head` operation of head `h`: its positions.
    fn initial_prefix(&self, h: HeadRef) -> KeyPrefix {
        match self.log.find(h.0, h.1).map(|r| &self.log.get(r).body) {
            Some(Body::Embed { head: Some(p), .. }) => KeyPrefix::of(p.clone()),
            _ => KeyPrefix::none(),
        }
    }

    /// The positions of the key a choice `c` of a place register gave its head.
    pub(crate) fn choice_prefix(&self, c: Id) -> Option<KeyPrefix> {
        let q = self.known_peer(c.peer)?;
        let rec = self.log.find(q, c.counter)?;
        let op = self.log.get(rec);
        match &op.body {
            Body::Move { prefix, .. } => Some(KeyPrefix {
                base: prefix.clone(),
                last: Some(c),
            }),
            _ => None,
        }
    }

    /// Whether head `h`'s insertion is off.
    fn head_off(&self, h: HeadRef) -> bool {
        self.locate(h.0, h.1)
            .is_some_and(|at| !self.piece(at).ins_on)
    }

    /// Whether head `h` was cut from the text of a section: its `Head` was inserted right
    /// before an element that is no head (its `right`), or right before text its writer saw
    /// (its `rv`, the next visible element, is a character: the text shown there was that of a
    /// section whose head is undone or deleted), so its section took that text and what follows
    /// it (a split of a paragraph's text in its middle or at its start); not right before a head
    /// it saw or at the end (a section made at the end of another, after an empty or a void one:
    /// it took nothing). Its `right` and `rv` are its operation's, so every replica reads the
    /// same.
    pub(crate) fn cut_from_text(&self, h: HeadRef) -> bool {
        let Some(rec) = self.log.find(h.0, h.1) else {
            return false;
        };
        match &self.log.get(rec).body {
            Body::Embed {
                right,
                rv,
                head: Some(_),
                ..
            } => {
                right.is_some_and(|r| self.locate_id(r).is_some_and(|at| !self.piece(at).head()))
                    || rv.is_some_and(|r| self.locate_id(r).is_some_and(|at| !self.piece(at).embed))
            }
            _ => false,
        }
    }

    /// The section that holds the element head `h`'s `Head` was inserted right after (its
    /// `left`; `None`: the first section, or the start of the list).
    fn left_section(&self, h: HeadRef) -> Option<HeadRef> {
        let rec = self.log.find(h.0, h.1)?;
        match &self.log.get(rec).body {
            Body::Embed {
                left: Some(l),
                head: Some(_),
                ..
            } => {
                let at = self.locate_id(*l)?;
                self.section_of_piece(at)
            }
            _ => None,
        }
    }

    /// The section before section `h` in the list (`Some(None)`: the first section; `None`:
    /// no head).
    fn list_prev_section(&self, h: HeadRef) -> Option<Option<HeadRef>> {
        match &self.sections.order {
            Some(o) => {
                let l = *o.label.get(&h)?;
                Some(o.by_label.before(l).map(|(_, x)| x))
            }
            None => {
                let r = self.head_rank(h)?;
                Some(r.checked_sub(1).and_then(|k| self.nth_head(k)))
            }
        }
    }

    /// Whether section `q` was cut from the text of section `from`, directly or through
    /// sections each cut from the text of the one before: each head on the way was cut from
    /// text, and the section holding its `left` is the next on the way.
    fn cut_since_from(&self, mut q: HeadRef, from: Option<HeadRef>) -> bool {
        loop {
            if !self.cut_from_text(q) {
                return false;
            }
            let l = self.left_section(q);
            if l == from {
                return true;
            }
            match l {
                Some(x) if x != q => q = x,
                _ => return false,
            }
        }
    }

    /// The section head `h` was cut from (`None`: the first section): the one that holds its
    /// insertion's `left`, or, where the text before `h` in the list was cut again since, the
    /// last section cut from it that stands before `h` in the list (the closest, walking back
    /// over the sections between that were not cut from it: a section made at the end of
    /// another took nothing of its text). So an undone split rejoins the text right before it,
    /// though a later split cut that text into two blocks.
    fn origin_section(&self, h: HeadRef) -> Option<HeadRef> {
        let from = self.left_section(h);
        let Some(mut q) = self.list_prev_section(h) else {
            return from;
        };
        loop {
            if q == from {
                return from;
            }
            let Some(qh) = q else {
                return from;
            };
            if self.cut_since_from(qh, from) {
                return Some(qh);
            }
            match self.list_prev_section(qh) {
                Some(x) => q = x,
                None => return from,
            }
        }
    }

    /// Whether head `h` shows a key derived from the section it was cut from when no write of
    /// its key stands: its insertion is off and it was cut from that section's text (an undone
    /// split rejoins the text it was cut from, wherever that is shown).
    fn derived_head(&self, h: HeadRef) -> bool {
        self.head_off(h) && self.cut_from_text(h)
    }

    /// Notes whether head `h` is among the undone heads cut from text (after its insertion was
    /// turned on or off, or it was placed).
    pub(crate) fn note_off_cut(&mut self, h: HeadRef) {
        if self.head_off(h) && self.cut_from_text(h) {
            self.sections.off_cut.insert(h);
            self.index_off_cut(h);
        } else {
            self.sections.off_cut.remove(&h);
            self.unindex_off_cut(h);
        }
    }

    /// Notes again the section that holds the `left` of undone head `d` (it is in `off_cut`).
    fn index_off_cut(&mut self, d: HeadRef) {
        let l = self.left_section(d);
        if self.sections.off_cut_left.get(&d) == Some(&l) {
            return;
        }
        self.unindex_off_cut(d);
        self.sections.off_cut_left.insert(d, l);
        self.sections
            .off_cut_by_left
            .entry(l)
            .or_default()
            .insert(d);
    }

    fn unindex_off_cut(&mut self, d: HeadRef) {
        if let Some(l) = self.sections.off_cut_left.remove(&d)
            && let Some(set) = self.sections.off_cut_by_left.get_mut(&l)
        {
            set.remove(&d);
            if set.is_empty() {
                self.sections.off_cut_by_left.remove(&l);
            }
        }
    }

    /// The undone heads cut from text whose `left` section `l` holds (as noted).
    fn off_cut_left_in(&self, l: Option<HeadRef>) -> Vec<HeadRef> {
        self.sections
            .off_cut_by_left
            .get(&l)
            .map(|set| set.iter().copied().collect())
            .unwrap_or_default()
    }

    /// Section `x`, then the section it was cut from, and so on while each was cut from text
    /// (`None`, the first section, ends it): the sections an undone head whose `left` one of
    /// them holds may be derived from through `x` (`origin_section`).
    fn cut_chain(&self, x: Option<HeadRef>) -> Vec<Option<HeadRef>> {
        let mut out: Vec<Option<HeadRef>> = Vec::new();
        let mut x = x;
        while !out.contains(&x) {
            out.push(x);
            match x {
                Some(q) if self.cut_from_text(q) => x = self.left_section(q),
                _ => break,
            }
        }
        out
    }

    /// The positions of the key head `h` shows, the sections it may be derived from as the cache
    /// has them.
    fn fresh_prefix(&self, h: HeadRef) -> KeyPrefix {
        let src = self
            .reg_state(&RegKey::Place {
                peer: h.0,
                counter: h.1,
            })
            .1;
        if let Some(c) = src {
            return self.choice_prefix(c).unwrap_or_else(KeyPrefix::none);
        }
        if !self.derived_head(h) {
            return self.initial_prefix(h);
        }
        // Derived: the positions of the key of the section it was cut from.
        match self.origin_section(h) {
            None => KeyPrefix::none(),
            Some(t) => self.key_prefix(t),
        }
    }

    /// The positions of the key head `h` shows (the cache, current after every settle).
    pub(crate) fn key_prefix(&self, h: HeadRef) -> KeyPrefix {
        self.sections
            .keys
            .get(&h)
            .cloned()
            .unwrap_or_else(KeyPrefix::none)
    }

    fn comp_of_head(&self, h: HeadRef) -> Comp {
        (self.label_of(Some(h)), 1, 0)
    }

    fn comp_of_pos(&self, id: Id) -> Comp {
        let q = self.known_peer(id.peer).unwrap_or(u32::MAX);
        match self.sections.positions.get(&(q, id.counter)) {
            Some((gap, at)) => {
                let l = match gap {
                    None => u64::MAX,
                    Some(g) => self.label_of(Some(*g)),
                };
                (l, 0, *at)
            }
            // (A key names positions that exist: none else is ever a key.)
            None => (0, 0, 0),
        }
    }

    /// Compares the keys of two sections (`None`: the first section, whose key is empty).
    pub(crate) fn cmp_sections(&self, a: Option<HeadRef>, b: Option<HeadRef>) -> Ordering {
        match (a, b) {
            (None, None) => Ordering::Equal,
            (None, Some(_)) => Ordering::Less,
            (Some(_), None) => Ordering::Greater,
            (Some(a), Some(b)) if a == b => Ordering::Equal,
            (Some(a), Some(b)) => {
                let (pa, pb) = (self.key_prefix(a), self.key_prefix(b));
                let n = pa.len().max(pb.len()) + 1;
                for i in 0..n {
                    let ca = match pa.get(i) {
                        Some(id) => self.comp_of_pos(id),
                        None => self.comp_of_head(a),
                    };
                    let cb = match pb.get(i) {
                        Some(id) => self.comp_of_pos(id),
                        None => self.comp_of_head(b),
                    };
                    match ca.cmp(&cb) {
                        Ordering::Equal if i < pa.len() && i < pb.len() => continue,
                        Ordering::Equal => break,
                        o => return o,
                    }
                }
                // (Distinct keys never compare equal: their last components are distinct
                // heads.)
                (a.0, a.1).cmp(&(b.0, b.1))
            }
        }
    }

    // ----- placing sections -----------------------------------------------------------------

    /// Notes that head `h`'s section may have to be placed again.
    pub(crate) fn section_dirty(&mut self, h: HeadRef) {
        self.sections.dirty.push(h);
    }

    /// A new head was placed (its section cut from the one before it in the list): its label in
    /// the list's order, and its section and the derived ones after it to be placed.
    pub(crate) fn head_made(&mut self, h: HeadRef) {
        // The section the new head cut: that of the element right before it in the list (the
        // one before it in the rope, until it is placed). Not always the one that holds its
        // `left`: a head made at the same place at the same time may stand between them, and
        // then the text after the new head was that head's.
        let cut = self.list_prev_section_of_new(h);
        if let Some(o) = &mut self.sections.order {
            o.insert_after(cut, h);
        }
        self.section_dirty(h);
        self.note_off_cut(h);
        // An undone section cut from text may be cut from this one now, or from another (a
        // new section between it and the one it was cut from changes the way back): those whose
        // way back can pass the new head are placed again. That is one whose `left` is in the new
        // section now, or in the section the new head was cut from, or in a section that one
        // was cut from in turn (`origin_section` walks back over the sections cut from the text
        // holding its `left`, and only those). Every other keeps its way back, so its key: a new
        // head never costs a pass over every undone one in the document.
        if !self.sections.off_cut.is_empty() {
            // (The text after the new head was the text of the section that holds its `left`:
            // the undone heads whose `left` is in it now hold theirs in the new section.)
            let p = self.left_section(h);
            for d in self.off_cut_left_in(p) {
                self.index_off_cut(d);
            }
            if cut != p {
                for d in self.off_cut_left_in(cut) {
                    self.index_off_cut(d);
                }
            }
            let mut near: Vec<Option<HeadRef>> = vec![Some(h)];
            near.extend(self.cut_chain(p));
            if cut != p {
                near.extend(self.cut_chain(cut));
            }
            let mut now: Vec<HeadRef> = Vec::new();
            for x in near {
                now.extend(self.off_cut_left_in(x).into_iter().filter(|&d| d != h));
            }
            for d in now {
                self.section_dirty(d);
            }
        }
    }

    /// The section before a head just placed in the rope (not labelled yet): the section of the
    /// element before it in the list, which is the element before it in the rope.
    fn list_prev_section_of_new(&self, h: HeadRef) -> Option<HeadRef> {
        let at = self.locate(h.0, h.1)?;
        let prev = if at.1 > 0 {
            Some((at.0, at.1 - 1))
        } else {
            let mut l = self.rope.prev(at.0);
            let mut found = None;
            while let Some(li) = l {
                let n = self.rope.leaves[li as usize].pieces.len();
                if n > 0 {
                    found = Some((li, n - 1));
                    break;
                }
                l = self.rope.prev(li);
            }
            found
        }?;
        self.section_of_piece(prev)
    }

    /// A head taken back (a transaction abandoned): its label goes, and the sections after it.
    /// The undone heads whose `left` its section held are given: once the head is out of the
    /// rope, the section before it holds those (`left_of_gone`).
    pub(crate) fn head_gone(&mut self, h: HeadRef) -> Vec<HeadRef> {
        let next = self.list_next_section(Some(h));
        if let Some(o) = &mut self.sections.order {
            o.remove(h);
        }
        self.sections.keys.remove(&h);
        self.sections.off_cut.remove(&h);
        self.unindex_off_cut(h);
        let held = self.off_cut_left_in(Some(h));
        if let Some(n) = next {
            self.section_dirty(n);
        }
        // The undone sections cut from its text are cut from the section before it now.
        let all: Vec<HeadRef> = self.sections.off_cut.iter().copied().collect();
        for d in all {
            self.section_dirty(d);
        }
        held
    }

    /// The undone heads `held` (given by `head_gone`) once the head is out of the rope: the
    /// sections that hold their `left` now.
    pub(crate) fn left_of_gone(&mut self, held: Vec<HeadRef>) {
        for d in held {
            if self.sections.off_cut.contains(&d) {
                self.index_off_cut(d);
            }
        }
    }

    /// Places again every section whose key may have changed: computes their keys, and
    /// moves those that are not where their keys sort. Every change of the order is recorded as
    /// a `Change::Move` (or a `Reset` when many sections moved at once).
    pub(crate) fn settle_sections(&mut self) {
        if self.sections.dirty.is_empty() {
            return;
        }
        // With no position anywhere every key is a head alone, and while no section ever left
        // its place the order shown is the list's: nothing can be out of place (every document
        // nobody moved anything in).
        if self.sections.positions.is_empty() && self.sections.order.is_none() {
            self.sections.dirty.clear();
            return;
        }
        if self.sections.order.is_none() {
            self.build_list_order();
        }
        let mut dirty = std::mem::take(&mut self.sections.dirty);
        dirty.retain(|h| self.is_head_ref(*h));
        dirty.sort_unstable();
        dirty.dedup();
        // With them, the undone sections cut from the text of one of them (their keys may be
        // derived from it), and so on.
        let mut all: HashSet<HeadRef> = dirty.iter().copied().collect();
        if !self.sections.off_cut.is_empty() {
            // An undone head derived from section `t` holds its `left` in `t` or in a section
            // `t` was cut from (`cut_chain`): those are the ones to look at for each `t`.
            let mut work: Vec<HeadRef> = all.iter().copied().collect();
            while let Some(t) = work.pop() {
                for x in self.cut_chain(Some(t)) {
                    for d in self.off_cut_left_in(x) {
                        if all.contains(&d) || !self.is_head_ref(d) {
                            continue;
                        }
                        if self.origin_section(d).is_some_and(|o| all.contains(&o)) {
                            all.insert(d);
                            work.push(d);
                        }
                    }
                }
            }
        }
        let mut list: Vec<HeadRef> = all.into_iter().collect();
        let o = self.sections.order.as_ref().expect("built");
        list.sort_by_key(|h| o.label.get(h).copied().unwrap_or(0));
        for &h in &list {
            let p = self.fresh_prefix(h);
            if p.is_empty() {
                self.sections.keys.remove(&h);
            } else {
                self.sections.keys.insert(h, p);
            }
        }
        if list.len() > MANY {
            self.order_all();
            return;
        }
        let mut pending: HashSet<HeadRef> = list.iter().copied().collect();
        for h in list {
            self.place(h, &mut pending);
        }
    }

    /// The list's order from the rope, which is the list until a section leaves its place.
    fn build_list_order(&mut self) {
        let n = self.rope.total().heads;
        let heads: Vec<HeadRef> = (0..n).filter_map(|k| self.nth_head(k)).collect();
        self.sections.order = Some(Box::new(ListOrder::of(&heads)));
    }

    /// The section shown at a rank nearest to `k` within `lo .. hi` that is settled (not
    /// `pending`, not `h`): its rank and head.
    fn settled_near(
        &self,
        k: u64,
        lo: u64,
        hi: u64,
        pending: &HashSet<HeadRef>,
        h: HeadRef,
    ) -> Option<(u64, HeadRef)> {
        let mut d = 0u64;
        loop {
            let mut any = false;
            for c in [k.checked_sub(d), k.checked_add(d)].into_iter().flatten() {
                if c >= lo && c < hi {
                    any = true;
                    if let Some(x) = self.nth_head(c)
                        && x != h
                        && !pending.contains(&x)
                    {
                        return Some((c, x));
                    }
                }
            }
            if !any {
                return None;
            }
            d += 1;
        }
    }

    /// The first settled section of rank `from` or more.
    fn settled_from(
        &self,
        from: u64,
        pending: &HashSet<HeadRef>,
        h: HeadRef,
    ) -> Option<(u64, HeadRef)> {
        let total = self.rope.total().heads;
        (from..total).find_map(|c| {
            self.nth_head(c)
                .filter(|x| *x != h && !pending.contains(x))
                .map(|x| (c, x))
        })
    }

    /// Puts section `h` where its key sorts among the settled sections (those not `pending`),
    /// if it is not there; it is settled afterwards. The settled sections are in the order of
    /// their keys (they were, and none of their keys changed), so a binary search over them,
    /// stepping over the pending ones, finds the last one whose key is below `h`'s.
    fn place(&mut self, h: HeadRef, pending: &mut HashSet<HeadRef>) {
        pending.remove(&h);
        let total = self.rope.total().heads;
        let (mut lo, mut hi) = (0u64, total);
        let mut after: Option<(u64, HeadRef)> = None;
        while lo < hi {
            let mid = lo + (hi - lo) / 2;
            let Some((r, x)) = self.settled_near(mid, lo, hi, pending, h) else {
                break;
            };
            if self.cmp_sections(Some(x), Some(h)) == Ordering::Less {
                after = Some((r, x));
                lo = r + 1;
            } else {
                hi = r;
            }
        }
        // In place: after `after` and before the next settled section (pending ones between do
        // not matter, they are placed in their turn).
        let now = self.head_rank(h).expect("a head");
        let from = after.map_or(0, |(r, _)| r + 1);
        let next = self.settled_from(from, pending, h);
        let in_place = after.is_none_or(|(r, _)| now > r) && next.is_none_or(|(r, _)| now < r);
        if !in_place {
            self.move_section(h, after.map(|(_, x)| x));
        }
    }

    /// Cuts the pieces of section `h` out of the rope, in order: with its visible units and
    /// where it began (visible units before it).
    fn cut_section(&mut self, h: HeadRef) -> (Vec<Piece>, u64, u64) {
        let m = self.unit_m();
        let (mut leaf, mut i) = self.locate(h.0, h.1).expect("a head");
        let from = self.before_piece((leaf, i)).get(m);
        let mut out: Vec<Piece> = Vec::new();
        let mut units = 0u64;
        loop {
            let len = self.rope.leaves[leaf as usize].pieces.len();
            if i < len {
                let p = self.rope.leaves[leaf as usize].pieces[i];
                if p.head() && !out.is_empty() {
                    break;
                }
                units += p.sums().get(m);
                self.rope.remove(leaf, i);
                self.ids[p.peer as usize].remove(&p.counter);
                out.push(p);
                continue;
            }
            match self.rope.next(leaf) {
                Some(n) => {
                    leaf = n;
                    i = 0;
                }
                None => break,
            }
        }
        (out, units, from)
    }

    /// Moves section `h` right after section `after` (`None`: right after the first section),
    /// recording a `Change::Move` of its visible units.
    fn move_section(&mut self, h: HeadRef, after: Option<HeadRef>) {
        let (pieces, units, from) = self.cut_section(h);
        let place = self.rope_end_of(after);
        let m = self.unit_m();
        let to = {
            let (leaf, idx) = place;
            let mut s = self.rope.before(leaf);
            for p in &self.rope.leaves[leaf as usize].pieces[..idx] {
                s.add(&p.sums());
            }
            s.get(m)
        };
        let mut at = place;
        for p in pieces {
            let placed = self.place_piece(at.0, at.1, p);
            at = (placed.0, placed.1 + 1);
        }
        if units > 0 && self.recording() {
            self.push_change(Change::Move {
                from: from as usize,
                len: units as usize,
                to: to as usize,
                head: Id::new(self.peers[h.0 as usize], h.1),
            });
        }
    }

    /// Checks the order of every section, and makes it anew when it is not the keys' order
    /// (many sections placed again at once: a snapshot loaded, an import of many moves).
    fn order_all(&mut self) {
        let n = self.rope.total().heads;
        let heads: Vec<HeadRef> = (0..n).filter_map(|k| self.nth_head(k)).collect();
        let sorted = heads
            .windows(2)
            .all(|w| self.cmp_sections(Some(w[0]), Some(w[1])) == Ordering::Less);
        if sorted {
            return;
        }
        let mut order = heads.clone();
        order.sort_by(|a, b| self.cmp_sections(Some(*a), Some(*b)));
        // Every section's pieces, the first section's staying first. In the order shown: a
        // section is cut while the next one is still there, so its cut ends at the next head
        // (cut from the last, each would walk over every leaf emptied after it: the square of
        // the sections).
        let mut by_head: HashMap<HeadRef, Vec<Piece>> = HashMap::new();
        for h in heads.iter() {
            let (p, _, _) = self.cut_section(*h);
            by_head.insert(*h, p);
        }
        let mut at = self.rope_end_of(None);
        for h in order {
            for p in by_head.remove(&h).unwrap_or_default() {
                let placed = self.place_piece(at.0, at.1, p);
                at = (placed.0, placed.1 + 1);
            }
        }
        if self.recording() {
            self.push_change(Change::Reset);
        }
    }

    // ----- positions --------------------------------------------------------------------

    /// The label of position `id` in the list of `gap` (`None`: it is no position of it).
    pub(crate) fn pos_label(&self, gap: Gap, id: Id) -> Option<u64> {
        let q = self.known_peer(id.peer)?;
        match self.sections.positions.get(&(q, id.counter)) {
            Some((g, at)) if *g == gap => Some(*at),
            _ => None,
        }
    }

    /// The gap of a move's `gap` (`Some(None)`: the end; `None`: it is no head).
    pub(crate) fn gap_of(&self, gap: Option<Id>) -> Option<Gap> {
        match gap {
            None => Some(None),
            Some(g) => {
                let q = self.known_peer(g.peer)?;
                self.is_head_ref((q, g.counter))
                    .then_some(Some((q, g.counter)))
            }
        }
    }

    /// Inserts the positions of move `rec` into its gap's list (FugueMax's scan, FORMAT.md, over
    /// that list). `false`: they do not exist (origins that are no positions of the gap, or that
    /// no writer makes).
    ///
    /// The scan compares places in the list by their labels, which ascend with the list, as
    /// FORMAT.md compares indices: an origin that is none (or no position of the gap) is 0, before
    /// every label, as a left origin and `u64::MAX`, past every label, as a right one. It starts
    /// right after `left` and visits what lies between the two origins (what is concurrent), so
    /// a move put before the first position of a gap, or after its last, costs a few steps
    /// however long the list is.
    pub(crate) fn place_positions(&mut self, gap: Gap, rec: u32) -> bool {
        let op = self.log.get(rec);
        let (id, k) = (op.id, op.len);
        let Body::Move { left, right, .. } = &op.body else {
            return false;
        };
        let (left, right) = (*left, *right);
        let at_left = |d: &Doc, o: Option<Id>| o.and_then(|o| d.pos_label(gap, o)).unwrap_or(0);
        let at_right =
            |d: &Doc, o: Option<Id>| o.and_then(|o| d.pos_label(gap, o)).unwrap_or(u64::MAX);
        let l = match left {
            None => 0,
            Some(o) => match self.pos_label(gap, o) {
                Some(x) => x,
                None => return false,
            },
        };
        let r = match right {
            None => u64::MAX,
            Some(o) => match self.pos_label(gap, o) {
                Some(x) => x,
                None => return false,
            },
        };
        if l >= r {
            return false;
        }
        let dest = {
            let empty = Labels::default();
            let list = self.sections.gaps.get(&gap).unwrap_or(&empty);
            // Origins no writer makes: the right origin's own left origin, or the left origin's
            // own right origin, strictly between the two.
            let entry = |at: u64| list.get(at).expect("a position of the gap");
            let without_effect = right.is_some_and(|_| {
                let ol = at_left(self, entry(r).left);
                ol > l && ol < r
            }) || left.is_some_and(|_| {
                let or = at_right(self, entry(l).right);
                or > l && or < r
            });
            if without_effect {
                return false;
            }
            // The scan, from right after `left`: `dest` is the position the new ones go right
            // after (`None`: first), `prev` the one before the position looked at.
            let mut dest = (l > 0).then_some(l);
            let mut prev = dest;
            let mut scanning = false;
            let mut list = list.after(l);
            loop {
                if !scanning {
                    dest = prev;
                }
                let Some((at, o)) = list.next() else {
                    break;
                };
                if at >= r {
                    break;
                }
                let (ol, or) = (at_left(self, o.left), at_right(self, o.right));
                if ol < l {
                    break;
                }
                if ol == l {
                    if or < r {
                        scanning = true;
                    } else if or == r {
                        if (id.peer, id.counter) < (o.id.peer, o.id.counter) {
                            break;
                        }
                        scanning = false;
                    } else {
                        scanning = false;
                    }
                }
                prev = Some(at);
            }
            dest
        };
        let mut entries: Vec<PosEntry> = Vec::with_capacity(k as usize);
        for i in 0..k {
            entries.push(PosEntry {
                id: Id::new(id.peer, id.counter + i),
                left: if i == 0 {
                    left
                } else {
                    Some(Id::new(id.peer, id.counter + i - 1))
                },
                right,
            });
        }
        let q = self.peer_idx(id.peer);
        let (peer_index, positions) = (&self.peer_index, &mut self.sections.positions);
        self.sections
            .gaps
            .entry(gap)
            .or_default()
            .insert_after(dest, &entries, |e, at| {
                let eq = if e.id.peer == id.peer {
                    q
                } else {
                    // (Every position's peer is known: it made a move.)
                    match peer_index.get(&e.id.peer) {
                        Some(x) => *x,
                        None => return,
                    }
                };
                positions.insert((eq, e.id.counter), (gap, at));
            });
        true
    }

    /// Takes the positions of move `rec` (a transaction abandoned) out of their list. (Its
    /// positions are the last put in their gap: what came after them in the transaction was
    /// taken out before them, and nothing else can come during one.)
    pub(crate) fn unplace_positions(&mut self, rec: u32) {
        let op = self.log.get(rec);
        let (id, k) = (op.id, op.len);
        let Some(q) = self.known_peer(id.peer) else {
            return;
        };
        for c in 0..k {
            let Some((gap, at)) = self.sections.positions.remove(&(q, id.counter + c)) else {
                continue;
            };
            if let Some(v) = self.sections.gaps.get_mut(&gap) {
                v.remove(at);
                if v.is_empty() {
                    self.sections.gaps.remove(&gap);
                }
            }
        }
    }

    // ----- the move rule (a writer) ----------------------------------------------------------

    /// What a move of the sections of `heads` to `to` writes (the move rule, DESIGN.md): its
    /// prefix, gap and origins. `Err`: not heads, a head named twice, `to` among them, or a key
    /// past the depth.
    pub(crate) fn plan_move(
        &self,
        heads: &[Id],
        to: Destination,
    ) -> Result<MovePlan, crate::error::Error> {
        use crate::error::{Error, LimitKind};
        // (A set: a head named twice is found in time in proportion to the heads, not to their
        // square.)
        let mut named: HashSet<HeadRef> = HashSet::with_capacity(heads.len());
        for h in heads {
            let at = self.locate_id(*h).ok_or(Error::UnknownElement(*h))?;
            if !self.piece(at).head() {
                return Err(Error::NotAHead(*h));
            }
            let r = (self.piece(at).peer, h.counter);
            if !named.insert(r) {
                return Err(Error::NotAHead(*h));
            }
        }
        let to_ref = match to {
            Destination::End => None,
            Destination::Before(t) => {
                let at = self.locate_id(t).ok_or(Error::UnknownElement(t))?;
                if !self.piece(at).head() {
                    return Err(Error::NotAHead(t));
                }
                let r = (self.piece(at).peer, t.counter);
                if named.contains(&r) {
                    return Err(Error::NotAHead(t));
                }
                Some(r)
            }
        };
        // beta: the key of `to`'s section; alpha: the section shown last before it among the
        // rest (the first section's key is empty).
        let beta: Option<Vec<Comp2>> = to_ref.map(|t| self.components(t));
        let before_rank = match to_ref {
            Some(t) => self.head_rank(t).expect("a head"),
            None => self.rope.total().heads,
        };
        let mut alpha: Vec<Comp2> = Vec::new();
        let mut r = before_rank;
        while r > 0 {
            r -= 1;
            let x = self.nth_head(r).expect("a rank below the count");
            if !named.contains(&x) {
                alpha = self.components(x);
                break;
            }
        }
        let (prefix, gap, left, right) = match beta {
            None => {
                // The end: j = 0, the gap of the end of the list, after its last position.
                let last = self
                    .sections
                    .gaps
                    .get(&None)
                    .and_then(|v| v.last())
                    .map(|(_, e)| e.id);
                (Vec::new(), None, last, None)
            }
            Some(beta) => {
                let mut j = 0;
                while j < alpha.len() && j < beta.len() && alpha[j] == beta[j] {
                    j += 1;
                }
                let prefix: Vec<Id> = beta[..j]
                    .iter()
                    .map(|c| match c {
                        Comp2::Pos(id) => *id,
                        Comp2::Head(_) => {
                            unreachable!("a key's components but its last are positions")
                        }
                    })
                    .collect();
                match beta[j] {
                    Comp2::Head(g) => {
                        let gid = Id::new(self.peers[g.0 as usize], g.1);
                        let last = self
                            .sections
                            .gaps
                            .get(&Some(g))
                            .and_then(|v| v.last())
                            .map(|(_, e)| e.id);
                        (prefix, Some(gid), last, None)
                    }
                    Comp2::Pos(q) => {
                        let qq = self.known_peer(q.peer).expect("a position's peer is known");
                        let (g, at) = self.sections.positions[&(qq, q.counter)];
                        let gid = g.map(|g| Id::new(self.peers[g.0 as usize], g.1));
                        let left = self.sections.gaps[&g].before(at).map(|(_, e)| e.id);
                        (prefix, gid, left, Some(q))
                    }
                }
            }
        };
        if prefix.len() + 2 > MAX_KEY {
            return Err(Error::Limit(LimitKind::KeyDepth));
        }
        Ok((prefix.into(), gap, left, right))
    }

    /// The components of head `h`'s key.
    fn components(&self, h: HeadRef) -> Vec<Comp2> {
        let mut v: Vec<Comp2> = self.key_prefix(h).iter().map(Comp2::Pos).collect();
        v.push(Comp2::Head(h));
        v
    }

    // ----- reading ------------------------------------------------------------------------

    /// Whether element `id` is the head of a section (`None`: no element here).
    pub fn is_head(&self, id: Id) -> Option<bool> {
        Some(self.piece(self.locate_id(id)?).head())
    }

    /// The head of the section element `id` is in (`Some(None)`: the first section, before every
    /// head; `None`: no element here).
    pub fn section_of(&self, id: Id) -> Option<Option<Id>> {
        let at = self.locate_id(id)?;
        Some(
            self.section_of_piece(at)
                .map(|h| Id::new(self.peers[h.0 as usize], h.1)),
        )
    }

    /// The head of the section shown after the section of `head` (`None` for `head`: after the
    /// first section; `None`: it is the last, or no head). O(log n).
    pub fn next_section(&self, head: Option<Id>) -> Option<Id> {
        let rank = match head {
            None => 0,
            Some(h) => {
                let at = self.locate_id(h)?;
                if !self.piece(at).head() {
                    return None;
                }
                self.before_piece(at).heads + 1
            }
        };
        self.nth_head(rank)
            .map(|h| Id::new(self.peers[h.0 as usize], h.1))
    }

    /// The last element of the section of `head` in the list (`head` itself when its run is
    /// empty), whatever its state: what [`Transaction::insert_after`](crate::Transaction) names to
    /// write at the end of a section whose elements are all deleted. `Error::NotAHead` for an
    /// element that is no head, `Error::UnknownElement` for an id that is no element. O(log n).
    pub fn section_end(&self, head: Id) -> Result<Id, crate::error::Error> {
        use crate::error::Error;
        let at = self.locate_id(head).ok_or(Error::UnknownElement(head))?;
        if !self.piece(at).head() {
            return Err(Error::NotAHead(head));
        }
        let h = (self.piece(at).peer, head.counter);
        // A section's run is contiguous in the rope, in the order of the list.
        let end = self.section_end_index(Some(h));
        let (pat, k) = self
            .at_index(end - 1)
            .expect("a section holds its head, so it ends after it");
        Ok(self.elem_id(pat, k))
    }

    /// Whether the key `head` shows is derived from the section it was cut from (DESIGN.md,
    /// "derived": its insertion is off, it was cut from that section's text, and no write of its
    /// place register stands): `Ok(Some(origin))`, the head of that section (`None` inside: the
    /// first section); `Ok(None)`: it shows its own key or a move's. `Error::NotAHead`,
    /// `Error::UnknownElement` as [`section_end`](Doc::section_end). O(log n) from the cache.
    pub fn derived_from(&self, head: Id) -> Result<Option<Option<Id>>, crate::error::Error> {
        use crate::error::Error;
        let at = self.locate_id(head).ok_or(Error::UnknownElement(head))?;
        if !self.piece(at).head() {
            return Err(Error::NotAHead(head));
        }
        let h = (self.piece(at).peer, head.counter);
        let written = self
            .reg_state(&RegKey::Place {
                peer: h.0,
                counter: h.1,
            })
            .1
            .is_some();
        if written || !self.derived_head(h) {
            return Ok(None);
        }
        Ok(Some(
            self.origin_section(h)
                .map(|o| Id::new(self.peers[o.0 as usize], o.1)),
        ))
    }

    /// The heads of every section in the order shown. O(S log n).
    pub fn sections(&self) -> Vec<Id> {
        (0..self.rope.total().heads)
            .filter_map(|k| self.nth_head(k))
            .map(|h| Id::new(self.peers[h.0 as usize], h.1))
            .collect()
    }

    /// Every section's key computed from the registers and the list, against the order shown
    /// and the cache (for `check_invariants`).
    pub(crate) fn check_sections(&self) -> Result<(), String> {
        let n = self.rope.total().heads;
        let heads: Vec<HeadRef> = (0..n).filter_map(|k| self.nth_head(k)).collect();
        if heads.len() as u64 != n {
            return Err("the heads are not counted right".into());
        }
        // The undone heads cut from text, and where their `left` is, as noted.
        if self.sections.off_cut_left.len() != self.sections.off_cut.len() {
            return Err("an undone head cut from text is not noted where its left is".into());
        }
        let mut by_left = 0;
        for (l, set) in &self.sections.off_cut_by_left {
            by_left += set.len();
            for d in set {
                if self.sections.off_cut_left.get(d) != Some(l) {
                    return Err("the undone heads by their left sections are stale".into());
                }
            }
        }
        if by_left != self.sections.off_cut.len() {
            return Err("the undone heads by their left sections are not all there".into());
        }
        for d in &self.sections.off_cut {
            if !(self.head_off(*d) && self.cut_from_text(*d)) {
                return Err(format!(
                    "head {}@{} is no undone head cut from text",
                    d.1, d.0
                ));
            }
            if self.sections.off_cut_left.get(d) != Some(&self.left_section(*d)) {
                return Err(format!(
                    "undone head {}@{}: the section holding its left is not the one noted \
                     ({:?} noted, {:?} now)",
                    d.1,
                    d.0,
                    self.sections.off_cut_left.get(d),
                    self.left_section(*d)
                ));
            }
        }
        if self.sections.positions.is_empty() {
            if !self.sections.keys.is_empty() {
                return Err("keys with no position anywhere".into());
            }
            return Ok(());
        }
        if self.sections.order.is_none() {
            return Err("positions and no order of the list".into());
        }
        let o = self.sections.order.as_ref().expect("checked");
        if o.label.len() != heads.len() || o.by_label.len() != heads.len() {
            return Err(format!("{} heads, {} labels", heads.len(), o.label.len()));
        }
        for h in &heads {
            let Some(l) = o.label.get(h) else {
                return Err(format!("head {}@{} has no label", h.1, h.0));
            };
            if o.by_label.get(*l) != Some(*h) {
                return Err("labels are not one to one".into());
            }
        }
        // Keys computed again, in the list's order (a derived key reads the one before it).
        let mut by_list = heads.clone();
        by_list.sort_by_key(|h| o.label[h]);
        let mut fresh: HashMap<HeadRef, KeyPrefix> = HashMap::new();
        for h in &by_list {
            let src = self
                .reg_state(&RegKey::Place {
                    peer: h.0,
                    counter: h.1,
                })
                .1;
            let p: KeyPrefix = if let Some(c) = src {
                self.choice_prefix(c).unwrap_or_else(KeyPrefix::none)
            } else if !self.derived_head(*h) {
                self.initial_prefix(*h)
            } else {
                match self.origin_section(*h) {
                    None => KeyPrefix::none(),
                    Some(t) => fresh.get(&t).cloned().unwrap_or_else(KeyPrefix::none),
                }
            };
            if p != self.key_prefix(*h) {
                return Err(format!(
                    "head {}@{}: its key is stale ({:?} computed, {:?} kept)",
                    h.1,
                    self.peers[h.0 as usize],
                    p,
                    self.key_prefix(*h)
                ));
            }
            fresh.insert(*h, p);
        }
        for w in heads.windows(2) {
            if self.cmp_sections(Some(w[0]), Some(w[1])) != Ordering::Less {
                return Err(format!(
                    "sections {}@{} and {}@{} are shown out of the order of their keys",
                    w[0].1, self.peers[w[0].0 as usize], w[1].1, self.peers[w[1].0 as usize]
                ));
            }
        }
        self.check_gaps()
    }

    /// Every gap's list against the positions noted, and made again from scratch: the moves that
    /// have positions, in the order they were integrated (a causal one), each put into a plain
    /// list of its gap by FORMAT.md's scan written literally, with indices; the labelled lists
    /// must hold the same positions in the same order.
    fn check_gaps(&self) -> Result<(), String> {
        let mut listed = 0;
        for (gap, v) in &self.sections.gaps {
            if v.is_empty() {
                return Err("an empty list of positions is kept".into());
            }
            for (at, e) in v.iter() {
                listed += 1;
                let q = self
                    .known_peer(e.id.peer)
                    .ok_or("a position of an unknown peer")?;
                if self.sections.positions.get(&(q, e.id.counter)) != Some(&(*gap, at)) {
                    return Err("a position's label is stale".into());
                }
            }
        }
        if listed != self.sections.positions.len() {
            return Err("a position is noted that no list holds".into());
        }
        let mut moves: Vec<u32> = self.sections.moved.iter().copied().collect();
        moves.sort_unstable();
        let mut plain: HashMap<Gap, Vec<PosEntry>> = HashMap::new();
        for rec in moves {
            let op = self.log.get(rec);
            let (id, k) = (op.id, op.len);
            let Body::Move {
                gap, left, right, ..
            } = &op.body
            else {
                return Err("an operation that is no move has positions".into());
            };
            let (left, right) = (*left, *right);
            let g = self
                .gap_of(*gap)
                .ok_or("a move with positions names a gap that is no head")?;
            let list = plain.entry(g).or_default();
            let n = list.len();
            // (From both ends: a move is mostly put first or last.)
            let find = |o: Id| -> Option<usize> {
                (0..n.div_ceil(2)).find_map(|i| {
                    if list[i].id == o {
                        Some(i)
                    } else if list[n - 1 - i].id == o {
                        Some(n - 1 - i)
                    } else {
                        None
                    }
                })
            };
            let index_of_left = |o: Option<Id>| o.and_then(find).map_or(-1, |i| i as i64);
            let index_of_right = |o: Option<Id>| o.and_then(find).map_or(n as i64, |i| i as i64);
            let without = || {
                format!(
                    "the move {}@{} has positions, and FORMAT.md's scan finds its origins \
                     without effect",
                    id.counter, id.peer
                )
            };
            let (li, ri) = (left.map(find), right.map(find));
            if li == Some(None) || ri == Some(None) {
                return Err(without());
            }
            let l = index_of_left(left);
            let r = index_of_right(right);
            if l >= r
                || ri.flatten().is_some_and(|ri| {
                    let ol = index_of_left(list[ri].left);
                    ol > l && ol < r
                })
                || li.flatten().is_some_and(|li| {
                    let or = index_of_right(list[li].right);
                    or > l && or < r
                })
            {
                return Err(without());
            }
            let mut dest = (l + 1) as usize;
            let mut scanning = false;
            let mut j = (l + 1) as usize;
            loop {
                if !scanning {
                    dest = j;
                }
                if j >= n || j as i64 >= r {
                    break;
                }
                let o = &list[j];
                let (ol, or) = (index_of_left(o.left), index_of_right(o.right));
                if ol < l {
                    break;
                }
                if ol == l {
                    if or < r {
                        scanning = true;
                    } else if or == r {
                        if (id.peer, id.counter) < (o.id.peer, o.id.counter) {
                            break;
                        }
                        scanning = false;
                    } else {
                        scanning = false;
                    }
                }
                j += 1;
            }
            let entries: Vec<PosEntry> = (0..k)
                .map(|i| PosEntry {
                    id: Id::new(id.peer, id.counter + i),
                    left: if i == 0 {
                        left
                    } else {
                        Some(Id::new(id.peer, id.counter + i - 1))
                    },
                    right,
                })
                .collect();
            list.splice(dest..dest, entries);
        }
        if plain.len() != self.sections.gaps.len() {
            return Err("the gaps that have positions are not the ones the moves name".into());
        }
        for (g, list) in &plain {
            let kept: Vec<PosEntry> = self
                .sections
                .gaps
                .get(g)
                .map(|v| v.iter().map(|(_, e)| e).collect())
                .unwrap_or_default();
            if kept != *list {
                return Err(format!(
                    "the positions of gap {g:?} are not in the order of FORMAT.md's scan \
                     ({} kept, {} made again)",
                    kept.len(),
                    list.len()
                ));
            }
        }
        Ok(())
    }
}

/// What a move writes: its prefix, its gap and its two origins in the gap's list.
pub(crate) type MovePlan = (Prefix, Option<Id>, Option<Id>, Option<Id>);

/// A component of a key, by identity (what the move rule compares for equality).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Comp2 {
    Head(HeadRef),
    Pos(Id),
}
