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
use std::collections::{BTreeSet, HashMap, HashSet};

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
    pub off_cut_by_left: HeadsBy<Option<HeadRef>>,
    /// The moves whose positions exist (log indices): their choices are writes of their heads'
    /// place registers.
    pub moved: HashSet<u32>,
    /// FORMAT 4, links: for each head, the linked choices (positions of moves with effect) that
    /// name it.
    pub links_of: HashMap<HeadRef, Vec<Id>>,
    /// FORMAT 4: the heads that follow now (a link in force), as the last settle computed them.
    pub follows: HashMap<HeadRef, Follow>,
    /// FORMAT 4: for each target, the heads that follow it now.
    pub followed_by: HeadsBy<HeadRef>,
    /// FORMAT 4: the walk forest, the sections the followers' target walks read,
    /// each once however many walks read it (`WalkNode`).
    pub walk: HashMap<HeadRef, WalkNode>,
    /// FORMAT 4: the sections of the walk forest cut from text, by the section that
    /// holds their `left` (as noted): a head made in that section may give them another. In
    /// each section by the element their `left` names (`ByLeft`), so that a
    /// head made there reads what it takes and no more.
    pub walk_kids: HashMap<Option<HeadRef>, ByLeft>,
    /// FORMAT 4: the followers by the section their walk starts at (the one that
    /// holds their own `left`), by the element their `left` names, and
    /// always the section that holds it now (a head made moves the ones it takes at once).
    pub walk_starts: HashMap<Option<HeadRef>, ByLeft>,
    /// FORMAT 4: the followers whose walk may have changed (a head made or taken
    /// back): walked again at the next settle, and placed again only when their target changed.
    pub walk_dirty: HashSet<HeadRef>,
    /// FORMAT 4: of those, the ones whose target the head made may have changed
    /// (a head made in a section of their walk at or under the target: `walk_cut`); the others keep
    /// their target and only have their walk noted again.
    pub walk_retarget: HashSet<HeadRef>,
    /// FORMAT 4: every one of them is walked again for its target (a second head
    /// was made before they were: the first one's cut left sections out of the forest, which the
    /// second one's cut cannot find).
    pub walk_all_retarget: bool,
    /// FORMAT 4: the groups of followers (by the element their `left` names) a head
    /// made has moved since the last settle: every follower of such a group is in `walk_dirty`, and
    /// is not read again when another head takes the group before the settle.
    pub walk_moved: HashSet<(u32, u64)>,
    /// The settles since the start (each that walked followers again
    /// counts): a map of followers whose `marked` is this one has every follower in `walk_dirty`.
    pub walk_epoch: u64,
    /// The work the walk forest and the settles of sections have done (elements, pieces and
    /// followers read, sections keyed again), for tests of cost (`Stats::section_work`).
    pub work: u64,
    /// FORMAT 4: while reading without the open group, its counters (this replica's own): its
    /// links and releases count as off.
    pub reading_off: Vec<(u64, u64)>,
    /// FORMAT 4: for each deletion a deletion again (tag 17) names as the root it repeats, the
    /// deletions again of its own writer that name it (log indices, in counter order).
    pub repeated_by: HashMap<Id, Vec<u32>>,
    /// FORMAT 4: for each cause a link names, the heads of those links (with
    /// how many links of each name it): a new deletion again of that cause places them again.
    pub heads_by_cause: HashMap<Id, HashMap<HeadRef, u32>>,
    /// FORMAT 4: the same, the other way: for each linked head, the causes its
    /// links name (with how many links name each), so whether any link of it can hold is asked
    /// once a cause and not once a link.
    pub causes_by_head: HashMap<HeadRef, HashMap<Id, u32>>,
    /// FORMAT 4: the causes whose chain of deletions again changed since the last settle.
    pub dirty_causes: Vec<Id>,
    /// FORMAT 4: the heads that have linked choices (the keys of `links_of`), in order of ids, so
    /// that a deletion noted finds the linked heads it names by a range of ids.
    pub linked_heads: BTreeSet<HeadRef>,
    /// FORMAT 4: every head, in order of ids (which deletions name a head).
    pub all_heads: BTreeSet<HeadRef>,
    /// FORMAT 4: the log indices of the deletions that name a head, in the log's order: a writer
    /// finds the deletions that hide a head among these only.
    pub head_dels: Vec<u32>,
    /// FORMAT 4: for each linked choice a move names as released, those moves (log indices,
    /// with effect).
    pub released_of: HashMap<Id, Vec<u32>>,
}

/// FORMAT 4: a head that follows: the link in force, and what its key is made from.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Follow {
    /// The linked choice in force.
    pub choice: Id,
    /// The head named before it in that choice's move.
    pub pred: HeadRef,
    /// The section whose key's positions the head's key takes.
    pub target: HeadRef,
    /// The stamp of the choice's move.
    pub stamp: crate::id::Stamp,
    /// The section its walk starts at (the one that holds its `left`), as computed.
    pub start: Option<HeadRef>,
}

/// FORMAT 4: a section of the walk forest. A target walk goes from a section to
/// the one that holds its `left` (`up`) while it was cut from text; `up` is that section when the
/// section was cut from text and that section is before it in the list (always, but for a document
/// that is not what it must be), and `None` ends every walk there. Every section is in the forest
/// once, whatever the number of walks that read it, with its depth and a jump pointer (an ancestor:
/// Myers's skew-binary pointers, so any ancestor, and the oldest `Head` on the way to it, is found in
/// a logarithmic number of steps) and the oldest stamp of the heads from it up to the jump, the jump
/// left out (`None` for a head without a stamp, older than every stamp; a root covers nothing).
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct WalkNode {
    pub up: Option<HeadRef>,
    /// The section that held its `left` when it was noted, and whether it is noted under it in
    /// `walk_kids` (a section cut from text).
    pub left: Option<HeadRef>,
    pub cut: bool,
    pub depth: u32,
    pub jump: HeadRef,
    pub jmin: Option<crate::id::Stamp>,
}

/// FORMAT 4: heads noted under one section (nodes of the walk forest, or followers
/// whose walk starts there), by the element their `Head`'s `left` names: (peer index, counter), and
/// `NO_LEFT` for none (the start of the list: never taken by a head made). A head made in the section
/// takes those whose element its own section holds now, found by the elements it took (a range of
/// this map for each piece it took) or by these elements (each asked which section holds it),
/// whichever are fewer: a head made costs what it takes, not what the section holds.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct ByLeft {
    pub by: Groups,
    /// The `walk_epoch` in which every follower of this map was given to be
    /// walked again (0: none).
    pub marked: u64,
}

/// Heads noted under keys (a section, a target), as one ordered set of (key, head): a key with a
/// few heads costs those entries and no set of its own (a set per key held most of the memory of
/// these maps).
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct HeadsBy<K: Ord + Copy> {
    set: BTreeSet<(K, HeadRef)>,
}

impl<K: Ord + Copy> Default for HeadsBy<K> {
    fn default() -> HeadsBy<K> {
        HeadsBy {
            set: BTreeSet::new(),
        }
    }
}

impl<K: Ord + Copy> HeadsBy<K> {
    pub(crate) fn insert(&mut self, k: K, h: HeadRef) {
        self.set.insert((k, h));
    }

    /// Whether `h` was noted under `k`.
    pub(crate) fn remove(&mut self, k: K, h: HeadRef) -> bool {
        self.set.remove(&(k, h))
    }

    /// The heads noted under `k`, in order.
    pub(crate) fn of(&self, k: K) -> impl Iterator<Item = HeadRef> + '_ {
        self.set
            .range((k, (0, 0))..=(k, (u32::MAX, u64::MAX)))
            .map(|&(_, h)| h)
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.set.is_empty()
    }

    pub(crate) fn len(&self) -> usize {
        self.set.len()
    }

    pub(crate) fn iter(&self) -> impl Iterator<Item = (K, HeadRef)> + '_ {
        self.set.iter().copied()
    }
}

/// The element key of a head whose `Head` names no `left`.
pub(crate) const NO_LEFT: (u32, u64) = (u32::MAX, u64::MAX);

impl ByLeft {
    pub(crate) fn insert(&mut self, e: (u32, u64), h: HeadRef) {
        self.by.insert(e, h);
    }

    /// Removes `h` noted under element `e`; whether it was there.
    pub(crate) fn remove(&mut self, e: (u32, u64), h: HeadRef) -> bool {
        self.by.remove(e, h)
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.by.is_empty()
    }

    pub(crate) fn heads(&self) -> impl Iterator<Item = HeadRef> + '_ {
        self.by.iter().map(|(_, h)| h)
    }
}

/// The heads of a `ByLeft`, by element, as ordered (element, head) pairs: a sorted `Vec` while
/// there are few (most sections hold one or two), an ordered set past [`Groups::SMALL`], so a
/// section with few costs a few dozen bytes (a map of sets cost hundreds) and one with many is
/// still read and changed in logarithmic time. `groups` counts the elements noted.
#[derive(Clone, Debug, Default)]
pub(crate) struct Groups {
    small: Vec<((u32, u64), HeadRef)>,
    // (Boxed: a section with few heads holds 8 bytes for it, not a set's 24.)
    #[allow(clippy::box_collection)]
    large: Option<Box<BTreeSet<Pair>>>,
    groups: usize,
}

/// A head noted under an element: (element, head).
type Pair = ((u32, u64), HeadRef);

/// (By what they hold: the same pairs may be kept either way.)
impl PartialEq for Groups {
    fn eq(&self, other: &Groups) -> bool {
        self.len_pairs() == other.len_pairs() && self.iter().eq(other.iter())
    }
}

/// The least and the greatest head, to bound ranges.
const HEAD_MIN: HeadRef = (0, 0);
const HEAD_MAX: HeadRef = (u32::MAX, u64::MAX);

impl Groups {
    /// The most pairs kept in the sorted `Vec`.
    const SMALL: usize = 16;

