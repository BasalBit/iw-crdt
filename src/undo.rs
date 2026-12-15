//! Undo and redo of this replica's own changes: groups of its operations, and an
//! `Undo` operation that turns them off (or on again).
//!
//! A group is the local operations between two closes. An undo turns off the
//! group's insertions, deletions, marks and register choices (their undo counts
//! become odd, by a new operation sent like any other) and writes what each
//! register is to show then ([`Doc::put_back`]). A redo turns them on again and
//! writes what each register is to show again ([`Doc::redo_shows`]), but for
//! deletions: it deletes anew, and leaves what another replica had deleted too and
//! brought back meanwhile (`Entry::Redelete`). Imports touch neither stack and
//! never end a group.
//!
//! **The history is bounded** ([`UndoLimits`]): at most so many steps and about so many
//! bytes, the oldest going first (the newest is kept whatever it holds); an undo past
//! them does nothing. A step holds what it did by counters, not the operations (those are
//! in the log for good): a word typed is about 50 bytes of it.

use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};

use crate::changes::Origin;
use crate::doc::Doc;
use crate::error::Error;
use crate::id::{Id, IdRange};
use crate::op::{Body, Op, Write, normalize_ranges};
use crate::registers::{PutBack, RegEntry, RegKey, RegUndone, Shown};
use crate::rope::Piece;

/// One thing a group did.
#[derive(Clone, Debug)]
pub(crate) enum Entry {
    /// Operations of this peer (by counters): insertions, deletions, marks.
    Ops { counter: u64, len: u64 },
    /// A register written.
    Reg(Box<RegEntry>),
    /// A register whose group was undone.
    Undone(Box<RegUndone>),
    /// Deletions an undo turned off.
    Redelete(Box<Redeletion>),
    /// A register another replica's undo had left, put back by this one with what led
    /// it (`Doc::left_behind`).
    Repaired(Box<Repair>),
    /// A register an undo kept in force ([`Doc::undo_keeping`]): its redo leaves it as it
    /// is, an undo of the step redone asks again.
    Kept(Box<RegEntry>),
}

/// Deletions an undo turned off: what they named, and what of it came to be visible by it,
/// or is hidden by nothing but an undo of its own writer. A redo deletes those anew, and
/// what is not visible when it is made (so that it stays hidden when what hides it now is
/// taken back); what another replica had deleted too and brought back meanwhile stays.
#[derive(Clone, Debug)]
pub(crate) struct Redeletion {
    named: Vec<IdRange>,
    back: Vec<IdRange>,
    /// FORMAT 4: the step's deletions (tag 3 or 17) that named a head: a redo's deletion
    /// names them as what it repeats (tag 17).
    repeats: Vec<Id>,
}

/// A register put back with what led it: what it showed before, and what it was given.
/// The other way round, it is given what it showed again where nothing changed it.
#[derive(Clone, Debug)]
pub(crate) struct Repair {
    key: RegKey,
    was: Shown,
    put: Shown,
}

/// How much undo history a document keeps ([`DocOptions::undo`](crate::DocOptions)): at most
/// `steps` steps that can be undone and about `bytes` bytes of them, the oldest going first;
/// the newest step is kept whatever it holds (unless `steps` is 0: then none is, and an undo
/// does nothing). An undo past what is kept does nothing ([`Doc::undo`] answers `false`); the
/// changes of a step that went stay, as everything does that is not undone.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct UndoLimits {
    /// Steps kept (1,000 by default, as many as a writing app's own editor keeps).
    pub steps: usize,
    /// About the bytes the steps kept hold (32 MiB by default). A step holds what it did by
    /// counters (a word typed: about 50 bytes), and a register it wrote with what that showed
    /// before (about 200 bytes each): a step that formats or changes thousands of objects at
    /// once is the large one.
    pub bytes: usize,
}

impl Default for UndoLimits {
    fn default() -> UndoLimits {
        UndoLimits {
            steps: 1000,
            bytes: 32 << 20,
        }
    }
}

/// What a redo of a step that deleted deletes again ([`DocOptions::redo_deletion`](crate::DocOptions::redo_deletion)).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum RedoDeletion {
    /// The step repeated: everything its deletions named, also what another replica, which
    /// had deleted it too, brought back since its undo.
    #[default]
    Repeat,
    /// What its undo brought back (or would have, had its writer's own undo not hidden it),
    /// and what of the old deletion's is not visible at the redo: what another replica, which
    /// had deleted it too, brought back since stays.
    LeaveRestored,
}

/// What a register's entry, an undone one and a repair count for themselves: their sizes in 0.2.0
/// on a 64-bit target. An optional id or stamp is smaller since 0.2.1 (a `PeerId` has a niche);
/// the counts stay what they were, so that the undo limits keep the same steps.
const REG_ENTRY_BYTES: usize = 200;
const REG_UNDONE_BYTES: usize = 160;
const REPAIR_BYTES: usize = 136;

