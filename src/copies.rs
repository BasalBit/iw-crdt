//! Copies (DESIGN.md, "Copies"): an insertion may say which elements it copies (an editor's
//! move of a paragraph is a deletion and an insertion of copies). Every element has a root,
//! itself or for a copy its source's root; a copy is visible only while its root's insertion
//! is on, so an undo of the typing reaches what a move made of it, and its redo brings it back
//! there. The root of an element is a function of the operations (a source is integrated
//! before its copy, and the relation is acyclic), and the state of a copy a function of the
//! undo counts.

use std::collections::HashMap;

use crate::doc::Doc;
use crate::error::Error;
use crate::id::{Id, IdRange};
use crate::op::{Body, Copies, CopyRun, Pairs, copies_within, no_copies, vv_get};

/// A run of elements of another place: its length, and the peer index and the counter of its
/// first element (in `Doc::copied` the roots, in `Doc::copies` the copies).
pub(crate) type Run = (u64, u32, u64);

impl Doc {
    /// The copies of a local insertion of `n` elements that copy those of `of`, in order:
    /// each must be an element of this document.
    pub(crate) fn copy_runs(&self, n: u64, of: &[IdRange]) -> Result<Copies, Error> {
        let named: u64 = of.iter().map(|r| r.len).sum();
        if named != n {
            return Err(Error::CopiesDiffer { inserted: n, named });
        }
        let mut runs: Vec<CopyRun> = Vec::with_capacity(of.len());
        let mut at = 0;
        for r in of.iter().filter(|r| r.len > 0) {
            let q = self
                .known_peer(r.start.peer)
                .ok_or(Error::UnknownElement(r.start))?;
            let parts = self.element_parts(q, r.start.counter, r.end());
            if parts != [(r.start.counter, r.end())] {
                let c = match parts.first() {
                    Some(&(a, _)) if a == r.start.counter => parts[0].1,
                    _ => r.start.counter,
                };
                return Err(Error::UnknownElement(Id::new(r.start.peer, c)));
            }
            match runs.last_mut() {
                Some(l) if l.of.peer == r.start.peer && l.of.counter + l.len == r.start.counter => {
                    l.len += r.len
                }
                _ => runs.push(CopyRun {
                    at,
                    len: r.len,
                    of: r.start,
                }),
            }
            at += r.len;
        }
        if runs.is_empty() {
            return Ok(no_copies());
        }
        Ok(runs.into())
    }

    /// The roots of the elements `s .. e` of peer `q`, as runs `(start, end, root peer
    /// index, root counter of start)`, in order (what is no copy is its own root).
    pub(crate) fn roots_of(&self, q: u32, s: u64, e: u64) -> Vec<(u64, u64, u32, u64)> {
        let mut runs: Vec<(u64, u64, u32, u64)> = Vec::new();
        if !self.copied.is_empty() {
            // Disjoint and sorted by start: the last one that starts before `e`, back to the
            // first that ends after `s`.
            for (&(_, cs), &(n, rq, rc)) in self.copied.range((q, 0)..(q, e)).rev() {
                if cs + n <= s {
                    break;
                }
                runs.push((cs, cs + n, rq, rc));
            }
            runs.reverse();
        }
        let mut out = Vec::with_capacity(2 * runs.len() + 1);
        let mut c = s;
        for (cs, ce, rq, rc) in runs {
            let (a, b) = (cs.max(s), ce.min(e));
            if a > c {
                out.push((c, a, q, c));
            }
            out.push((a, b, rq, rc + (a - cs)));
            c = b;
        }
        if c < e {
            out.push((c, e, q, c));
        }
        out
    }

    /// The copies made of the roots `a .. b` of peer `rq`: `(peer index, start, end)`.
    pub(crate) fn copies_of_roots(&self, rq: u32, a: u64, b: u64) -> Vec<(u32, u64, u64)> {
        let mut out = Vec::new();
        if self.copies.is_empty() {
            return out;
        }
        let reach = self.copy_reach.get(&rq).copied().unwrap_or(0);
        for (&(_, rc), list) in self.copies.range((rq, a.saturating_sub(reach))..(rq, b)) {
            for &(n, q, ca) in list {
                let (lo, hi) = (rc.max(a), (rc + n).min(b));
                if lo < hi {
                    out.push((q, ca + (lo - rc), ca + (hi - rc)));
                }
            }
        }
        out
    }

