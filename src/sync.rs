//! Sync: updates imported (checked, then integrated, or refused whole),
//! exported by version, and snapshots.

use std::collections::btree_map::Entry;
use std::collections::{BTreeMap, BTreeSet, HashMap, VecDeque};
use std::sync::Arc;

use crate::changes::Origin;
use crate::codec::{Decoded, decode};
use crate::doc::{Doc, DocOptions};
use crate::error::{Error, LimitKind, Limits};
use crate::id::{DocId, Id, PeerId, VersionVector};
use crate::op::{Body, Op, copies_within};
use crate::pending::{Key, missing_of};

/// A job that makes bytes: what must be done under the caller's lock is done
/// when the job is made, the rest when it runs, on any thread.
pub type BytesJob = Box<dyn FnOnce() -> Vec<u8> + Send + 'static>;

/// What an import does with operations whose causes have not arrived.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum ImportPolicy {
    /// They are kept (within the limits) and integrated when their causes
    /// arrive.
    #[default]
    KeepPending,
    /// The whole update is refused, and nothing changes, when any of its
    /// operations would wait: what a server does with what a client sends (a
    /// client sends what the server lacks, causes included).
    RejectIfPending,
}

/// What an import did.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct Imported {
    /// Operations integrated (of this update and of earlier ones that waited).
    pub integrated: usize,
    /// Operations of the update this replica had already.
    pub duplicates: usize,
    /// Operations of the update that wait.
    pub pending: usize,
}

/// The operations that wait for their causes.
#[derive(Clone, PartialEq, Eq, Debug, Default)]
pub struct PendingInfo {
    /// How many.
    pub ops: usize,
    /// About the bytes they hold in memory.
    pub bytes: usize,
    /// The ids they wait for (the first each lacks).
    pub waiting_for: Vec<Id>,
}

/// What an update holds, without importing it: what a server looks at before
/// it takes one.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct UpdateInfo {
    /// The document it is of.
    pub doc: DocId,
    /// Whether it is a snapshot.
    pub snapshot: bool,
    /// How many operations.
    pub operations: usize,
    /// The peers whose operations it holds, each with the first counter and the
    /// one after the last: a server takes only those of the peers it bound to
    /// the writer who sent it.
    pub peers: Vec<(PeerId, u64, u64)>,
    /// The largest Lamport time of its operations (compare with
    /// [`Doc::lamport`]; `Limits::max_lamport_ahead` is the same as a limit).
    pub max_lamport: u64,
}

/// Reads what an update or a snapshot holds (checked as an import checks it).
pub fn update_info(bytes: &[u8], limits: &Limits) -> Result<UpdateInfo, Error> {
    if bytes.len() > limits.max_input_bytes {
        return Err(Error::Limit(LimitKind::InputBytes));
    }
    let dec = decode(bytes, limits)?;
    let mut peers: BTreeMap<PeerId, (u64, u64)> = BTreeMap::new();
    let mut max_lamport = 0;
    for op in &dec.ops {
        let e = peers.entry(op.id.peer).or_insert((op.id.counter, op.end()));
        e.0 = e.0.min(op.id.counter);
        e.1 = e.1.max(op.end());
        max_lamport = max_lamport.max(op.lamport + op.len() - 1);
    }
    Ok(UpdateInfo {
        doc: dec.doc,
        snapshot: dec.snapshot,
        operations: dec.ops.len(),
        peers: peers.into_iter().map(|(p, (a, b))| (p, a, b)).collect(),
        max_lamport,
    })
}

impl Doc {
    /// What this replica has integrated.
    pub fn version(&self) -> VersionVector {
        let mut v = VersionVector::new();
        for (i, p) in self.peers.iter().enumerate() {
            v.set(*p, self.vv[i]);
        }
        v
    }

    /// Every integrated operation a replica at `since` lacks (causes first).
    pub fn export_since(&self, since: &VersionVector) -> Vec<u8> {
        self.log
            .missing(|i| since.get(self.peers[i as usize]))
            .encode(false, self.id, |p| since.get(p), std::iter::empty())
    }