/// About the bytes a group holds (its place in the stack, its own vector and what its
/// entries hold on the heap; values that are shared are not counted).
fn group_bytes(g: &[Entry]) -> usize {
    let ranges = std::mem::size_of::<IdRange>();
    let heap: usize = g
        .iter()
        .map(|e| match e {
            Entry::Ops { .. } => 0,
            Entry::Reg(w) => REG_ENTRY_BYTES + w.ops.capacity() * std::mem::size_of::<u64>(),
            Entry::Undone(u) => REG_UNDONE_BYTES + u.ops.capacity() * std::mem::size_of::<u64>(),
            Entry::Redelete(r) => {
                std::mem::size_of::<Redeletion>()
                    + (r.named.capacity() + r.back.capacity()) * ranges
            }
            Entry::Repaired(_) => REPAIR_BYTES,
            Entry::Kept(w) => REG_ENTRY_BYTES + w.ops.capacity() * std::mem::size_of::<u64>(),
        })
        .sum();
    std::mem::size_of::<(Vec<Entry>, usize)>() + std::mem::size_of_val(g) + heap
}

#[derive(Clone, Debug, Default)]
pub(crate) struct UndoState {
    /// The open group.
    pub open: Vec<Entry>,
    /// Where each register is in it.
    pub open_regs: HashMap<RegKey, usize>,
    /// The steps that can be undone, the oldest first, and what each holds (bytes).
    undo: VecDeque<(Vec<Entry>, usize)>,
    /// What the steps of `undo` hold together.
    undo_bytes: usize,
    pub redo: Vec<Vec<Entry>>,
    /// Steps that went past the limits.
    dropped: u64,
}

impl UndoState {
    fn take_open(&mut self) -> Vec<Entry> {
        self.open_regs.clear();
        std::mem::take(&mut self.open)
    }

    /// A step on top of what can be undone, then the oldest dropped past `limits`.
    fn push_step(&mut self, mut g: Vec<Entry>, limits: UndoLimits) {
        g.shrink_to_fit();
        let bytes = group_bytes(&g);
        self.undo_bytes += bytes;
        self.undo.push_back((g, bytes));
        self.trim(limits);
    }

    fn pop_step(&mut self) -> Option<Vec<Entry>> {
        let (g, bytes) = self.undo.pop_back()?;
        self.undo_bytes -= bytes;
        Some(g)
    }

    /// The step on top, to change (`again` after it: what it holds is counted again).
    fn last_step(&mut self) -> Option<&mut Vec<Entry>> {
        self.undo.back_mut().map(|(g, _)| g)
    }

    fn again(&mut self, limits: UndoLimits) {
        if let Some((g, bytes)) = self.undo.back_mut() {
            g.shrink_to_fit();
            let now = group_bytes(g);
            self.undo_bytes = self.undo_bytes - *bytes + now;
            *bytes = now;
        }
        self.trim(limits);
    }

    fn trim(&mut self, limits: UndoLimits) {
        while self.undo.len() > limits.steps
            || (self.undo_bytes > limits.bytes && self.undo.len() > 1)
        {
            if let Some((_, bytes)) = self.undo.pop_front() {
                self.undo_bytes -= bytes;
                self.dropped += 1;
            }
        }
    }

    pub fn steps(&self) -> usize {
        self.undo.len()
    }

    pub fn bytes(&self) -> usize {
        self.undo_bytes + self.redo.iter().map(|g| group_bytes(g)).sum::<usize>()
    }

    pub fn dropped(&self) -> u64 {
        self.dropped
    }
}

/// `new` after what `old` says of the same register.
fn go_on(old: &mut RegEntry, new: RegEntry) {
    old.ops.extend(new.ops);
    old.seen = new.seen;
    old.lead = new.lead;
}

impl Doc {
    pub(crate) fn undo_record_ops(&mut self, counter: u64, len: u64) {
        self.forget_redo();
        if let Some(Entry::Ops { counter: c, len: l }) = self.undo.open.last_mut()
            && *c + *l == counter
        {
            *l += len;
            return;
        }
        self.undo.open.push(Entry::Ops { counter, len });
    }

    /// A register this replica wrote: one entry per register and group (what it
    /// showed before the first write; what was integrated up to the last).
    pub(crate) fn undo_record_reg(&mut self, new: RegEntry) {
        self.forget_redo();
        let u = &mut self.undo;
        match u.open_regs.get(&new.key) {
            Some(&i) => {
                if let Entry::Reg(w) = &mut u.open[i] {
                    go_on(w, new);
                }
            }
            None => {
                u.open_regs.insert(new.key.clone(), u.open.len());
                u.open.push(Entry::Reg(Box::new(new)));
            }
        }
    }

