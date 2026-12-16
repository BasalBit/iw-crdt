//! Registers: fields of embedded objects and entries of named maps. A write is a
//! **choice** (a value somebody set) or a **back** (what an undo or a redo shows, with
//! the choice whose value that is, [`Write::Back`]). A choice is **withdrawn** while its
//! undo count is odd. A register shows **its latest write that stands** (last writer
//! wins among them): a choice that is not withdrawn, or a back whose value comes from
//! such a choice of the register (or from what it was before any write); with none,
//! what it was before any write. So when every write that followed a value is undone,
//! the value shows again, also where the undos crossed (each made without having seen
//! the other). An undo withdraws its group's choices and writes what is to be shown
//! instead as a back where that is not what shows anyway; a redo takes the withdrawal
//! back and writes what is to be shown then. Which value that is, is the decision of the
//! replica that undoes ([`Doc::put_back`], [`Doc::redo_shows`]); the result is an
//! ordinary write, and whether a write stands depends on the undo counts alone, so the
//! state stays a function of the set of operations.

use std::collections::HashSet;
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};

use crate::changes::Change;
use crate::doc::{Doc, pairs_get};
use crate::id::{Id, PeerId, Stamp};
use crate::op::{Body, Op, Write, no_str};
use crate::value::Value;

/// A register, named.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(crate) enum RegKey {
    /// A field of the embed `(peer index, counter)`.
    Field {
        peer: u32,
        counter: u64,
        key: Arc<str>,
    },
    /// An entry of a named map.
    Map { map: Arc<str>, key: Arc<str> },
    /// The key of the section of head `(peer index, counter)` (`sections.rs`): its writes are
    /// the choices of moves and the backs of undos, its value the positions of the key (a
    /// choice's, as bytes; none: the initial key).
    Place { peer: u32, counter: u64 },
}

/// What a register shows, and the choice that value comes from (`None`: what
/// it was before any write).
pub(crate) type Shown = (Option<Value>, Option<Id>);

/// No write.
const NONE: u32 = u32::MAX;

/// A register written by a `Field` or a `MapSet`: every write of it, by log
/// index, in the order this replica integrated them (so ascending).
#[derive(Debug)]
pub(crate) struct Reg {
    pub writes: Vec<u32>,
    /// The write with the largest stamp (its place in `writes`), standing or not: what
    /// is shown, unless it does not stand.
    top: u32,
    /// The write it shows (its log index; `NONE`: none stands), as last found, valid while the
    /// document's undo counts are those of `shown_at` (`Doc::count_epoch`; `u64::MAX`: never
    /// found, or its writes changed since). Whether a write stands depends on the undo counts
    /// and the register's own writes alone, so nothing else can make it stale. Not part of the
    /// state: a cache (atomics, so that a read through `&Doc` can fill it and `Doc` stays
    /// `Sync`).
    shown: AtomicU32,
    shown_at: AtomicU64,
    /// Only once a yielding choice was integrated (a field's): how many of its writes yield, and
    /// for each peer the largest counter of its writes that do not (choices and backs, standing
    /// or not, never lowered: a superset of the firm writes, so "no write of it that a yielding
    /// choice had not integrated" is enough to know the choice is not overridden). `None`: every
    /// read and every decision is the one of a register without yielding writes.
    yields: Option<Box<Yields>>,
}

/// What a register with yielding writes keeps beside them (`Reg::yields`).
#[derive(Clone, Debug, Default)]
pub(crate) struct Yields {
    count: u32,
    plain_max: Vec<(PeerId, u64)>,
    /// For each peer, its last yielding write in the register that is not void (its place in the
    /// log), sorted by peer: what its next one is held to.
    last: Vec<(PeerId, u32)>,
}

impl Default for Reg {
    fn default() -> Reg {
        Reg {
            writes: Vec::new(),
            top: NONE,
            shown: AtomicU32::new(NONE),
            shown_at: AtomicU64::new(u64::MAX),
            yields: None,
        }
    }
}

impl Clone for Reg {
    fn clone(&self) -> Reg {
        // (The epoch first, with Acquire: a `shown` read after it is at least the one stored
        // before that epoch was, so the pair is never a newer epoch with an older answer. An
        // older epoch with a newer answer is only a miss.)
        let shown_at = self.shown_at.load(Ordering::Acquire);
        let shown = self.shown.load(Ordering::Relaxed);
        Reg {
            writes: self.writes.clone(),
            top: self.top,
            shown: AtomicU32::new(shown),
            shown_at: AtomicU64::new(shown_at),
            yields: self.yields.clone(),
        }
    }
}

impl Reg {
    /// Forgets the write it was found to show (its writes changed). Only with the register
    /// borrowed mutably: no read can be filling the cache meanwhile.
    fn forget_shown(&mut self) {
        *self.shown_at.get_mut() = u64::MAX;
    }
}

/// Raises `v`'s entry of `peer` to `c` at least (sorted by peer).
fn raise(v: &mut Vec<(PeerId, u64)>, peer: PeerId, c: u64) {
    match v.binary_search_by_key(&peer, |x| x.0) {
        Ok(i) => v[i].1 = v[i].1.max(c),
        Err(i) => v.insert(i, (peer, c)),
    }
}

/// What an undo or a redo does with a register.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum PutBack {
    /// What is shown stays.
    Leave,
    /// It shows this value (of this choice).
    Put(Shown),
}

/// A register as a group wrote it.
#[derive(Clone, Debug)]
pub(crate) struct RegEntry {
    pub key: RegKey,
    /// What was shown before the group's first write.
    pub old: Shown,
    /// Whether the choice that came from stood then (one that shows although its
    /// writer had withdrawn it, by two undos that crossed, is what was shown).
    pub stood: bool,
    /// The stamp of the write that showed it (`None`: no write stood). A choice of
    /// another replica integrated before the group's first write with a larger stamp
    /// did not stand then (else it would have shown): one that stands now was taken
    /// back and is in force again since (redone).
    pub old_at: Option<Stamp>,
    /// The counters of the group's choices.
    pub ops: Vec<u64>,
    /// How many writes of it were integrated before the group's first one, and up
    /// to its last one.
    pub first: u32,
    pub seen: u32,
    /// The register it was written together with, first (a kind, of which it is a
    /// parameter): an undo that leaves that one to another's change leaves it too.
    pub lead: Option<RegKey>,
}

/// A register as an undo of its group left it.
#[derive(Clone, Debug)]
pub(crate) struct RegUndone {
    pub key: RegKey,
    /// The group's choices.
    pub ops: Vec<u64>,
    /// What was shown before the undo.
    pub was: Shown,
    /// How many writes were integrated up to it.
    pub seen: u32,
    /// (As the entry's.)
    pub lead: Option<RegKey>,
}

impl RegKey {
    /// Whether both are of one object, or of one map.
    fn beside(&self, o: &RegKey) -> bool {
        match (self, o) {
            (
                RegKey::Field { peer, counter, .. },
                RegKey::Field {
                    peer: p,
                    counter: c,
                    ..
                },
            ) => (peer, counter) == (p, c),
            (RegKey::Map { map, .. }, RegKey::Map { map: m, .. }) => map == m,
            _ => false,
        }
    }
}