    /// [`export_since`](Doc::export_since) as a job: only `Arc`s of the log's
    /// chunks are taken here; the bytes are made when the job runs.
    pub fn export_job(&self, since: &VersionVector) -> BytesJob {
        let view = self.log.missing(|i| since.get(self.peers[i as usize]));
        let since = since.clone();
        let id = self.id;
        Box::new(move || view.encode(false, id, |p| since.get(p), std::iter::empty()))
    }

    /// The whole state: the op log and the operations that wait, with a
    /// checksum. [`Doc::from_snapshot`] loads it; [`Doc::import`] reads it like
    /// any update.
    pub fn snapshot(&self) -> Vec<u8> {
        self.log.view_from(0).encode(
            true,
            self.id,
            |_| 0,
            self.pending.ops.values().map(|w| &*w.op),
        )
    }

    /// [`snapshot`](Doc::snapshot) as a job (see [`BytesJob`]).
    pub fn snapshot_job(&self) -> BytesJob {
        let view = self.log.view_from(0);
        let pending = self.pending.ops.clone();
        let id = self.id;
        Box::new(move || view.encode(true, id, |_| 0, pending.values().map(|w| &*w.op)))
    }

    /// Loads a snapshot (its checksum is checked: `Error::Damaged` when it does
    /// not match) or an update that holds the whole state. No undo history.
    ///
    /// `peer` should be a new one ([`PeerId::random`](crate::PeerId::random)) each
    /// time a document is opened. One the document has operations of goes on from
    /// that peer's next counter, which is right only when the snapshot holds
    /// everything this peer ever sent: a process that stopped between sending and
    /// storing, and goes on from what it had stored, makes other operations with
    /// ids it has used, and the document forks (see [`PeerId`]).
    pub fn from_snapshot(peer: PeerId, options: DocOptions, bytes: &[u8]) -> Result<Doc, Error> {
        let dec = decode(bytes, &options.limits)?;
        if dec.snapshot && !dec.checksum_ok {
            return Err(Error::Damaged);
        }
        let mut d = Doc::new(peer, dec.doc, options);
        let record = d.recording;
        d.recording = false;
        // An update is compared as `import` compares it, its waiting operations too (only a
        // snapshot's came from several inputs).
        let r = d.import_ops(dec.ops, ImportPolicy::KeepPending, !dec.snapshot);
        d.recording = record;
        d.current = None;
        d.changes.clear();
        r?;
        d.deps.compact();
        d.settle_registers();
        Ok(d)
    }

    /// Imports an update or a snapshot of this document, in any order, again,
    /// or partly known. Refused whole on any error (nothing changes).
    pub fn import(&mut self, bytes: &[u8]) -> Result<Imported, Error> {
        self.import_with(bytes, ImportPolicy::KeepPending)
    }

    /// [`import`](Doc::import) with a policy.
    pub fn import_with(&mut self, bytes: &[u8], policy: ImportPolicy) -> Result<Imported, Error> {
        let dec = self.decode_update(bytes)?;
        self.begin_changes(Origin::Remote);
        let r = self.import_ops(dec.ops, policy, !dec.snapshot);
        self.end_changes();
        r
    }

    /// Reads an update of this document, within the limits.
    fn decode_update(&self, bytes: &[u8]) -> Result<Decoded, Error> {
        if bytes.len() > self.opts.limits.max_input_bytes {
            return Err(Error::Limit(LimitKind::InputBytes));
        }
        let dec = decode(bytes, &self.opts.limits)?;
        if dec.doc != self.id {
            return Err(Error::WrongDocument {
                expected: self.id,
                found: dec.doc,
            });
        }
        let ahead = self.opts.limits.max_lamport_ahead;
        if ahead != u64::MAX {
            let all: u64 = dec.ops.iter().map(|op| op.len()).sum();
            let most = self.max_lamport.saturating_add(all).saturating_add(ahead);
            if dec.ops.iter().any(|op| op.lamport + op.len() - 1 > most) {
                return Err(Error::Limit(LimitKind::Lamport));
            }
        }
        Ok(dec)
    }