    /// The open group's entry of a register.
    pub(crate) fn open_entry(&self, key: &RegKey) -> Option<&RegEntry> {
        match self.undo.open.get(*self.undo.open_regs.get(key)?) {
            Some(Entry::Reg(w)) => Some(&**w),
            _ => None,
        }
    }

    /// The open group's entry of a register before a write of an abandoned
    /// transaction (`before`: how many writes it had, and what was integrated up
    /// to them; none: there was no entry).
    pub(crate) fn open_entry_back(&mut self, key: &RegKey, before: Option<(usize, u32)>) {
        let Some(&i) = self.undo.open_regs.get(key) else {
            return;
        };
        match (before, &mut self.undo.open[i]) {
            (Some((n, seen)), Entry::Reg(w)) => {
                w.ops.truncate(n);
                w.seen = seen;
            }
            (_, e) => {
                // (Taken out with the other empty ones, `open_group_back`.)
                *e = Entry::Ops { counter: 0, len: 0 };
                self.undo.open_regs.remove(key);
            }
        }
    }

    /// The open group without the operations from `counter` on (those of an
    /// abandoned transaction).
    pub(crate) fn open_group_back(&mut self, counter: u64) {
        self.undo.open.retain_mut(|e| match e {
            Entry::Ops { counter: c, len } => {
                *len = (*len).min(counter.saturating_sub(*c));
                *len > 0
            }
            _ => true,
        });
        self.undo.open_regs.clear();
        for (i, e) in self.undo.open.iter().enumerate() {
            if let Entry::Reg(w) = e {
                self.undo.open_regs.insert(w.key.clone(), i);
            }
        }
    }

    /// Ends the open group: what comes next is a new step. The group becomes a
    /// step only when its operations have a net effect now (an inserted
    /// element is visible, a deleted one came to be invisible, a mark or a
    /// register has another value with the group than without); returns
    /// whether it did. A group without one is part of the step before it
    /// ([`join_group`](Doc::join_group)): its operations are in force, and an
    /// undo that left them there would not get below them (bold set and
    /// cleared again over text a step before had made bold).
    pub fn close_group(&mut self) -> bool {
        if self.undo.open.is_empty() {
            return false;
        }
        if self.net_effect(&self.undo.open) {
            let g = self.undo.take_open();
            let limits = self.opts.undo;
            self.undo.push_step(g, limits);
            true
        } else {
            self.join_group();
            false
        }
    }

    /// Ends the open group as a step of its own, whatever net effect the engine sees in it
    /// (an editor that decides by content: what it shows may depend on who chose a value of
    /// a register, not only on the value, so a group that wrote the value shown can still
    /// change what shows). Returns whether there was a group to close (with no step kept,
    /// `UndoLimits { steps: 0 }`, it is dropped as it closes, as at any close).
    pub fn close_group_as_step(&mut self) -> bool {
        if self.undo.open.is_empty() {
            return false;
        }
        let g = self.undo.take_open();
        let limits = self.opts.undo;
        self.undo.push_step(g, limits);
        true
    }

    /// Ends the open group and makes it part of the last step: it is undone
    /// and redone with it. With no step to undo it is forgotten (its changes
    /// stay). For a group that changed nothing an editor shows (a paragraph
    /// moved away and back is made of other elements).
    pub fn join_group(&mut self) {
        let g = self.undo.take_open();
        let me = self.peer;
        let limits = self.opts.undo;
        let Some(last) = self.undo.last_step() else {
            return;
        };
        let regs: HashMap<RegKey, usize> = last
            .iter()
            .enumerate()
            .filter_map(|(i, e)| match e {
                Entry::Reg(w) => Some((w.key.clone(), i)),
                _ => None,
            })
            .collect();
        for e in g {
            match e {
                Entry::Reg(w) => match regs.get(&w.key).map(|i| &mut last[*i]) {
                    Some(Entry::Reg(x)) => {
                        // What another replica wrote between the two is what was
                        // there before them.
                        let own = |id: &Id| id.peer == me && x.ops.contains(&id.counter);
                        if !w.old.1.as_ref().is_some_and(own) {
                            x.old = w.old.clone();
                            x.stood = w.stood;
                            x.old_at = w.old_at;
                            x.first = w.first;
                        }
                        go_on(x, *w)
                    }
                    _ => last.push(Entry::Reg(w)),
                },
                e => last.push(e),
            }
        }
        self.undo.again(limits);
    }

    /// Ends the open group without making it a step: its changes stay, an
    /// undo skips it.
    pub fn discard_group(&mut self) {
        self.undo.take_open();
    }