    /// The parts of the roots `a .. b` of peer `rq` that copies were made of, sorted and
    /// merged.
    pub(crate) fn roots_with_copies(&self, rq: u32, a: u64, b: u64) -> Vec<(u64, u64)> {
        let mut parts: Vec<(u64, u64)> = Vec::new();
        if self.copies.is_empty() {
            return parts;
        }
        let reach = self.copy_reach.get(&rq).copied().unwrap_or(0);
        for (&(_, rc), list) in self.copies.range((rq, a.saturating_sub(reach))..(rq, b)) {
            for &(n, _, _) in list {
                let (lo, hi) = (rc.max(a), (rc + n).min(b));
                if lo < hi {
                    parts.push((lo, hi));
                }
            }
        }
        parts.sort_unstable();
        let mut out: Vec<(u64, u64)> = Vec::with_capacity(parts.len());
        for (lo, hi) in parts {
            match out.last_mut() {
                Some(l) if l.1 >= lo => l.1 = l.1.max(hi),
                _ => out.push((lo, hi)),
            }
        }
        out
    }

    /// The parts of `a .. b` of peer `q` that are elements (an insertion's, not without
    /// effect), merged.
    fn element_parts(&self, q: u32, a: u64, b: u64) -> Vec<(u64, u64)> {
        let mut out: Vec<(u64, u64)> = Vec::new();
        for at in self.pieces_overlapping(q, a, b) {
            let p = self.piece(at);
            let (s, e) = (p.counter.max(a), p.end().min(b));
            if s >= e {
                continue;
            }
            match out.last_mut() {
                Some(l) if l.1 == s => l.1 = e,
                _ => out.push((s, e)),
            }
        }
        out
    }

    /// Notes what the elements `from ..` of the insertion at log index `rec` (placed now)
    /// copy, and turns off those whose root's insertion is off.
    pub(crate) fn note_copies(&mut self, rec: u32, from: u64) {
        let op = self.log.get(rec);
        let (Body::Text { copies, .. } | Body::Embed { copies, .. }) = &op.body else {
            return;
        };
        if copies.is_empty() {
            return;
        }
        let runs = copies_within(copies, from - op.id.counter, op.len);
        let Some(q) = self.known_peer(op.id.peer) else {
            return;
        };
        for run in runs {
            let Some(sq) = self.known_peer(run.of.peer) else {
                continue;
            };
            let (s0, s1) = (run.of.counter, run.of.counter + run.len);
            for (a, b) in self.element_parts(sq, s0, s1) {
                for (ra, rb, rq, rc) in self.roots_of(sq, a, b) {
                    let ca = from + run.at + (ra - s0);
                    self.add_copy(q, ca, rb - ra, rq, rc);
                }
                self.add_made(q, from + run.at + (a - s0), b - a, sq, a);
            }
        }
    }

    /// Elements `ca .. ca + n` of peer `q` are copies of the elements `sa .. sa + n` of `sq`
    /// (their sources, integrated before them): they read their sources' own marks and the
    /// mark operations their sources read that their writer had (DESIGN.md, "Copies"), now and
    /// when one of those comes to cover a source later (it arrived after the copy: `made_of`).
    fn add_made(&mut self, q: u32, ca: u64, n: u64, sq: u32, sa: u64) {
        self.made_of.entry((sq, sa)).or_default().push((n, q, ca));
        let r = self.made_reach.entry(sq).or_insert(0);
        *r = (*r).max(n);
        let mut parts: Vec<(u64, u64, u32, u32)> = Vec::new();
        for at in self.pieces_overlapping(sq, sa, sa + n) {
            let p = *self.piece(at);
            let (x, y) = (p.counter.max(sa), p.end().min(sa + n));
            if x < y {
                parts.push((x, y, p.explicit, self.vset_of(&p)));
            }
        }
        for (x, y, explicit, vset) in parts {
            // What its source reads that its writer had seen (the same for the whole run: an
            // insertion's own peer's marks are all before it).
            let past: Vec<u32> = self
                .sets
                .list(vset)
                .into_iter()
                .filter(|&slot| self.mark_in_past(self.mark_at(slot), q, ca))
                .collect();
            let inherited = self.sets.of(&past);
            for st in self.pieces_in(q, ca + (x - sa), ca + (y - sa)) {
                let Some(at) = self.locate(q, st) else {
                    continue;
                };
                let overlay = self.piece(at).overlay;
                let reads = self.union_of(overlay, inherited);
                self.piece_mut(at).explicit = explicit;
                self.set_vset(at, reads);
            }
        }
    }