    /// The largest Lamport time of the operations this replica holds.
    pub fn lamport(&self) -> u64 {
        self.max_lamport
    }

    /// Imports several updates at once: all decoded first (any error refuses
    /// the whole batch, nothing changes), then integrated together.
    pub fn import_batch(&mut self, updates: &[&[u8]]) -> Result<Imported, Error> {
        let mut ops = Vec::new();
        let mut updates_only = true;
        for u in updates {
            let dec = self.decode_update(u)?;
            updates_only &= !dec.snapshot;
            ops.extend(dec.ops);
        }
        self.begin_changes(Origin::Remote);
        let r = self.import_ops(ops, ImportPolicy::KeepPending, updates_only);
        self.end_changes();
        r
    }

    /// What waits.
    pub fn pending(&self) -> PendingInfo {
        let mut waiting_for: Vec<Id> = Vec::new();
        for w in self.pending.ops.values() {
            if let Some(id) = self.first_missing_of(&w.op) {
                waiting_for.push(id);
            }
        }
        waiting_for.sort();
        waiting_for.dedup();
        PendingInfo {
            ops: self.pending.len(),
            bytes: self.pending.bytes,
            waiting_for,
        }
    }

    /// Refuses an operation that is not the one of its id this replica has
    /// integrated: two writers with one peer id, or one that went on from a state
    /// older than what it had sent. (What only waits is not asked: anybody can make
    /// up what waits, and it must not stand in the way of the operation itself.)
    /// Takes time by what it compares.
    fn check_known(&self, op: &Op) -> Result<(), Error> {
        let conflict = || Err(Error::Conflict(op.id));
        let (peer, counter) = (op.id.peer, op.id.counter);
        let Some(p) = self.known_peer(peer) else {
            return Ok(());
        };
        let end = op.end().min(self.vv[p as usize]);
        if counter >= end {
            return Ok(());
        }
        let Body::Text {
            len: _,
            left,
            right,
            rv,
            ins,
            text,
        } = &op.body
        else {
            return match self.log.find(p, counter).map(|r| self.log.get(r)) {
                Some(old) if old == op => Ok(()),
                _ => conflict(),
            };
        };
        // From counter `c` on.
        let (seen, marks, copies) = (&ins.seen, &ins.marks, &ins.copies);
        let (mut c, mut rest) = (counter, &text[..]);
        for r in self.log.range(p, counter, end) {
            let old = self.log.get(r);
            let Body::Text {
                len: _,
                left: l0,
                right: r0,
                rv: rv0,
                ins: i0,
                text: t0,
            } = &old.body
            else {
                return conflict();
            };
            let (s0, m0, c0) = (&i0.seen, &i0.marks, &i0.copies);
            let before = Some(Id::new(peer, c.saturating_sub(1)));
            let was = if c == old.id.counter { *l0 } else { before };
            let is = if c == counter { *left } else { before };
            // What both say the elements both have copy.
            let both = old.end().min(op.end());
            let same = was == is
                && (r0, rv0) == (right, rv)
                && (Arc::ptr_eq(s0, seen) || s0 == seen)
                && m0 == marks
                && copies_within(c0, c - old.id.counter, both - old.id.counter)
                    == copies_within(copies, c - counter, both - counter);
            let tail = &t0[self.byte_in(p, old, t0, c - old.id.counter)..];
            // (One of the two ends with what both hold.)
            if op.end() >= old.end() {
                let Some(r) = rest.strip_prefix(tail).filter(|_| same) else {
                    return conflict();
                };
                rest = r;
            } else if !same || !tail.starts_with(rest) {
                return conflict();
            }
            c = old.end();
        }
        Ok(())
    }