    /// Whether the open group holds anything.
    pub fn has_open_group(&self) -> bool {
        !self.undo.open.is_empty()
    }

    /// Undoes this replica's last step that is not undone (closing the open
    /// group first): operations that turn its own operations off, sent like any
    /// other. `Ok(false)` when there is none.
    pub fn undo(&mut self) -> Result<bool, Error> {
        self.undo_keeping(|_, _, _| false)
    }

    /// [`undo`](Doc::undo), keeping in force the step's writes of the entries of named maps
    /// for which `keep(doc, map, key)` says so (asked of the document as it is before the
    /// undo): they are not withdrawn and nothing is put back in them, while everything else
    /// of the step is undone. For an editor that keeps a container while something another
    /// person put in it is there (a comment thread with another's reply in it). The redo of
    /// the step leaves them as they are; an undo of the step redone asks again.
    pub fn undo_keeping(&mut self, keep: impl Fn(&Doc, &str, &str) -> bool) -> Result<bool, Error> {
        self.close_group();
        let Some(g) = self.undo.pop_step() else {
            return Ok(false);
        };
        let kept: HashSet<RegKey> = g
            .iter()
            .filter_map(|e| match e {
                Entry::Reg(w) => match &w.key {
                    RegKey::Map { map, key } if keep(self, map, key) => Some(w.key.clone()),
                    _ => None,
                },
                _ => None,
            })
            .collect();
        self.begin_changes(Origin::Undo);
        let done = self.invert(g, &kept);
        self.end_changes();
        self.undo.redo.push(done);
        self.wake_own();
        Ok(true)
    }

    /// Redoes the last undone step. A local edit after an undo ends what can
    /// be redone.
    pub fn redo(&mut self) -> Result<bool, Error> {
        // An open group with an effect is a step of its own (and recording it
        // cleared the redo stack).
        self.close_group();
        let Some(g) = self.undo.redo.pop() else {
            return Ok(false);
        };
        self.begin_changes(Origin::Redo);
        let done = self.invert(g, &HashSet::new());
        self.end_changes();
        let limits = self.opts.undo;
        self.undo.push_step(done, limits);
        self.wake_own();
        Ok(true)
    }

    /// Whether [`undo`](Doc::undo) has a step to undo (the open group counts
    /// when it has a net effect).
    pub fn can_undo(&self) -> bool {
        // (With no step kept, the open group is dropped as it closes.)
        self.undo.steps() > 0
            || (self.opts.undo.steps > 0
                && !self.undo.open.is_empty()
                && self.net_effect(&self.undo.open))
    }

    /// Whether [`redo`](Doc::redo) has a step.
    pub fn can_redo(&self) -> bool {
        !self.undo.redo.is_empty()
    }

    /// The steps that can be undone now (closed groups; the open group is none yet). O(1).
    pub fn undo_steps(&self) -> usize {
        self.undo.steps()
    }

    /// The steps that can be redone now. O(1).
    pub fn redo_steps(&self) -> usize {
        self.undo.redo.len()
    }

    /// The steps that went past [`UndoLimits`] so far (the oldest first), for good. O(1).
    pub fn undo_dropped(&self) -> u64 {
        self.undo.dropped()
    }

    /// Forgets what can be redone.
    pub fn clear_redo(&mut self) {
        self.undo.redo.clear();
    }

    /// The same for a local edit, whose transaction may still be taken back.
    fn forget_redo(&mut self) {
        if self.undo.redo.is_empty() {
            return;
        }
        let redo = std::mem::take(&mut self.undo.redo);
        if let Some(t) = &mut self.txn
            && t.redo.is_empty()
        {
            t.redo = redo;
        }
    }

    /// Forgets both stacks and the open group (a snapshot loaded, a first
    /// conversion: nothing to undo).
    pub fn clear_undo(&mut self) {
        let dropped = self.undo.dropped;
        self.undo = UndoState {
            dropped,
            ..UndoState::default()
        };
    }

