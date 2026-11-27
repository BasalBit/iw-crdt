//! The order of elements against a naive implementation of the same rule:
//! YjsMod's integration written literally on a plain list, element by element
//! (Joseph Gentle's published description; the code here is our own). The
//! engine works on pieces and scans only what is concurrent; the plain list
//! scans everything. Both must have the same text, always: at every
//! delivery, not only at the end. And concurrent typing at one place never
//! interleaves, forwards or backwards.

use iw_crdt::{Doc, DocId, DocOptions, InsertMarks, PeerId, Unit, VersionVector};

use super::rng::Rng;

/// An element of the plain list.
#[derive(Clone, Debug)]
struct Elem {
    id: (u64, u64),
    left: Option<(u64, u64)>,
    right: Option<(u64, u64)>,
    ch: char,
    deleted: bool,
}

/// What a local edit made, in the naive list's own form.
#[derive(Clone, Debug)]
enum Op {
    Ins(Vec<Elem>),
    Del(Vec<(u64, u64)>),
}

/// A replica of the naive list.
struct Plain {
    peer: u64,
    counter: u64,
    list: Vec<Elem>,
    vv: std::collections::BTreeMap<u64, u64>,
    pending: Vec<(u64, u64, Op)>,
}

impl Plain {
    fn new(peer: u64) -> Plain {
        Plain {
            peer,
            counter: 0,
            list: Vec::new(),
            vv: Default::default(),
            pending: Vec::new(),
        }
    }

    fn find(&self, id: Option<(u64, u64)>) -> i64 {
        match id {
            None => -1,
            Some(id) => self
                .list
                .iter()
                .position(|e| e.id == id)
                .map_or(i64::MIN, |i| i as i64),
        }
    }

    fn text(&self) -> String {
        self.list
            .iter()
            .filter(|e| !e.deleted)
            .map(|e| e.ch)
            .collect()
    }

    /// YjsMod's integration, literally.
    fn integrate(&mut self, e: Elem) {
        let left = self.find(e.left);
        let right = e
            .right
            .map_or(self.list.len() as i64, |id| self.find(Some(id)));
        let mut dest = (left + 1) as usize;
        let mut scanning = false;
        let mut i = (left + 1) as usize;
        loop {
            if !scanning {
                dest = i;
            }
            if i == self.list.len() || i as i64 == right {
                break;
            }
            let o = &self.list[i];
            let ol = self.find(o.left);
            let or = o
                .right
                .map_or(self.list.len() as i64, |id| self.find(Some(id)));
            if ol < left {
                break;
            }
            if ol == left {
                if or < right {
                    scanning = true;
                } else if or == right {
                    if e.id.0 < o.id.0 {
                        break;
                    }
                    scanning = false;
                } else {
                    scanning = false;
                }
            }
            i += 1;
        }
        self.list.insert(dest, e);
    }

    /// A local insertion before the visible position `pos`.
    fn insert(&mut self, pos: usize, s: &str) -> Op {
        // V: the visible element before; the new elements follow it.
        let mut seen = 0;
        let mut vi: i64 = -1;
        if pos > 0 {
            for (i, e) in self.list.iter().enumerate() {
                if !e.deleted {
                    seen += 1;
                    if seen == pos {
                        vi = i as i64;
                        break;
                    }
                }
            }
        }
        let right = self.list.get((vi + 1) as usize).map(|e| e.id);
        let mut left = (vi >= 0).then(|| self.list[vi as usize].id);
        let mut out = Vec::new();
        for ch in s.chars() {
            let id = (self.peer, self.counter);
            self.counter += 1;
            let e = Elem {
                id,
                left,
                right,
                ch,
                deleted: false,
            };
            out.push(e.clone());
            self.integrate(e);
            left = Some(id);
        }
        let c = self.vv.entry(self.peer).or_insert(0);
        *c = self.counter;
        Op::Ins(out)
    }

    fn delete(&mut self, pos: usize) -> Op {
        let mut seen = 0;
        let mut target = None;
        for e in &mut self.list {
            if !e.deleted {
                if seen == pos {
                    e.deleted = true;
                    target = Some(e.id);
                    break;
                }
                seen += 1;
            }
        }
        // A deletion takes a counter too, as the engine's does.
        self.counter += 1;
        *self.vv.entry(self.peer).or_insert(0) = self.counter;
        Op::Del(vec![target.unwrap()])
    }

    fn receive(&mut self, peer: u64, seq: u64, op: Op) {
        if self.vv.get(&peer).copied().unwrap_or(0) > seq
            || self.pending.iter().any(|(p, s, _)| *p == peer && *s == seq)
        {
            return;
        }
        self.pending.push((peer, seq, op));
        loop {
            let next = self.pending.iter().position(|(p, s, op)| {
                if self.vv.get(p).copied().unwrap_or(0) != *s {
                    return false;
                }
                match op {
                    Op::Ins(es) => {
                        let has = |id: &Option<(u64, u64)>| {
                            id.is_none_or(|id| self.vv.get(&id.0).copied().unwrap_or(0) > id.1)
                        };
                        has(&es[0].left) && has(&es[0].right)
                    }
                    Op::Del(ids) => ids
                        .iter()
                        .all(|id| self.vv.get(&id.0).copied().unwrap_or(0) > id.1),
                }
            });
            let Some(i) = next else { break };
            let (p, s, op) = self.pending.remove(i);
            match op {
                Op::Ins(es) => {
                    let n = es.len() as u64;
                    for e in es {
                        self.integrate(e);
                    }
                    self.vv.insert(p, s + n);
                }
                Op::Del(ids) => {
                    for id in ids {
                        if let Some(e) = self.list.iter_mut().find(|e| e.id == id) {
                            e.deleted = true;
                        }
                    }
                    self.vv.insert(p, s + 1);
                }
            }
        }
    }
}