    /// Where the `k`-th character of a text of peer `p` starts in it.
    fn byte_in(&self, p: u32, op: &Op, text: &str, k: u64) -> usize {
        if text.len() as u64 == op.len() {
            return k as usize;
        }
        let c = op.id.counter + k;
        match self.locate(p, c) {
            Some(at) => {
                let piece = *self.piece(at);
                let within = self.split_sizes(&piece, (c - piece.counter) as u32).0;
                (piece.byte_start + within) as usize
            }
            // (Without effect: it has no pieces.)
            None => text
                .char_indices()
                .nth(k as usize)
                .map_or(text.len(), |x| x.0),
        }
    }

    /// `waiting_too`: the operations of the input that wait are compared with the others
    /// as well (an update, or updates; not a snapshot, whose waiting operations came from
    /// several inputs and were never compared).
    fn import_ops(
        &mut self,
        ops: Vec<Op>,
        policy: ImportPolicy,
        waiting_too: bool,
    ) -> Result<Imported, Error> {
        let mut out = Imported::default();
        for op in &ops {
            self.check_known(op)?;
        }
        // What is known already is dropped.
        let mut new: Vec<Op> = Vec::with_capacity(ops.len());
        for op in ops {
            if op.end() <= self.vv_of(op.id.peer) {
                out.duplicates += 1;
            } else {
                new.push(op);
            }
        }
        if new.is_empty() {
            return Ok(out);
        }
        // The common case: everything is ready, in order (but an operation that waited, woken
        // by one of them, may take counters of a later one: `run_ready` compares that one).
        if self.all_ready_in_order(&new) {
            check_input(new.iter())?;
            let mut left = Left::default();
            out.integrated = self.run_ready(new, &mut left);
            if !left.dropped.is_empty() {
                out.pending = self.after_drops(left, policy);
            }
            self.settle();
            return Ok(out);
        }
        let plan = self.plan(&new, policy)?;
        // The operations of one update are compared with each other whether they wait or
        // not: an update that holds two that differ is refused whole, whatever came before
        // it (what waits is still not compared with what was integrated before: anybody
        // can make up what waits, and it must not stand in the way of the operation
        // itself; one that differs from it when it wakes is dropped, `wake`).
        check_input(
            new.iter().filter(|op| {
                waiting_too || !plan.uncompared.contains(&(op.id.peer, op.id.counter))
            }),
        )?;
        out.pending = plan.waiting.len();
        if policy == ImportPolicy::RejectIfPending
            && let Some(missing) = plan.missing
        {
            return Err(Error::WouldWait { missing });
        }
        let mut left = Left::default();
        out.integrated = self.run(new, &mut left);
        if !left.dropped.is_empty() {
            out.pending = self.after_drops(left, policy);
        }
        self.settle();
        Ok(out)
    }

    /// After a run that dropped operations (`left.dropped`): what waits for the counters they
    /// would have given (an operation of the input that needs them, or one that waited before
    /// and that this input was to make ready) waits as if they had never come, unless the
    /// replica would then hold more waiting operations or bytes than its limits allow, or the
    /// policy leaves nothing of an input waiting: then it is not kept, nor what waits for its
    /// own counters in turn (an update that holds it brings it again, and it waits there within
    /// the limits). What is left is what the plan allowed: every operation the plan made ready
    /// and the run did not is dropped, or waits for counters of one that is dropped or not
    /// kept. Returns how many operations of the input wait.
    fn after_drops(&mut self, left: Left, policy: ImportPolicy) -> usize {
        let limits = &self.opts.limits;
        if policy == ImportPolicy::RejectIfPending
            || self.pending.len() > limits.max_pending_ops
            || self.pending.bytes > limits.max_pending_bytes
        {
            let mut lost = left.dropped;
            while let Some((p, end)) = lost.pop() {
                let have = self.vv_of(p);
                let keys: Vec<Key> = self.pending.waiting_for(p, have, end).collect();
                for k in keys {
                    if let Some(op) = self.pending.remove(&k) {
                        lost.push((op.id.peer, op.end()));
                    }
                }
            }
        }
        let mut waiting = left.waiting;
        waiting.sort_unstable();
        waiting.dedup();
        waiting.retain(|k| self.pending.ops.contains_key(k));
        waiting.len()
    }

