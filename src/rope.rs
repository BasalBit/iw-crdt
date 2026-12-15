//! The sequence in memory: pieces (runs of elements of one operation with one
//! state) in leaves of at most 64, the leaves in the order shown (the order of the
//! list where no section left its place: `sections.rs`) with a Fenwick tree over six
//! measures (every element, the visible UTF-8 bytes, UTF-16 units, chars and embeds,
//! and the heads of sections whatever their state), so a position in any unit, an
//! element's index, an embed's rank and the section an element is in are each
//! found in O(log n).

/// The most pieces a leaf holds before it is split in two.
pub(crate) const LEAF_MAX: usize = 64;

/// How many pieces a leaf's room grows by when it is full, and how much spare room it keeps after
/// a split or a removal (a leaf's `Vec` doubling would leave most leaves half empty).
const GROW: usize = 8;

/// A run of elements of one operation, contiguous in ids and in the list,
/// with one state.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Piece {
    /// The peer index of its elements.
    pub peer: u32,
    /// The counter of its first element.
    pub counter: u64,
    /// Elements.
    pub len: u32,
    /// The log index of its operation.
    pub rec: u32,
    /// Where its text starts in the operation's text (bytes).
    pub byte_start: u32,
    /// UTF-8 bytes (1 for an embed).
    pub bytes: u32,
    /// UTF-16 units (1 for an embed).
    pub utf16: u32,
    /// An embedded object (len 1).
    pub embed: bool,
    /// Its insertion is on (not undone).
    pub ins_on: bool,
    /// The insertion of the root its elements are copies of is on (true for what is no
    /// copy: DESIGN.md, "Copies").
    pub src_on: bool,
    /// Enabled deletions that name it.
    pub dels: u32,
    /// Its own marks (a mark set id).
    pub explicit: u32,
    /// The mark operations that cover it and are not in its past (a set of
    /// slots; 0: none).
    pub overlay: u32,
    /// Its values are read from more mark operations than `overlay`'s: it is a copy, and
    /// reads what its source reads too (DESIGN.md, "Copies"); the set is in `Doc::vsets`
    /// under its first element. Which operations cover an element is `overlay`'s, never
    /// that. (A flag, so that a piece stays 48 bytes.)
    pub reads_more: bool,
}

/// What `byte_start` holds for the piece of a head (an embed has no text, and its
/// `byte_start` is 0 otherwise): so that a piece stays 48 bytes.
pub(crate) const HEAD: u32 = 1;

impl Piece {
    /// The head of a section (an embed inserted as a head: `sections.rs`).
    pub fn head(&self) -> bool {
        self.embed && self.byte_start == HEAD
    }

    pub fn visible(&self) -> bool {
        self.ins_on && self.src_on && self.dels == 0
    }

    pub fn sums(&self) -> Sums {
        let len = self.len as u64;
        if self.visible() {
            Sums {
                elems: len,
                utf8: self.bytes as u64,
                utf16: self.utf16 as u64,
                chars: len,
                embeds: self.embed as u64,
                heads: self.head() as u64,
            }
        } else {
            Sums {
                elems: len,
                heads: self.head() as u64,
                ..Sums::default()
            }
        }
    }

    pub fn end(&self) -> u64 {
        self.counter + self.len as u64
    }

    pub fn contains(&self, peer: u32, counter: u64) -> bool {
        self.peer == peer && counter >= self.counter && counter < self.end()
    }
}

/// Which measure a position is counted in.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum M {
    Elems,
    Utf8,
    Utf16,
    Chars,
    Embeds,
    /// Heads of sections, visible or not.
    Heads,
}

/// The six measures of a run of pieces.
#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
pub(crate) struct Sums {
    pub elems: u64,
    pub utf8: u64,
    pub utf16: u64,
    pub chars: u64,
    pub embeds: u64,
    /// Heads, whatever their state.
    pub heads: u64,
}

impl Sums {
    pub fn get(&self, m: M) -> u64 {
        match m {
            M::Elems => self.elems,
            M::Utf8 => self.utf8,
            M::Utf16 => self.utf16,
            M::Chars => self.chars,
            M::Embeds => self.embeds,
            M::Heads => self.heads,
        }
    }