    /// The set of the slots of `a` and of `b`.
    pub(crate) fn union_of(&mut self, a: u32, b: u32) -> u32 {
        if a == b || b == 0 {
            return a;
        }
        if a == 0 {
            return b;
        }
        let mut all = self.sets.list(a);
        all.extend(self.sets.list(b));
        all.sort_unstable();
        all.dedup();
        self.sets.of(&all)
    }

    /// The copies made directly of the elements `a .. b` of peer `q`: `(peer index, start,
    /// end)`.
    pub(crate) fn made_of_range(&self, q: u32, a: u64, b: u64) -> Vec<(u32, u64, u64)> {
        let mut out = Vec::new();
        if self.made_of.is_empty() {
            return out;
        }
        let reach = self.made_reach.get(&q).copied().unwrap_or(0);
        for (&(_, sc), list) in self.made_of.range((q, a.saturating_sub(reach))..(q, b)) {
            for &(n, cq, ca) in list {
                let (lo, hi) = (sc.max(a), (sc + n).min(b));
                if lo < hi {
                    out.push((cq, ca + (lo - sc), ca + (hi - sc)));
                }
            }
        }
        out
    }

    /// Whether mark operation `m` is in the past of element `c` of peer `cq`: its insertion's
    /// writer had it (a copy reads of what its source reads only those: what its mover saw on
    /// the text, DESIGN.md, "Copies").
    pub(crate) fn mark_in_past(&self, m: u32, cq: u32, c: u64) -> bool {
        let mo = &self.marks[m as usize];
        if self.peers[cq as usize] == mo.stamp.peer {
            return mo.stamp.counter < c;
        }
        let Some(rec) = self.log.find(cq, c) else {
            return false;
        };
        match &self.log.get(rec).body {
            Body::Text { seen, .. } | Body::Embed { seen, .. } => {
                vv_get(seen, mo.stamp.peer) > mo.stamp.counter
            }
            _ => false,
        }
    }

    /// The copies made directly of the elements `a .. b` of peer `q` that read mark operation
    /// `m` when those do: the copies whose writers had `m` (DESIGN.md, "Copies").
    /// `(peer index, start, end)`.
    pub(crate) fn copies_reading(&self, m: u32, q: u32, a: u64, b: u64) -> Vec<(u32, u64, u64)> {
        let mut out = self.made_of_range(q, a, b);
        if out.is_empty() {
            return out;
        }
        let mo = self.marks[m as usize];
        out.retain_mut(|(cq, ca, cb)| {
            if self.peers[*cq as usize] == mo.stamp.peer {
                // (Of its own peer: what came after it.)
                *ca = (*ca).max(mo.stamp.counter + 1);
                return ca < cb;
            }
            self.mark_in_past(m, *cq, *ca)
        });
        out
    }

    /// The elements whose values mark operation `m` is read for: those it covers
    /// ([`Doc::covered_now`]) and the copies that read it ([`Doc::copies_reading`]), the
    /// copies of those, and so on.
    pub(crate) fn read_by(&self, m: u32) -> Vec<(u32, u64, u64)> {
        let mut out = self.covered_now(m);
        if self.made_of.is_empty() {
            return out;
        }
        let mut i = 0;
        while i < out.len() {
            let (q, a, b) = out[i];
            out.extend(self.copies_reading(m, q, a, b));
            i += 1;
        }
        out
    }

    /// Elements `ca .. ca + n` of peer `q` are copies of the roots `rc .. rc + n` of `rq`.
    fn add_copy(&mut self, q: u32, ca: u64, n: u64, rq: u32, rc: u64) {
        self.copied.insert((q, ca), (n, rq, rc));
        self.copies.entry((rq, rc)).or_default().push((n, q, ca));
        let r = self.copy_reach.entry(rq).or_insert(0);
        *r = (*r).max(n);
        for (a, b, count) in self.count_segments(rq, rc, rc + n) {
            if count % 2 == 0 {
                continue;
            }
            for st in self.pieces_in(q, ca + (a - rc), ca + (b - rc)) {
                if let Some(at) = self.locate(q, st) {
                    self.piece_mut(at).src_on = false;
                    self.rope.refresh(at.0);
                }
            }
        }
    }

    /// The insertions of the roots `a .. b` of peer `rq` were turned on or off: their copies
    /// follow (recorded as changes of visibility).
    pub(crate) fn copies_follow(&mut self, rq: u32, a: u64, b: u64, on: bool) {
        for (q, x, y) in self.copies_of_roots(rq, a, b) {
            for st in self.pieces_in(q, x, y) {
                let Some(at) = self.locate(q, st) else {
                    continue;
                };
                if self.piece(at).src_on == on {
                    continue;
                }
                let was = self.piece(at).visible();
                if was && self.recording() {
                    self.change_visible(at, false);
                }
                self.piece_mut(at).src_on = on;
                self.rope.refresh(at.0);
                if !was && self.piece(at).visible() && self.recording() {
                    self.change_visible(at, true);
                }
            }
        }
    }