    /// Whether every operation of `new` can be integrated as it comes.
    fn all_ready_in_order(&self, new: &[Op]) -> bool {
        let mut vv: HashMap<PeerId, u64> = HashMap::new();
        let get = |vv: &HashMap<PeerId, u64>, p: PeerId| {
            vv.get(&p).copied().unwrap_or_else(|| self.vv_of(p))
        };
        for op in new {
            if missing_of(op, |p| get(&vv, p)).is_some() {
                return false;
            }
            let have = get(&vv, op.id.peer);
            vv.insert(op.id.peer, have.max(op.end()));
        }
        true
    }

    /// What an import of `new` would do, without doing it ([`Plan`]): the operations of it
    /// that would wait, with the first id one of them lacks. `Err` when more would
    /// wait than may. Looks at `new` and at what of the waiting operations it would
    /// make ready, and at nothing else.
    fn plan(&self, new: &[Op], policy: ImportPolicy) -> Result<Plan, Error> {
        let mut vv: HashMap<PeerId, u64> = HashMap::new();
        let get = |vv: &HashMap<PeerId, u64>, p: PeerId| {
            vv.get(&p).copied().unwrap_or_else(|| self.vv_of(p))
        };
        // The operations of the update by their first ids: the longest of each (of those that
        // wait, the longest of an id is kept, `Pending::add`), and the others of an id apart. One
        // of those may be ready where the longest waits: a forked writer's two operations of one
        // id in a snapshot (an update that holds two that differ is refused). It is integrated,
        // and the longest waits for the rest of its counters.
        let mut cand: BTreeMap<Key, &Op> = BTreeMap::new();
        let mut others: BTreeMap<Key, Vec<&Op>> = BTreeMap::new();
        for op in new {
            match cand.entry((op.id.peer, op.id.counter)) {
                Entry::Vacant(e) => {
                    e.insert(op);
                }
                Entry::Occupied(mut e) => {
                    let other = if e.get().len() < op.len() {
                        std::mem::replace(e.get_mut(), op)
                    } else {
                        op
                    };
                    others.entry(*e.key()).or_default().push(other);
                }
            }
        }
        let mut work: VecDeque<Key> = new.iter().map(|op| (op.id.peer, op.id.counter)).collect();
        // What waits for what within the plan, and which of the waiting operations
        // are done with.
        let mut waits: BTreeMap<Key, Vec<Key>> = BTreeMap::new();
        let mut done: BTreeSet<Key> = BTreeSet::new();
        // (A key with several operations is noted once under an id, or each wake of it would
        // look at it as often as it was noted, and note it as often again.)
        let wait = |waits: &mut BTreeMap<Key, Vec<Key>>, id: Id, k: Key, once: bool| {
            let e = waits.entry((id.peer, id.counter)).or_default();
            if !once || !e.contains(&k) {
                e.push(k);
            }
        };
        // Keys whose longest operation was made ready by another of its id (it waited, and is
        // compared with nothing, as one that waits).
        let mut late: BTreeSet<Key> = BTreeSet::new();
        while let Some(k) = work.pop_front() {
            if let Some(&op) = cand.get(&k) {
                let several = others.contains_key(&k);
                match missing_of(op, |p| get(&vv, p)) {
                    Some(id) => {
                        wait(&mut waits, id, k, several);
                        // Another of its id may be ready: it is integrated, and what it gives
                        // wakes the longest if that is what it waits for.
                        let Some(list) = others.get_mut(&k) else {
                            continue;
                        };
                        let mut i = 0;
                        while i < list.len() {
                            match missing_of(list[i], |p| get(&vv, p)) {
                                Some(id) => {
                                    wait(&mut waits, id, k, true);
                                    i += 1;
                                }
                                None => {
                                    let o = list.swap_remove(i);
                                    let to = self.give(o, &mut vv, &mut waits, &mut work);
                                    late.insert(k);
                                    if self.pending.ops.get(&k).is_some_and(|w| w.op.end() <= to) {
                                        done.insert(k);
                                    }
                                }
                            }
                        }
                    }
                    None => {
                        let to = self.give(op, &mut vv, &mut waits, &mut work);
                        cand.remove(&k);
                        others.remove(&k);
                        match self.pending.ops.get(&k) {
                            Some(w) if w.op.end() <= to => {
                                done.insert(k);
                            }
                            // One that waited with the same first id and goes further than the
                            // operation of the update is not forgotten (`forget_known`): it goes
                            // on waiting, or is made ready, as any other that waits.
                            Some(_) => work.push_back(k),
                            None => {}
                        }
                    }
                }
            } else if let Some(w) = self.pending.ops.get(&k)
                && !done.contains(&k)
            {
                match missing_of(&w.op, |p| get(&vv, p)) {
                    Some(id) => wait(&mut waits, id, k, false),
                    None => {
                        self.give(&w.op, &mut vv, &mut waits, &mut work);
                        done.insert(k);
                    }
                }
            }
        }
        // What waits then: what waited and is not done with, and what of the update waits under
        // a key that nothing waited under, or one whose operation is done with.
        let waits_again = |k: &Key| self.pending.ops.contains_key(k) && !done.contains(k);
        let more = cand.keys().filter(|k| !waits_again(k)).count();
        // What each key holds then: of an operation that waits already and one of the update
        // with its first id, the longer one (`Pending::add`; the one that waited, of two as long).
        let bytes: usize = cand
            .iter()
            .map(|(k, op)| match self.pending.ops.get(k) {
                Some(w) if waits_again(k) && w.op.len() >= op.len() => w.op.weight(),
                _ => op.weight(),
            })
            .sum();
        if policy == ImportPolicy::KeepPending && !cand.is_empty() {
            let limits = &self.opts.limits;
            if self.pending.len() - done.len() + more > limits.max_pending_ops {
                return Err(Error::Limit(LimitKind::PendingOps));
            }
            let freed: usize = done.iter().map(|k| self.pending.weight(k)).sum();
            let again: usize = cand
                .keys()
                .filter(|k| !done.contains(k))
                .map(|k| self.pending.weight(k))
                .sum();
            let after = self.pending.bytes.saturating_sub(freed + again) + bytes;
            if after > limits.max_pending_bytes {
                return Err(Error::Limit(LimitKind::PendingBytes));
            }
        }
        let missing = cand.values().find_map(|op| missing_of(op, |p| get(&vv, p)));
        let waiting: BTreeSet<Key> = cand.into_keys().collect();
        late.extend(waiting.iter().copied());
        Ok(Plan {
            waiting,
            uncompared: late,
            missing,
        })
    }