impl Doc {
    pub(crate) fn reg(&self, k: &RegKey) -> Option<&Reg> {
        match k {
            RegKey::Field { peer, counter, key } => {
                self.fields.get(&(*peer, *counter, key.clone()))
            }
            RegKey::Map { map, key } => self.maps.get(&(map.clone(), key.clone())),
            RegKey::Place { peer, counter } => self.places.get(&(*peer, *counter)),
        }
    }

    /// The register, made if it was never written.
    fn reg_mut(&mut self, k: &RegKey) -> &mut Reg {
        match k {
            RegKey::Field { peer, counter, key } => self
                .fields
                .entry((*peer, *counter, key.clone()))
                .or_default(),
            RegKey::Map { map, key } => self.maps.entry((map.clone(), key.clone())).or_default(),
            RegKey::Place { peer, counter } => self.places.entry((*peer, *counter)).or_default(),
        }
    }

    /// Which of the heads of move `heads` (`order`: their order by id) the place register `k`
    /// is (`None`: none; `k` is no place register).
    fn head_index(&self, heads: &[Id], order: &[usize], k: Option<&RegKey>) -> Option<usize> {
        let Some(RegKey::Place { peer, counter }) = k else {
            return None;
        };
        let h = Id::new(self.peers[*peer as usize], *counter);
        crate::op::head_place(heads, order, h)
    }

    /// The write at log index `rec` of register `k` (a move writes several registers; `k`
    /// may be `None` for a register no move writes).
    fn write_of(&self, rec: u32, k: Option<&RegKey>) -> Option<&Write> {
        match &self.log.get(rec).body {
            Body::Field { write, .. }
            | Body::MapSet { write, .. }
            | Body::KeyBack { write, .. } => Some(write),
            Body::Move(m) => {
                self.head_index(&m.heads, &m.order, k)?;
                Some(&crate::op::MOVE_CHOICE)
            }
            _ => None,
        }
    }

    /// The id of the write at `rec` of register `k`: a move's choice for its `i`-th head is the
    /// position it made for it, its counter plus `i`.
    fn write_id(&self, rec: u32, k: Option<&RegKey>) -> Id {
        let op = self.log.get(rec);
        match &op.body {
            Body::Move(m) => {
                let i = self.head_index(&m.heads, &m.order, k).unwrap_or(0) as u64;
                Id::new(op.id.peer, op.id.counter + i)
            }
            _ => op.id,
        }
    }

    /// Whether the write at `rec` of register `k` is a choice.
    fn is_choice(&self, rec: u32, k: Option<&RegKey>) -> bool {
        matches!(
            self.write_of(rec, k),
            Some(Write::Choice(_) | Write::Yielding { .. })
        )
    }

    /// Whether the write `id` counts as on, this peer's counters `off` taken as off and `on` as
    /// on (a group whose undo or redo is being decided), every other by its undo count.
    fn on_as(&self, id: Id, off: &[u64], on: &[u64]) -> bool {
        if id.peer == self.peer {
            if off.contains(&id.counter) {
                return false;
            }
            if on.contains(&id.counter) {
                return true;
            }
        }
        !self.is_off(id)
    }

    /// Whether write `rec` of register `r` is firm and stands, this peer's counters `off` taken as
    /// off and `on` as on: a choice that does not yield, or a back that stands whose value comes
    /// from such a choice or from what the register was before any write. (What a yielding choice
    /// yields to; it depends on undo counts alone.)
    fn firm_stands_as(
        &self,
        k: Option<&RegKey>,
        r: &Reg,
        rec: u32,
        off: &[u64],
        on: &[u64],
    ) -> bool {
        if !self.on_as(self.write_id(rec, k), off, on) {
            return false;
        }
        match self.write_of(rec, k) {
            Some(Write::Choice(_)) | Some(Write::Back { of: None, .. }) => true,
            Some(Write::Back { of: Some(id), .. }) => {
                self.choice_rec(k, r, *id)
                    .is_some_and(|c| matches!(self.write_of(c, k), Some(Write::Choice(_))))
                    && self.on_as(*id, off, on)
            }
            _ => false,
        }
    }

    /// The firm writes of `r` that stand, as their peers and the largest counter of each, sorted
    /// by peer (`ignore`: this peer's counters taken as withdrawn, a group whose undo is being
    /// decided, and a back of one of them with it). What decides every yielding choice of the
    /// register: O(its writes).
    fn firm_summary(&self, k: Option<&RegKey>, r: &Reg, ignore: &[u64]) -> Vec<(PeerId, u64)> {
        self.firm_summary_as(k, r, ignore, &[])
    }

    /// As [`firm_summary`](Doc::firm_summary), this peer's counters `off` taken as off and `on`
    /// as on.
    fn firm_summary_as(
        &self,
        k: Option<&RegKey>,
        r: &Reg,
        off: &[u64],
        on: &[u64],
    ) -> Vec<(PeerId, u64)> {
        let mut out: Vec<(PeerId, u64)> = Vec::new();
        for &f in &r.writes {
            if !self.firm_stands_as(k, r, f, off, on) {
                continue;
            }
            let id = self.write_id(f, k);
            match out.binary_search_by_key(&id.peer, |x| x.0) {
                Ok(i) => out[i].1 = out[i].1.max(id.counter),
                Err(i) => out.insert(i, (id.peer, id.counter)),
            }
        }
        out
    }

    /// Whether the yielding choice at `rec` yields to a firm write of `firm` (a
    /// [`firm_summary`](Doc::firm_summary)) that its writer had not integrated: of its own peer
    /// after it, of another at or past what its version says. O(its version). False for any other
    /// write.
    fn yields_to(&self, k: Option<&RegKey>, rec: u32, firm: &[(PeerId, u64)]) -> bool {
        let Some(Write::Yielding { seen, .. }) = self.write_of(rec, k) else {
            return false;
        };
        // (A void one never stands.)
        if self.is_void(rec) {
            return true;
        }
        let me = self.log.get(rec).id;
        // (By binary search: the count decides at once for a choice whose writer had seen fewer
        // peers than wrote firmly.)
        let others = firm.len() - usize::from(firm.binary_search_by_key(&me.peer, |x| x.0).is_ok());
        // (A peer of `firm` that `seen` does not name: it had none of it.)
        if others > seen.len() {
            return true;
        }
        firm.iter().any(|&(p, m)| {
            if p == me.peer {
                m > me.counter
            } else {
                m >= crate::op::vv_get(seen, p)
            }
        })
    }

    /// Whether the yielding write at `rec` is void (FORMAT.md, "Registers").
    fn is_void(&self, rec: u32) -> bool {
        !self.void_yields.is_empty() && self.void_yields.binary_search(&rec).is_ok()
    }

