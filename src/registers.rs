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

use crate::changes::Change;
use crate::doc::{Doc, pairs_get};
use crate::id::{Id, Stamp};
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
#[derive(Clone, Debug)]
pub(crate) struct Reg {
    pub writes: Vec<u32>,
    /// The write with the largest stamp (its place in `writes`), standing or not: what
    /// is shown, unless it does not stand.
    top: u32,
}

impl Default for Reg {
    fn default() -> Reg {
        Reg {
            writes: Vec::new(),
            top: NONE,
        }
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
            Body::Move { heads, order, .. } => {
                self.head_index(heads, order, k)?;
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
            Body::Move { heads, order, .. } => {
                let i = self.head_index(heads, order, k).unwrap_or(0) as u64;
                Id::new(op.id.peer, op.id.counter + i)
            }
            _ => op.id,
        }
    }

    /// Whether the write at `rec` of register `k` is a choice.
    fn is_choice(&self, rec: u32, k: Option<&RegKey>) -> bool {
        matches!(self.write_of(rec, k), Some(Write::Choice(_)))
    }

    /// The choice the value of the write at `rec` comes from.
    fn source_of(&self, rec: u32, k: Option<&RegKey>) -> Option<Id> {
        match self.write_of(rec, k)? {
            Write::Choice(_) => Some(self.write_id(rec, k)),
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
            Some(Write::Back { of: None, .. }) => true,
            Some(Write::Back { of: Some(id), .. }) => {
                self.choice_rec(k, r, *id).is_some() && !self.is_off(*id)
            }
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
        r.writes
            .iter()
            .copied()
            .filter(|&rec| self.write_stands(k, r, rec))
            .max_by_key(|&rec| self.log.get(rec).stamp())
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
                    w @ Write::Choice(_) => w,
                },
            },
        };
        let op = Op {
            id: Id::new(self.peer, counter),
            lamport,
            len: 1,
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
            Body::Move { heads, .. } => {
                if !self.sections.moved.contains(&rec) {
                    return Vec::new();
                }
                heads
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

    pub(crate) fn integrate_reg(&mut self, rec: u32) {
        let stamp = self.log.get(rec).stamp();
        for key in self.regs_of(rec) {
            let top = self
                .reg(&key)
                .and_then(|r| r.writes.get(r.top as usize))
                .map(|t| self.log.get(*t).stamp());
            let newest = top.is_none_or(|t| stamp > t);
            let first = self.reg(&key).is_none_or(|r| r.writes.is_empty());
            let was = self.reg_state(&key);
            let r = self.reg_mut(&key);
            r.writes.push(rec);
            if newest {
                r.top = r.writes.len() as u32 - 1;
            }
            // (A write that is not the newest shows where the newer ones do not stand. The same
            // value shown by another write is a change too: an editor may read who chose it.)
            if first || was != self.reg_state(&key) {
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
                    Body::Field { .. }
                        | Body::MapSet { .. }
                        | Body::Move { .. }
                        | Body::KeyBack { .. }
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
        let mut r = std::mem::take(self.reg_mut(key));
        r.writes.pop();
        r.top = (0..r.writes.len())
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
        for r in self
            .fields
            .values()
            .chain(self.maps.values())
            .chain(self.places.values())
        {
            let newest = (0..r.writes.len())
                .max_by_key(|&i| self.log.get(r.writes[i]).stamp())
                .map_or(NONE, |i| i as u32);
            if r.top != newest {
                return Err("what a register shows is stale".into());
            }
            if r.writes.windows(2).any(|w| w[0] >= w[1]) {
                return Err("a register's writes are out of order".into());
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
    ) -> impl Iterator<Item = (u32, Stamp, Id)> + 'a {
        let from = (from as usize).min(r.writes.len());
        r.writes[from..]
            .iter()
            .enumerate()
            .filter_map(move |(i, &rec)| {
                let op = self.log.get(rec);
                let id = self.write_id(rec, Some(k));
                (self.is_choice(rec, Some(k)) && op.id.peer != self.peer && !self.is_off(id)).then(
                    || {
                        let at = (from + i) as u32;
                        (at, op.stamp(), id)
                    },
                )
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
            Body::Move { .. } => Some(crate::op::position_value(id)),
            _ => w.value().cloned(),
        }
    }

    /// The latest choice of `r` that stands among its first `to` writes, the group's
    /// own (`ops`) left out; what it was before any when none does.
    fn below(&self, k: &RegKey, r: &Reg, to: u32, ops: &[u64]) -> Shown {
        let to = (to as usize).min(r.writes.len());
        let best = r.writes[..to]
            .iter()
            .filter_map(|&rec| {
                let op = self.log.get(rec);
                let id = self.write_id(rec, Some(k));
                let counts = self.is_choice(rec, Some(k))
                    && !self.is_off(id)
                    && !self.is_mine(Some(id), ops);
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
        r.writes[..first].iter().any(|&rec| {
            let op = self.log.get(rec);
            self.is_choice(rec, k)
                && op.id.peer != self.peer
                && !self.is_off(self.write_id(rec, k))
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
        if self.rivals(&e.key, r, e.first).next().is_some() || self.in_force_again(r, e) {
            return PutBack::Put(self.below(&e.key, r, u32::MAX, &e.ops));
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
        let left = self
            .rivals(&u.key, r, 0)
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
}