    /// Forgets what the elements `a .. b` of peer `q` copy (they are taken back: an
    /// abandoned transaction).
    pub(crate) fn forget_copies(&mut self, q: u32, a: u64, b: u64) {
        let gone: Vec<((u32, u64), Run)> = self
            .copied
            .range((q, a)..(q, b))
            .map(|(k, v)| (*k, *v))
            .collect();
        for ((_, ca), (n, rq, rc)) in gone {
            self.copied.remove(&(q, ca));
            if let Some(list) = self.copies.get_mut(&(rq, rc)) {
                list.retain(|x| *x != (n, q, ca));
                if list.is_empty() {
                    self.copies.remove(&(rq, rc));
                }
            }
        }
        // (The whole map: a transaction is taken back seldom.)
        self.made_of.retain(|_, list| {
            list.retain(|&(_, cq, ca)| !(cq == q && ca >= a && ca < b));
            !list.is_empty()
        });
    }

    /// Whether the elements of the piece `(q, s .. e)` should be turned off for their root, by
    /// what `copied` and the undo counts say (`None`: they do not agree with each other).
    fn src_on_should_be(&self, q: u32, s: u64, e: u64) -> Option<bool> {
        let mut on: Option<bool> = None;
        for (a, b, rq, rc) in self.roots_of(q, s, e) {
            if (rq, rc) == (q, a) {
                // Its own root.
                match on {
                    None => on = Some(true),
                    Some(x) if x => {}
                    Some(_) => return None,
                }
                continue;
            }
            for (_, _, count) in self.count_segments(rq, rc, rc + (b - a)) {
                let x = count % 2 == 0;
                match on {
                    None => on = Some(x),
                    Some(y) if y == x => {}
                    Some(_) => return None,
                }
            }
        }
        on
    }

    /// Every piece's flag of its root, against what `copied` and the counts say; what a
    /// piece reads, against `vsets`.
    pub(crate) fn check_copies(&self) -> Result<(), String> {
        let mut flagged = 0;
        for leaf in &self.rope.leaves {
            for p in &leaf.pieces {
                if p.reads_more {
                    flagged += 1;
                    let Some(&v) = self.vsets.get(&(p.peer, p.counter)) else {
                        return Err(format!(
                            "piece {}@{}: it reads more than it is covered by, and nothing says what",
                            p.counter, p.peer
                        ));
                    };
                    let over = self.sets.list(p.overlay);
                    let reads = self.sets.list(v);
                    if over.iter().any(|s| !reads.contains(s)) {
                        return Err(format!(
                            "piece {}@{}: it reads {reads:?}, which does not hold what covers it, {over:?}",
                            p.counter, p.peer
                        ));
                    }
                }
                match self.src_on_should_be(p.peer, p.counter, p.end()) {
                    Some(on) if on == p.src_on => {}
                    other => {
                        return Err(format!(
                            "piece {}@{}: its root's state is {}, should be {other:?}",
                            p.counter, p.peer, p.src_on
                        ));
                    }
                }
            }
        }
        if flagged != self.vsets.len() {
            return Err(format!(
                "{} entries of what pieces read, {flagged} pieces that read more",
                self.vsets.len()
            ));
        }
        for (&(q, ca), &(n, rq, rc)) in &self.copied {
            let back = self
                .copies
                .get(&(rq, rc))
                .is_some_and(|l| l.contains(&(n, q, ca)));
            if !back {
                return Err(format!("copies {ca}@{q}: not found from their roots"));
            }
            if self
                .copied
                .range((rq, 0)..(rq, rc + n))
                .rev()
                .take(1)
                .any(|(&(_, s), &(m, _, _))| s + m > rc)
            {
                return Err(format!("copies {ca}@{q}: their root is a copy"));
            }
        }
        Ok(())
    }