    /// Whether the yielding write at `rec`, about to join register `r`, is void: the last yielding
    /// write of its peer in `r` that is not void has a Lamport time larger than its own, or a version
    /// that gives some peer more than its own does. O(the new version). Never for an honest writer,
    /// whose clock and version only grow.
    fn yield_void(&self, r: Option<&Reg>, rec: u32) -> bool {
        let Some(y) = r.and_then(|r| r.yields.as_ref()) else {
            return false;
        };
        let op = self.log.get(rec);
        let Ok(i) = y.last.binary_search_by_key(&op.id.peer, |x| x.0) else {
            return false;
        };
        let prev = y.last[i].1;
        if self.log.get(prev).lamport > op.lamport {
            return true;
        }
        let (Some(Write::Yielding { seen: was, .. }), Some(Write::Yielding { seen, .. })) =
            (self.write_of(prev, None), self.write_of(rec, None))
        else {
            return false;
        };
        // (Both sorted by peer: one walk, ending at the first peer the earlier one gives more
        // than the new one does; every peer before it is named by both, so the walk is no longer
        // than the new version.)
        let mut j = 0;
        for &(p, c) in was.iter() {
            while j < seen.len() && seen[j].0 < p {
                j += 1;
            }
            if j == seen.len() || seen[j].0 != p || seen[j].1 < c {
                return true;
            }
        }
        false
    }

    /// Whether the yielding choice at `rec` yields (as [`yields_to`](Doc::yields_to), the
    /// summary made for it).
    fn yielded(&self, k: Option<&RegKey>, r: &Reg, rec: u32, ignore: &[u64]) -> bool {
        if !matches!(self.write_of(rec, k), Some(Write::Yielding { .. })) {
            return false;
        }
        // (No write that does not yield and that its writer had not integrated: nothing can
        // override it. O(the peers of the register).)
        if let Some(y) = &r.yields
            && !self.yields_to(k, rec, &y.plain_max)
        {
            return false;
        }
        self.yields_to(k, rec, &self.firm_summary(k, r, ignore))
    }

    /// The firm summary of `r` when it has yielding writes (empty otherwise: then every
    /// choice is in force exactly when it is not withdrawn, today's rule).
    fn summary_if_yields(&self, k: Option<&RegKey>, r: &Reg, ignore: &[u64]) -> Vec<(PeerId, u64)> {
        if r.yields.is_none() {
            return Vec::new();
        }
        self.firm_summary(k, r, ignore)
    }

    /// Whether choice `rec` of `r` is in force: not withdrawn, and not yielded.
    fn in_force(&self, k: Option<&RegKey>, r: &Reg, rec: u32, ignore: &[u64]) -> bool {
        !self.is_off(self.write_id(rec, k)) && !self.yielded(k, r, rec, ignore)
    }

    /// As [`in_force`](Doc::in_force) with the register's firm summary made once.
    fn in_force_with(&self, k: Option<&RegKey>, rec: u32, firm: &[(PeerId, u64)]) -> bool {
        !self.is_off(self.write_id(rec, k)) && !self.yields_to(k, rec, firm)
    }

    /// As [`write_stands`](Doc::write_stands) with the register's firm summary made once.
    fn stands_with(&self, k: Option<&RegKey>, r: &Reg, rec: u32, firm: &[(PeerId, u64)]) -> bool {
        if self.is_off(self.write_id(rec, k)) {
            return false;
        }
        match self.write_of(rec, k) {
            Some(Write::Choice(_)) => true,
            Some(Write::Yielding { .. }) => !self.yields_to(k, rec, firm),
            Some(Write::Back { of: None, .. }) => true,
            Some(Write::Back { of: Some(id), .. }) => self
                .choice_rec(k, r, *id)
                .is_some_and(|c| self.in_force_with(k, c, firm)),
            None => false,
        }
    }

    /// The choice the value of the write at `rec` comes from.
    fn source_of(&self, rec: u32, k: Option<&RegKey>) -> Option<Id> {
        match self.write_of(rec, k)? {
            Write::Choice(_) | Write::Yielding { .. } => Some(self.write_id(rec, k)),
            Write::Back { of, .. } => *of,
        }
    }

    /// Whether the operation `id` is turned off.
    pub(crate) fn is_off(&self, id: Id) -> bool {
        self.known_peer(id.peer)
            .is_some_and(|p| self.count_at(p, id.counter) % 2 == 1)
    }

    /// The write of register `k` (of `r`) that choice `id` is (`None`: it is none of them).
    fn choice_rec(&self, k: Option<&RegKey>, r: &Reg, id: Id) -> Option<u32> {
        let rec = self
            .known_peer(id.peer)
            .and_then(|p| self.log.find(p, id.counter))?;
        (r.writes.binary_search(&rec).is_ok()
            && self.is_choice(rec, k)
            && self.write_id(rec, k) == id)
            .then_some(rec)
    }

    /// Whether `id` is a write of `r` that was withdrawn (one that is not known,
    /// or not a write of it, was not).
    fn withdrawn(&self, k: Option<&RegKey>, r: &Reg, id: Id) -> bool {
        self.is_off(id)
            && self
                .known_peer(id.peer)
                .and_then(|p| self.log.find(p, id.counter))
                .is_some_and(|rec| {
                    r.writes.binary_search(&rec).is_ok() && self.write_id(rec, k) == id
                })
    }

    /// Whether write `rec` of register `r` stands: a choice that is not withdrawn, or a
    /// back of what the register was before any write or of a choice of `r` that is not
    /// withdrawn.
    fn write_stands(&self, k: Option<&RegKey>, r: &Reg, rec: u32) -> bool {
        if self.is_off(self.write_id(rec, k)) {
            return false;
        }
        match self.write_of(rec, k) {
            Some(Write::Choice(_)) => true,
            Some(Write::Yielding { .. }) => !self.yielded(k, r, rec, &[]),
            Some(Write::Back { of: None, .. }) => true,
            Some(Write::Back { of: Some(id), .. }) => self
                .choice_rec(k, r, *id)
                .is_some_and(|c| self.in_force(k, r, c, &[])),
            None => false,
        }
    }

    /// The write a register shows: its latest that stands (`None`: none does; it is what
    /// it was before any write).
    fn shown_rec(&self, k: Option<&RegKey>, r: &Reg) -> Option<u32> {
        let top = *r.writes.get(r.top as usize)?;
        if self.write_stands(k, r, top) {
            return Some(top);
        }
        // (A place register's writes are read through its key, `write_of`: it is never cached,
        // so a read of one without its key cannot leave an answer for one with it.)
        let cached = !matches!(k, Some(RegKey::Place { .. }));
        let epoch = self.count_epoch;
        // (Reads through `&Doc` on several threads can fill one register's cache at once. All
        // of them read one epoch, `count_epoch` changing only through `&mut Doc`, and so find
        // the same answer; what must not happen is a reader that sees this epoch and an answer
        // stored for an older one. So the answer is stored before the epoch, the epoch with
        // Release and loaded with Acquire, which makes the answer stored before it visible.)
        if cached && r.shown_at.load(Ordering::Acquire) == epoch {
            let s = r.shown.load(Ordering::Relaxed);
            return (s != NONE).then_some(s);
        }
        let found = if r.yields.is_some() {
            self.shown_rec_by_writer(k, r, &self.firm_summary(k, r, &[]))
        } else {
            self.newest_standing(k, r)
        };
        if cached {
            r.shown.store(found.unwrap_or(NONE), Ordering::Relaxed);
            r.shown_at.store(epoch, Ordering::Release);
        }
        found
    }

