//! Sets of mark operations, shared: which mark operations cover a piece.
//!
//! A set is a trie over slot numbers (32 slots a leaf, 8 children a node)
//! whose nodes are interned by their content, so equal sets are one node,
//! sets that differ in one member share all but a path, and the memory of the
//! sets of a document grows with the number of places where the covering
//! operations change, not with the number of pieces times the number of
//! operations. Nodes no piece needs any more are freed by a sweep
//! ([`Sets::sweep`]), which renumbers the rest.

/// Slots of one leaf (also how many slots a peer's marks take at a time, so a
/// leaf holds operations of one peer).
pub(crate) const LEAF: u32 = 32;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct Node {
    /// 0: a leaf, `kids[0]` its 32 slots as bits. Else the height; every
    /// child has the height below.
    height: u8,
    kids: [u32; 8],
}

impl Node {
    fn hash(&self) -> u64 {
        let mut h: u64 = 0x9E37_79B9_7F4A_7C15 ^ self.height as u64;
        for k in self.kids {
            h = (h ^ k as u64).wrapping_mul(0xBF58_476D_1CE4_E5B9);
            h ^= h >> 29;
        }
        h
    }
}

/// The slots a node of `height` spans.
fn span(height: u8) -> u64 {
    (LEAF as u64) << (3 * height as u32)
}

/// Every set of a document. Set 0 is empty.
#[derive(Clone, Debug)]
pub(crate) struct Sets {
    nodes: Vec<Node>,
    /// Open addressing over `nodes` by content; 0 is free.
    table: Vec<u32>,
    /// Raised by every sweep: a set's number means the same set only within
    /// one generation.
    pub generation: u32,
    sweep_at: usize,
}

/// The fewest nodes a sweep is worth.
const SWEEP_MIN: usize = 1 << 14;

impl Sets {
    pub fn new() -> Sets {
        Sets {
            nodes: vec![Node {
                height: 0,
                kids: [0; 8],
            }],
            table: vec![0; 64],
            generation: 0,
            sweep_at: SWEEP_MIN,
        }
    }

    /// Nodes held.
    pub fn nodes(&self) -> usize {
        self.nodes.len()
    }

    fn intern(&mut self, n: Node) -> u32 {
        if n.kids == [0; 8] {
            return 0;
        }
        let mask = self.table.len() - 1;
        let mut i = n.hash() as usize & mask;
        loop {
            let id = self.table[i];
            if id == 0 {
                break;
            }
            if self.nodes[id as usize] == n {
                return id;
            }
            i = (i + 1) & mask;
        }
        let id = self.nodes.len() as u32;
        self.nodes.push(n);
        self.table[i] = id;
        if self.nodes.len() * 2 > self.table.len() {
            self.rehash(self.table.len() * 2);
        }
        id
    }

    fn rehash(&mut self, size: usize) {
        let mask = size - 1;
        let mut t = vec![0u32; size];
        for (id, n) in self.nodes.iter().enumerate().skip(1) {
            let mut i = n.hash() as usize & mask;
            while t[i] != 0 {
                i = (i + 1) & mask;
            }
            t[i] = id as u32;
        }
        self.table = t;
    }

    /// Whether `set` holds `slot`.
    pub fn has(&self, set: u32, slot: u32) -> bool {
        if set == 0 {
            return false;
        }
        let mut n = self.nodes[set as usize];
        let mut s = slot as u64;
        if s >= span(n.height) {
            return false;
        }
        while n.height > 0 {
            let below = span(n.height - 1);
            let kid = n.kids[(s / below) as usize];
            if kid == 0 {
                return false;
            }
            s %= below;
            n = self.nodes[kid as usize];
        }
        n.kids[0] >> s & 1 == 1
    }

    /// `set` with `slot`.
    pub fn with(&mut self, set: u32, slot: u32) -> u32 {
        let s = slot as u64;
        if set == 0 {
            let mut h = 0;
            while s >= span(h) {
                h += 1;
            }
            return self.path(h, s);
        }
        let mut root = set;
        let mut h = self.nodes[set as usize].height;
        while s >= span(h) {
            h += 1;
            let mut kids = [0; 8];
            kids[0] = root;
            root = self.intern(Node { height: h, kids });
        }
        self.put(root, s)
    }

    fn path(&mut self, height: u8, s: u64) -> u32 {
        let mut kids = [0; 8];
        if height == 0 {
            kids[0] = 1 << s;
        } else {
            let below = span(height - 1);
            kids[(s / below) as usize] = self.path(height - 1, s % below);
        }
        self.intern(Node { height, kids })
    }

    fn put(&mut self, node: u32, s: u64) -> u32 {
        let mut n = self.nodes[node as usize];
        if n.height == 0 {
            n.kids[0] |= 1 << s;
        } else {
            let below = span(n.height - 1);
            let i = (s / below) as usize;
            n.kids[i] = if n.kids[i] == 0 {
                self.path(n.height - 1, s % below)
            } else {
                self.put(n.kids[i], s % below)
            };
        }
        self.intern(n)
    }

    /// Every slot of `set`, ascending.
    pub fn each(&self, set: u32, f: &mut impl FnMut(u32)) {
        if set != 0 {
            self.each_at(set, 0, f);
        }
    }