    /// The root of every element and its visibility, computed naively from the op log (each
    /// insertion's copies, followed back), against what the document holds: for the crate's
    /// tests. O(elements).
    #[doc(hidden)]
    pub fn check_copies_naively(&self) -> Result<(), String> {
        let mut root: HashMap<Id, Id> = HashMap::new();
        for i in 0..self.log.len() {
            let op = self.log.get(i);
            let (Body::Text { copies, .. } | Body::Embed { copies, .. }) = &op.body else {
                continue;
            };
            for r in copies.iter() {
                for k in 0..r.len {
                    let me = Id::new(op.id.peer, op.id.counter + r.at + k);
                    let src = Id::new(r.of.peer, r.of.counter + k);
                    // A source that is no element gives no copy.
                    if self.locate_id(src).is_none() || self.locate_id(me).is_none() {
                        continue;
                    }
                    let to = root.get(&src).copied().unwrap_or(src);
                    root.insert(me, to);
                }
            }
        }
        for leaf in &self.rope.leaves {
            for p in &leaf.pieces {
                for k in 0..p.len as u64 {
                    let c = p.counter + k;
                    let me = Id::new(self.peers[p.peer as usize], c);
                    let r = root.get(&me).copied().unwrap_or(me);
                    let held = self.roots_of(p.peer, c, c + 1)[0];
                    let rq = self.known_peer(r.peer).ok_or("a root of an unknown peer")?;
                    if (held.2, held.3) != (rq, r.counter) {
                        return Err(format!(
                            "element {me}: its root is {r}, the document says {held:?}"
                        ));
                    }
                    let on = self.count_at(p.peer, c).is_multiple_of(2)
                        && self.count_at(rq, r.counter).is_multiple_of(2);
                    if on != (p.ins_on && p.src_on) {
                        return Err(format!(
                            "element {me}: on {on}, the document says {}",
                            p.ins_on && p.src_on
                        ));
                    }
                }
            }
        }
        Ok(())
    }

    /// What every element's values are read from, computed naively from the op log: its own
    /// marks (an insertion's, or for a copy its source's) and the mark operations it reads
    /// (those that cover it, by the pieces' `overlay`, which [`Doc::check_marks_naively`]
    /// holds against the definition, and for a copy every one its source reads), against
    /// what the pieces hold: for the crate's tests. O(elements x copies).
    #[doc(hidden)]
    pub fn check_reads_naively(&self) -> Result<(), String> {
        let at_of = |id: Id| self.locate_id(id).map(|at| *self.piece(at));
        // (own marks, slots read) of every element, in the log's order: a source is
        // integrated before its copies.
        let mut want: HashMap<Id, (Pairs, Vec<u32>)> = HashMap::new();
        for i in 0..self.log.len() {
            let op = self.log.get(i);
            let (marks, copies, seen) = match &op.body {
                Body::Text {
                    marks,
                    copies,
                    seen,
                    ..
                }
                | Body::Embed {
                    marks,
                    copies,
                    seen,
                    ..
                } => (marks, copies, seen),
                _ => continue,
            };
            for k in 0..op.len {
                let me = Id::new(op.id.peer, op.id.counter + k);
                let Some(p) = at_of(me) else {
                    continue;
                };
                let src = copies.iter().find_map(|r| {
                    (k >= r.at && k < r.at + r.len)
                        .then(|| Id::new(r.of.peer, r.of.counter + (k - r.at)))
                });
                // A source that is no element gives no copy.
                let from = src.and_then(|s| want.get(&s).cloned());
                let mut reads = self.sets.list(p.overlay);
                let own = match from {
                    Some((own, theirs)) => {
                        // What its source reads, of the mark operations its writer had.
                        reads.extend(theirs.into_iter().filter(|&slot| {
                            let mo = &self.marks[self.mark_at(slot) as usize];
                            match me.peer == mo.stamp.peer {
                                true => mo.stamp.counter < me.counter,
                                false => vv_get(seen, mo.stamp.peer) > mo.stamp.counter,
                            }
                        }));
                        reads.sort_unstable();
                        reads.dedup();
                        own
                    }
                    None => marks.clone(),
                };
                want.insert(me, (own, reads));
            }
        }
        for leaf in &self.rope.leaves {
            for p in &leaf.pieces {
                for k in 0..p.len as u64 {
                    let me = Id::new(self.peers[p.peer as usize], p.counter + k);
                    let Some((own, reads)) = want.get(&me) else {
                        return Err(format!(
                            "element {me}: not inserted by an operation of the log"
                        ));
                    };
                    if self.msets[p.explicit as usize] != *own {
                        return Err(format!(
                            "element {me}: its own marks are {:?}, the definition {own:?}",
                            self.msets[p.explicit as usize]
                        ));
                    }
                    if self.sets.list(self.vset_of(p)) != *reads {
                        return Err(format!(
                            "element {me}: it reads the mark operations of slots {:?}, the definition {reads:?}",
                            self.sets.list(self.vset_of(p))
                        ));
                    }
                }
            }
        }
        Ok(())
    }
}