    /// The write of `r` (with no yielding writes) with the largest stamp of those that stand:
    /// its writes read from the newest integrated, a write's stamp compared before whether it
    /// stands is asked (writes come mostly in the order of their stamps, so most are passed by
    /// their stamp alone), and whether one is turned off asked with the index of its writer
    /// kept from the write before (most are one writer's).
    fn newest_standing(&self, k: Option<&RegKey>, r: &Reg) -> Option<u32> {
        let mut best: Option<(Stamp, u32)> = None;
        let mut writer: Option<(PeerId, Option<u32>)> = None;
        for &rec in r.writes.iter().rev() {
            let s = self.log.get(rec).stamp();
            if best.is_some_and(|b| s <= b.0) {
                continue;
            }
            let id = self.write_id(rec, k);
            let q = match writer {
                Some((p, q)) if p == id.peer => q,
                _ => {
                    let q = self.known_peer(id.peer);
                    writer = Some((id.peer, q));
                    q
                }
            };
            if q.is_some_and(|q| self.count_at(q, id.counter) % 2 == 1) {
                continue;
            }
            if self.write_stands(k, r, rec) {
                best = Some((s, rec));
            }
        }
        best.map(|b| b.1)
    }

    /// [`shown_rec`](Doc::shown_rec)'s scan of a register with yielding writes, in O(its writes +
    /// its yielding writers x their versions). A void one never stands. Of a writer's others, a
    /// later one had integrated at least what an earlier one had, has a larger Lamport time and
    /// is followed by fewer of its writer's own writes (the rule of void writes makes that so,
    /// whatever the input), so those that are on are overridden by a prefix of them by counter:
    /// of each writer only the last that is on is judged; it stands exactly when one of them
    /// does, and then its stamp is their largest. Every other write is judged as it is (a back of
    /// a yielding choice by its choice).
    fn shown_rec_by_writer(
        &self,
        k: Option<&RegKey>,
        r: &Reg,
        firm: &[(PeerId, u64)],
    ) -> Option<u32> {
        let mut best: Option<(Stamp, u32)> = None;
        let take = |best: &mut Option<(Stamp, u32)>, rec: u32| {
            let s = self.log.get(rec).stamp();
            if best.is_none_or(|b| s > b.0) {
                *best = Some((s, rec));
            }
        };
        let mut last: Vec<(PeerId, u64, u32)> = Vec::new();
        for &rec in &r.writes {
            if matches!(self.write_of(rec, k), Some(Write::Yielding { .. })) {
                let id = self.write_id(rec, k);
                if self.is_off(id) || self.is_void(rec) {
                    continue;
                }
                match last.binary_search_by_key(&id.peer, |x| x.0) {
                    Ok(i) if last[i].1 < id.counter => last[i] = (id.peer, id.counter, rec),
                    Ok(_) => {}
                    Err(i) => last.insert(i, (id.peer, id.counter, rec)),
                }
            } else if self.stands_with(k, r, rec, firm) {
                take(&mut best, rec);
            }
        }
        for (_, _, rec) in last {
            if !self.yields_to(k, rec, firm) {
                take(&mut best, rec);
            }
        }
        best.map(|b| b.1)
    }

    /// Whether write `rec` of `r` would stand, this peer's counters `off` taken as off and `on` as
    /// on (`firm`: [`firm_summary_as`](Doc::firm_summary_as) with the same sets).
    fn stands_as(
        &self,
        k: Option<&RegKey>,
        r: &Reg,
        rec: u32,
        firm: &[(PeerId, u64)],
        off: &[u64],
        on: &[u64],
    ) -> bool {
        if !self.on_as(self.write_id(rec, k), off, on) {
            return false;
        }
        match self.write_of(rec, k) {
            Some(Write::Choice(_)) | Some(Write::Back { of: None, .. }) => true,
            Some(Write::Yielding { .. }) => !self.yields_to(k, rec, firm),
            Some(Write::Back { of: Some(id), .. }) => self
                .choice_rec(k, r, *id)
                .is_some_and(|c| self.on_as(*id, off, on) && !self.yields_to(k, c, firm)),
            None => false,
        }
    }

    /// What register `k` shows by the rule now, this peer's counters `off` taken as off and `on`
    /// as on, no back written: what an undo of a group leaves it showing (`off`: the group's
    /// choices), or a redo (`on`). O(its writes).
    pub(crate) fn shown_as(&self, k: &RegKey, off: &[u64], on: &[u64]) -> Shown {
        let Some(r) = self.reg(k) else {
            return (self.initial(k).cloned(), None);
        };
        let kk = Some(k);
        let firm = self.firm_summary_as(kk, r, off, on);
        let best = r
            .writes
            .iter()
            .copied()
            .filter(|&rec| self.stands_as(kk, r, rec, &firm, off, on))
            .max_by_key(|&rec| self.log.get(rec).stamp());
        match best {
            Some(rec) => {
                let source = self.source_of(rec, kk);
                let value = match k {
                    RegKey::Place { .. } => source.and_then(|c| self.chosen(c, k)),
                    _ => self.write_of(rec, kk).and_then(|w| w.value()).cloned(),
                };
                (value, source)
            }
            None => (self.initial(k).cloned(), None),
        }
    }

    /// What a group's own choices (`ops`) give register `k` once they are on again, by the rule
    /// now: the latest of them that would stand, with its stamp (`None`: each yields to a firm
    /// write its writer had not integrated).
    fn group_shows(&self, k: &RegKey, r: &Reg, ops: &[u64]) -> Option<(Shown, Stamp)> {
        let kk = Some(k);
        let firm = self.firm_summary_as(kk, r, &[], ops);
        ops.iter()
            .filter_map(|&c| {
                let rec = self.log.find(self.me, c)?;
                (r.writes.binary_search(&rec).is_ok()
                    && self.is_choice(rec, kk)
                    && self.stands_as(kk, r, rec, &firm, &[], ops))
                .then(|| (self.log.get(rec).stamp(), self.write_id(rec, kk)))
            })
            .max_by_key(|x| x.0)
            .map(|(at, id)| ((self.chosen(id, k), Some(id)), at))
    }

    /// Whether register `k` holds a yielding write (only there does an undo or a redo decide
    /// otherwise than one of a register without them did).
    pub(crate) fn has_yields(&self, k: &RegKey) -> bool {
        self.reg(k).is_some_and(|r| r.yields.is_some())
    }

    /// Whether choice `id` of register `k` stands now (not withdrawn, and not overridden).
    pub(crate) fn stands_now(&self, k: &RegKey, id: Id) -> bool {
        let Some(r) = self.reg(k) else { return false };
        self.choice_rec(Some(k), r, id)
            .is_some_and(|c| self.in_force(Some(k), r, c, &[]))
    }