    fn pairs_in(
        &self,
        a: (u32, u64),
        b: (u32, u64),
    ) -> Box<dyn Iterator<Item = ((u32, u64), HeadRef)> + '_> {
        match &self.large {
            Some(set) => Box::new(set.range((a, HEAD_MIN)..(b, HEAD_MIN)).copied()),
            None => {
                let lo = self.small.partition_point(|x| x.0 < a);
                let hi = self.small.partition_point(|x| x.0 < b);
                Box::new(self.small[lo..hi].iter().copied())
            }
        }
    }

    fn has(&self, e: (u32, u64)) -> bool {
        match &self.large {
            Some(set) => set.range((e, HEAD_MIN)..=(e, HEAD_MAX)).next().is_some(),
            None => {
                let i = self.small.partition_point(|x| x.0 < e);
                self.small.get(i).is_some_and(|x| x.0 == e)
            }
        }
    }

    pub(crate) fn len_pairs(&self) -> usize {
        match &self.large {
            Some(set) => set.len(),
            None => self.small.len(),
        }
    }

    /// Notes `h` under element `e`.
    pub(crate) fn insert(&mut self, e: (u32, u64), h: HeadRef) {
        let new_group = !self.has(e);
        let added = match &mut self.large {
            Some(set) => set.insert((e, h)),
            None => match self.small.binary_search(&(e, h)) {
                Ok(_) => false,
                Err(i) => {
                    if self.small.len() == self.small.capacity() {
                        self.small.reserve_exact(4);
                    }
                    self.small.insert(i, (e, h));
                    true
                }
            },
        };
        if added && new_group {
            self.groups += 1;
        }
        if self.large.is_none() && self.small.len() > Self::SMALL {
            let set: BTreeSet<_> = std::mem::take(&mut self.small).into_iter().collect();
            self.large = Some(Box::new(set));
        }
    }

    /// Removes `h` noted under element `e`; whether it was there.
    pub(crate) fn remove(&mut self, e: (u32, u64), h: HeadRef) -> bool {
        let was = match &mut self.large {
            Some(set) => set.remove(&(e, h)),
            None => match self.small.binary_search(&(e, h)) {
                Ok(i) => {
                    self.small.remove(i);
                    true
                }
                Err(_) => false,
            },
        };
        if was {
            if !self.has(e) {
                self.groups -= 1;
            }
            self.settle();
        }
        was
    }

    /// Back to the sorted `Vec` when few are left, with no room to spare.
    fn settle(&mut self) {
        if let Some(set) = &self.large {
            if set.len() <= Self::SMALL / 2 {
                let set = self.large.take().expect("large");
                self.small = set.into_iter().collect();
            }
        } else if self.small.capacity() >= self.small.len() + 8 {
            self.small.shrink_to(self.small.len() + 2);
        }
    }

    /// Takes out every head noted under element `e`.
    pub(crate) fn take(&mut self, e: (u32, u64)) -> Vec<HeadRef> {
        let hs: Vec<HeadRef> = match &self.large {
            Some(set) => set
                .range((e, HEAD_MIN)..=(e, HEAD_MAX))
                .map(|x| x.1)
                .collect(),
            None => {
                let lo = self.small.partition_point(|x| x.0 < e);
                let hi = self.small.partition_point(|x| x.0 <= e);
                self.small[lo..hi].iter().map(|x| x.1).collect()
            }
        };
        if hs.is_empty() {
            return hs;
        }
        match &mut self.large {
            Some(set) => {
                for &h in &hs {
                    set.remove(&(e, h));
                }
            }
            None => {
                let lo = self.small.partition_point(|x| x.0 < e);
                self.small.drain(lo..lo + hs.len());
            }
        }
        self.groups -= 1;
        self.settle();
        hs
    }

    /// Notes every head of `hs` under element `e`.
    pub(crate) fn put(&mut self, e: (u32, u64), hs: Vec<HeadRef>) {
        for h in hs {
            self.insert(e, h);
        }
    }

    /// Every pair of `other` noted here too.
    pub(crate) fn extend_from(&mut self, other: Groups) {
        for (e, h) in other.iter().collect::<Vec<_>>() {
            self.insert(e, h);
        }
    }

    pub(crate) fn contains_key(&self, e: &(u32, u64)) -> bool {
        self.has(*e)
    }

    /// The elements noted.
    pub(crate) fn len(&self) -> usize {
        self.groups
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.len_pairs() == 0
    }

    /// The elements noted in `a .. b`, in order, each once.
    pub(crate) fn keys_in(
        &self,
        a: (u32, u64),
        b: (u32, u64),
    ) -> impl Iterator<Item = (u32, u64)> + '_ {
        let mut last = None;
        self.pairs_in(a, b).filter_map(move |(e, _)| {
            if last == Some(e) {
                None
            } else {
                last = Some(e);
                Some(e)
            }
        })
    }

    /// Every element noted, in order, each once.
    pub(crate) fn keys(&self) -> impl Iterator<Item = (u32, u64)> + '_ {
        let mut last = None;
        self.iter().filter_map(move |(e, _)| {
            if last == Some(e) {
                None
            } else {
                last = Some(e);
                Some(e)
            }
        })
    }

    /// Every (element, head), in order.
    pub(crate) fn iter(&self) -> Box<dyn Iterator<Item = ((u32, u64), HeadRef)> + '_> {
        match &self.large {
            Some(set) => Box::new(set.iter().copied()),
            None => Box::new(self.small.iter().copied()),
        }
    }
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
            Body::Move { prefix, links, .. } => {
                // FORMAT 4: a linked head's choice takes the position of the head it is linked
                // to (and so on back to the first head of the run that is not linked): its key
                // is the one it shows while it follows, as long as that head shows this move's
                // choice, so a link that stands down moves nothing that did not move since.
                let mut i = c.counter - op.id.counter;
                if !links.is_empty() {
                    while i > 0 && links.binary_search(&(i as u32)).is_ok() {
                        i -= 1;
                    }
                }
                Some(KeyPrefix {
                    base: prefix.clone(),
                    last: Some(Id::new(op.id.peer, op.id.counter + i)),
                })
            }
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
        self.sections.off_cut_by_left.insert(l, d);
    }

    fn unindex_off_cut(&mut self, d: HeadRef) {
        if let Some(l) = self.sections.off_cut_left.remove(&d) {
            self.sections.off_cut_by_left.remove(l, d);
        }
    }

    /// The undone heads cut from text whose `left` section `l` holds (as noted).
    fn off_cut_left_in(&self, l: Option<HeadRef>) -> Vec<HeadRef> {
        self.sections.off_cut_by_left.of(l).collect()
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
        if let Some(f) = self.sections.follows.get(&h) {
            return self.key_prefix(f.target);
        }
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
        self.sections.all_heads.insert(h);
        self.section_dirty(h);
        // FORMAT 4: the sections of the walk forest, and the followers' starts, whose `left` the
        // new head took from the section it cut.
        self.walk_cut(cut, h);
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
        self.sections.all_heads.remove(&h);
        self.sections.keys.remove(&h);
        self.sections.off_cut.remove(&h);
        self.unindex_off_cut(h);
        // FORMAT 4: every follower is looked at again, its walk too (a transaction taken back: rare).
        self.note_follow(h, None);
        self.sections.walk.clear();
        self.sections.walk_kids.clear();
        // (FORMAT 4: the followers noted under its section are noted again at the
        // settle, where the section before it holds their `left`.)
        self.sections.walk_starts.remove(&Some(h));
        let fs: Vec<HeadRef> = self.sections.follows.keys().copied().collect();
        for f in fs {
            self.sections.walk_dirty.insert(f);
            self.sections.walk_retarget.insert(f);
            self.section_dirty(f);
        }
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
        self.settle_sections_inner();
    }

    fn settle_sections_inner(&mut self) {
        if !self.sections.dirty_causes.is_empty() {
            let mut ds = std::mem::take(&mut self.sections.dirty_causes);
            ds.sort_unstable();
            ds.dedup();
            for d in ds {
                let hs: Vec<HeadRef> = self
                    .sections
                    .heads_by_cause
                    .get(&d)
                    .map(|m| m.keys().copied().collect())
                    .unwrap_or_default();
                for h in hs {
                    self.section_dirty(h);
                }
            }
        }
        // FORMAT 4: the followers whose walk a head made or taken back may have changed, walked
        // again for the link they follow by; only one whose target changed is placed again (most
        // enters change a walk and no target). One whose link or predecessor is gone is left to the
        // loop below.
        let mut rewalk: HashSet<HeadRef> = HashSet::new();
        if !self.sections.walk_dirty.is_empty() {
            let all = std::mem::take(&mut self.sections.walk_all_retarget);
            self.sections.walk_moved.clear();
            self.sections.walk_epoch += 1;
            let mut ws: Vec<HeadRef> = std::mem::take(&mut self.sections.walk_dirty)
                .into_iter()
                .collect();
            ws.sort_unstable();
            self.sections.work += ws.len() as u64;
            for f in ws {
                let Some(old) = self.sections.follows.get(&f).cloned() else {
                    continue;
                };
                if !self.is_head_ref(f) || !self.is_head_ref(old.pred) {
                    rewalk.insert(f);
                    self.section_dirty(f);
                    continue;
                }
                if !all && !self.sections.walk_retarget.contains(&f) {
                    // (Its target stays; its walk is noted in the forest again, so a head made later
                    // on it finds it.)
                    let start = self.left_section(f);
                    if let Some(st) = start
                        && st != old.pred
                    {
                        self.walk_node(st);
                    }
                    self.note_follow(f, Some(Follow { start, ..old }));
                    continue;
                }
                let (target, start) = self.walk_target(f, old.pred, old.stamp);
                let changed = target != old.target;
                self.note_follow(
                    f,
                    Some(Follow {
                        target,
                        start,
                        ..old
                    }),
                );
                if changed {
                    self.section_dirty(f);
                }
            }
            self.sections.walk_retarget.clear();
        }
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
        if !self.sections.off_cut.is_empty() || !self.sections.followed_by.is_empty() {
            // An undone head derived from section `t` holds its `left` in `t` or in a section
            // `t` was cut from (`cut_chain`): those are the ones to look at for each `t`.
            let mut work: Vec<HeadRef> = all.iter().copied().collect();
            while let Some(t) = work.pop() {
                // FORMAT 4: the heads that follow it (their keys are made of its key; their
                // targets stay, a walk reads no key).
                for f in self.sections.followed_by.of(t) {
                    if self.is_head_ref(f) && all.insert(f) {
                        work.push(f);
                    }
                }
                if self.sections.off_cut.is_empty() {
                    continue;
                }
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
        self.sections.work += all.len() as u64;
        let o = self.sections.order.as_ref().expect("built");
        // (Each label read once: sorting by a lookup read two for every comparison, the most of a
        // move's import when thousands of sections follow the moved one.)
        let mut keyed: Vec<(u64, HeadRef)> = all
            .into_iter()
            .map(|h| (o.label.get(&h).copied().unwrap_or(0), h))
            .collect();
        keyed.sort_unstable();
        let list: Vec<HeadRef> = keyed.into_iter().map(|(_, h)| h).collect();
        for &h in &list {
            // FORMAT 4: the link in force; its target is kept while the link is the same (a walk
            // that changed was walked again above), else walked in the forest.
            let fol = match self.links_standing(h) {
                None => None,
                Some((st, choice, pred)) => {
                    let kept = if rewalk.contains(&h) {
                        None
                    } else {
                        self.sections
                            .follows
                            .get(&h)
                            .filter(|f| f.choice == choice)
                            .cloned()
                    };
                    Some(kept.unwrap_or_else(|| {
                        let (target, start) = self.walk_target(h, pred, st);
                        Follow {
                            choice,
                            pred,
                            target,
                            stamp: st,
                            start,
                        }
                    }))
                }
            };
            self.note_follow(h, fol);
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
        let heads: Vec<HeadRef> = self
            .rope
            .order()
            .iter()
            .flat_map(|&l| self.rope.leaves[l as usize].pieces.iter())
            .filter(|p| p.head())
            .map(|p| (p.peer, p.counter))
            .collect();
        self.sections.work += heads.len() as u64;
        let sorted = heads
            .windows(2)
            .all(|w| self.cmp_sections(Some(w[0]), Some(w[1])) == Ordering::Less);
        if sorted {
            return;
        }
        let mut order = heads.clone();
        order.sort_by(|a, b| self.cmp_sections(Some(*a), Some(*b)));
        // The rope is built anew in the new order, the pieces before the first head staying first
        // (placed one by one at the end, as 0.1.0 did, each reorder left the leaves it emptied
        // behind: a document reordered often grew without bound, and so did every split's cost).
        let mut first: Vec<Piece> = Vec::new();
        let mut by_head: HashMap<HeadRef, Vec<Piece>> = HashMap::with_capacity(heads.len());
        let mut cur: Option<HeadRef> = None;
        for &l in self.rope.order() {
            for p in &self.rope.leaves[l as usize].pieces {
                if p.head() {
                    let h = (p.peer, p.counter);
                    cur = Some(h);
                    by_head.insert(h, vec![*p]);
                } else {
                    match cur {
                        None => first.push(*p),
                        Some(h) => by_head.get_mut(&h).expect("noted").push(*p),
                    }
                }
            }
        }
        for h in order {
            first.extend(by_head.remove(&h).unwrap_or_default());
        }
        self.rope = crate::rope::Rope::from_pieces(first);
        for m in self.ids.iter_mut() {
            m.clear();
        }
        for (l, leaf) in self.rope.leaves.iter().enumerate() {
            for p in &leaf.pieces {
                self.ids[p.peer as usize].insert(p.counter, l as u32);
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

    /// The head whose key's positions the key of `head` takes (format 4), while `head` follows by a link in force (its section is hidden: its
    /// making undone, or deleted by a cause the link names; the link not released, its move on, the
    /// head it names before `head` before it in the list): the target of its walk. `None`: `head`
    /// follows nothing (its key is its own), or it is no head. As the last settle left it (a read
    /// settles).
    pub fn follows(&self, head: Id) -> Option<Id> {
        let q = self.known_peer(head.peer)?;
        let f = self.sections.follows.get(&(q, head.counter))?;
        Some(Id::new(self.peers[f.target.0 as usize], f.target.1))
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
        for (l, d) in self.sections.off_cut_by_left.iter() {
            if self.sections.off_cut_left.get(&d) != Some(&l) {
                return Err("the undone heads by their left sections are stale".into());
            }
        }
        if self.sections.off_cut_by_left.len() != self.sections.off_cut.len() {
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
        // FORMAT 4: the links and the releases made again from the moves with effect.
        let mut links: HashMap<HeadRef, Vec<Id>> = HashMap::new();
        let mut rels: HashMap<Id, Vec<u32>> = HashMap::new();
        let mut recs: Vec<u32> = self.sections.moved.iter().copied().collect();
        recs.sort_unstable();
        for r in recs {
            let op = self.log.get(r);
            if let Body::Move {
                heads: hs,
                links: ls,
                releases,
                ..
            } = &op.body
            {
                for &i in ls.iter() {
                    let hh = hs[i as usize];
                    if let Some(q) = self.known_peer(hh.peer) {
                        links
                            .entry((q, hh.counter))
                            .or_default()
                            .push(Id::new(op.id.peer, op.id.counter + u64::from(i)));
                    }
                }
                for &c in releases.iter() {
                    rels.entry(c).or_default().push(r);
                }
            }
        }
        for (h, cs) in &links {
            let mut a = cs.clone();
            a.sort_unstable();
            let mut b = self.sections.links_of.get(h).cloned().unwrap_or_default();
            b.sort_unstable();
            if a != b {
                return Err(format!(
                    "head {}@{}: its links are not the ones noted",
                    h.1, h.0
                ));
            }
        }
        if links.len() != self.sections.links_of.len() {
            return Err("links are noted of a head no move links".into());
        }
        // FORMAT 4: the ordered sets of heads, as noted.
        let lk: BTreeSet<HeadRef> = self.sections.links_of.keys().copied().collect();
        if lk != self.sections.linked_heads {
            return Err("the linked heads are not the ones noted".into());
        }
        let ah: BTreeSet<HeadRef> = heads.iter().copied().collect();
        if ah != self.sections.all_heads {
            return Err("the heads are not the ones noted".into());
        }
        // FORMAT 4: the walk forest, as noted.
        self.check_walk_forest()?;
        let mut by_cause: HashMap<Id, HashMap<HeadRef, u32>> = HashMap::new();
        for r in self.sections.moved.iter().copied() {
            if let Body::Move {
                heads: hs,
                links: ls,
                causes,
                ..
            } = &self.log.get(r).body
            {
                for (j, &i) in ls.iter().enumerate() {
                    let hh = hs[i as usize];
                    if let (Some(q), Some(cs)) = (self.known_peer(hh.peer), causes.get(j)) {
                        for &x in cs.iter() {
                            *by_cause
                                .entry(x)
                                .or_default()
                                .entry((q, hh.counter))
                                .or_default() += 1;
                        }
                    }
                }
            }
        }
        if by_cause != self.sections.heads_by_cause {
            return Err("the heads by cause are not the ones noted".into());
        }
        let mut by_head: HashMap<HeadRef, HashMap<Id, u32>> = HashMap::new();
        for (x, m) in &by_cause {
            for (h, n) in m {
                by_head.entry(*h).or_default().insert(*x, *n);
            }
        }
        if by_head != self.sections.causes_by_head {
            return Err("the causes by head are not the ones noted".into());
        }
        let naive_follow = |h: HeadRef| -> Option<(Id, HeadRef)> {
            let cs = links.get(&h)?;
            let hid = Id::new(self.peers[h.0 as usize], h.1);
            let mut best: Option<(crate::id::Stamp, Id, HeadRef)> = None;
            for &c in cs {
                if self.choice_off(c) {
                    continue;
                }
                let st = {
                    let q = self.known_peer(c.peer)?;
                    self.log.get(self.log.find(q, c.counter)?).stamp()
                };
                // Released: a move that is on names `c` among the choices it releases.
                let _ = (hid, st);
                let released = rels
                    .get(&c)
                    .is_some_and(|rs| rs.iter().any(|&r2| !self.choice_off(self.log.get(r2).id)));
                if released {
                    continue;
                }
                if !self.link_holds(c, h) {
                    continue;
                }
                let q = self.known_peer(c.peer)?;
                let rec = self.log.find(q, c.counter)?;
                let op = self.log.get(rec);
                let Body::Move { heads: hs, .. } = &op.body else {
                    continue;
                };
                let i = (c.counter - op.id.counter) as usize;
                let p = hs[i - 1];
                let pred = (self.known_peer(p.peer)?, p.counter);
                if o.label[&pred] >= o.label[&h] {
                    continue;
                }
                if best.is_none_or(|b| op.stamp() > b.0) {
                    best = Some((op.stamp(), c, pred));
                }
            }
            let (st, c, pred) = best?;
            Some((c, self.follow_target(h, pred, st)))
        };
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
            let fol = naive_follow(*h);
            let kept = self.sections.follows.get(h).map(|f| (f.choice, f.target));
            if fol != kept {
                return Err(format!(
                    "head {}@{}: follows {:?} computed, {:?} kept",
                    h.1, self.peers[h.0 as usize], fol, kept
                ));
            }
            let p: KeyPrefix = if let Some((_, t)) = fol {
                fresh.get(&t).cloned().unwrap_or_else(KeyPrefix::none)
            } else if let Some(c) = src {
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

// ----- FORMAT 4: links ----------------------------------------------------------------------
//
// A move of format 4 (tag 16) may say that its choice for head `i` (i >= 1) is **linked** to its
// head `i - 1`, its predecessor (its writer saw the head hidden, its text continuing the
// predecessor's paragraph). A linked choice that is on, that no release in force names, and whose
// predecessor is before its head in the list is a **link** of that head; the one with the largest
// stamp is **in force**, and while one is the head shows the **followed key** whatever its place
// register shows: the positions of its **target**'s key, then itself. The target is the section
// that holds the head's `left` when that is the predecessor, or a section cut from the
// predecessor's text by a chain of sections each cut from text and made after the move (each
// holding its `left` in the next, the last in the predecessor); with no such chain, the
// predecessor. A release (of a move with effect) names a linked choice of one of its own heads
// and takes it, and every linked choice of that head whose move has a smaller stamp, out of force
// while its own choice for that head is on.

impl Doc {
    /// The move (with effect) a choice `c` is a position of, with its log index and `c`'s place.
    fn choice_move(&self, c: Id) -> Option<(u32, usize)> {
        let q = self.known_peer(c.peer)?;
        let rec = self.log.find(q, c.counter)?;
        if !self.sections.moved.contains(&rec) {
            return None;
        }
        let op = self.log.get(rec);
        match &op.body {
            Body::Move { heads, .. } => {
                let i = (c.counter - op.id.counter) as usize;
                (i < heads.len()).then_some((rec, i))
            }
            _ => None,
        }
    }

    /// Notes the links and the releases of move `rec`, which has effect.
    pub(crate) fn note_links(&mut self, rec: u32) {
        let op = self.log.get(rec);
        let Body::Move {
            heads,
            links,
            releases,
            ..
        } = &op.body
        else {
            return;
        };
        if links.is_empty() && releases.is_empty() {
            return;
        }
        let (peer, first) = (op.id.peer, op.id.counter);
        let causes = match &op.body {
            Body::Move { causes, .. } => causes.clone(),
            _ => Default::default(),
        };
        let (heads, links, releases) = (heads.clone(), links.clone(), releases.clone());
        for (j, &i) in links.iter().enumerate() {
            let h = heads[i as usize];
            if let Some(q) = self.known_peer(h.peer) {
                self.sections.linked_heads.insert((q, h.counter));
                if let Some(cs) = causes.get(j) {
                    for &x in cs.iter() {
                        *self
                            .sections
                            .heads_by_cause
                            .entry(x)
                            .or_default()
                            .entry((q, h.counter))
                            .or_default() += 1;
                        *self
                            .sections
                            .causes_by_head
                            .entry((q, h.counter))
                            .or_default()
                            .entry(x)
                            .or_default() += 1;
                    }
                }
                let c = Id::new(peer, first + u64::from(i));
                // (Kept in the order of their moves' stamps: the newest standing is found first.)
                let st = self.link_stamp(c);
                let at = {
                    let v = self.sections.links_of.get(&(q, h.counter));
                    v.map_or(0, |v| v.partition_point(|x| self.link_stamp(*x) <= st))
                };
                self.sections
                    .links_of
                    .entry((q, h.counter))
                    .or_default()
                    .insert(at, c);
                self.section_dirty((q, h.counter));
            }
        }
        for &c in releases.iter() {
            self.sections.released_of.entry(c).or_default().push(rec);
            if let Some(h) = self.choice_head(c) {
                self.section_dirty(h);
            }
        }
    }

    /// FORMAT 4: the head linked choice `c` names (`None`: its move is not integrated, or `c` is
    /// no choice of a move).
    pub(crate) fn choice_head(&self, c: Id) -> Option<HeadRef> {
        let (rec, i) = self.choice_move(c)?;
        let Body::Move { heads, .. } = &self.log.get(rec).body else {
            return None;
        };
        let h = heads.get(i)?;
        Some((self.known_peer(h.peer)?, h.counter))
    }

    /// FORMAT 4: whether linked choice `c` is released: a move with effect that is on names it.
    pub(crate) fn released(&self, c: Id) -> bool {
        self.sections.released_of.get(&c).is_some_and(|rs| {
            rs.iter()
                .any(|&r| self.sections.moved.contains(&r) && !self.choice_off(self.log.get(r).id))
        })
    }

    /// FORMAT 4, a writer: the linked choices of head `h` it releases when it moves `h` without
    /// linking it: every one it has, also one another writer's release takes already (that release
    /// may be undone, and this one stands for the move it goes with), but not one a release of its
    /// own that is on takes (its own release goes off only by an undo, and its undo takes this move
    /// off first: the undo is last in, first out).
    pub(crate) fn links_to_release(&self, h: Id) -> Vec<Id> {
        let Some(q) = self.known_peer(h.peer) else {
            return Vec::new();
        };
        self.sections
            .links_of
            .get(&(q, h.counter))
            .map(|cs| {
                cs.iter()
                    .copied()
                    .filter(|c| !self.released_by_own(*c))
                    .collect()
            })
            .unwrap_or_default()
    }

    /// FORMAT 4, a writer: whether linked choice `c` is released by a move of its own that is on.
    fn released_by_own(&self, c: Id) -> bool {
        self.sections.released_of.get(&c).is_some_and(|rs| {
            rs.iter().any(|&r| {
                let id = self.log.get(r).id;
                id.peer == self.peer && self.sections.moved.contains(&r) && !self.choice_off(id)
            })
        })
    }

    /// FORMAT 4: notes the roots a deletion again (tag 17) repeats: each a deletion of its own
    /// writer at a smaller counter (any other name repeats nothing). The heads whose links name
    /// such a root are placed again: the newest of a root's chain decides whether it hides.
    pub(crate) fn note_repeats(&mut self, rec: u32) {
        let op = self.log.get(rec);
        let Body::Delete { repeats, .. } = &op.body else {
            return;
        };
        let e = op.id;
        let roots: Vec<Id> = repeats
            .iter()
            .copied()
            .filter(|d| d.peer == e.peer && d.counter < e.counter)
            .collect();
        for d in roots {
            self.sections.repeated_by.entry(d).or_default().push(rec);
            self.dirty_cause(d);
        }
    }

    /// FORMAT 4: forgets the roots of a deletion again taken back.
    pub(crate) fn unnote_repeats(&mut self, rec: u32) {
        let Body::Delete { repeats, .. } = &self.log.get(rec).body else {
            return;
        };
        for d in repeats.clone().iter() {
            if let Some(v) = self.sections.repeated_by.get_mut(d) {
                v.retain(|x| *x != rec);
                if v.is_empty() {
                    self.sections.repeated_by.remove(d);
                }
                self.dirty_cause(*d);
            }
        }
    }

    /// FORMAT 4: notes that the heads whose links name cause `d` are to be placed again (once
    /// a settle, however many deletions again of it came).
    fn dirty_cause(&mut self, d: Id) {
        if self.sections.heads_by_cause.contains_key(&d) {
            self.sections.dirty_causes.push(d);
        }
    }

    /// FORMAT 4: the deletion that decides for cause `d`: the newest of `d` and the deletions
    /// again of its writer that name `d` as their root (`None`: `d` is no deletion).
    pub(crate) fn cause_decider(&self, d: Id) -> Option<u32> {
        let q = self.known_peer(d.peer)?;
        let rec = self.log.find(q, d.counter)?;
        let op = self.log.get(rec);
        if op.id != d || !matches!(op.body, Body::Delete { .. }) {
            return None;
        }
        // (While a replica reads without its open group, a member of that group is not there.)
        let reading = |r: u32| {
            let id = self.log.get(r).id;
            id.peer == self.peer
                && self
                    .sections
                    .reading_off
                    .iter()
                    .any(|&(a, l)| id.counter >= a && id.counter < a + l)
        };
        Some(
            self.sections
                .repeated_by
                .get(&d)
                .and_then(|v| v.iter().rev().copied().find(|&r| !reading(r)))
                .unwrap_or(rec),
        )
    }

    /// FORMAT 4: whether cause `cause` hides head `h`: `h` itself with its insertion off; or, for
    /// a deletion, the newest of it and the deletions again of its writer that name it as their
    /// root is on and names `h`.
    pub(crate) fn cause_hides(&self, cause: Id, h: HeadRef) -> bool {
        let hid = Id::new(self.peers[h.0 as usize], h.1);
        if cause == hid {
            return self.head_off(h);
        }
        let Some(r) = self.cause_decider(cause) else {
            return false;
        };
        let op = self.log.get(r);
        let Body::Delete { targets, .. } = &op.body else {
            return false;
        };
        !self.choice_off(op.id) && targets.iter().any(|t| t.contains(hid))
    }

    /// FORMAT 4: whether the linked choice `c` of head `h` holds: `h`'s insertion is off (an
    /// undone split always hides its head), or one of its causes still hides `h`.
    pub(crate) fn link_holds(&self, c: Id, h: HeadRef) -> bool {
        if self.head_off(h) {
            return true;
        }
        let Some((rec, i)) = self.choice_move(c) else {
            return false;
        };
        let Body::Move { links, causes, .. } = &self.log.get(rec).body else {
            return false;
        };
        let Ok(j) = links.binary_search(&(i as u32)) else {
            return false;
        };
        if let Some(cs) = causes.get(j)
            && cs.iter().any(|x| self.cause_hides(*x, h))
        {
            return true;
        }
        false
    }

    /// FORMAT 4, a writer: what hides head `h` now, as the causes of a link: `h` itself when its
    /// insertion is off, and for every deletion that is on and names it, its root (a deletion
    /// again names its roots; any other deletion is its own root). Found among the deletions
    /// that name a head (`head_dels`), from the newest.
    #[cfg_attr(not(debug_assertions), allow(dead_code))]
    pub(crate) fn causes_of(&self, h: Id) -> Vec<Id> {
        let Some(q) = self.known_peer(h.peer) else {
            return Vec::new();
        };
        let mut out = Vec::new();
        if self.head_off((q, h.counter)) {
            out.push(h);
        }
        let Some(at) = self.locate(q, h.counter) else {
            return out;
        };
        let mut need = self.piece(at).dels;
        for &r in self.sections.head_dels.iter().rev() {
            if need == 0 {
                break;
            }
            let op = self.log.get(r);
            if let Body::Delete { targets, repeats } = &op.body
                && !self.is_off(op.id)
                && targets.iter().any(|t| t.contains(h))
            {
                let e = op.id;
                let roots: Vec<Id> = repeats
                    .iter()
                    .copied()
                    .filter(|d| d.peer == e.peer && d.counter < e.counter)
                    .collect();
                if roots.is_empty() {
                    out.push(e);
                } else {
                    out.extend(roots);
                }
                need -= 1;
            }
        }
        let mut seen = HashSet::new();
        out.retain(|x| seen.insert(*x));
        out
    }

    /// FORMAT 4: `causes_of` for every head of `hs` at once, in one pass over the log of deletions
    /// that name heads, from its end (a move of a paragraph of many joined parts asks for all its
    /// parts: one pass, not one a part).
    pub(crate) fn causes_of_many(&self, hs: &[Id]) -> Vec<Vec<Id>> {
        let mut out: Vec<Vec<Id>> = vec![Vec::new(); hs.len()];
        let mut need: Vec<u32> = vec![0; hs.len()];
        let mut slots: std::collections::BTreeMap<HeadRef, usize> =
            std::collections::BTreeMap::new();
        let mut total: u64 = 0;
        for (i, h) in hs.iter().enumerate() {
            let Some(q) = self.known_peer(h.peer) else {
                continue;
            };
            if self.head_off((q, h.counter)) {
                out[i].push(*h);
            }
            let Some(at) = self.locate(q, h.counter) else {
                continue;
            };
            need[i] = self.piece(at).dels;
            total += u64::from(need[i]);
            slots.insert((q, h.counter), i);
        }
        let mut hit: Vec<usize> = Vec::new();
        for &r in self.sections.head_dels.iter().rev() {
            if total == 0 {
                break;
            }
            let op = self.log.get(r);
            let Body::Delete { targets, repeats } = &op.body else {
                continue;
            };
            if self.is_off(op.id) {
                continue;
            }
            hit.clear();
            for t in targets.iter() {
                let Some(q) = self.known_peer(t.start.peer) else {
                    continue;
                };
                for (_, &i) in slots.range((q, t.start.counter)..(q, t.end())) {
                    if need[i] > 0 {
                        hit.push(i);
                    }
                }
            }
            if hit.is_empty() {
                continue;
            }
            hit.sort_unstable();
            hit.dedup();
            let e = op.id;
            let roots: Vec<Id> = repeats
                .iter()
                .copied()
                .filter(|d| d.peer == e.peer && d.counter < e.counter)
                .collect();
            for &i in &hit {
                if roots.is_empty() {
                    out[i].push(e);
                } else {
                    out[i].extend(roots.iter().copied());
                }
                need[i] -= 1;
                total -= 1;
            }
        }
        for o in out.iter_mut() {
            let mut seen = HashSet::new();
            o.retain(|x| seen.insert(*x));
        }
        out
    }

    /// FORMAT 4: whether the deletion of `targets` names a head.
    pub(crate) fn names_a_head(&self, targets: &[crate::id::IdRange]) -> bool {
        targets.iter().any(|r| {
            self.known_peer(r.start.peer).is_some_and(|q| {
                self.sections
                    .all_heads
                    .range((q, r.start.counter)..(q, r.end()))
                    .next()
                    .is_some()
            })
        })
    }

    /// Forgets the links and the releases of move `rec` (a transaction taken back).
    pub(crate) fn unnote_links(&mut self, rec: u32) {
        let op = self.log.get(rec);
        let Body::Move {
            heads,
            links,
            releases,
            ..
        } = &op.body
        else {
            return;
        };
        let (peer, first) = (op.id.peer, op.id.counter);
        let causes = match &op.body {
            Body::Move { causes, .. } => causes.clone(),
            _ => Default::default(),
        };
        let (heads, links, releases) = (heads.clone(), links.clone(), releases.clone());
        for (j, &i) in links.iter().enumerate() {
            let h = heads[i as usize];
            if let Some(q) = self.known_peer(h.peer) {
                if let Some(cs) = causes.get(j) {
                    for &x in cs.iter() {
                        if let Some(v) = self.sections.heads_by_cause.get_mut(&x) {
                            if let Some(n) = v.get_mut(&(q, h.counter)) {
                                *n -= 1;
                                if *n == 0 {
                                    v.remove(&(q, h.counter));
                                }
                            }
                            if v.is_empty() {
                                self.sections.heads_by_cause.remove(&x);
                            }
                        }
                        if let Some(v) = self.sections.causes_by_head.get_mut(&(q, h.counter)) {
                            if let Some(n) = v.get_mut(&x) {
                                *n -= 1;
                                if *n == 0 {
                                    v.remove(&x);
                                }
                            }
                            if v.is_empty() {
                                self.sections.causes_by_head.remove(&(q, h.counter));
                            }
                        }
                    }
                }
                let c = Id::new(peer, first + u64::from(i));
                if let Some(v) = self.sections.links_of.get_mut(&(q, h.counter)) {
                    v.retain(|x| *x != c);
                    if v.is_empty() {
                        self.sections.links_of.remove(&(q, h.counter));
                        self.sections.linked_heads.remove(&(q, h.counter));
                    }
                }
                self.section_dirty((q, h.counter));
            }
        }
        for &c in releases.iter() {
            if let Some(v) = self.sections.released_of.get_mut(&c) {
                v.retain(|x| *x != rec);
                if v.is_empty() {
                    self.sections.released_of.remove(&c);
                }
            }
            if let Some(h) = self.choice_head(c) {
                self.section_dirty(h);
            }
        }
    }

    /// The heads of the moves among peer `q`'s counters `ranges` that link or release: their
    /// sections are placed again when those counters are turned off or on.
    pub(crate) fn dirty_linking(&mut self, q: u32, ranges: &[(u64, u64)]) {
        if self.sections.links_of.is_empty() && self.sections.released_of.is_empty() {
            return;
        }
        let mut hs: Vec<HeadRef> = Vec::new();
        for &(a, b) in ranges {
            for r in self.log.range(q, a, b) {
                if let Body::Move {
                    heads,
                    links,
                    releases,
                    ..
                } = &self.log.get(r).body
                    && (!links.is_empty() || !releases.is_empty())
                {
                    hs.extend(
                        heads
                            .iter()
                            .filter_map(|h| Some((self.known_peer(h.peer)?, h.counter))),
                    );
                    hs.extend(releases.iter().filter_map(|c| self.choice_head(*c)));
                }
            }
        }
        for h in hs {
            self.section_dirty(h);
        }
    }

    /// Whether choice `c` is off (its open group, read without, counts as off).
    fn choice_off(&self, c: Id) -> bool {
        self.is_off(c)
            || (c.peer == self.peer
                && self
                    .sections
                    .reading_off
                    .iter()
                    .any(|&(a, l)| c.counter >= a && c.counter < a + l))
    }

    /// The stamp of the move of a linked choice `c` (`None`: not integrated, or no move).
    fn link_stamp(&self, c: Id) -> Option<crate::id::Stamp> {
        let (rec, _) = self.choice_move(c)?;
        Some(self.log.get(rec).stamp())
    }

    /// The visible head of the paragraph section `x` is shown in: the nearest visible head at or
    /// before it in the order shown (`None`: before every visible head).
    pub(crate) fn paragraph_of(&self, x: HeadRef) -> Option<HeadRef> {
        let mut k = self.head_rank(x)?;
        loop {
            let h = self.nth_head(k)?;
            if self.head_visible(h) {
                return Some(h);
            }
            k = k.checked_sub(1)?;
        }
    }

    pub(crate) fn head_visible(&self, h: HeadRef) -> bool {
        self.locate(h.0, h.1)
            .is_some_and(|at| self.piece(at).visible())
    }

    fn head_stamp(&self, h: HeadRef) -> Option<crate::id::Stamp> {
        let rec = self.log.find(h.0, h.1)?;
        Some(self.log.get(rec).stamp())
    }

    /// Whether head `a` is before head `b` in the list.
    pub(crate) fn list_before(&self, a: HeadRef, b: HeadRef) -> bool {
        match &self.sections.order {
            Some(o) => match (o.label.get(&a), o.label.get(&b)) {
                (Some(x), Some(y)) => x < y,
                _ => false,
            },
            None => match (self.head_rank(a), self.head_rank(b)) {
                (Some(x), Some(y)) => x < y,
                _ => false,
            },
        }
    }

    /// The links of head `h` that are in force (on, not released, the predecessor before `h`
    /// in the list), each as (stamp, choice, predecessor).
    fn links_standing(&self, h: HeadRef) -> Option<(crate::id::Stamp, Id, HeadRef)> {
        let cs = self.sections.links_of.get(&h)?;
        // (No link of `h` holds unless its insertion is off or a cause one of its links names hides
        // it: asked once a cause, so a join undone and redone over many links of one head costs
        // the causes and not the links.)
        if !self.head_off(h)
            && !self
                .sections
                .causes_by_head
                .get(&h)
                .is_some_and(|m| m.keys().any(|x| self.cause_hides(*x, h)))
        {
            return None;
        }
        // (In the order of their stamps: the newest that stands is in force.)
        for &c in cs.iter().rev() {
            if self.choice_off(c) || self.released(c) {
                continue;
            }
            let Some((rec, i)) = self.choice_move(c) else {
                continue;
            };
            let op = self.log.get(rec);
            let Body::Move { heads, .. } = &op.body else {
                continue;
            };
            if i == 0 {
                continue;
            }
            let p = heads[i - 1];
            let Some(pq) = self.known_peer(p.peer) else {
                continue;
            };
            let pred = (pq, p.counter);
            if !self.list_before(pred, h) {
                continue;
            }
            if !self.link_holds(c, h) {
                continue;
            }
            return Some((op.stamp(), c, pred));
        }
        None
    }

    /// The target of head `h` that follows `pred` by a link of stamp `st`, by the rule's own walk
    /// (FORMAT.md, read as it is written: `check_sections` holds the walk forest against it).
    pub(crate) fn follow_target(&self, h: HeadRef, pred: HeadRef, st: crate::id::Stamp) -> HeadRef {
        let mut chain: Vec<HeadRef> = Vec::new();
        let mut q = self.left_section(h);
        loop {
            match q {
                Some(x) if x == pred => break,
                Some(x)
                    if x != h
                        && self.list_before(pred, x)
                        && self.list_before(x, h)
                        && self.cut_from_text(x) =>
                {
                    chain.push(x);
                    q = self.left_section(x);
                }
                _ => return pred,
            }
        }
        let mut target = pred;
        // (Cuts newer than the move, by stamps, from the predecessor on.)
        for &x in chain.iter().rev() {
            if self.head_stamp(x).is_some_and(|y| y > st) {
                target = x;
            } else {
                break;
            }
        }
        target
    }

    /// Notes what head `h` follows now (`None`: nothing).
    pub(crate) fn note_follow(&mut self, h: HeadRef, f: Option<Follow>) {
        if self.sections.follows.get(&h) == f.as_ref() {
            return;
        }
        if let Some(o) = self.sections.follows.remove(&h) {
            self.sections.followed_by.remove(o.target, h);
            // (Where it is noted: under its start as noted, or, when a head made since took its
            // group, under the section that holds its `left` now.)
            let e = self.head_left_elem(h);
            let mut found = false;
            for at in [Some(o.start), self.left_section_if_moved(h, o.start)]
                .into_iter()
                .flatten()
            {
                if let Some(set) = self.sections.walk_starts.get_mut(&at) {
                    found = set.remove(e, h);
                    if set.is_empty() {
                        self.sections.walk_starts.remove(&at);
                    }
                }
                if found {
                    break;
                }
            }
        }
        if let Some(f) = f {
            self.sections.followed_by.insert(f.target, h);
            let e = self.head_left_elem(h);
            self.sections
                .walk_starts
                .entry(f.start)
                .or_default()
                .insert(e, h);
            self.sections.follows.insert(h, f);
        }
    }

    // ----- FORMAT 4: the walk forest -------------------------------------

    /// The section a target walk goes on to from head `x`, and the section that holds `x`'s
    /// `left` with whether `x` was cut from text (what `walk_kids` notes it under).
    fn walk_step(&self, x: HeadRef) -> (Option<HeadRef>, Option<HeadRef>, bool) {
        if !self.cut_from_text(x) {
            return (None, None, false);
        }
        let l = self.left_section(x);
        (l.filter(|p| self.list_before(*p, x)), l, true)
    }

    /// The node of head `s` in the walk forest, computed (with the sections above it that are not
    /// in it yet) when it is not there: each section once, whatever the number of walks that read it.
    fn walk_node(&mut self, s: HeadRef) -> WalkNode {
        if let Some(n) = self.sections.walk.get(&s) {
            return *n;
        }
        let bound = self.rope.total().heads as usize + 1;
        // Each: the section, and its step (the section it goes on to, the one that held its `left`, cut from text).
        type Step = (Option<HeadRef>, Option<HeadRef>, bool);
        let mut path: Vec<(HeadRef, Step)> = Vec::new();
        let mut v = s;
        loop {
            let step = self.walk_step(v);
            path.push((v, step));
            match step.0 {
                Some(p) if !self.sections.walk.contains_key(&p) && path.len() < bound => v = p,
                _ => break,
            }
        }
        let mut last = None;
        for &(v, (up, left, cut)) in path.iter().rev() {
            let st = self.head_stamp(v);
            let parent = up.and_then(|p| self.sections.walk.get(&p).copied().map(|n| (p, n)));
            let node = match parent {
                None => WalkNode {
                    up: None,
                    left,
                    cut,
                    depth: 0,
                    jump: v,
                    jmin: None,
                },
                Some((p, pn)) => self.walk_child(p, &pn, left, cut, st),
            };
            self.sections.walk.insert(v, node);
            if cut {
                let e = self.head_left_elem(v);
                self.sections
                    .walk_kids
                    .entry(left)
                    .or_default()
                    .insert(e, v);
            }
            last = Some(node);
        }
        last.expect("a node")
    }

    /// The node of a section whose parent in the forest is `p` (Myers's rule: the jump of a child
    /// skips the jumps of its parent and of the parent's jump when those two cover as many sections,
    /// else it is the parent).
    fn walk_child(
        &self,
        p: HeadRef,
        pn: &WalkNode,
        left: Option<HeadRef>,
        cut: bool,
        st: Option<crate::id::Stamp>,
    ) -> WalkNode {
        let jn = self.sections.walk[&pn.jump];
        let jjd = self.sections.walk[&jn.jump].depth;
        if pn.depth > 0 && pn.depth - jn.depth == jn.depth - jjd {
            WalkNode {
                up: Some(p),
                left,
                cut,
                depth: pn.depth + 1,
                jump: jn.jump,
                jmin: st.min(pn.jmin).min(jn.jmin),
            }
        } else if pn.depth == 0 {
            // (A child of a root: its jump is the root, and it covers itself alone.)
            WalkNode {
                up: Some(p),
                left,
                cut,
                depth: 1,
                jump: p,
                jmin: st,
            }
        } else {
            WalkNode {
                up: Some(p),
                left,
                cut,
                depth: pn.depth + 1,
                jump: p,
                jmin: st,
            }
        }
    }

    /// The ancestor of `v` at depth `d` (`v`'s depth at least `d`).
    fn walk_ancestor(&self, mut v: HeadRef, d: u32) -> HeadRef {
        loop {
            let n = &self.sections.walk[&v];
            if n.depth <= d {
                return v;
            }
            if self.sections.walk[&n.jump].depth >= d {
                v = n.jump;
            } else {
                v = n.up.expect("not a root");
            }
        }
    }

    /// The oldest stamp of the heads from `v` up to its ancestor at depth `d`, both with (`None`: a
    /// head without one, older than every stamp).
    fn walk_min(&self, mut v: HeadRef, d: u32) -> Option<crate::id::Stamp> {
        let mut m: Option<Option<crate::id::Stamp>> = None;
        let take = |m: Option<Option<crate::id::Stamp>>, x: Option<crate::id::Stamp>| {
            Some(m.map_or(x, |y| y.min(x)))
        };
        loop {
            let n = &self.sections.walk[&v];
            if n.depth <= d {
                return take(m, self.head_stamp(v)).flatten();
            }
            if self.sections.walk[&n.jump].depth >= d {
                m = take(m, n.jmin);
                v = n.jump;
            } else {
                m = take(m, self.head_stamp(v));
                v = n.up.expect("not a root");
            }
        }
    }

    /// The target of head `h` that follows `pred` by a link of stamp `st` (FORMAT.md's walk, in the
    /// forest), and the section its walk starts at. The walk from the section holding `h`'s `left`
    /// reaches `pred` when `pred` is its ancestor in the forest; the target is then the deepest
    /// section on the way down from `pred` whose heads from `pred` on all have stamps above `st`.
    fn walk_target(
        &mut self,
        h: HeadRef,
        pred: HeadRef,
        st: crate::id::Stamp,
    ) -> (HeadRef, Option<HeadRef>) {
        let start = self.left_section(h);
        let Some(s) = start else {
            return (pred, start);
        };
        if s == pred {
            return (pred, start);
        }
        let sn = self.walk_node(s);
        let pn = self.walk_node(pred);
        if pn.depth >= sn.depth || self.walk_ancestor(s, pn.depth) != pred {
            return (pred, start);
        }
        let top = pn.depth + 1;
        let young = |d: &Doc, at: u32| -> bool {
            let v = d.walk_ancestor(s, at);
            d.walk_min(v, top).is_some_and(|m| m > st)
        };
        if young(self, sn.depth) {
            return (s, start);
        }
        if !young(self, top) {
            return (pred, start);
        }
        // (The deepest depth whose heads from the top on are all younger than the link: between
        // `lo`, which is, and `hi`, which is not.)
        let (mut lo, mut hi) = (top, sn.depth);
        while hi - lo > 1 {
            let mid = lo + (hi - lo) / 2;
            if young(self, mid) {
                lo = mid;
            } else {
                hi = mid;
            }
        }
        (self.walk_ancestor(s, lo), start)
    }

    /// Head `h` was made in section `cut`: the sections of the walk forest whose `left` it took go,
    /// each with the sections under it, and every follower whose walk starts at one of them, or whose
    /// own `left` it took, is to be walked again. Nothing else changes a walk: a walk reads the
    /// sections that hold elements, the list's order and the `Head`s' fields, never a key, a register,
    /// a deletion or whether an insertion is on.
    fn walk_cut(&mut self, cut: Option<HeadRef>, h: HeadRef) {
        if self.sections.walk_kids.is_empty() && self.sections.walk_starts.is_empty() {
            return;
        }
        // A head made while followers of an earlier one wait to be walked again (a transaction or an
        // import that makes several): the earlier cut left sections out of the forest, and its
        // followers' walks through them are not where this cut can find them. Every waiting follower,
        // and every one this cut gives, is then walked again for its target.
        if !self.sections.walk_dirty.is_empty() {
            self.sections.walk_all_retarget = true;
        }
        // (What the new head took is read by what it took, and moved at once: a transaction or an
        // import that makes many heads in the section many walks start at does not read every head
        // noted under `cut` for each.)
        let gone: Vec<HeadRef> = self
            .walk_taken(true, cut, h)
            .into_iter()
            .flat_map(|(_, set)| set.into_iter())
            .collect();
        let mut moved: Vec<HeadRef> = Vec::new();
        {
            // The followers whose `left` the new head took start at it now: their group is noted
            // under it at once, as a whole (their `Follow::start` is noted again at the settle). A
            // group's followers are given to be walked again the first time a head takes it since
            // the settle, and not read again by the next head that takes it (each one is in
            // `walk_dirty` then, and every waiting follower is walked again for its target).
            // When the part of `cut` before `h` has fewer pieces than
            // `h`'s section (the two read in turns, so this costs the smaller), the map of `cut` is
            // taken whole and the groups of that part are put back: a head made costs the smaller
            // side of its cut, and the followers of a map are given once a settle.
            let epoch = self.sections.walk_epoch + 1;
            let mut spent = 0u64;
            let kept = self.walk_kept_before(cut, h, &mut spent);
            self.sections.work += spent;
            if let Some(kept) = kept {
                let mut m = self.sections.walk_starts.remove(&cut).expect("noted");
                let mut back = ByLeft {
                    marked: m.marked,
                    ..ByLeft::default()
                };
                for k in kept {
                    let set = m.by.take(k);
                    if !set.is_empty() {
                        back.by.put(k, set);
                    }
                }
                if !back.is_empty() {
                    self.sections.walk_starts.insert(cut, back);
                }
                if !m.is_empty() {
                    if m.marked != epoch {
                        moved.extend(m.heads());
                        m.marked = epoch;
                    }
                    let to = self.sections.walk_starts.entry(Some(h)).or_default();
                    if to.is_empty() {
                        *to = m;
                    } else {
                        let mk = to.marked.min(m.marked);
                        to.by.extend_from(m.by);
                        to.marked = mk;
                    }
                }
            }
            let src_marked = self
                .sections
                .walk_starts
                .get(&cut)
                .is_some_and(|m| m.marked == epoch);
            for (e, set) in self.walk_taken(false, cut, h) {
                if !src_marked && self.sections.walk_moved.insert(e) {
                    moved.extend(set.iter().copied());
                }
                let to = self.sections.walk_starts.entry(Some(h)).or_default();
                let was_empty = to.is_empty();
                to.by.put(e, set);
                if was_empty && src_marked {
                    to.marked = epoch;
                } else if !src_marked {
                    to.marked = 0;
                }
            }
        }
        let mut forgotten: HashSet<HeadRef> = HashSet::new();
        for r in gone {
            self.walk_forget(r, &mut forgotten, &mut moved);
        }
        // When the new head was cut from the text of `cut` (its own `left` is there), it is put
        // between `cut` and the sections whose `left` it took, on every walk through them and on none
        // other: such a walk keeps its target unless its target is `cut` or under it and its
        // predecessor is not under it (the run of newer cuts from the predecessor down reached the new
        // head's place). Otherwise (a head made at the same place at the same time stands between
        // the new head's `left` and `cut`, or the new head was not cut from text) the walks through
        // them leave `cut` out, or end at the new head: each is walked again for its target.
        let between = self.left_section(h) == cut && self.cut_from_text(h);
        self.sections.work += (moved.len() + forgotten.len()) as u64;
        for f in moved {
            if !self.sections.walk_dirty.insert(f) && self.sections.walk_retarget.contains(&f) {
                continue;
            }
            let retarget = match self.sections.follows.get(&f) {
                None => true,
                Some(fo) => {
                    !between
                        || ((Some(fo.target) == cut || forgotten.contains(&fo.target))
                            && !forgotten.contains(&fo.pred))
                }
            };
            if retarget {
                self.sections.walk_retarget.insert(f);
            }
        }
    }

    /// The elements of `cut`'s map of followers that `cut` keeps after
    /// head `h` was made in it (those in `cut`'s own text, read from its head to the first head after
    /// it), when that side is the smaller: the two sides, `cut`'s text and `h`'s section, are read in
    /// turns, a piece or a group of the map at a time, so this costs the smaller of them. `None` when
    /// `h`'s section ends first (the read by what `h` took decides, at the cost of that side).
    fn walk_kept_before(
        &self,
        cut: Option<HeadRef>,
        h: HeadRef,
        spent: &mut u64,
    ) -> Option<Vec<(u32, u64)>> {
        let noted = self.sections.walk_starts.get(&cut)?;
        if noted.by.contains_key(&NO_LEFT) {
            return None;
        }
        let mut pc = match cut {
            Some(c) => {
                let (l, k) = self.locate(c.0, c.1)?;
                (l, k + 1)
            }
            None => (self.rope.first(), 0),
        };
        // (A follower whose `left` is `cut`'s head itself starts at `cut`.)
        let mut kept = Vec::new();
        if let Some(c) = cut
            && noted.by.contains_key(&c)
        {
            kept.push(c);
        }
        let (sl, sk) = self.locate(h.0, h.1)?;
        let mut sc = (sl, sk + 1);
        // Each side: the rest of the piece being read, as (peer, next counter, end).
        let mut bcur: Option<(u32, u64, u64)> = None;
        let mut acur: Option<(u32, u64, u64)> = None;
        let (mut bspent, mut aspent) = (0usize, 0usize);
        loop {
            *spent = (bspent + aspent) as u64;
            if bspent <= aspent {
                bspent += 1;
                if let Some((q, from, end)) = bcur {
                    if let Some(k) = noted.by.keys_in((q, from), (q, end)).next() {
                        kept.push(k);
                        bcur = Some((q, k.1 + 1, end));
                        continue;
                    }
                    bcur = None;
                    continue;
                }
                match self.walk_next_piece(&mut pc) {
                    Some(p) if p.head() => return Some(kept),
                    Some(p) => bcur = Some((p.peer, p.counter, p.end())),
                    None => return Some(kept),
                }
            } else {
                aspent += 1;
                if let Some((q, from, end)) = acur {
                    if let Some(k) = noted.by.keys_in((q, from), (q, end)).next() {
                        acur = Some((q, k.1 + 1, end));
                        continue;
                    }
                    acur = None;
                    continue;
                }
                match self.walk_next_piece(&mut sc) {
                    Some(p) if !p.head() => acur = Some((p.peer, p.counter, p.end())),
                    _ => return None,
                }
            }
        }
    }

    /// The piece at a cursor of the rope (leaf, index), the cursor moved past it.
    fn walk_next_piece(&self, at: &mut (u32, usize)) -> Option<crate::rope::Piece> {
        loop {
            let ps = &self.rope.leaves[at.0 as usize].pieces;
            if at.1 < ps.len() {
                let p = ps[at.1];
                at.1 += 1;
                return Some(p);
            }
            at.0 = self.rope.next(at.0)?;
            at.1 = 0;
        }
    }

    /// The section that holds head `h`'s `left` now, when that is not `noted`.
    fn left_section_if_moved(&self, h: HeadRef, noted: Option<HeadRef>) -> Option<Option<HeadRef>> {
        let now = self.left_section(h);
        (now != noted).then_some(now)
    }

    /// The element head `h`'s `Head` names as its `left`, as `ByLeft` keys it (`NO_LEFT`: none).
    pub(crate) fn head_left_elem(&self, h: HeadRef) -> (u32, u64) {
        let Some(rec) = self.log.find(h.0, h.1) else {
            return NO_LEFT;
        };
        match &self.log.get(rec).body {
            Body::Embed { left: Some(l), .. } => match self.known_peer(l.peer) {
                Some(q) => (q, l.counter),
                None => NO_LEFT,
            },
            _ => NO_LEFT,
        }
    }

    /// FORMAT 4: head `h` was just made in section `cut`: takes out of `cut`'s
    /// heads by left (`kids`: the forest's nodes; else the followers' starts) those whose element
    /// `h`'s section holds now, each with its element. They are found by the pieces `h`'s section
    /// took, a range of the map each, or by the elements noted, each asked which section holds it,
    /// whichever are fewer: so a head made costs what it takes (a head that takes nothing, made in
    /// the section many walks start at, costs nothing).
    fn walk_taken(
        &mut self,
        kids: bool,
        cut: Option<HeadRef>,
        h: HeadRef,
    ) -> Vec<((u32, u64), Vec<HeadRef>)> {
        let idx = if kids {
            &self.sections.walk_kids
        } else {
            &self.sections.walk_starts
        };
        let Some(noted) = idx.get(&cut) else {
            return Vec::new();
        };
        let groups = noted.by.len();
        // The pieces of `h`'s section (after its head, up to the next head), at most `groups + 1`.
        let mut pieces: Vec<(u32, u64, u64)> = Vec::new();
        let mut more = false;
        if let Some((mut leaf, mut i)) = self.locate(h.0, h.1) {
            i += 1;
            'walk: loop {
                let ps = &self.rope.leaves[leaf as usize].pieces;
                while i < ps.len() {
                    let p = &ps[i];
                    if p.head() {
                        break 'walk;
                    }
                    if pieces.len() > groups {
                        more = true;
                        break 'walk;
                    }
                    pieces.push((p.peer, p.counter, p.end()));
                    i += 1;
                }
                match self.rope.next(leaf) {
                    Some(n) => {
                        leaf = n;
                        i = 0;
                    }
                    None => break,
                }
            }
        }
        let read = if more { groups } else { pieces.len() } as u64;
        let keys: Vec<(u32, u64)> = if !more {
            let mut ks = Vec::new();
            for (q, a, b) in pieces {
                ks.extend(noted.by.keys_in((q, a), (q, b)));
            }
            ks
        } else {
            noted
                .by
                .keys()
                .filter(|&k| {
                    k != NO_LEFT
                        && self
                            .locate(k.0, k.1)
                            .is_some_and(|at| self.section_of_piece(at) == Some(h))
                })
                .collect()
        };
        self.sections.work += read + keys.len() as u64;
        if keys.is_empty() {
            return Vec::new();
        }
        let idx = if kids {
            &mut self.sections.walk_kids
        } else {
            &mut self.sections.walk_starts
        };
        let noted = idx.get_mut(&cut).expect("noted");
        let mut out = Vec::with_capacity(keys.len());
        for k in keys {
            let set = noted.by.take(k);
            if !set.is_empty() {
                out.push((k, set));
            }
        }
        if noted.is_empty() {
            idx.remove(&cut);
        }
        out
    }

    /// Forgets section `r` of the walk forest and every section under it (each noted in
    /// `forgotten`); the followers whose walks start there are given (`starts`).
    fn walk_forget(
        &mut self,
        r: HeadRef,
        forgotten: &mut HashSet<HeadRef>,
        starts: &mut Vec<HeadRef>,
    ) {
        let mut stack = vec![r];
        while let Some(v) = stack.pop() {
            let Some(n) = self.sections.walk.remove(&v) else {
                continue;
            };
            forgotten.insert(v);
            if n.cut {
                let e = self.head_left_elem(v);
                if let Some(set) = self.sections.walk_kids.get_mut(&n.left) {
                    set.remove(e, v);
                    if set.is_empty() {
                        self.sections.walk_kids.remove(&n.left);
                    }
                }
            }
            if let Some(ks) = self.sections.walk_kids.get(&Some(v)) {
                stack.extend(ks.heads());
            }
            if let Some(fs) = self.sections.walk_starts.get(&Some(v)) {
                starts.extend(fs.heads());
            }
        }
    }

    /// Holds the walk forest against the document: every node as it would be computed now, its
    /// parent in the forest, `walk_kids` and `walk_starts` as noted, every follower's start where it
    /// is (so a head made that changes a walk finds the followers to walk again).
    fn check_walk_forest(&self) -> Result<(), String> {
        let mut kids: HashMap<Option<HeadRef>, HashSet<HeadRef>> = HashMap::new();
        for (&v, n) in &self.sections.walk {
            let (up, left, cut) = self.walk_step(v);
            if cut {
                kids.entry(left).or_default().insert(v);
            }
            // (A parent left out of the forest only where the walk was cut short, which a document
            // that is what it must be never needs.)
            let up_noted = match up {
                Some(p) if self.sections.walk.contains_key(&p) => Some(p),
                _ => None,
            };
            let st = self.head_stamp(v);
            let want = match up_noted {
                None => WalkNode {
                    up: None,
                    left,
                    cut,
                    depth: 0,
                    jump: v,
                    jmin: None,
                },
                Some(p) => self.walk_child(p, &self.sections.walk[&p], left, cut, st),
            };
            if *n != want {
                return Err(format!(
                    "walk node {}@{}: {:?} noted, {:?} computed",
                    v.1, v.0, n, want
                ));
            }
        }
        let flat = |m: &HashMap<Option<HeadRef>, ByLeft>| -> Result<HashMap<Option<HeadRef>, HashSet<HeadRef>>, String> {
            let mut out: HashMap<Option<HeadRef>, HashSet<HeadRef>> = HashMap::new();
            for (k, b) in m {
                if b.is_empty() {
                    return Err("an empty set of heads by left is noted".into());
                }
                if b.by.len() != b.by.keys().count() {
                    return Err("the count of elements of a set of heads by left is stale".into());
                }
                for (e, x) in b.by.iter() {
                    if e != self.head_left_elem(x) {
                        return Err(format!("{}@{} is noted under another element than its left", x.1, x.0));
                    }
                    out.entry(*k).or_default().insert(x);
                }
            }
            Ok(out)
        };
        if kids != flat(&self.sections.walk_kids)? {
            return Err("the walk forest's sections by left are not the ones noted".into());
        }
        let mut starts: HashMap<Option<HeadRef>, HashSet<HeadRef>> = HashMap::new();
        for (&h, f) in &self.sections.follows {
            if f.start != self.left_section(h) {
                return Err(format!("follower {}@{}: its start is stale", h.1, h.0));
            }
            starts.entry(f.start).or_default().insert(h);
            if let Some(s) = f.start
                && s != f.pred
                && !self.sections.walk.contains_key(&s)
            {
                return Err(format!(
                    "follower {}@{}: its walk is not in the forest",
                    h.1, h.0
                ));
            }
        }
        if starts != flat(&self.sections.walk_starts)? {
            return Err("the followers by start are not the ones noted".into());
        }
        Ok(())
    }

    // ----- FORMAT 4: what a writer does -----------------------------------------------------

    /// Whether a writer links head `h` to `p` in a move that names `p` right before it: `h` is
    /// hidden, after `p` in the list, and shown after `p` with no visible head between.
    pub(crate) fn links_as_seen(&self, p: Id, h: Id) -> bool {
        let (Some(pq), Some(hq)) = (self.known_peer(p.peer), self.known_peer(h.peer)) else {
            return false;
        };
        let (pr, hr) = ((pq, p.counter), (hq, h.counter));
        if self.head_visible(hr) || !self.list_before(pr, hr) {
            return false;
        }
        let mut cur = p;
        loop {
            match self.next_section(Some(cur)) {
                Some(n) if n == h => return true,
                Some(n) => {
                    let Some(nq) = self.known_peer(n.peer) else {
                        return false;
                    };
                    if self.head_visible((nq, n.counter)) {
                        return false;
                    }
                    cur = n;
                }
                None => return false,
            }
        }
    }

    /// The sections a writer's move of `named` takes, and the undone splits it pins: `named`,
    /// and every undone split whose key is derived from a section taken (with no write of its key
    /// and following nothing), which goes with the move when it is shown in the paragraph of the
    /// section it was cut from, and is pinned (the second list) when it is shown in another.
    fn taken_by_move(&self, named: &HashSet<HeadRef>) -> (HashSet<HeadRef>, Vec<HeadRef>) {
        let mut set = named.clone();
        let mut pins: Vec<HeadRef> = Vec::new();
        if self.sections.off_cut.is_empty() {
            return (set, pins);
        }
        loop {
            let mut more = false;
            // (A section that follows one the move takes and that the move does not name is
            // released by it and stays, or is pinned: it takes no undone split with it.)
            let mut near: Vec<HeadRef> = Vec::new();
            for &x in set.iter() {
                for c in self.cut_chain(Some(x)) {
                    near.extend(self.off_cut_left_in(c));
                }
            }
            for d in near {
                if set.contains(&d)
                    || pins.contains(&d)
                    || !self.derived_head(d)
                    || self.sections.follows.contains_key(&d)
                {
                    continue;
                }
                if self
                    .reg_state(&RegKey::Place {
                        peer: d.0,
                        counter: d.1,
                    })
                    .1
                    .is_some()
                {
                    continue;
                }
                if let Some(o) = self.origin_section(d).filter(|o| set.contains(o)) {
                    more = true;
                    // An undone split shown in another paragraph than the one it was cut from (a
                    // section was made between them) stays where it is shown: pinned, it takes
                    // nothing with it. Any other goes with the move.
                    if !named.contains(&d) && self.paragraph_of(d) != self.paragraph_of(o) {
                        pins.push(d);
                    } else {
                        set.insert(d);
                    }
                }
            }
            if !more {
                break;
            }
        }
        (set, pins)
    }

    /// The sections whose key the key of `x` decides: those that follow it (`x` their target) and
    /// the undone splits derived from it (no write of their key, following nothing).
    fn keys_decided_by(&self, x: HeadRef) -> Vec<HeadRef> {
        let mut out: Vec<HeadRef> = Vec::new();
        out.extend(self.sections.followed_by.of(x));
        if !self.sections.off_cut.is_empty() {
            for c in self.cut_chain(Some(x)) {
                for d in self.off_cut_left_in(c) {
                    if self.derived_head(d)
                        && !self.sections.follows.contains_key(&d)
                        && self
                            .reg_state(&RegKey::Place {
                                peer: d.0,
                                counter: d.1,
                            })
                            .1
                            .is_none()
                        && self.origin_section(d) == Some(x)
                    {
                        out.push(d);
                    }
                }
            }
        }
        out.sort_unstable();
        out.dedup();
        out
    }

    /// The sections that follow a section a writer's move of `named` takes (that section their
    /// target) and that it does not name.
    pub(crate) fn followers_left_by_move(&self, named: &[Id]) -> Vec<Id> {
        if self.sections.followed_by.is_empty() {
            return Vec::new();
        }
        let named: HashSet<HeadRef> = named
            .iter()
            .filter_map(|h| Some((self.known_peer(h.peer)?, h.counter)))
            .collect();
        let (set, _) = self.taken_by_move(&named);
        let mut left: Vec<HeadRef> = Vec::new();
        for t in &set {
            left.extend(
                self.sections
                    .followed_by
                    .of(*t)
                    .filter(|f| !named.contains(f)),
            );
        }
        left.sort_unstable();
        left.dedup();
        left.into_iter()
            .map(|f| Id::new(self.peers[f.0 as usize], f.1))
            .collect()
    }

    /// The heads a writer's move of `named` pins first, in the order shown, the last first, each
    /// with whether it follows (`true`: its pin releases its links). An undone split whose key is
    /// derived from a section the move takes (one of `named`, or an undone split derived from one,
    /// which goes with it too) and that is shown in another paragraph than the section it was cut
    /// from; and a section that follows a section the move takes (that section its target), that
    /// the move does not name and that is shown in another paragraph than that section, with every
    /// section that follows it, and so on. A follower the move names goes with it; one it does not
    /// name and that is shown in the moved paragraph is released by it (`links_of_move`).
    pub(crate) fn followers_to_pin(&self, named: &[Id]) -> Vec<(Id, bool)> {
        let pin_followers = !self.sections.followed_by.is_empty();
        if !pin_followers && self.sections.off_cut.is_empty() {
            return Vec::new();
        }
        let named: HashSet<HeadRef> = named
            .iter()
            .filter_map(|h| Some((self.known_peer(h.peer)?, h.counter)))
            .collect();
        let (set, split_pins) = self.taken_by_move(&named);
        // The roots: the undone splits shown in another paragraph than the section they were cut
        // from, and the sections that follow a section the move takes (a link in force, that
        // section their target), that the move does not name and that are shown in another
        // paragraph than that section.
        let mut roots: Vec<HeadRef> = split_pins;
        if pin_followers {
            let mut ts: Vec<HeadRef> = set.iter().copied().collect();
            ts.sort_unstable();
            for t in ts {
                // (In order: the set is ordered.)
                for f in self.sections.followed_by.of(t) {
                    if !named.contains(&f) && self.paragraph_of(f) != self.paragraph_of(t) {
                        roots.push(f);
                    }
                }
            }
        }
        // Each root stays where it is shown, and so does every section whose key it decides (its
        // followers and the undone splits derived from it), and so on: each pinned where it is
        // shown, so none of them takes a key derived from a pinned one and passes a section shown
        // between. A pinned section that follows is released by its pin.
        let mut pinned: HashSet<HeadRef> = HashSet::new();
        let mut pins: Vec<HeadRef> = Vec::new();
        let mut work: Vec<HeadRef> = roots;
        work.reverse();
        while let Some(x) = work.pop() {
            if named.contains(&x) || set.contains(&x) || !pinned.insert(x) {
                continue;
            }
            pins.push(x);
            work.extend(self.keys_decided_by(x));
        }
        pins.sort_by(|a, b| self.cmp_sections(Some(*b), Some(*a)));
        pins.into_iter()
            .map(|h| {
                (
                    Id::new(self.peers[h.0 as usize], h.1),
                    self.sections.follows.contains_key(&h),
                )
            })
            .collect()
    }
}