fn engine(peer: u64) -> Doc {
    Doc::new(
        PeerId::new(peer).unwrap(),
        DocId::new(8),
        DocOptions {
            unit: Unit::Char,
            ..DocOptions::default()
        },
    )
}

#[test]
fn the_engine_orders_elements_as_yjsmod_does() {
    for seed in 0..120u64 {
        let mut rng = Rng::new(seed);
        let n = rng.between(2, 4);
        let mut docs: Vec<Doc> = (0..n).map(|i| engine(i as u64 + 1)).collect();
        let mut plain: Vec<Plain> = (0..n).map(|i| Plain::new(i as u64 + 1)).collect();
        // (from, seq, engine update, naive op)
        let mut sent: Vec<(usize, u64, Vec<u8>, Op)> = Vec::new();
        for step in 0..45 {
            let i = rng.below(n);
            let before = docs[i].version();
            let len = docs[i].len();
            let (first, op) = if len == 0 || rng.chance(0.75) {
                let pos = rng.between(0, len);
                let s: String = (0..rng.between(1, 3))
                    .map(|_| (b'a' + rng.below(26) as u8) as char)
                    .collect();
                docs[i]
                    .transact()
                    .insert(pos, &s, InsertMarks::Inherit)
                    .unwrap();
                let first = plain[i].counter;
                (first, plain[i].insert(pos, &s))
            } else {
                let pos = rng.below(len);
                docs[i].transact().delete(pos..pos + 1).unwrap();
                let first = plain[i].counter;
                (first, plain[i].delete(pos))
            };
            assert_eq!(
                docs[i].text(),
                plain[i].text(),
                "seed {seed} step {step}: local"
            );
            sent.push((i, first, docs[i].export_since(&before), op));
            for _ in 0..rng.below(3) {
                let k = rng.below(sent.len());
                let (from, seq, u, op) = sent[k].clone();
                let to = rng.below(n);
                if to == from {
                    continue;
                }
                docs[to].import(&u).unwrap();
                plain[to].receive(from as u64 + 1, seq, op);
                assert_eq!(
                    docs[to].text(),
                    plain[to].text(),
                    "seed {seed} step {step}: delivery"
                );
            }
        }
        for to in 0..n {
            let mut order: Vec<usize> = (0..sent.len()).collect();
            for k in (1..order.len()).rev() {
                order.swap(k, rng.below(k + 1));
            }
            for k in order {
                let (from, seq, u, op) = sent[k].clone();
                if from == to {
                    continue;
                }
                docs[to].import(&u).unwrap();
                plain[to].receive(from as u64 + 1, seq, op);
            }
        }
        let texts: Vec<String> = docs.iter().map(|d| d.text()).collect();
        for (i, p) in plain.iter().enumerate() {
            assert!(p.pending.is_empty());
            assert_eq!(
                texts[i],
                p.text(),
                "seed {seed}: replica {i} against the naive list"
            );
        }
        assert!(texts.windows(2).all(|w| w[0] == w[1]), "seed {seed}");
    }
}

/// Two people typing at the same place, forwards and backwards (each character
/// before the last one): no character of one lands inside the other's word,
/// whatever the ids.
#[test]
fn concurrent_typing_at_one_place_never_interleaves() {
    for (p, q) in [(1u64, 2u64), (2, 1)] {
        for backwards in [false, true] {
            let mut a = engine(p);
            a.transact().insert(0, "[]", InsertMarks::Inherit).unwrap();
            let mut b =
                Doc::from_snapshot(PeerId::new(q).unwrap(), a.options().clone(), &a.snapshot())
                    .unwrap();
            let word = |d: &mut Doc, w: &str| {
                for c in w.chars() {
                    let at = if backwards { 1 } else { d.len() - 1 };
                    d.transact()
                        .insert(at, &c.to_string(), InsertMarks::Inherit)
                        .unwrap();
                }
            };
            word(&mut a, "AAAA");
            word(&mut b, "bbbbb");
            let (va, vb) = (a.version(), b.version());
            let ua = a.export_since(&vb);
            let ub = b.export_since(&va);
            a.import(&ub).unwrap();
            b.import(&ua).unwrap();
            assert_eq!(a.text(), b.text());
            let t = a.text();
            assert!(
                t == "[AAAAbbbbb]" || t == "[bbbbbAAAA]",
                "interleaved (backwards {backwards}, {p} and {q}): {t}"
            );
        }
    }
    let _ = VersionVector::new();
}