    /// Calls `f` with the document as it would be with the open group's
    /// operations turned off and its registers as its undo would show them (their
    /// values before it, or another replica's choice the group wrote over), then
    /// turns them on again. Nothing is recorded, sent or reported as a change.
    /// For an editor that decides by content whether a group changed anything.
    pub fn read_without_open_group<R>(&mut self, f: impl FnOnce(&Doc) -> R) -> R {
        if self.undo.open.is_empty() {
            return f(self);
        }
        let was = std::mem::replace(&mut self.recording, false);
        let mut ops: Vec<(u64, u64)> = Vec::new();
        // FORMAT 4: the group's register choices (a move's), whose links and releases count as
        // off too while the group is read without.
        let mut chosen: Vec<(u64, u64)> = Vec::new();
        let mut regs = BTreeMap::new();
        for e in &self.undo.open {
            match e {
                Entry::Ops { counter, len } => ops.push((*counter, *len)),
                Entry::Reg(w) => {
                    chosen.extend(w.ops.iter().map(|c| (*c, 1)));
                    // What its undo would show: what was shown before the group, or another
                    // replica's choice that came meanwhile and the group wrote over.
                    // (In a register with yielding writes, where the undo leaves the register, what
                    // it shows with the group's choices off: a firm choice of the group that does
                    // not show can still decide what shows.)
                    let shown = if self.has_yields(&w.key) {
                        self.undo_would_show(w)
                    } else {
                        match self.put_back(w) {
                            PutBack::Put(v) => v,
                            PutBack::Leave => self.reg_state(&w.key),
                        }
                    };
                    regs.insert(w.key.clone(), shown);
                }
                _ => {}
            }
        }
        for &(c, l) in &ops {
            self.toggle(self.me, c, c + l, false);
        }
        // The sections whose keys the group wrote, shown where their keys sort without it (and
        // those of the heads it made, which `toggle` noted).
        let places: Vec<(u32, u64)> = regs
            .keys()
            .filter_map(|k| match k {
                RegKey::Place { peer, counter } => Some((*peer, *counter)),
                _ => None,
            })
            .collect();
        for h in &places {
            self.section_dirty(*h);
        }
        self.reading = Some(Box::new(regs));
        // FORMAT 4: the group's links and releases count as off while it is read without.
        let off: Vec<(u64, u64)> = ops.iter().chain(chosen.iter()).copied().collect();
        self.sections.reading_off = off.clone();
        self.dirty_linking(
            self.me,
            &off.iter().map(|&(c, l)| (c, c + l)).collect::<Vec<_>>(),
        );
        self.settle_sections();
        let out = f(self);
        self.reading = None;
        self.sections.reading_off.clear();
        self.dirty_linking(
            self.me,
            &off.iter().map(|&(c, l)| (c, c + l)).collect::<Vec<_>>(),
        );
        for &(c, l) in &ops {
            self.toggle(self.me, c, c + l, true);
        }
        for h in &places {
            self.section_dirty(*h);
        }
        self.settle_sections();
        self.recording = was;
        out
    }