    pub fn add(&mut self, o: &Sums) {
        self.elems = self.elems.wrapping_add(o.elems);
        self.utf8 = self.utf8.wrapping_add(o.utf8);
        self.utf16 = self.utf16.wrapping_add(o.utf16);
        self.chars = self.chars.wrapping_add(o.chars);
        self.embeds = self.embeds.wrapping_add(o.embeds);
        self.heads = self.heads.wrapping_add(o.heads);
    }

    pub fn sub(&mut self, o: &Sums) {
        self.elems = self.elems.wrapping_sub(o.elems);
        self.utf8 = self.utf8.wrapping_sub(o.utf8);
        self.utf16 = self.utf16.wrapping_sub(o.utf16);
        self.chars = self.chars.wrapping_sub(o.chars);
        self.embeds = self.embeds.wrapping_sub(o.embeds);
        self.heads = self.heads.wrapping_sub(o.heads);
    }
}

#[derive(Clone, Debug, Default)]
pub(crate) struct Leaf {
    pub pieces: Vec<Piece>,
    pub sums: Sums,
}

impl Leaf {
    fn computed(&self) -> Sums {
        let mut s = Sums::default();
        for p in &self.pieces {
            s.add(&p.sums());
        }
        s
    }
}

/// The leaves (an arena: a leaf keeps its index), their order, and the
/// Fenwick tree over that order.
#[derive(Clone, Debug)]
pub(crate) struct Rope {
    pub leaves: Vec<Leaf>,
    order: Vec<u32>,
    rank: Vec<u32>,
    fen: Vec<Sums>,
}

impl Rope {
    pub fn new() -> Rope {
        let mut r = Rope {
            leaves: vec![Leaf::default()],
            order: vec![0],
            rank: vec![0],
            fen: Vec::new(),
        };
        r.rebuild();
        r
    }

    /// A rope of `pieces` in this order, in leaves half full (FORMAT 4: a full
    /// reorder builds the rope anew, so it leaves no emptied leaves behind).
    pub fn from_pieces(pieces: Vec<Piece>) -> Rope {
        let half = LEAF_MAX / 2;
        let mut leaves: Vec<Leaf> = Vec::with_capacity(pieces.len() / half + 1);
        let mut it = pieces.into_iter().peekable();
        loop {
            let chunk: Vec<Piece> = it.by_ref().take(half).collect();
            if chunk.is_empty() && !leaves.is_empty() {
                break;
            }
            let mut l = Leaf {
                pieces: chunk,
                sums: Sums::default(),
            };
            l.sums = l.computed();
            leaves.push(l);
            if it.peek().is_none() {
                break;
            }
        }
        let n = leaves.len() as u32;
        let mut r = Rope {
            leaves,
            order: (0..n).collect(),
            rank: Vec::new(),
            fen: Vec::new(),
        };
        r.rebuild();
        r
    }

    fn rebuild(&mut self) {
        let n = self.order.len();
        self.rank = vec![0; self.leaves.len()];
        for (i, &l) in self.order.iter().enumerate() {
            self.rank[l as usize] = i as u32;
        }
        self.fen = vec![Sums::default(); n + 1];
        for i in 1..=n {
            let s = self.leaves[self.order[i - 1] as usize].sums;
            self.fen[i].add(&s);
            let j = i + (i & i.wrapping_neg());
            if j <= n {
                let v = self.fen[i];
                self.fen[j].add(&v);
            }
        }
    }

    fn fen_add(&mut self, rank: usize, d: &Sums, neg: bool) {
        let n = self.order.len();
        let mut i = rank + 1;
        while i <= n {
            if neg {
                self.fen[i].sub(d);
            } else {
                self.fen[i].add(d);
            }
            i += i & i.wrapping_neg();
        }
    }

    fn fen_prefix(&self, rank: usize) -> Sums {
        let mut s = Sums::default();
        let mut i = rank;
        while i > 0 {
            s.add(&self.fen[i]);
            i -= i & i.wrapping_neg();
        }
        s
    }

    pub fn leaf_count(&self) -> usize {
        self.order.len()
    }

    pub fn total(&self) -> Sums {
        self.fen_prefix(self.order.len())
    }

    /// The measures of every leaf before `leaf`.
    pub fn before(&self, leaf: u32) -> Sums {
        self.fen_prefix(self.rank[leaf as usize] as usize)
    }