    /// In a plan: `op` is integrated, which gives the counters of its peer up to its end; what
    /// waited for one of them is looked at again. Returns what is integrated of its peer then.
    fn give(
        &self,
        op: &Op,
        vv: &mut HashMap<PeerId, u64>,
        waits: &mut BTreeMap<Key, Vec<Key>>,
        work: &mut VecDeque<Key>,
    ) -> u64 {
        let p = op.id.peer;
        let from = vv.get(&p).copied().unwrap_or_else(|| self.vv_of(p));
        let to = from.max(op.end());
        vv.insert(p, to);
        let keys: Vec<Key> = waits.range((p, 0)..(p, to)).map(|(k, _)| *k).collect();
        for wk in keys {
            work.extend(waits.remove(&wk).unwrap_or_default());
        }
        work.extend(self.pending.waiting_for(p, from, to));
        to
    }

    fn integrate_ready(&mut self, op: Op) {
        let have = self.vv_of(op.id.peer);
        self.integrate_ready_over(op, have);
    }

    /// [`Doc::integrate_ready`], `have` being what this replica has of the operation's peer.
    fn integrate_ready_over(&mut self, op: Op, have: u64) {
        if op.end() <= have {
            return;
        }
        let op = if op.id.counter < have {
            op.sliced(have - op.id.counter)
        } else {
            op
        };
        self.integrate(op, false);
    }