    /// Applies the inverse of a group as new operations, but for the registers of `kept`,
    /// which stay as they are; what it did, as a group for the other stack.
    fn invert(&mut self, mut group: Vec<Entry>, kept: &HashSet<RegKey>) -> Vec<Entry> {
        // What is kept, and what was kept by the undo this redoes, goes to the other stack
        // as it is (in force throughout).
        let mut through: Vec<Entry> = Vec::new();
        group.retain(|e| match e {
            Entry::Reg(w) if kept.contains(&w.key) => {
                through.push(Entry::Kept(w.clone()));
                false
            }
            Entry::Kept(w) => {
                through.push(Entry::Reg(w.clone()));
                false
            }
            _ => true,
        });
        let me = self.me;
        // Everything the group did is turned the other way by one operation:
        // the parts of its insertions, deletions (with what they name) and marks,
        // and its register choices.
        let mut turned: Vec<(u64, u64)> = Vec::new();
        let mut marks: Vec<(u64, u64)> = Vec::new();
        let mut inserts: Vec<(u64, u64)> = Vec::new();
        let mut named: Vec<IdRange> = Vec::new();
        let mut repeats: Vec<(Id, crate::op::Prefix)> = Vec::new();
        for e in &group {
            match e {
                Entry::Ops { counter, len } => {
                    turned.push((*counter, *len));
                    for r in self.log.range(me, *counter, counter + len) {
                        let op: &Op = self.log.get(r);
                        let s = (*counter).max(op.id.counter);
                        let n = (counter + len).min(op.end()) - s;
                        match &op.body {
                            Body::Delete {
                                targets,
                                repeats: rp,
                            } => {
                                named.extend(targets.iter().copied());
                                repeats.push((op.id, rp.clone()));
                            }
                            Body::Text { .. } | Body::Embed { .. } => inserts.push((s, n)),
                            _ => marks.push((s, n)),
                        }
                    }
                }
                Entry::Reg(w) => turned.extend(w.ops.iter().map(|c| (*c, 1))),
                Entry::Undone(u) => turned.extend(u.ops.iter().map(|c| (*c, 1))),
                Entry::Redelete(_) | Entry::Repaired(_) | Entry::Kept(_) => {}
            }
        }
        let named = normalize_ranges(named);
        // What is not visible of what the deletions name.
        let mut hidden: Vec<(u32, u64, u64)> = Vec::new();
        self.each_piece_of(&named, |_, q, p, s, e| {
            if !p.visible() {
                hidden.push((q, s, e));
            }
        });
        // The registers as they are shown now, and what each shows afterwards. Where
        // another replica's choice stands in one, its parameters are left with it.
        let mut left: HashSet<&RegKey> = HashSet::new();
        for e in group.iter() {
            if let Entry::Reg(w) = e
                && w.lead.is_none()
                && self.put_back(w) == PutBack::Leave
                && let Some(id) = self.reg_state(&w.key).1
                && id.peer != self.peer
                && self.stands(&w.key, Some(id))
            {
                left.insert(&w.key);
            }
        }
        let mut regs: Vec<(Entry, PutBack)> = Vec::new();
        for e in group.iter() {
            match e {
                Entry::Reg(w) => {
                    // (A parameter that another's change also wrote since goes with that
                    // change, as the change's own.)
                    let put = match (self.put_back(w), &w.lead) {
                        (PutBack::Put(x), Some(l)) if left.contains(l) && x == w.old => {
                            PutBack::Leave
                        }
                        (put, _) => put,
                    };
                    let was = self.reg_state(&w.key);
                    let undone = RegUndone {
                        key: w.key.clone(),
                        ops: w.ops.clone(),
                        was,
                        seen: 0,
                        lead: w.lead.clone(),
                    };
                    regs.push((Entry::Undone(Box::new(undone)), put));
                }
                Entry::Undone(u) => {
                    let put = self.redo_shows(u);
                    let old = self.reg_state(&u.key);
                    let again = RegEntry {
                        stood: self.stands(&u.key, old.1),
                        old_at: self.shown_stamp(&u.key),
                        old,
                        ops: u.ops.clone(),
                        first: self.reg(&u.key).map_or(0, |r| r.writes.len() as u32),
                        seen: 0,
                        lead: u.lead.clone(),
                        key: u.key.clone(),
                    };
                    regs.push((Entry::Reg(Box::new(again)), put));
                }
                _ => {}
            }
        }
        if !turned.is_empty() {
            self.local_undo_op(turned);
        }
        let mut done: Vec<Entry> = marks
            .into_iter()
            .map(|(counter, len)| Entry::Ops { counter, len })
            .collect();
        // An insertion is turned the other way again, whole: what another
        // replica's deletion hides stays hidden by that. What the step itself
        // inserted and deleted is nothing to turn, but for what was copied of it (a
        // move: its copies are shown while it is on).
        let mut gone: Vec<(u64, u64)> = Vec::new();
        for t in named.iter().filter(|t| t.start.peer == self.peer) {
            let copied = self.roots_with_copies(me, t.start.counter, t.end());
            gone.extend(without((t.start.counter, t.end()), &copied));
        }
        gone.sort_unstable();
        for (c, l) in inserts {
            for (a, b) in without((c, c + l), &gone) {
                done.push(Entry::Ops {
                    counter: a,
                    len: b - a,
                });
            }
        }
        if !named.is_empty() {
            let mut back: Vec<IdRange> = Vec::new();
            for (q, s, e) in hidden {
                let r = [IdRange::new(Id::new(self.peers[q as usize], s), e - s)];
                self.each_piece_of(&r, |d, q, p, a, b| {
                    // (Hidden by nothing but its own writer's undo: what that one's redo
                    // shows is what this step's redo deletes.)
                    if p.visible() || p.dels == 0 {
                        back.push(IdRange::new(Id::new(d.peers[q as usize], a), b - a));
                    }
                });
            }
            let back = normalize_ranges(back);
            // FORMAT 4: only the deletions that named a head are repeated, each by its root: a
            // deletion again names the roots it repeats (no chain), any other is its own root.
            let mut roots: Vec<Id> = Vec::new();
            for (id, rp) in repeats {
                if !self.deletion_names_a_head(id) {
                    continue;
                }
                let own: Vec<Id> = rp
                    .iter()
                    .copied()
                    .filter(|d| d.peer == id.peer && d.counter < id.counter)
                    .collect();
                if own.is_empty() {
                    roots.push(id);
                } else {
                    roots.extend(own);
                }
            }
            let mut seen = HashSet::new();
            roots.retain(|x| seen.insert(*x));
            let repeats = roots;
            done.push(Entry::Redelete(Box::new(Redeletion {
                named,
                back,
                repeats,
            })));
        }
        for e in &group {
            if let Entry::Redelete(r) = e
                && let Some(counter) = self.delete_again(&r.named, &r.back, &r.repeats)
            {
                done.push(Entry::Ops { counter, len: 1 });
            }
        }
        // What other undos left with what this one puts back.
        let put: HashSet<RegKey> = regs
            .iter()
            .filter_map(|(e, p)| match (e, p) {
                (Entry::Undone(u), PutBack::Put(x)) if self.reg_state(&u.key) != *x => {
                    Some(u.key.clone())
                }
                _ => None,
            })
            .collect();
        let mut repaired = Vec::new();
        for (key, put) in self.left_behind(&put) {
            let was = self.reg_state(&key);
            let (value, of) = put.clone();
            self.write_reg(&key, Write::Back { value, of });
            repaired.push(Entry::Repaired(Box::new(Repair { key, was, put })));
        }
        for e in &group {
            if let Entry::Repaired(r) = e
                && self.reg_state(&r.key) == r.put
                && (!self.has_yields(&r.key)
                    || r.was.1.is_none_or(|id| self.stands_now(&r.key, id)))
            {
                let (value, of) = r.was.clone();
                self.write_reg(&r.key, Write::Back { value, of });
                repaired.push(Entry::Repaired(Box::new(Repair {
                    key: r.key.clone(),
                    was: r.put.clone(),
                    put: r.was.clone(),
                })));
            }
        }
        for (mut e, put) in regs {
            let key = match &e {
                Entry::Reg(w) => &w.key,
                Entry::Undone(u) => &u.key,
                _ => continue,
            };
            if let PutBack::Put((value, of)) = put
                && self.reg_state(key) != (value.clone(), of)
            {
                self.write_reg(key, Write::Back { value, of });
            }
            let now = self.reg(key).map_or(0, |r| r.writes.len() as u32);
            match &mut e {
                Entry::Reg(w) => w.seen = now,
                Entry::Undone(u) => u.seen = now,
                _ => {}
            }
            done.push(e);
        }
        done.extend(repaired);
        done.extend(through);
        done
    }