    /// The leaf that holds position `pos` of measure `m` (the first whose
    /// running total passes `pos`), with the measures before it. Past the end:
    /// the last leaf.
    pub fn seek(&self, m: M, pos: u64) -> (u32, Sums) {
        let n = self.order.len();
        let mut idx = 0usize;
        let mut acc = Sums::default();
        let mut step = if n == 0 {
            0
        } else {
            1usize << (usize::BITS - 1 - n.leading_zeros())
        };
        while step > 0 {
            let next = idx + step;
            if next <= n {
                let v = acc.get(m).wrapping_add(self.fen[next].get(m));
                if v <= pos {
                    idx = next;
                    acc.add(&self.fen[next]);
                }
            }
            step >>= 1;
        }
        if idx >= n {
            let last = self.order[n - 1];
            return (last, self.before(last));
        }
        (self.order[idx], acc)
    }

    pub fn first(&self) -> u32 {
        self.order[0]
    }

    pub fn last(&self) -> u32 {
        self.order[self.order.len() - 1]
    }

    pub fn next(&self, leaf: u32) -> Option<u32> {
        let r = self.rank[leaf as usize] as usize + 1;
        self.order.get(r).copied()
    }

    pub fn prev(&self, leaf: u32) -> Option<u32> {
        let r = (self.rank[leaf as usize] as usize).checked_sub(1)?;
        self.order.get(r).copied()
    }

    /// The leaves in document order.
    pub fn order(&self) -> &[u32] {
        &self.order
    }

    /// After pieces of `leaf` changed: its sums and the tree.
    pub fn refresh(&mut self, leaf: u32) {
        let new = self.leaves[leaf as usize].computed();
        let old = self.leaves[leaf as usize].sums;
        if new == old {
            return;
        }
        let rank = self.rank[leaf as usize] as usize;
        self.fen_add(rank, &old, true);
        self.fen_add(rank, &new, false);
        self.leaves[leaf as usize].sums = new;
    }

    /// Inserts `piece` at `at` in `leaf`. A leaf past [`LEAF_MAX`] is split in
    /// two; the result is where the piece is now and, if a split happened, the
    /// new leaf (whose pieces moved: the caller updates its index of them).
    pub fn insert(&mut self, leaf: u32, at: usize, piece: Piece) -> ((u32, usize), Option<u32>) {
        let pieces = &mut self.leaves[leaf as usize].pieces;
        if pieces.len() == pieces.capacity() {
            // Grown by a few pieces at a time, never doubled: most leaves are never full.
            pieces.reserve_exact(GROW);
        }
        pieces.insert(at, piece);
        if self.leaves[leaf as usize].pieces.len() <= LEAF_MAX {
            self.refresh(leaf);
            return ((leaf, at), None);
        }
        let half = self.leaves[leaf as usize].pieces.len() / 2;
        let moved = self.leaves[leaf as usize].pieces.split_off(half);
        let new = self.leaves.len() as u32;
        let mut nl = Leaf {
            pieces: moved,
            sums: Sums::default(),
        };
        nl.sums = nl.computed();
        let old = &mut self.leaves[leaf as usize];
        old.sums = old.computed();
        // The room the moved half held is given back.
        old.pieces.shrink_to(half + GROW);
        self.leaves.push(nl);
        let r = self.rank[leaf as usize] as usize;
        self.order.insert(r + 1, new);
        self.rebuild();
        let place = if at < half {
            (leaf, at)
        } else {
            (new, at - half)
        };
        (place, Some(new))
    }

    /// Takes a piece out (a leaf may come to be empty).
    pub fn remove(&mut self, leaf: u32, at: usize) {
        let pieces = &mut self.leaves[leaf as usize].pieces;
        pieces.remove(at);
        if pieces.capacity() >= pieces.len() + 2 * GROW {
            pieces.shrink_to(pieces.len() + GROW);
        }
        self.refresh(leaf);
    }

    /// Checks the sums and the tree (O(n)).
    pub fn check(&self) -> Result<(), String> {
        for &l in &self.order {
            let leaf = &self.leaves[l as usize];
            if leaf.computed() != leaf.sums {
                return Err(format!("leaf {l}: its sums are stale"));
            }
        }
        let mut acc = Sums::default();
        for (i, &l) in self.order.iter().enumerate() {
            if self.fen_prefix(i) != acc {
                return Err(format!("the tree's prefix before rank {i} is wrong"));
            }
            acc.add(&self.leaves[l as usize].sums);
        }
        if self.total() != acc {
            return Err("the tree's total is wrong".into());
        }
        Ok(())
    }
}
