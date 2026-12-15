//! Operations that arrived before their causes: kept (within the limits),
//! integrated as soon as what they wait for is there (an import brought it, or
//! this replica made it), never exported, never read.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use crate::doc::Doc;
use crate::id::{Id, PeerId};
use crate::op::Op;

/// An operation that waits, by its peer and counter.
pub(crate) type Key = (PeerId, u64);

/// One that waits, and what for: the first id it lacks.
#[derive(Clone, Debug)]
pub(crate) struct Waiting {
    pub op: Arc<Op>,
    weight: usize,
    missing: Option<Id>,
}

/// Operations waiting for their causes, and by the id each waits for, so that an
/// integration wakes only those it may have made ready.
#[derive(Clone, Debug, Default)]
pub(crate) struct Pending {
    /// Behind an `Arc`, so that a snapshot job takes them in one step.
    pub ops: Arc<BTreeMap<Key, Waiting>>,
    /// About the bytes they hold ([`Op::weight`]).
    pub bytes: usize,
    waits: BTreeSet<(Key, Key)>,
}

impl Pending {
    pub fn len(&self) -> usize {
        self.ops.len()
    }

    /// Adds an operation that waits for `missing`; of two that start at the same
    /// counter the longer one is kept.
    pub fn add(&mut self, op: Op, missing: Id) {
        let k = (op.id.peer, op.id.counter);
        if self.ops.get(&k).is_some_and(|w| w.op.len() >= op.len()) {
            return;
        }
        self.remove(&k);
        let weight = op.weight();
        self.bytes += weight;
        self.waits.insert(((missing.peer, missing.counter), k));
        let w = Waiting {
            op: Arc::new(op),
            weight,
            missing: Some(missing),
        };
        Arc::make_mut(&mut self.ops).insert(k, w);
    }

    pub fn remove(&mut self, k: &Key) -> Option<Op> {
        if !self.ops.contains_key(k) {
            return None;
        }
        let w = Arc::make_mut(&mut self.ops).remove(k)?;
        self.bytes = self.bytes.saturating_sub(w.weight);
        if let Some(id) = w.missing {
            self.waits.remove(&((id.peer, id.counter), *k));
        }
        Some(Arc::try_unwrap(w.op).unwrap_or_else(|op| (*op).clone()))
    }

    /// Every key waiting for an id of `peer` below `counter`, which it waits for no
    /// more ([`wait`](Pending::wait) says what it waits for next).
    pub fn wake(&mut self, peer: PeerId, counter: u64) -> Vec<Key> {
        if self.waits.is_empty() {
            return Vec::new();
        }
        let woken: Vec<(Key, Key)> = self
            .waits
            .range(
                ((peer, 0), (PeerId::from_raw(0), 0))..((peer, counter), (PeerId::from_raw(0), 0)),
            )
            .copied()
            .collect();
        let mut out = Vec::with_capacity(woken.len());
        for w in woken {
            self.waits.remove(&w);
            out.push(w.1);
        }
        out
    }

    /// `k`, woken, waits for `missing` now.
    pub fn wait(&mut self, k: Key, missing: Id) {
        if let Some(w) = Arc::make_mut(&mut self.ops).get_mut(&k) {
            w.missing = Some(missing);
            self.waits.insert(((missing.peer, missing.counter), k));
        }
    }

    /// The bytes `k` holds (0: it does not wait).
    pub fn weight(&self, k: &Key) -> usize {
        self.ops.get(k).map_or(0, |w| w.weight)
    }

    /// The keys that wait for an id of `peer` in `from .. to`.
    pub fn waiting_for(&self, peer: PeerId, from: u64, to: u64) -> impl Iterator<Item = Key> + '_ {
        let none = (PeerId::from_raw(0), 0);
        self.waits
            .range(((peer, from), none)..((peer, to.max(from)), none))
            .map(|x| x.1)
    }

    /// Forgets what waits and is wholly below what is integrated of `peer` (the
    /// operation itself came another way).
    pub fn forget_known(&mut self, peer: PeerId, have: u64) {
        let known: Vec<Key> = self
            .ops
            .range((peer, 0)..(peer, have))
            .filter(|(_, w)| w.op.end() <= have)
            .map(|(k, _)| *k)
            .collect();
        for k in known {
            self.remove(&k);
        }
    }

    /// Debug: each pending operation waits for something this replica lacks, and
    /// is found by it.
    pub fn check(&self, doc: &Doc) -> Result<(), String> {
        for (k, w) in self.ops.iter() {
            let Some(id) = doc.first_missing_of(&w.op) else {
                return Err(format!("a pending operation {}@{} is ready", k.1, k.0));
            };
            let found = w
                .missing
                .is_some_and(|m| self.waits.contains(&((m.peer, m.counter), *k)));
            if !found || w.missing.is_some_and(|m| doc.has(m)) {
                return Err(format!(
                    "a pending operation {}@{} lacks {id} and is not found by what it waits for",
                    k.1, k.0
                ));
            }
        }
        if self.waits.len() != self.ops.len() {
            return Err("the index of what waits is wrong".into());
        }
        if self.bytes != self.ops.values().map(|w| w.weight).sum::<usize>() {
            return Err("the size of what waits is wrong".into());
        }
        Ok(())
    }
}

impl Doc {
    /// The first id `op` needs that this replica lacks; `None` when it is
    /// ready.
    pub(crate) fn first_missing_of(&self, op: &Op) -> Option<Id> {
        missing_of(op, |p| self.vv_of(p))
    }
}

/// The first id `op` needs that a replica with the version `have` lacks; `None`
/// when it is ready (or known).
pub(crate) fn missing_of(op: &Op, have: impl Fn(PeerId) -> u64) -> Option<Id> {
    let own = have(op.id.peer);
    if op.id.counter > own {
        return Some(Id::new(op.id.peer, op.id.counter - 1));
    }
    if op.end() <= own {
        return None;
    }
    let mut missing = None;
    op.for_each_dependency(|id| {
        if id.counter < have(id.peer) {
            true
        } else {
            missing = Some(id);
            false
        }
    });
    missing
}