    /// Integrates what waited for an id of `peer` and is ready now, and what that
    /// makes ready. Returns how many.
    fn wake(&mut self, peer: PeerId, left: &mut Left) -> usize {
        if self.pending.len() == 0 {
            return 0;
        }
        let mut n = 0;
        let mut peers: VecDeque<PeerId> = VecDeque::from([peer]);
        while let Some(p) = peers.pop_front() {
            self.pending.forget_known(p, self.vv_of(p));
            for k in self.pending.wake(p, self.vv_of(p)) {
                let Some(w) = self.pending.ops.get(&k) else {
                    continue;
                };
                let op = w.op.clone();
                match self.first_missing_of(&op) {
                    Some(id) => self.pending.wait(k, id),
                    None => {
                        drop(op);
                        if let Some(op) = self.pending.remove(&k) {
                            // One that differs from the operation of its id this replica
                            // integrated meanwhile is dropped whole: taking its other
                            // part would make a text of two writers.
                            if self.check_known(&op).is_err() {
                                left.dropped.push((op.id.peer, op.end()));
                                continue;
                            }
                            peers.push_back(op.id.peer);
                            self.integrate_ready(op);
                            n += 1;
                        }
                    }
                }
            }
        }
        n
    }

    /// What waited for elements this replica has just made (an operation of
    /// another replica that names what this one had not made yet, when this
    /// replica goes on from a state older than what it had sent, or somebody made
    /// it up): integrated as an import is.
    pub(crate) fn wake_own(&mut self) {
        if self.pending.len() == 0 {
            return;
        }
        self.begin_changes(Origin::Remote);
        // (What waits for one it drops waited before, and is counted: nothing more waits.)
        if self.wake(self.peer, &mut Left::default()) > 0 {
            self.settle();
        }
        self.end_changes();
    }

    /// Integrates what is ready of `new` and of what waited, to a fixpoint,
    /// and keeps the rest waiting (noted in `left`, with what is dropped). Returns how many
    /// were integrated.
    fn run(&mut self, new: Vec<Op>, left: &mut Left) -> usize {
        let mut integrated = 0;
        for op in new {
            match self.first_missing_of(&op) {
                Some(id) => {
                    left.waiting.push((op.id.peer, op.id.counter));
                    self.pending.add(op, id);
                }
                None => {
                    // An operation of its own id may have been integrated since the input was
                    // checked: one of this input that it waited for in the plan (a snapshot's
                    // waiting operations are compared with nothing), or one that waited before
                    // and was woken by this input (what waits is not compared with the input).
                    // It is compared as `wake` compares, and dropped whole when it differs:
                    // integrated, it would take counters another operation has.
                    if op.id.counter < self.vv_of(op.id.peer) && self.check_known(&op).is_err() {
                        left.dropped.push((op.id.peer, op.end()));
                        continue;
                    }
                    let p = op.id.peer;
                    self.integrate_ready(op);
                    integrated += 1 + self.wake(p, left);
                }
            }
        }
        integrated
    }

    /// [`Doc::run`] for an input every operation of which was found ready in order
    /// (`all_ready_in_order`): each is integrated as it comes, without a second look at what it
    /// names. That holds while none is dropped, since what is integrated meanwhile (an operation
    /// of the input, which takes the version of its peer to its end, or one it woke) only makes
    /// more ready. One is dropped as `run` drops it, and leaves its counters past what was
    /// integrated of its id missing, which a later one may need: the rest go through `run`.
    fn run_ready(&mut self, new: Vec<Op>, left: &mut Left) -> usize {
        let mut integrated = 0;
        let mut ops = new.into_iter();
        while let Some(op) = ops.next() {
            let p = op.id.peer;
            let have = self.vv_of(p);
            if op.id.counter < have && self.check_known(&op).is_err() {
                left.dropped.push((p, op.end()));
                return integrated + self.run(ops.collect(), left);
            }
            self.integrate_ready_over(op, have);
            integrated += 1 + self.wake(p, left);
        }
        integrated
    }
}