    /// What an undo of the group of `e` would leave register `e.key` showing, by the rule now: the
    /// value [`put_back`](Doc::put_back) puts, or, where it leaves the register, what the register
    /// shows with the group's choices off (in a register with yielding writes a firm choice that
    /// does not show can still decide what shows, by overriding a yielding one).
    pub(crate) fn undo_would_show(&self, e: &RegEntry) -> Shown {
        match self.put_back(e) {
            PutBack::Put(v) => v,
            PutBack::Leave => self.shown_as(&e.key, &e.ops, &[]),
        }
    }

    /// The write a register shows (`None`: what it was before any).
    fn reg_write(&self, k: Option<&RegKey>, r: &Reg) -> Option<&Write> {
        self.write_of(self.shown_rec(k, r)?, k)
    }

    /// The value of a map's entry (`r`: its writes).
    pub(crate) fn map_value<'a>(&'a self, r: &'a Reg) -> Option<&'a Value> {
        self.reg_write(None, r)?.value()
    }

    /// What a register had before any write.
    fn initial(&self, k: &RegKey) -> Option<&Value> {
        match k {
            RegKey::Field { peer, counter, key } => {
                pairs_get(self.initial_fields(*peer, *counter)?, key)
            }
            RegKey::Map { .. } | RegKey::Place { .. } => None,
        }
    }

    /// The value of a register (`r`: its writes).
    pub(crate) fn reg_value<'a>(&'a self, k: &RegKey, r: Option<&'a Reg>) -> Option<&'a Value> {
        if let Some(o) = &self.reading
            && let Some((v, _)) = o.get(k)
        {
            return v.as_ref();
        }
        match r.and_then(|r| self.reg_write(Some(k), r)) {
            Some(w) => w.value(),
            None => self.initial(k),
        }
    }

    /// The stamp of the write a register shows (`None`: none stands).
    pub(crate) fn shown_stamp(&self, k: &RegKey) -> Option<Stamp> {
        let r = self.reg(k)?;
        self.shown_rec(Some(k), r)
            .map(|rec| self.log.get(rec).stamp())
    }

    /// What a register shows.
    pub(crate) fn reg_state(&self, k: &RegKey) -> Shown {
        if let Some(o) = &self.reading
            && let Some(s) = o.get(k)
        {
            return s.clone();
        }
        let r = self.reg(k);
        let source = r
            .and_then(|r| self.shown_rec(Some(k), r))
            .and_then(|rec| self.source_of(rec, Some(k)));
        if let RegKey::Place { .. } = k {
            // (A back of a key keeps no value: the choice it names has it.)
            return (source.and_then(|c| self.chosen(c, k)), source);
        }
        (self.reg_value(k, r).cloned(), source)
    }

    /// Writes a register as a new local operation; its counter.
    pub(crate) fn write_reg(&mut self, key: &RegKey, write: Write) -> u64 {
        let lamport = self.next_lamport(1);
        let counter = self.vv[self.me as usize];
        let body = match key {
            RegKey::Field { peer, counter, key } => Body::Field {
                target: Id::new(self.peers[*peer as usize], *counter),
                key: key.clone(),
                write,
            },
            RegKey::Map { map, key } => Body::MapSet {
                map: map.clone(),
                key: key.clone(),
                write,
            },
            RegKey::Place { peer, counter } => Body::KeyBack {
                head: Id::new(self.peers[*peer as usize], *counter),
                write: match write {
                    Write::Back { of, .. } => Write::Back { value: None, of },
                    // (Moves write the choices of keys, never a register write of its own.)
                    w @ (Write::Choice(_) | Write::Yielding { .. }) => w,
                },
            },
        };
        let op = Op {
            id: Id::new(self.peer, counter),
            lamport,
            body,
        };
        self.integrate(op, true);
        counter
    }

    /// The registers an operation writes: a `Field`'s or a `MapSet`'s, a `KeyBack`'s, a `Move`'s
    /// (one a head; none of a move whose positions do not exist, `Doc::moved`).
    pub(crate) fn regs_of(&self, rec: u32) -> Vec<RegKey> {
        let op = self.log.get(rec);
        match &op.body {
            Body::Move(m) => {
                if !self.sections.moved.contains(&rec) {
                    return Vec::new();
                }
                m.heads
                    .iter()
                    .filter_map(|h| {
                        let q = self.known_peer(h.peer)?;
                        Some(RegKey::Place {
                            peer: q,
                            counter: h.counter,
                        })
                    })
                    .collect()
            }
            Body::KeyBack { head, .. } => {
                let Some(q) = self.known_peer(head.peer) else {
                    return Vec::new();
                };
                if !self.is_head_ref((q, head.counter)) {
                    return Vec::new();
                }
                vec![RegKey::Place {
                    peer: q,
                    counter: head.counter,
                }]
            }
            b => self.reg_of(b).into_iter().collect(),
        }
    }

    /// The register a `Field` or a `MapSet` writes (`None`: no element, or no
    /// embed: it is inert).
    pub(crate) fn reg_of(&self, body: &Body) -> Option<RegKey> {
        match body {
            Body::Field { target, key, .. } => {
                let q = self.known_peer(target.peer)?;
                let at = self.locate(q, target.counter)?;
                self.piece(at).embed.then(|| RegKey::Field {
                    peer: q,
                    counter: target.counter,
                    key: key.clone(),
                })
            }
            Body::MapSet { map, key, .. } => Some(RegKey::Map {
                map: map.clone(),
                key: key.clone(),
            }),
            _ => None,
        }
    }

    /// Gives back the room the registers' write lists keep to spare (the end of a load).
    pub(crate) fn settle_registers(&mut self) {
        let regs = self.fields.values_mut();
        for r in regs
            .chain(self.maps.values_mut())
            .chain(self.places.values_mut())
        {
            r.writes.shrink_to_fit();
        }
    }