    /// Calls `f` with every piece that holds elements of `ranges` (disjoint): its
    /// peer index, and which of them it holds.
    /// FORMAT 4: whether the deletion `id` (of this peer) names a head.
    fn deletion_names_a_head(&self, id: Id) -> bool {
        let Some(rec) = self.log.find(self.me, id.counter) else {
            return false;
        };
        // (Noted when it was integrated: one search, whatever it names.)
        self.sections.head_dels.binary_search(&rec).is_ok()
    }

    fn each_piece_of(&self, ranges: &[IdRange], mut f: impl FnMut(&Doc, u32, &Piece, u64, u64)) {
        for r in ranges {
            let Some(q) = self.known_peer(r.start.peer) else {
                continue;
            };
            for at in self.pieces_overlapping(q, r.start.counter, r.end()) {
                let p = self.piece(at);
                let (a, b) = (p.counter.max(r.start.counter), p.end().min(r.end()));
                if a < b {
                    f(self, q, p, a, b);
                }
            }
        }
    }

    /// A new deletion, not part of the open group: of every element of `named` (a redo that
    /// repeats its step, [`RedoDeletion::Repeat`]), or of the elements of `named` that are not
    /// visible and of those of `back` that are ([`RedoDeletion::LeaveRestored`]). `None` when
    /// there is nothing to delete.
    fn delete_again(&mut self, named: &[IdRange], back: &[IdRange], repeats: &[Id]) -> Option<u64> {
        let mut targets: Vec<IdRange> = Vec::new();
        let repeat = self.opts.redo_deletion == RedoDeletion::Repeat;
        self.each_piece_of(named, |d, q, p, a, b| {
            if repeat || !p.visible() {
                targets.push(IdRange::new(Id::new(d.peers[q as usize], a), b - a));
            }
        });
        self.each_piece_of(back, |d, q, p, a, b| {
            if p.visible() {
                targets.push(IdRange::new(Id::new(d.peers[q as usize], a), b - a));
            }
        });
        if targets.is_empty() {
            return None;
        }
        let targets = normalize_ranges(targets);
        let lamport = self.next_lamport(1);
        let counter = self.vv[self.me as usize];
        let op = Op {
            id: Id::new(self.peer, counter),
            lamport,
            body: Body::Delete {
                targets: targets.into(),
                repeats: repeats.to_vec().into(),
            },
        };
        self.integrate(op, true);
        Some(counter)
    }