    fn each_at(&self, node: u32, base: u32, f: &mut impl FnMut(u32)) {
        let n = &self.nodes[node as usize];
        if n.height == 0 {
            let mut b = n.kids[0];
            while b != 0 {
                f(base + b.trailing_zeros());
                b &= b - 1;
            }
            return;
        }
        let below = span(n.height - 1) as u32;
        for (i, &k) in n.kids.iter().enumerate() {
            if k != 0 {
                self.each_at(k, base + i as u32 * below, f);
            }
        }
    }

    /// The slots of `set`, ascending.
    pub fn list(&self, set: u32) -> Vec<u32> {
        let mut out = Vec::new();
        self.each(set, &mut |s| out.push(s));
        out
    }

    /// The set of these slots (ascending, each once): what adding them one by
    /// one gives, without the sets between.
    pub fn of(&mut self, slots: &[u32]) -> u32 {
        let Some(&last) = slots.last() else {
            return 0;
        };
        let mut level: Vec<(u32, u32)> = Vec::new();
        for &s in slots {
            let (leaf, bit) = (s / LEAF, s % LEAF);
            match level.last_mut() {
                Some(l) if l.0 == leaf => l.1 |= 1 << bit,
                _ => level.push((leaf, 1 << bit)),
            }
        }
        for l in level.iter_mut() {
            let mut kids = [0; 8];
            kids[0] = l.1;
            l.1 = self.intern(Node { height: 0, kids });
        }
        let mut h = 0u8;
        while last as u64 >= span(h) {
            h += 1;
            let mut up: Vec<(u32, [u32; 8])> = Vec::new();
            for &(i, id) in &level {
                match up.last_mut() {
                    Some(u) if u.0 == i / 8 => u.1[(i % 8) as usize] = id,
                    _ => {
                        let mut kids = [0; 8];
                        kids[(i % 8) as usize] = id;
                        up.push((i / 8, kids));
                    }
                }
            }
            level = up
                .into_iter()
                .map(|(i, kids)| (i, self.intern(Node { height: h, kids })))
                .collect();
        }
        level[0].1
    }

    /// Whether so many nodes were made since the last sweep that one is worth
    /// its time.
    pub fn wants_sweep(&self) -> bool {
        self.nodes.len() > self.sweep_at
    }

    /// Keeps only what the sets of `roots` need, and renumbers them.
    pub fn sweep<'a>(&mut self, roots: impl Iterator<Item = &'a mut u32>) {
        let old = std::mem::take(&mut self.nodes);
        let mut map = vec![0u32; old.len()];
        self.nodes.push(old[0]);
        let mut stack: Vec<(u32, bool)> = Vec::new();
        for r in roots {
            if *r != 0 && map[*r as usize] == 0 {
                stack.push((*r, false));
                while let Some((id, done)) = stack.pop() {
                    if map[id as usize] != 0 {
                        continue;
                    }
                    let mut n = old[id as usize];
                    if n.height == 0 || done {
                        if n.height > 0 {
                            for k in n.kids.iter_mut() {
                                *k = map[*k as usize];
                            }
                        }
                        map[id as usize] = self.nodes.len() as u32;
                        self.nodes.push(n);
                    } else {
                        stack.push((id, true));
                        for k in n.kids {
                            if k != 0 && map[k as usize] == 0 {
                                stack.push((k, false));
                            }
                        }
                    }
                }
            }
            *r = map[*r as usize];
        }
        let mut size = 64;
        while size < self.nodes.len() * 4 {
            size *= 2;
        }
        self.rehash(size);
        self.generation = self.generation.wrapping_add(1);
        self.sweep_at = (self.nodes.len() * 2).max(SWEEP_MIN);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    #[test]
    fn sets_hold_what_was_put_and_are_shared_by_content() {
        let mut x: u64 = 7;
        let mut next = move || {
            x = x
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            (x >> 33) as u32
        };
        for limit in [40u32, 300, 5_000, 200_000] {
            let mut s = Sets::new();
            let mut sets: Vec<(u32, BTreeSet<u32>)> = vec![(0, BTreeSet::new())];
            for _ in 0..400 {
                let (id, model) = sets[next() as usize % sets.len()].clone();
                let slot = next() % limit;
                let mut m = model.clone();
                m.insert(slot);
                let n = s.with(id, slot);
                assert_eq!(s.list(n), m.iter().copied().collect::<Vec<_>>());
                assert_eq!(s.of(&m.iter().copied().collect::<Vec<_>>()), n);
                assert!(s.has(n, slot));
                let other = next() % limit;
                assert_eq!(s.has(n, other), m.contains(&other));
                sets.push((n, m));
            }
            let before = s.nodes();
            let mut roots: Vec<u32> = sets.iter().take(20).map(|x| x.0).collect();
            s.sweep(roots.iter_mut());
            assert!(s.nodes() <= before);
            for (r, (_, m)) in roots.iter().zip(&sets) {
                assert_eq!(s.list(*r), m.iter().copied().collect::<Vec<_>>());
                assert_eq!(s.of(&m.iter().copied().collect::<Vec<_>>()), *r);
            }
        }
    }

    #[test]
    fn a_staircase_of_sets_is_near_linear() {
        let mut s = Sets::new();
        let n = 1_500u32;
        let mut roots = vec![0u32; n as usize];
        for k in 0..n {
            for r in roots.iter_mut().take(k as usize + 1) {
                *r = s.with(*r, k);
            }
            if s.wants_sweep() {
                s.sweep(roots.iter_mut());
            }
        }
        s.sweep(roots.iter_mut());
        assert_eq!(s.list(roots[10]).len(), n as usize - 10);
        assert!(s.nodes() < 12 * n as usize, "{} nodes", s.nodes());
    }
}