/// What an import would do ([`Doc::plan`]).
struct Plan {
    /// The keys of the operations of the input that would wait.
    waiting: BTreeSet<Key>,
    /// Those, and the keys whose longest operation another of its id makes ready (a snapshot's
    /// operations that wait are compared with nothing).
    uncompared: BTreeSet<Key>,
    /// The first id one of them lacks.
    missing: Option<Id>,
}

/// What a run of an import leaves to be settled ([`Doc::after_drops`]): the operations it
/// dropped, each by its peer and the counter after its last (those it would have given past
/// what is integrated of its peer are missing), and the keys of the input's operations it
/// left waiting.
#[derive(Default)]
struct Left {
    dropped: Vec<(PeerId, u64)>,
    waiting: Vec<Key>,
}

/// Refuses an input (an update, or the updates of one batch) that integrates two operations
/// of one peer which differ where their counters meet: two writers with one peer id, or one
/// that went on from an older state, met in one input (`ops`: those of the input that are
/// integrated by it). What both say of an element they share must be the same, by the rule
/// an integrated one is compared with (`check_known`): a text may be cut, and its parts may
/// come in any order and more than once. Sorted by peer and counter, each operation is
/// compared with the one before it that reaches furthest, which is walked once: the time is
/// the sort's and the input's length.
fn check_input<'a>(ops: impl Iterator<Item = &'a Op>) -> Result<(), Error> {
    let mut ops: Vec<&Op> = ops.collect();
    if ops.len() < 2 {
        return Ok(());
    }
    ops.sort_by_key(|op| (op.id.peer, op.id.counter, std::cmp::Reverse(op.len())));
    // The operation that reaches furthest, and how far into its text the last one compared
    // with it began (elements, bytes).
    let mut reach: Option<(&Op, u64, usize)> = None;
    for op in ops {
        if let Some((y, k, b)) = &mut reach
            && y.id.peer == op.id.peer
            && y.end() > op.id.counter
        {
            if !agree(y, op, k, b) {
                return Err(Error::Conflict(op.id));
            }
            if op.end() <= y.end() {
                continue;
            }
        }
        reach = Some((op, 0, 0));
    }
    Ok(())
}

/// Whether `x`, which begins inside `y` (of the same peer, at or after where the last
/// one compared with `y` began: element `k` of its text, at byte `b`), says what `y` says
/// of the elements both take.
fn agree(y: &Op, x: &Op, k: &mut u64, b: &mut usize) -> bool {
    let (
        Body::Text {
            len: _,
            left: l0,
            right: r0,
            rv: rv0,
            ins: i0,
            text: t0,
        },
        Body::Text {
            len: _,
            left,
            right,
            rv,
            ins,
            text,
        },
    ) = (&y.body, &x.body)
    else {
        return y == x;
    };
    let (s0, m0, c0) = (&i0.seen, &i0.marks, &i0.copies);
    let (seen, marks, copies) = (&ins.seen, &ins.marks, &ins.copies);
    let skip = x.id.counter - y.id.counter;
    let was = if skip == 0 {
        *l0
    } else {
        Some(Id::new(y.id.peer, x.id.counter - 1))
    };
    let both = (y.end().min(x.end()) - x.id.counter) as usize;
    if was != *left
        || (r0, rv0) != (right, rv)
        || !(Arc::ptr_eq(s0, seen) || s0 == seen)
        || m0 != marks
        || copies_within(c0, skip, skip + both as u64) != copies_within(copies, 0, both as u64)
    {
        return false;
    }
    // Where x begins in y's text, from where the last one began.
    let mut chars = t0[*b..].char_indices();
    while *k < skip {
        let Some((_, c)) = chars.next() else {
            return false;
        };
        *b += c.len_utf8();
        *k += 1;
    }
    t0[*b..].chars().take(both).eq(text.chars().take(both))
}
