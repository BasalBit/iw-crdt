//! The op log: every integrated operation in the order this replica
//! integrated it (a causal order), in chunks of 512 that are sealed behind an
//! `Arc` when full. A snapshot or an export is made from the log, and the two
//! jobs take only `Arc`s of the chunks under the caller's lock: the bytes are
//! made when the job runs, on any thread.

use std::sync::Arc;

use crate::codec::Encoder;
use crate::id::{DocId, PeerId};
use crate::op::Op;

/// Operations per chunk.
pub(crate) const CHUNK: usize = 512;

#[derive(Clone)]
pub(crate) struct OpLog {
    sealed: Vec<Arc<Vec<Op>>>,
    open: Arc<Vec<Op>>,
    /// Per peer index: (first counter, log index) of each of its operations,
    /// in counter order.
    by_peer: Vec<Vec<(u64, u32)>>,
    /// Operations that insert an embed that is no head (`Doc::plain_embeds`).
    plain_embeds: u64,
}

/// Whether operation `op` inserts an embed that is no head of a section.
fn is_plain_embed(op: &Op) -> bool {
    matches!(&op.body, crate::op::Body::Embed { parts, .. } if parts.head.is_none())
}

impl OpLog {
    pub fn new() -> OpLog {
        OpLog {
            sealed: Vec::new(),
            open: Arc::new(Vec::with_capacity(CHUNK)),
            by_peer: Vec::new(),
            plain_embeds: 0,
        }
    }

    /// How many operations of the log insert an embed that is no head.
    pub fn plain_embeds(&self) -> u64 {
        self.plain_embeds
    }

    pub fn len(&self) -> u32 {
        (self.sealed.len() * CHUNK + self.open.len()) as u32
    }

    pub fn get(&self, i: u32) -> &Op {
        let i = i as usize;
        let c = i / CHUNK;
        if c < self.sealed.len() {
            &self.sealed[c][i % CHUNK]
        } else {
            &self.open[i % CHUNK]
        }
    }

    /// An operation, to be changed (a run of typing that goes on, or is cut
    /// back). Copies its chunk once if a job holds it.
    pub fn get_mut(&mut self, i: u32) -> &mut Op {
        let i = i as usize;
        let c = i / CHUNK;
        if c < self.sealed.len() {
            &mut Arc::make_mut(&mut self.sealed[c])[i % CHUNK]
        } else {
            &mut Arc::make_mut(&mut self.open)[i % CHUNK]
        }
    }

    /// The log index of the last operation of `peer`.
    pub fn last_of(&self, peer: u32) -> Option<u32> {
        self.by_peer.get(peer as usize)?.last().map(|(_, i)| *i)
    }

    /// Takes the last operation, one of `peer`'s, out again (a transaction
    /// taken back before anything could be exported).
    pub fn pop(&mut self, peer: u32) -> Option<Op> {
        if self.open.is_empty() {
            self.open = self.sealed.pop()?;
        }
        let op = Arc::make_mut(&mut self.open).pop()?;
        if let Some(l) = self.by_peer.get_mut(peer as usize) {
            l.pop();
        }
        if is_plain_embed(&op) {
            self.plain_embeds -= 1;
        }
        Some(op)
    }

    pub fn push(&mut self, peer: u32, op: Op) -> u32 {
        if self.open.len() >= CHUNK {
            let full = std::mem::replace(&mut self.open, Arc::new(Vec::with_capacity(CHUNK)));
            self.sealed.push(full);
        }
        let i = self.len();
        let p = peer as usize;
        if self.by_peer.len() <= p {
            self.by_peer.resize_with(p + 1, Vec::new);
        }
        let list = &mut self.by_peer[p];
        if list.is_empty() {
            // (Many peers may have one operation each.)
            list.reserve_exact(1);
        }
        list.push((op.id.counter, i));
        if is_plain_embed(&op) {
            self.plain_embeds += 1;
        }
        Arc::make_mut(&mut self.open).push(op);
        i
    }

    /// The log index of the operation of `peer` that holds `counter`.
    pub fn find(&self, peer: u32, counter: u64) -> Option<u32> {
        let list = self.by_peer.get(peer as usize)?;
        let k = list.partition_point(|(c, _)| *c <= counter);
        let (_, i) = *list.get(k.checked_sub(1)?)?;
        let op = self.get(i);
        (counter < op.end()).then_some(i)
    }