    pub(crate) fn integrate_reg(&mut self, rec: u32) {
        let stamp = self.log.get(rec).stamp();
        for key in self.regs_of(rec) {
            let wid = self.write_id(rec, Some(&key));
            let yielding = matches!(self.write_of(rec, Some(&key)), Some(Write::Yielding { .. }));
            // (Void: below the last yielding write of its peer in the register that is not. It never
            // stands, so it is never what the register shows: it is not the newest for `top`, and
            // nothing shown changes with it. It is kept among the writes, as a write that does not
            // stand is.)
            let void = yielding && self.yield_void(self.reg(&key), rec);
            let top = self
                .reg(&key)
                .and_then(|r| r.writes.get(r.top as usize))
                .map(|t| self.log.get(*t).stamp());
            let newest = !void && top.is_none_or(|t| stamp > t);
            let first = self.reg(&key).is_none_or(|r| r.writes.is_empty());
            let was = (!void).then(|| self.reg_state(&key));
            // (The first yielding write of a register: what it keeps beside them, from its writes.)
            let made = (yielding && self.reg(&key).is_none_or(|r| r.yields.is_none())).then(|| {
                let mut y = Yields::default();
                for &w in self.reg(&key).map_or(&[][..], |r| &r.writes[..]) {
                    if !matches!(self.write_of(w, Some(&key)), Some(Write::Yielding { .. })) {
                        let id = self.write_id(w, Some(&key));
                        raise(&mut y.plain_max, id.peer, id.counter);
                    } else {
                        y.count += 1;
                    }
                }
                Box::new(y)
            });
            let r = self.reg_mut(&key);
            // (A register keeps every write for ever: its room grows by half, not double, and a
            // load ends with none to spare, `settle_registers`.)
            if r.writes.len() == r.writes.capacity() {
                r.writes.reserve_exact((r.writes.len() / 2).max(1));
            }
            r.writes.push(rec);
            r.forget_shown();
            if let Some(y) = made {
                r.yields = Some(y);
            }
            if let Some(y) = &mut r.yields {
                if yielding {
                    y.count += 1;
                    if !void {
                        match y.last.binary_search_by_key(&wid.peer, |x| x.0) {
                            Ok(i) => y.last[i].1 = rec,
                            Err(i) => y.last.insert(i, (wid.peer, rec)),
                        }
                    }
                } else {
                    raise(&mut y.plain_max, wid.peer, wid.counter);
                }
            }
            if void && let Err(i) = self.void_yields.binary_search(&rec) {
                self.void_yields.insert(i, rec);
            }
            let r = self.reg_mut(&key);
            if newest {
                r.top = r.writes.len() as u32 - 1;
            }
            // (A write that is not the newest shows where the newer ones do not stand. The same
            // value shown by another write is a change too: an editor may read who chose it.)
            if let Some(was) = was
                && (first || was != self.reg_state(&key))
            {
                self.reg_changed(&key);
            }
        }
    }

    /// The registers the choices of peer `q` in counters `ranges` write: what an undo
    /// operation over them may change (a back stands by a choice of its own register).
    pub(crate) fn registers_of(&self, q: u32, ranges: &[(u64, u64)]) -> Vec<RegKey> {
        // (In the order first named; a set beside the list keeps an undo of a move of many
        // sections in time in proportion to its registers.)
        let mut out: Vec<RegKey> = Vec::new();
        let mut seen: HashSet<RegKey> = HashSet::new();
        for &(a, b) in ranges {
            for r in self.log.range(q, a, b) {
                let op = self.log.get(r);
                if matches!(
                    op.body,
                    Body::Field { .. } | Body::MapSet { .. } | Body::Move(_) | Body::KeyBack { .. }
                ) {
                    for k in self.regs_of(r) {
                        if seen.insert(k.clone()) {
                            out.push(k);
                        }
                    }
                }
            }
        }
        out
    }

    /// Tells of the registers of `keys` whose values are not `was` any more.
    /// The registers of `keys` whose value, or the write that shows it, is not what `was`
    /// says (each as `reg_state` gave it before), recorded as changed.
    pub(crate) fn regs_changed(&mut self, keys: &[RegKey], was: &[Shown]) {
        for (k, w) in keys.iter().zip(was) {
            if self.reg_state(k) != *w {
                self.reg_changed(k);
            }
        }
    }

    fn reg_changed(&mut self, key: &RegKey) {
        if let RegKey::Place { peer, counter } = key {
            // (The order shown follows at the settle: `Change::Move`.)
            self.section_dirty((*peer, *counter));
            return;
        }
        let c = match key {
            RegKey::Field { peer, counter, key } => Change::Field {
                embed: Id::new(self.peers[*peer as usize], *counter),
                key: key.clone(),
            },
            RegKey::Map { map, key } => Change::Map {
                map: map.clone(),
                key: key.clone(),
            },
            RegKey::Place { .. } => return,
        };
        self.push_change(c);
    }

    /// Takes back the last write of a register (one of a transaction that is
    /// abandoned, its operation in the log still).
    pub(crate) fn unwrite_reg(&mut self, key: &RegKey) {
        if let RegKey::Place { peer, counter } = key {
            self.section_dirty((*peer, *counter));
        }
        let popped_yields = self
            .reg(key)
            .and_then(|r| r.writes.last())
            .is_some_and(|&w| matches!(self.write_of(w, Some(key)), Some(Write::Yielding { .. })));
        let mut r = std::mem::take(self.reg_mut(key));
        let popped = r.writes.pop();
        r.forget_shown();
        if popped_yields && let Some(y) = &mut r.yields {
            // (Its largest counters stay: a superset is enough. None left: none kept.)
            y.count -= 1;
            if y.count == 0 {
                r.yields = None;
            }
        }
        if popped_yields && let Some(w) = popped {
            if let Ok(i) = self.void_yields.binary_search(&w) {
                self.void_yields.remove(i);
            } else if let Some(y) = &mut r.yields {
                // (It was its peer's last that is not void: the one before it is, if any.)
                let peer = self.log.get(w).id.peer;
                if let Ok(i) = y.last.binary_search_by_key(&peer, |x| x.0)
                    && y.last[i].1 == w
                {
                    let before = r.writes.iter().rev().copied().find(|&x| {
                        self.log.get(x).id.peer == peer
                            && matches!(self.write_of(x, Some(key)), Some(Write::Yielding { .. }))
                            && !self.is_void(x)
                    });
                    match before {
                        Some(x) => y.last[i].1 = x,
                        None => {
                            y.last.remove(i);
                        }
                    }
                }
            }
        }
        // (A void write is never the newest for `top`: it never stands.)
        r.top = (0..r.writes.len())
            .filter(|&i| !self.is_void(r.writes[i]))
            .max_by_key(|&i| self.log.get(r.writes[i]).stamp())
            .map_or(NONE, |i| i as u32);
        if !r.writes.is_empty() {
            *self.reg_mut(key) = r;
            return;
        }
        match key {
            RegKey::Field { peer, counter, key } => {
                self.fields.remove(&(*peer, *counter, key.clone()));
            }
            RegKey::Map { map, key } => {
                self.maps.remove(&(map.clone(), key.clone()));
            }
            RegKey::Place { peer, counter } => {
                self.places.remove(&(*peer, *counter));
            }
        }
    }