    /// Whether a group's operations have an effect now: the state with the
    /// group on differs from the state with it off, over what it touched.
    pub(crate) fn net_effect(&self, g: &[Entry]) -> bool {
        let me = self.me;
        let mut mine: Vec<(u64, u64)> = g
            .iter()
            .filter_map(|e| match e {
                Entry::Ops { counter, len } => Some((*counter, *counter + *len)),
                _ => None,
            })
            .collect();
        mine.sort_unstable();
        let in_group = |c: u64| {
            let k = mine.partition_point(|(a, _)| *a <= c);
            k > 0 && c < mine[k - 1].1
        };
        for &(a, b) in &mine {
            for r in self.log.range(me, a, b) {
                let op = self.log.get(r);
                let s = a.max(op.id.counter);
                let e = b.min(op.end());
                match &op.body {
                    Body::Text { .. } | Body::Embed { .. } => {
                        for at in self.pieces_overlapping(me, s, e) {
                            if self.piece(at).visible() {
                                return true;
                            }
                        }
                        // What a move made of it shows (DESIGN.md, "Copies").
                        for (q, x, y) in self.copies_of_roots(me, s, e) {
                            for at in self.pieces_overlapping(q, x, y) {
                                if self.piece(at).visible() {
                                    return true;
                                }
                            }
                        }
                    }
                    Body::Delete { targets, .. } => {
                        for t in targets {
                            let Some(q) = self.known_peer(t.start.peer) else {
                                continue;
                            };
                            for at in self.pieces_overlapping(q, t.start.counter, t.end()) {
                                let p: &Piece = self.piece(at);
                                if !p.visible()
                                    && p.ins_on
                                    && p.src_on
                                    && p.dels == 1
                                    && !(p.peer == me && in_group(p.counter))
                                {
                                    return true;
                                }
                            }
                        }
                    }
                    Body::Mark(_) => {
                        let Some(&mi) = self.mark_of.get(&(me, op.id.counter)) else {
                            continue;
                        };
                        let mo = &self.marks[mi as usize];
                        let (key, key_no) = (self.mark_body(mo).key, mo.key_no);
                        for (q, cs, ce) in self.read_by(mi) {
                            for at in self.pieces_overlapping(q, cs, ce) {
                                let p: &Piece = self.piece(at);
                                if !p.visible() {
                                    continue;
                                }
                                let reads = self.vset_of(p);
                                let now = self.winner_without(reads, key_no, |_| false);
                                let off = self.winner_without(reads, key_no, |m| {
                                    let x = &self.marks[m as usize];
                                    x.stamp.peer == self.peer && in_group(x.stamp.counter)
                                });
                                if now != off
                                    && self.value_by(p.explicit, key, now)
                                        != self.value_by(p.explicit, key, off)
                                {
                                    return true;
                                }
                            }
                        }
                    }
                    _ => {}
                }
            }
        }
        for e in g {
            let Entry::Reg(w) = e else { continue };
            let k = &w.key;
            // A field of an object that is not there now is part of no state: an
            // object the group made, changed and deleted again is nothing; one it
            // only deleted is its deletion's effect.
            if let RegKey::Field { peer, counter, .. } = k
                && !self
                    .locate(*peer, *counter)
                    .is_some_and(|at| self.piece(at).visible())
            {
                continue;
            }
            // A section is part of the state while any element of it is visible (its head may
            // be deleted or undone, and its text shown: it is moved all the same).
            if let RegKey::Place { peer, counter } = k
                && !self.section_visible((*peer, *counter))
            {
                continue;
            }
            let now = self.reg_state(k).0;
            // (In a register with yielding writes, the effect is read now: the register with the
            // group against what its undo would leave, never against what showed before the group,
            // whose standing may have changed since.)
            if self.has_yields(k) {
                if now != self.undo_would_show(w).0 {
                    return true;
                }
                continue;
            }
            if now != w.old.0 {
                return true;
            }
            // The value it showed before, written back over another replica's choice that came
            // meanwhile: its undo would show that choice (the step's effect is that it wins).
            if let PutBack::Put(v) = self.put_back(w)
                && v.0 != now
            {
                return true;
            }
        }
        false
    }
}

/// The parts of `range` outside `gone` (sorted).
fn without(range: (u64, u64), gone: &[(u64, u64)]) -> Vec<(u64, u64)> {
    let mut out = Vec::new();
    let mut at = range.0;
    for &(a, b) in &gone[gone.partition_point(|g| g.1 <= range.0)..] {
        if a >= range.1 {
            break;
        }
        if a > at {
            out.push((at, a));
        }
        at = at.max(b);
    }
    if at < range.1 {
        out.push((at, range.1));
    }
    out
}

#[cfg(test)]
mod sizes {
    /// The sizes `group_bytes` counts are 0.2.0's (`REG_ENTRY_BYTES` and the others); the sizes
    /// now are what a model of the types gave for both versions (0.2.0: 200, 160 and 136), so the
    /// model is held here and a change of these types is noticed.
    #[test]
    #[cfg(target_pointer_width = "64")]
    fn the_entries_are_as_the_model_of_their_sizes_says() {
        use std::mem::size_of;
        assert_eq!(
            (
                size_of::<crate::registers::RegEntry>(),
                size_of::<crate::registers::RegUndone>(),
                size_of::<super::Repair>(),
            ),
            (184, 152, 120)
        );
        assert_eq!(size_of::<crate::id::IdRange>(), 24);
        assert_eq!(size_of::<super::Redeletion>(), 72);
        assert_eq!(size_of::<super::Entry>(), 24);
    }
}