    /// The log indices of the operations of `peer` that hold any counter of
    /// `from .. to`, in counter order.
    pub fn range(&self, peer: u32, from: u64, to: u64) -> Vec<u32> {
        let Some(list) = self.by_peer.get(peer as usize) else {
            return Vec::new();
        };
        let mut k = list.partition_point(|(c, _)| *c <= from);
        k = k.saturating_sub(1);
        let mut out = Vec::new();
        while k < list.len() && list[k].0 < to {
            let i = list[k].1;
            if self.get(i).end() > from {
                out.push(i);
            }
            k += 1;
        }
        out
    }

    /// What an export to a replica at `have` (each peer's entry, by peer index)
    /// reads: the operations it lacks when they are few, wherever they are in
    /// the log (a run of typing that goes on is one operation at its old place),
    /// else everything from the first of them on.
    pub fn missing(&self, have: impl Fn(u32) -> u64) -> LogView {
        let mut first = self.len();
        let mut count = 0;
        let mut starts: Vec<(usize, usize)> = Vec::new();
        for (p, list) in self.by_peer.iter().enumerate() {
            let h = have(p as u32);
            let mut k = list.partition_point(|(c, _)| *c <= h);
            if let Some(&(_, i)) = k.checked_sub(1).and_then(|k| list.get(k))
                && self.get(i).end() > h
            {
                k -= 1;
            }
            if let Some(&(_, i)) = list.get(k) {
                // (A peer's operations are in the log in the order of their
                // counters.)
                first = first.min(i);
                count += list.len() - k;
                starts.push((p, k));
            }
        }
        if count > FEW {
            return self.view_from(first);
        }
        let mut which: Vec<u32> = Vec::with_capacity(count);
        for (p, k) in starts {
            which.extend(self.by_peer[p][k..].iter().map(|x| x.1));
        }
        which.sort_unstable();
        let mut chunks: Vec<Arc<Vec<Op>>> = Vec::new();
        let mut last = usize::MAX;
        let mut at: Vec<(u32, u32)> = Vec::with_capacity(count);
        for i in which {
            let c = i as usize / CHUNK;
            if c != last {
                last = c;
                chunks.push(self.sealed.get(c).unwrap_or(&self.open).clone());
            }
            at.push((chunks.len() as u32 - 1, i % CHUNK as u32));
        }
        LogView {
            chunks,
            skip: 0,
            only: Some(at),
        }
    }

    /// What a job needs: the chunks from the one holding `from` on.
    pub fn view_from(&self, from: u32) -> LogView {
        let c = from as usize / CHUNK;
        let mut chunks: Vec<Arc<Vec<Op>>> = self.sealed.get(c..).unwrap_or(&[]).to_vec();
        chunks.push(self.open.clone());
        LogView {
            chunks,
            skip: from as usize % CHUNK,
            only: None,
        }
    }
}

/// How many operations an export finds one by one (more: it reads the log from
/// the first of them on, when the job runs).
const FEW: usize = 2048;

/// Chunks of the log a job encodes: every operation from `skip` of the first, or
/// only those at `only` (chunk, place).
pub(crate) struct LogView {
    chunks: Vec<Arc<Vec<Op>>>,
    skip: usize,
    only: Option<Vec<(u32, u32)>>,
}

impl LogView {
    /// Encodes every operation of the view that a replica at `have` lacks (a
    /// text it has in part is cut), with `extra` after them (operations still
    /// waiting, in a snapshot).
    pub fn encode<'a>(
        &'a self,
        snapshot: bool,
        doc: DocId,
        have: impl Fn(PeerId) -> u64,
        extra: impl Iterator<Item = &'a Op>,
    ) -> Vec<u8> {
        let mut enc = Encoder::new();
        let put = |enc: &mut Encoder<'a>, op: &'a Op| {
            let h = have(op.id.peer);
            if op.end() > h {
                enc.op(op, h.saturating_sub(op.id.counter));
            }
        };
        match &self.only {
            Some(at) => {
                for &(c, i) in at {
                    put(&mut enc, &self.chunks[c as usize][i as usize]);
                }
            }
            None => {
                let first = self.chunks.first().and_then(|c| c.get(self.skip..));
                let rest = self.chunks.iter().skip(1).flat_map(|c| c.iter());
                for op in first.unwrap_or(&[]).iter().chain(rest) {
                    put(&mut enc, op);
                }
            }
        }
        for op in extra {
            enc.op(op, 0);
        }
        enc.finish(snapshot, doc)
    }
}