    /// Every register's newest write, found again.
    pub(crate) fn check_registers(&self) -> Result<(), String> {
        // What a register was found to show, while it counts as good, found again by the scan
        // of every write.
        let keyed = self
            .fields
            .iter()
            .map(|((peer, counter, key), r)| {
                let k = RegKey::Field {
                    peer: *peer,
                    counter: *counter,
                    key: key.clone(),
                };
                (k, r)
            })
            .chain(self.maps.iter().map(|((map, key), r)| {
                let k = RegKey::Map {
                    map: map.clone(),
                    key: key.clone(),
                };
                (k, r)
            }));
        for (k, r) in keyed {
            if r.shown_at.load(Ordering::Acquire) != self.count_epoch {
                continue;
            }
            let s = r.shown.load(Ordering::Relaxed);
            let k = Some(&k);
            let again = if r.yields.is_some() {
                self.shown_rec_by_writer(k, r, &self.firm_summary(k, r, &[]))
            } else {
                r.writes
                    .iter()
                    .copied()
                    .filter(|&rec| self.write_stands(k, r, rec))
                    .max_by_key(|&rec| self.log.get(rec).stamp())
            };
            if (s != NONE).then_some(s) != again {
                return Err("what a register was found to show is stale".into());
            }
        }
        for r in self
            .fields
            .values()
            .chain(self.maps.values())
            .chain(self.places.values())
        {
            let newest = (0..r.writes.len())
                .filter(|&i| !self.is_void(r.writes[i]))
                .max_by_key(|&i| self.log.get(r.writes[i]).stamp())
                .map_or(NONE, |i| i as u32);
            if r.top != newest {
                return Err("what a register shows is stale".into());
            }
            if r.writes.windows(2).any(|w| w[0] >= w[1]) {
                return Err("a register's writes are out of order".into());
            }
            let n = r
                .writes
                .iter()
                .filter(|&&w| matches!(self.write_of(w, None), Some(Write::Yielding { .. })))
                .count() as u32;
            match &r.yields {
                None if n > 0 => return Err("a register's yielding writes are not counted".into()),
                Some(y) if y.count != n => {
                    return Err("a register's yielding writes are counted wrong".into());
                }
                Some(y) => {
                    // (Void writes and the last of each peer, found again in the order of the
                    // writes.)
                    let mut last: Vec<(PeerId, u32)> = Vec::new();
                    for &w in &r.writes {
                        let Some(Write::Yielding { seen, .. }) = self.write_of(w, None) else {
                            continue;
                        };
                        let op = self.log.get(w);
                        let at = last.binary_search_by_key(&op.id.peer, |x| x.0);
                        let void = at.is_ok_and(|i| {
                            let Some(Write::Yielding { seen: was, .. }) =
                                self.write_of(last[i].1, None)
                            else {
                                return false;
                            };
                            self.log.get(last[i].1).lamport > op.lamport
                                || was.iter().any(|&(p, c)| crate::op::vv_get(seen, p) < c)
                        });
                        if void != self.is_void(w) {
                            return Err("a register's void yielding writes are wrong".into());
                        }
                        if !void {
                            match at {
                                Ok(i) => last[i].1 = w,
                                Err(i) => last.insert(i, (op.id.peer, w)),
                            }
                        }
                    }
                    if last != y.last {
                        return Err("a register's last yielding writes are wrong".into());
                    }
                    for &w in &r.writes {
                        if matches!(self.write_of(w, None), Some(Write::Yielding { .. })) {
                            continue;
                        }
                        let id = self.log.get(w).id;
                        let max = y
                            .plain_max
                            .binary_search_by_key(&id.peer, |x| x.0)
                            .map_or(None, |i| Some(y.plain_max[i].1));
                        if max.is_none_or(|m| m < id.counter) {
                            return Err(
                                "a register's writes that do not yield are not all summed".into()
                            );
                        }
                    }
                }
                None => {}
            }
        }
        Ok(())
    }

    /// The choices other replicas made of register `r` that stand, from its
    /// `from`-th write on: their places, their stamps and their ids.
    pub(crate) fn rivals<'a>(
        &'a self,
        k: &'a RegKey,
        r: &'a Reg,
        from: u32,
        off: &'a [u64],
        on: &'a [u64],
    ) -> impl Iterator<Item = (u32, Stamp, Id)> + 'a {
        let from = (from as usize).min(r.writes.len());
        let firm = if r.yields.is_some() {
            self.firm_summary_as(Some(k), r, off, on)
        } else {
            Vec::new()
        };
        r.writes[from..]
            .iter()
            .enumerate()
            .filter_map(move |(i, &rec)| {
                let op = self.log.get(rec);
                let id = self.write_id(rec, Some(k));
                (self.is_choice(rec, Some(k))
                    && op.id.peer != self.peer
                    && self.in_force_with(Some(k), rec, &firm))
                .then(|| {
                    let at = (from + i) as u32;
                    (at, op.stamp(), id)
                })
            })
    }

    /// The value the choice `id` gave register `k`.
    fn chosen(&self, id: Id, k: &RegKey) -> Option<Value> {
        let rec = self.log.find(self.known_peer(id.peer)?, id.counter)?;
        if self.write_id(rec, Some(k)) != id {
            return None;
        }
        let w = self.write_of(rec, Some(k))?;
        match &self.log.get(rec).body {
            // (A move keeps no value for its choices: each is told by its position.)
            Body::Move(_) => Some(crate::op::position_value(id)),
            _ => w.value().cloned(),
        }
    }

    /// The latest choice of `r` that stands among its first `to` writes, the group's
    /// own (`ops`) left out; what it was before any when none does.
    fn below(&self, k: &RegKey, r: &Reg, to: u32, ops: &[u64]) -> Shown {
        let to = (to as usize).min(r.writes.len());
        let firm = self.summary_if_yields(Some(k), r, ops);
        let best = r.writes[..to]
            .iter()
            .filter_map(|&rec| {
                let op = self.log.get(rec);
                let id = self.write_id(rec, Some(k));
                let counts = self.is_choice(rec, Some(k))
                    && !self.is_mine(Some(id), ops)
                    && self.in_force_with(Some(k), rec, &firm);
                counts.then(|| (op.stamp(), id))
            })
            .max_by_key(|x| x.0);
        match best {
            Some((_, id)) => (self.chosen(id, k), Some(id)),
            None => (self.initial(k).cloned(), None),
        }
    }

    /// Whether a choice of another replica integrated before the group's first write of
    /// `r` stands now that did not when the group wrote: one later than the write that
    /// showed then (which showed because it was the latest that stood).
    fn in_force_again(&self, r: &Reg, e: &RegEntry) -> bool {
        let first = (e.first as usize).min(r.writes.len());
        let k = Some(&e.key);
        let firm = self.summary_if_yields(k, r, &e.ops);
        let own_yields = r.yields.is_some();
        r.writes[..first].iter().any(|&rec| {
            let op = self.log.get(rec);
            // (This replica's own choices change standing only by its own undos and redos,
            // which the group's entry has seen; but a yielding one also by another's undo or redo
            // of a write it yields to: it may be in force again with no redo. The group's own are
            // never in force again: a redone group's entry has them before `first`.)
            self.is_choice(rec, k)
                && (op.id.peer != self.peer
                    || (own_yields
                        && matches!(self.write_of(rec, k), Some(Write::Yielding { .. }))
                        && !self.is_mine(Some(self.write_id(rec, k)), &e.ops)))
                && self.in_force_with(k, rec, &firm)
                && e.old_at.is_none_or(|at| op.stamp() > at)
        })
    }

    /// Whether the choice a value of register `k` comes from stands (one of nobody
    /// does).
    pub(crate) fn stands(&self, k: &RegKey, source: Option<Id>) -> bool {
        match (self.reg(k), source) {
            (Some(r), Some(id)) => !self.withdrawn(Some(k), r, id),
            _ => true,
        }
    }

    /// What an undo of a group's writes of one register does.
    ///
    /// - What is shown is not the group's: it stays.
    /// - Another replica chose a value after the group's first write (since its last,
    ///   or between its writes, which wrote over it) and it stands, or a choice of
    ///   another replica integrated before it that did not stand then stands again (a
    ///   redo of it came since): what the register shows without the group, the latest
    ///   choice that stands but the group's. That is the latest of those choices, or one
    ///   integrated before the group's first write that is later still: a choice the
    ///   group's writer saw that followed one of theirs it had not seen yet (an older
    ///   choice is never put back over a later change nobody took back).
    /// - Else what was shown before the group; when the choice that came from was
    ///   withdrawn since, the latest choice before the group that stands.
    pub(crate) fn put_back(&self, e: &RegEntry) -> PutBack {
        let Some(r) = self.reg(&e.key) else {
            return PutBack::Leave;
        };
        if !self.is_mine(self.reg_state(&e.key).1, &e.ops) {
            return PutBack::Leave;
        }
        if self
            .rivals(&e.key, r, e.first, &e.ops, &[])
            .next()
            .is_some()
            || self.in_force_again(r, e)
        {
            return PutBack::Put(self.below(&e.key, r, u32::MAX, &e.ops));
        }
        // (What showed before the group is put back only while the choice it came from stands. One
        // that yields now, to a firm write its writer had not integrated that came, or came back,
        // since: the register shows by the rule what it shows without the group, and the undo
        // writes nothing over that.)
        if r.yields.is_some()
            && let Some(id) = e.old.1
            && e.stood
            && let Some(c) = self.choice_rec(Some(&e.key), r, id)
            && !self.is_off(id)
            && self.yielded(Some(&e.key), r, c, &e.ops)
        {
            return PutBack::Put(self.shown_as(&e.key, &e.ops, &[]));
        }
        PutBack::Put(match e.old.1 {
            Some(id) if e.stood && self.withdrawn(Some(&e.key), r, id) => {
                self.below(&e.key, r, e.first, &e.ops)
            }
            _ => e.old.clone(),
        })
    }

    /// The registers an undo puts back besides its group's, when it puts back those of
    /// `put`: parameters somebody's undo left when it left what leads them to another
    /// replica's change (`RegEntry::lead`), which show a choice its writer has taken back, written
    /// together with one of a register of `put`. With what each shows then.
    pub(crate) fn left_behind(&self, put: &HashSet<RegKey>) -> Vec<(RegKey, Shown)> {
        // The objects and maps, each looked at once.
        let mut at: Vec<&RegKey> = Vec::new();
        for k in put {
            if !at.iter().rev().take(8).any(|x| x.beside(k)) {
                at.push(k);
            }
        }
        let mut seen: HashSet<RegKey> = HashSet::new();
        let mut out = Vec::new();
        for k in at {
            let beside: Vec<RegKey> = match k {
                RegKey::Field { peer, counter, .. } => self
                    .fields
                    .range((*peer, *counter, no_str())..)
                    .take_while(|((p, c, _), _)| (p, c) == (peer, counter))
                    .map(|((_, _, key), _)| RegKey::Field {
                        peer: *peer,
                        counter: *counter,
                        key: key.clone(),
                    })
                    .collect(),
                RegKey::Map { map, .. } => self
                    .maps
                    .range((map.clone(), no_str())..)
                    .take_while(|((m, _), _)| m == map)
                    .map(|((_, key), _)| RegKey::Map {
                        map: map.clone(),
                        key: key.clone(),
                    })
                    .collect(),
                // (A key is written with no other register: nothing is left with it.)
                RegKey::Place { .. } => Vec::new(),
            };
            for b in beside {
                if put.contains(&b) || !seen.insert(b.clone()) {
                    continue;
                }
                let Some(r) = self.reg(&b) else { continue };
                let Some(id) = self.reg_state(&b).1 else {
                    continue;
                };
                if self.withdrawn(Some(&b), r, id) && self.written_with(id, &b, put) {
                    let below = self.below(&b, r, u32::MAX, &[]);
                    out.push((b, below));
                }
            }
        }
        out
    }

    /// Whether the choice `id` (of register `key`) was written together with one of a
    /// register of `put`: the operations before it, of its peer and on its object or
    /// map.
    fn written_with(&self, id: Id, key: &RegKey, put: &HashSet<RegKey>) -> bool {
        let Some(p) = self.known_peer(id.peer) else {
            return false;
        };
        (1..=32u64)
            .map_while(|n| {
                let c = id.counter.checked_sub(n)?;
                let op = self.log.get(self.log.find(p, c)?);
                self.reg_of(&op.body).filter(|k| k.beside(key))
            })
            .any(|k| put.contains(&k))
    }

    /// Whether `id` is one of this peer's operations `ops`.
    pub(crate) fn is_mine(&self, id: Option<Id>, ops: &[u64]) -> bool {
        id.is_some_and(|id| id.peer == self.peer && ops.contains(&id.counter))
    }

    /// What a redo shows of a register its undo left so (`u`).
    ///
    /// - Another replica's choice that came since the undo, or one later than the
    ///   group's that stands (withdrawn then and in force again, or one that stood under
    ///   a later choice that has been taken back since): it stays. A redo never shows the
    ///   group's older value over a later change nobody took back.
    /// - The group's value was shown: it is again.
    /// - Something else was, and is: it stays. It is not any more: the group's value.
    pub(crate) fn redo_shows(&self, u: &RegUndone) -> PutBack {
        let (Some(r), Some(last)) = (self.reg(&u.key), u.ops.last()) else {
            return PutBack::Leave;
        };
        let last = Id::new(self.peer, *last);
        let stamp = self
            .log
            .find(self.me, last.counter)
            .map(|rec| self.log.get(rec).stamp());
        if r.yields.is_some() {
            return self.redo_shows_now(u, r);
        }
        let left = self
            .rivals(&u.key, r, 0, &[], &[])
            .any(|(at, s, _)| at >= u.seen || Some(s) > stamp);
        if left {
            return PutBack::Leave;
        }
        if self.is_mine(u.was.1, &u.ops) {
            return PutBack::Put(u.was.clone());
        }
        if self.reg_state(&u.key) == u.was {
            return PutBack::Leave;
        }
        PutBack::Put((self.chosen(last, &u.key), Some(last)))
    }

    /// [`redo_shows`](Doc::redo_shows) in a register with yielding writes, decided from the
    /// operations' standing now: the group's value is what its choices give once on again
    /// ([`group_shows`](Doc::group_shows); none: each of them yields, and the register is left
    /// to the rule), never the value remembered at the undo; a rival is judged with the group on,
    /// as the redo leaves it, and is later than the group's choice whose value would be put back.
    fn redo_shows_now(&self, u: &RegUndone, r: &Reg) -> PutBack {
        let Some((value, at)) = self.group_shows(&u.key, r, &u.ops) else {
            return PutBack::Leave;
        };
        let left = self
            .rivals(&u.key, r, 0, &[], &u.ops)
            .any(|(i, s, _)| i >= u.seen || s > at);
        if left {
            return PutBack::Leave;
        }
        if !self.is_mine(u.was.1, &u.ops) && self.reg_state(&u.key) == u.was {
            return PutBack::Leave;
        }
        PutBack::Put(value)
    }
}
