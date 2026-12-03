//! Moves into one gap, sections made at one place and moves of many sections, attacked from
//! outside the crate: where the labels that order a gap's positions and the list's sections run out
//! of room between two of them and are given again (`src/labels.rs`), while several replicas write
//! there at once, undo and redo, abort transactions and load snapshots in the middle; every
//! scenario delivered in every order (and with a reload from a snapshot after the first update),
//! each result held against the crate's checks (which make every gap's list again from scratch by
//! FORMAT.md's scan) and the results of all orders against each other. Moves whose heads are not in
//! the order of their ids, a head named twice, heads that do not exist yet or are no heads; crafted
//! moves for panics, loops and time; and what a move of many sections costs to make, to undo and to
//! redo, here and at the other replicas.
//!
//! ```text
//! cargo test -p iw-crdt --test attacked8
//! cargo test -p iw-crdt --release --test attacked8 -- --ignored --nocapture
//! ```

use std::collections::HashSet;

use iw_crdt::{
    Chunk, Destination, Doc, DocId, DocOptions, Expand, Id, InsertMarks, MarkRules, PeerId, Unit,
    VersionVector,
};

fn opts() -> DocOptions {
    DocOptions {
        unit: Unit::Char,
        marks: MarkRules::new(Expand::After).with_key("link", Expand::None),
        ..DocOptions::default()
    }
}

fn doc(peer: u64) -> Doc {
    Doc::new(PeerId::new(peer).unwrap(), DocId::new(8), opts())
}

fn load(bytes: &[u8], peer: u64) -> Doc {
    Doc::from_snapshot(PeerId::new(peer).unwrap(), opts(), bytes).unwrap()
}

fn pid(p: u64, c: u64) -> Id {
    Id::new(PeerId::new(p).unwrap(), c)
}

/// Paragraphs `texts` (a head, then its text), made by peer 1; their heads.
fn paragraphs(texts: &[&str]) -> (Doc, Vec<Id>) {
    let mut d = doc(1);
    let mut heads = Vec::new();
    {
        let mut t = d.transact();
        for s in texts {
            let at = t.doc().len();
            heads.push(t.insert_head(at, &[], InsertMarks::Exact(&[])).unwrap());
            t.insert(at + 1, s, InsertMarks::Exact(&[])).unwrap();
        }
    }
    d.close_group();
    d.clear_undo();
    (d, heads)
}

/// `n` paragraphs "p0", "p1", ...
fn numbered(n: usize) -> (Doc, Vec<Id>) {
    let texts: Vec<String> = (0..n).map(|i| format!("p{i}")).collect();
    let refs: Vec<&str> = texts.iter().map(|s| s.as_str()).collect();
    paragraphs(&refs)
}

/// The paragraphs shown: a visible head starts one; text before every visible head is "^…".
fn para(d: &Doc) -> Vec<String> {
    let mut out: Vec<String> = vec!["^".into()];
    for c in d.chunks() {
        match c {
            Chunk::Text { text, .. } => out.last_mut().unwrap().push_str(text),
            Chunk::Embed { .. } => out.push(String::new()),
        }
    }
    if out[0] == "^" {
        out.remove(0);
    }
    out
}

/// What two replicas must agree on.
#[derive(Debug, PartialEq, Clone)]
struct Shown {
    text: String,
    digest: u64,
    sections: Vec<Id>,
    para: Vec<String>,
}

fn shown(d: &Doc) -> Shown {
    Shown {
        text: d.text(),
        digest: d.digest(),
        sections: d.sections(),
        para: para(d),
    }
}

/// Every visible element, in the order shown.
fn elems(d: &Doc) -> Vec<Id> {
    let mut out = Vec::new();
    for c in d.chunks() {
        match c {
            Chunk::Text { first, text, .. } => {
                for i in 0..text.chars().count() {
                    out.push(Id::new(first.peer, first.counter + i as u64));
                }
            }
            Chunk::Embed { id, .. } => out.push(id),
        }
    }
    out
}

/// The crate's checks, no element shown twice, every section shown whole.
fn sound(d: &Doc) -> Result<(), String> {
    d.check_invariants()?;
    d.check_marks_naively()?;
    let mut seen = HashSet::new();
    let mut left: HashSet<Option<Id>> = HashSet::new();
    let mut cur: Option<Option<Id>> = None;
    for id in elems(d) {
        if !seen.insert(id) {
            return Err(format!("element {id:?} is shown twice"));
        }
        let s = d.section_of(id).ok_or("an element shown is no element")?;
        if cur != Some(s) {
            if left.contains(&s) {
                return Err(format!("section {s:?} is shown in two pieces"));
            }
            if s.is_none() && cur.is_some() {
                return Err("text before every head is shown after a head".into());
            }
            if let Some(c) = cur {
                left.insert(c);
            }
            cur = Some(s);
        }
    }
    Ok(())
}

/// Every order of `0 .. n`.
fn orders(n: usize) -> Vec<Vec<usize>> {
    if n == 0 {
        return vec![Vec::new()];
    }
    let mut out = Vec::new();
    for rest in orders(n - 1) {
        for i in 0..=rest.len() {
            let mut o = rest.clone();
            o.insert(i, n - 1);
            out.push(o);
        }
    }
    out
}

/// `updates` delivered to a replica of `base` (a snapshot) in every order, and in every order
/// with the replica loaded again from its own snapshot after the first update: each result is
/// sound, every result is the same, and it is `expected` (what the replicas show once they met).
fn every_order(base: &[u8], updates: &[Vec<u8>], expected: &Shown) {
    for order in orders(updates.len()) {
        for reload in [false, true] {
            let mut d = load(base, 50);
            for (k, &i) in order.iter().enumerate() {
                d.import(&updates[i]).unwrap();
                sound(&d).unwrap_or_else(|e| panic!("order {order:?}, reload {reload}: {e}"));
                if reload && k == 0 {
                    d = load(&d.snapshot(), 51);
                    sound(&d).unwrap_or_else(|e| panic!("order {order:?}, reloaded: {e}"));
                }
            }
            let s = shown(&d);
            assert_eq!(
                &s, expected,
                "order {order:?}, reload {reload}: not what the replicas show once they met"
            );
        }
    }
}

/// Replicas `docs` meet (every update to every replica), each sound, all the same; what they show.
fn meet(docs: &mut [Doc]) -> Shown {
    let n = docs.len();
    let updates: Vec<Vec<u8>> = docs
        .iter()
        .map(|d| d.export_since(&VersionVector::new()))
        .collect();
    for (i, d) in docs.iter_mut().enumerate() {
        for (j, u) in updates.iter().enumerate() {
            if i != j {
                d.import(u).unwrap();
            }
        }
        sound(d).unwrap();
    }
    let s = shown(&docs[0]);
    for d in docs[1..n].iter() {
        assert_eq!(shown(d), s, "the replicas differ once they met");
    }
    s
}

/// Where a section is shown among the sections.
fn rank(d: &Doc, head: Id) -> usize {
    d.sections().iter().position(|h| *h == head).unwrap()
}

fn mv(d: &mut Doc, heads: &[Id], to: Destination) {
    d.transact().move_sections(heads, to).unwrap();
    d.close_group();
}

/// Right after a local move, the sections it names are shown one after the other, in that
/// order, right before the destination (or last).
fn moved_where_asked(d: &Doc, heads: &[Id], to: Destination) {
    let s = d.sections();
    let first = rank(d, heads[0]);
    for (i, h) in heads.iter().enumerate() {
        assert_eq!(
            s[first + i],
            *h,
            "the sections moved are not shown in their order"
        );
    }
    match to {
        Destination::Before(t) => assert_eq!(s[first + heads.len()], t, "not right before"),
        Destination::End => assert_eq!(first + heads.len(), s.len(), "not last"),
    }
}

/// A base of `n` paragraphs where two of them, `y0` and `y1`, were moved to the end: the gap of the
/// end of the list holds two positions, and a move right before `y1` puts its position between
/// theirs. Its snapshot, its heads, `y0`, `y1`.
fn gap_with_two_positions(n: usize) -> (Vec<u8>, Vec<Id>, Id, Id) {
    let (mut d, h) = numbered(n);
    let (y0, y1) = (h[0], h[1]);
    mv(&mut d, &[y0], Destination::End);
    mv(&mut d, &[y1], Destination::End);
    d.clear_undo();
    sound(&d).unwrap();
    (d.snapshot(), h, y0, y1)
}

// ----- moves into one place of one gap, from several replicas at once ---------------------------

/// Three replicas each move sections, one after another, right before the section they moved last,
/// starting right before `y1`: every position goes between `y0`'s and the one put last, so the
/// labels there halve at every move and run out of room many times (each replica makes 60). They
/// do it at once (none sees another's), one of them also aborting moves in the middle, undoing and
/// redoing some; then the updates are delivered in every order, with a reload in the middle.
#[test]
fn moves_into_one_place_of_one_gap_from_three_replicas() {
    let (base, h, _y0, y1) = gap_with_two_positions(12);
    let movers: [&[Id]; 3] = [&h[2..5], &h[5..8], &h[8..11]];
    let mut docs: Vec<Doc> = (0..3).map(|i| load(&base, 2 + i as u64)).collect();
    for (r, d) in docs.iter_mut().enumerate() {
        let mut last = y1;
        for i in 0..60usize {
            let x = movers[r][i % 3];
            let before = last;
            if r == 1 && i % 7 == 3 {
                // (A move taken back with its transaction: its positions were put last and go first.)
                let mut t = d.transact();
                t.move_sections(&[x], Destination::Before(last)).unwrap();
                t.abort();
                sound(d).unwrap();
            }
            mv(d, &[x], Destination::Before(last));
            moved_where_asked(d, &[x], Destination::Before(last));
            last = x;
            if r == 2 && i % 9 == 8 {
                d.undo().unwrap();
                sound(d).unwrap();
                d.redo().unwrap();
                moved_where_asked(d, &[x], Destination::Before(before));
            }
        }
        sound(d).unwrap();
    }
    let updates: Vec<Vec<u8>> = docs
        .iter()
        .map(|d| d.export_since(&load(&base, 60).version()))
        .collect();
    let met = meet(&mut docs);
    every_order(&base, &updates, &met);
}

/// The same place of one gap, written by two replicas at once while each also undoes its moves and
/// redoes them one at a time, and a third replica moves the sections the two move to the end
/// (another gap) at the same time: undos and redos write the keys back, positions stay. Every
/// order, with a reload.
#[test]
fn moves_into_one_place_with_undos_and_redos() {
    let (base, h, _y0, y1) = gap_with_two_positions(10);
    let mut a = load(&base, 2);
    let mut b = load(&base, 3);
    let mut c = load(&base, 4);
    let mut la = y1;
    let mut lb = y1;
    for i in 0..50usize {
        let xa = h[2 + i % 3];
        let xb = h[5 + i % 3];
        mv(&mut a, &[xa], Destination::Before(la));
        la = xa;
        mv(&mut b, &[xb], Destination::Before(lb));
        lb = xb;
        if i % 5 == 4 {
            for _ in 0..3 {
                a.undo().unwrap();
            }
            sound(&a).unwrap();
            for _ in 0..2 {
                a.redo().unwrap();
            }
            sound(&a).unwrap();
        }
        if i % 11 == 10 {
            b.undo().unwrap();
            b.undo().unwrap();
            sound(&b).unwrap();
        }
        if i % 13 == 0 {
            mv(&mut c, &[h[2 + i % 6]], Destination::End);
        }
    }
    for d in [&a, &b, &c] {
        sound(d).unwrap();
    }
    let v0 = load(&base, 60).version();
    let updates: Vec<Vec<u8>> = [&a, &b, &c].iter().map(|d| d.export_since(&v0)).collect();
    let mut docs = vec![a, b, c];
    let met = meet(&mut docs);
    every_order(&base, &updates, &met);
}

/// Two replicas write into one place of one gap at once, each having relabelled its list many
/// times, then meet; then each goes on writing into the same place, now between positions of the
/// other's, again at once, and meets again. The second round is delivered in every order to a
/// replica that holds the first round, loaded from a snapshot (so its labels came in another
/// order than either writer's).
#[test]
fn two_rounds_into_one_place_after_a_meeting() {
    let (base, h, _y0, y1) = gap_with_two_positions(9);
    let mut a = load(&base, 2);
    let mut b = load(&base, 3);
    let (mut la, mut lb) = (y1, y1);
    for i in 0..45usize {
        let xa = h[2 + i % 3];
        let xb = h[5 + i % 3];
        mv(&mut a, &[xa], Destination::Before(la));
        la = xa;
        mv(&mut b, &[xb], Destination::Before(lb));
        lb = xb;
    }
    let mut docs = vec![a, b];
    meet(&mut docs);
    let mid = docs[0].snapshot();
    let v1 = docs[0].version();
    let mut b = docs.pop().unwrap();
    let mut a = docs.pop().unwrap();
    // (Each moves right before the section the other moved last in the first round, and then
    // before its own last.)
    let (mut la, mut lb) = (lb, la);
    for i in 0..45usize {
        let xa = h[2 + (i + 1) % 3];
        let xb = h[5 + (i + 2) % 3];
        if xa != la {
            mv(&mut a, &[xa], Destination::Before(la));
            moved_where_asked(&a, &[xa], Destination::Before(la));
            la = xa;
        }
        if xb != lb {
            mv(&mut b, &[xb], Destination::Before(lb));
            moved_where_asked(&b, &[xb], Destination::Before(lb));
            lb = xb;
        }
    }
    let updates = vec![a.export_since(&v1), b.export_since(&v1)];
    let mut docs = vec![a, b];
    let met = meet(&mut docs);
    every_order(&mid, &updates, &met);
}

// ----- sections made at one place by several replicas at once ------------------------------------

/// In a document whose list's order is kept (a section was moved), three replicas press Enter
/// again and again at one place inside one paragraph at once (each new head right before the one
/// made before it: the labels of the list's order halve there and run out of room many times), one
/// of them also undoing some of its splits and redoing them, and typing into the new paragraphs.
/// Every order, with a reload.
#[test]
fn sections_made_at_one_place_by_three_replicas() {
    let (mut base, h) = paragraphs(&["abcdef", "ghijkl", "mnopqr"]);
    mv(&mut base, &[h[1]], Destination::Before(h[0]));
    base.clear_undo();
    let snap = base.snapshot();
    let mut docs: Vec<Doc> = (0..3).map(|i| load(&snap, 2 + i as u64)).collect();
    for (r, d) in docs.iter_mut().enumerate() {
        // (Inside "abcdef", shown second: "ghijkl" was moved before it.)
        for i in 0..45usize {
            let at = d.position_of(h[0]).unwrap().pos + 1 + 3;
            let new = d
                .transact()
                .insert_head(at, &[], InsertMarks::Exact(&[]))
                .unwrap();
            d.close_group();
            if i % 4 == 0 {
                let p = d.position_of(new).unwrap().pos + 1;
                d.transact()
                    .insert(p, &format!("{r}"), InsertMarks::Exact(&[]))
                    .unwrap();
                d.close_group();
            }
            if r == 0 && i % 6 == 5 {
                d.undo().unwrap();
                d.undo().unwrap();
                sound(d).unwrap();
                d.redo().unwrap();
            }
        }
        sound(d).unwrap();
    }
    let v0 = load(&snap, 60).version();
    let updates: Vec<Vec<u8>> = docs.iter().map(|d| d.export_since(&v0)).collect();
    let met = meet(&mut docs);
    assert!(
        met.para.iter().any(|p| p.starts_with("abc")),
        "{:?}",
        met.para
    );
    every_order(&snap, &updates, &met);
}

/// Sections made at one place by two replicas, and at the same time moves of those sections by a
/// third into one place of one gap: the list's order and a gap's positions both labelled again in
/// one import. Every order, with a reload.
#[test]
fn sections_made_and_moved_at_one_place_at_once() {
    let (base, h, _y0, y1) = gap_with_two_positions(6);
    let mut a = load(&base, 2);
    let mut b = load(&base, 3);
    let mut c = load(&base, 4);
    for d in [&mut a, &mut b] {
        for _ in 0..40 {
            let at = d.position_of(h[3]).unwrap().pos + 2;
            d.transact()
                .insert_head(at, &[], InsertMarks::Exact(&[]))
                .unwrap();
            d.close_group();
        }
    }
    let mut last = y1;
    for i in 0..40usize {
        let x = h[2 + i % 3];
        mv(&mut c, &[x], Destination::Before(last));
        last = x;
    }
    let v0 = load(&base, 60).version();
    let updates: Vec<Vec<u8>> = [&a, &b, &c].iter().map(|d| d.export_since(&v0)).collect();
    let mut docs = vec![a, b, c];
    let met = meet(&mut docs);
    every_order(&base, &updates, &met);
}

// ----- moves of many sections: their heads' order, a head twice, heads not there -----------------

/// What crafts an update by hand (FORMAT.md): moves, undos.
struct Craft {
    peers: Vec<u64>,
    ops: Vec<u8>,
    n: u64,
}

impl Craft {
    fn new(peers: &[u64]) -> Craft {
        Craft {
            peers: peers.to_vec(),
            ops: Vec::new(),
            n: 0,
        }
    }
    fn vi(&mut self, mut v: u64) {
        loop {
            let b = (v & 0x7f) as u8;
            v >>= 7;
            if v == 0 {
                self.ops.push(b);
                return;
            }
            self.ops.push(b | 0x80);
        }
    }
    fn peer(&self, p: u64) -> u64 {
        self.peers.iter().position(|x| *x == p).expect("listed") as u64
    }
    fn id(&mut self, id: Option<Id>) {
        match id {
            None => self.vi(0),
            Some(id) => {
                let i = self.peer(id.peer.get());
                self.vi(i + 1);
                self.vi(id.counter);
            }
        }
    }
    #[allow(clippy::too_many_arguments)]
    fn move_op(
        &mut self,
        peer: u64,
        counter: u64,
        lamport: u64,
        heads: &[Id],
        prefix: &[Id],
        gap: Option<Id>,
        left: Option<Id>,
        right: Option<Id>,
    ) {
        self.ops.push(13);
        let i = self.peer(peer);
        self.vi(i);
        self.vi(counter);
        self.vi(lamport);
        self.vi(heads.len() as u64);
        for h in heads {
            self.id(Some(*h));
        }
        self.vi(prefix.len() as u64);
        for p in prefix {
            self.id(Some(*p));
        }
        self.id(gap);
        self.id(left);
        self.id(right);
        self.n += 1;
    }
    /// An undo of peer `peer`'s own counters: (counter, length, count) runs.
    fn undo_op(&mut self, peer: u64, counter: u64, lamport: u64, runs: &[(u64, u64, u64)]) {
        self.ops.push(7);
        let i = self.peer(peer);
        self.vi(i);
        self.vi(counter);
        self.vi(lamport);
        self.vi(runs.len() as u64);
        for &(c, l, n) in runs {
            self.vi(c);
            self.vi(l);
            self.vi(n);
        }
        self.n += 1;
    }
    fn bytes(&self) -> Vec<u8> {
        let mut out = b"RTCU".to_vec();
        let mut w = Craft::new(&[]);
        w.vi(3);
        out.extend(w.ops);
        out.extend(8u64.to_le_bytes());
        let mut w = Craft::new(&[]);
        w.vi(0);
        w.vi(0);
        w.vi(self.peers.len() as u64);
        for p in &self.peers {
            w.vi(*p);
        }
        w.vi(self.n);
        out.extend(w.ops);
        out.extend(&self.ops);
        out
    }
}

/// A move whose heads are not in the order of their ids shows them in its own order (a head's
/// place in the move is found by a search over the heads sorted by id, and the choice the move
/// makes for it is named by that place): locally, and at another replica, through its undo and its
/// redo, in every order of delivery, with a reload. And the same move crafted by another peer.
#[test]
fn a_move_whose_heads_are_not_in_the_order_of_their_ids() {
    let (base, h) = numbered(9);
    let snap = base.snapshot();
    let named = [h[6], h[1], h[4], h[8], h[0], h[3]];
    // Made by a writer.
    let mut a = load(&snap, 2);
    let mut b = load(&snap, 3);
    let v0 = a.version();
    mv(&mut a, &named, Destination::Before(h[2]));
    moved_where_asked(&a, &named, Destination::Before(h[2]));
    let after_move = a.export_since(&v0);
    let v1 = a.version();
    a.undo().unwrap();
    assert_eq!(a.sections(), h, "the undo gives the order back");
    let after_undo = a.export_since(&v1);
    let v2 = a.version();
    a.redo().unwrap();
    moved_where_asked(&a, &named, Destination::Before(h[2]));
    let after_redo = a.export_since(&v2);
    for u in [&after_move, &after_undo, &after_redo] {
        b.import(u).unwrap();
        sound(&b).unwrap();
    }
    assert_eq!(shown(&a), shown(&b));
    // (In every order: the undo and the redo wait for the move.)
    every_order(&snap, &[after_move, after_undo, after_redo], &shown(&a));
    // Crafted by peer 9, with its undo and redo: the same order.
    let mut c = Craft::new(&[1, 9]);
    c.move_op(9, 0, 1_000, &named, &[], None, None, None);
    let mv9 = c.bytes();
    let mut c = Craft::new(&[1, 9]);
    c.move_op(9, 0, 1_000, &named, &[], None, None, None);
    c.undo_op(9, named.len() as u64, 1_100, &[(0, named.len() as u64, 1)]);
    let undo9 = c.bytes();
    let mut d = load(&snap, 4);
    d.import(&mv9).unwrap();
    sound(&d).unwrap();
    moved_where_asked(&d, &named, Destination::End);
    d.import(&undo9).unwrap();
    sound(&d).unwrap();
    assert_eq!(d.sections(), h, "the crafted undo gives the order back");
}

/// A crafted move that names a head twice is refused whole (FORMAT.md), and nothing of its update
/// is taken; one that names heads that do not exist yet waits for them and takes effect when they
/// come, in either order; one that names an element that is no head (a plain embed, a character)
/// has no effect, nor does one whose gap is no head, and none of them panics.
#[test]
fn moves_with_a_head_twice_heads_not_there_and_no_heads() {
    let (base, h) = numbered(5);
    let snap = base.snapshot();
    // A head twice, also among others, also as the last of many.
    for heads in [
        vec![h[1], h[1]],
        vec![h[0], h[2], h[0]],
        (0..5).map(|i| h[i]).chain([h[4]]).collect::<Vec<Id>>(),
    ] {
        let mut c = Craft::new(&[1, 9]);
        c.move_op(9, 0, 1_000, &heads, &[], None, None, None);
        let mut d = load(&snap, 2);
        let before = shown(&d);
        let v = d.version();
        assert!(
            d.import(&c.bytes()).is_err(),
            "a head named twice is refused"
        );
        assert_eq!(shown(&d), before);
        assert_eq!(d.version(), v);
        sound(&d).unwrap();
    }
    // Heads of peer 3 that do not exist yet: the move waits, then takes effect.
    let mut w = load(&snap, 3);
    let v0 = w.version();
    let mut made = Vec::new();
    for _ in 0..3 {
        let at = w.len();
        made.push(
            w.transact()
                .insert_head(at, &[], InsertMarks::Exact(&[]))
                .unwrap(),
        );
        w.close_group();
    }
    let heads_update = w.export_since(&v0);
    let named = [made[2], h[3], made[0], h[0]];
    let mut c = Craft::new(&[1, 3, 9]);
    c.move_op(9, 0, 1_000, &named, &[], Some(h[1]), None, None);
    let moved = c.bytes();
    let mut results = Vec::new();
    for first in [true, false] {
        let mut d = load(&snap, 4);
        if first {
            let r = d.import(&moved).unwrap();
            assert_eq!(r.pending, 1, "the move waits for its heads");
            sound(&d).unwrap();
            d.import(&heads_update).unwrap();
        } else {
            d.import(&heads_update).unwrap();
            d.import(&moved).unwrap();
        }
        sound(&d).unwrap();
        moved_where_asked(&d, &named, Destination::Before(h[1]));
        results.push(shown(&d));
    }
    assert_eq!(results[0], results[1]);
    // An element that is no head among the heads, a gap that is no head: no effect.
    let mut t = load(&snap, 5);
    let v5 = t.version();
    let plain = t
        .transact()
        .insert_embed(1, &[], InsertMarks::Exact(&[]))
        .unwrap();
    t.close_group();
    let embed_update = t.export_since(&v5);
    let ch = t.elem_at(2).unwrap();
    for (heads, gap) in [
        (vec![h[2], plain], None),
        (vec![ch, h[3]], None),
        (vec![h[2]], Some(plain)),
        (vec![h[2]], Some(ch)),
    ] {
        let mut c = Craft::new(&[1, 5, 9]);
        c.move_op(9, 0, 1_000, &heads, &[], gap, None, None);
        let mut d = load(&snap, 6);
        d.import(&embed_update).unwrap();
        let before = shown(&d);
        d.import(&c.bytes()).unwrap();
        sound(&d).unwrap();
        assert_eq!(
            shown(&d),
            before,
            "a move with what is no head has no effect"
        );
    }
}

/// A writer's move that names a head twice, or names the head it goes before, is refused and
/// changes nothing, also with many heads and with the duplicate last; one that names no head
/// does nothing.
#[test]
fn a_local_move_that_names_a_head_twice_is_refused() {
    let (d0, h) = numbered(40);
    let snap = d0.snapshot();
    let mut d = load(&snap, 2);
    let before = shown(&d);
    let v = d.version();
    let mut many: Vec<Id> = h[..30].to_vec();
    many.push(h[17]);
    for (heads, to) in [
        (vec![h[3], h[3]], Destination::End),
        (many.clone(), Destination::Before(h[35])),
        (vec![h[1], h[2]], Destination::Before(h[2])),
        (h[..39].to_vec(), Destination::Before(h[5])),
    ] {
        let r = d.transact().move_sections(&heads, to);
        assert!(matches!(r, Err(iw_crdt::Error::NotAHead(_))), "{:?}", r);
        d.close_group();
        assert_eq!(shown(&d), before);
        assert_eq!(d.version(), v);
        sound(&d).unwrap();
    }
    d.transact().move_sections(&[], Destination::End).unwrap();
    assert_eq!(d.version(), v);
}

/// A small generator of numbers (splitmix64), so that a run is told by its seed.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }
    fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }
    fn chance(&mut self, p: f64) -> bool {
        (self.next() >> 11) as f64 / (1u64 << 53) as f64 <= p
    }
}

/// A chain of crafted moves: its gap, its left origin, the first position of its last move, how
/// many more.
type Chain = (usize, Option<Id>, Id, usize);

/// One session of crafted moves (seed `seed`, `ops` operations): three crafted peers (7, 8, 9)
/// move the sections of a document of eight paragraphs into gaps (the end, or right before a
/// head), with origins among the positions made so far in that gap (mostly; any position or a
/// head sometimes, which a writer never names), chains of moves each right before the one made last
/// with one left origin (where the labels run out of room), undos of their own earlier moves and
/// heads that are no heads. Each operation is an update of its own; two replicas take them in two
/// random orders (an operation waits for its causes), one of them loaded again from its snapshot
/// now and then, each checked by the crate after every import: they agree at the end.
fn crafted_session(seed: u64, ops: usize) -> Result<(), String> {
    let (base, h) = numbered(8);
    let snap = base.snapshot();
    let mut rng = Rng(seed);
    let peers = [7u64, 8, 9];
    let mut next = [0u64; 3];
    // Positions made so far in each gap (the index of the gap: 0 the end, 1 + i before h[i]).
    let mut made: Vec<Vec<Id>> = vec![Vec::new(); 9];
    let mut chain: Vec<Option<Chain>> = vec![None; 3];
    let mut moves_of: Vec<Vec<(u64, u64)>> = vec![Vec::new(); 3];
    let mut undo_count: Vec<std::collections::HashMap<u64, u64>> = vec![Default::default(); 3];
    let mut updates: Vec<Vec<u8>> = Vec::new();
    for step in 0..ops {
        let p = rng.below(3);
        let peer = peers[p];
        let counter = next[p];
        let lamport = 1_000 + step as u64;
        let mut c = Craft::new(&[1, 7, 8, 9]);
        if rng.chance(0.12) && !moves_of[p].is_empty() {
            // An undo (or a redo: the next count) of one of its own moves.
            let (mc, mk) = moves_of[p][rng.below(moves_of[p].len())];
            let n = undo_count[p].entry(mc).or_insert(0);
            *n += 1;
            c.undo_op(peer, counter, lamport, &[(mc, mk, *n)]);
            next[p] += 1;
            updates.push(c.bytes());
            continue;
        }
        let k = 1 + rng.below(3);
        let mut heads: Vec<Id> = Vec::new();
        while heads.len() < k {
            let x = h[rng.below(8)];
            if !heads.contains(&x) {
                heads.push(x);
            }
        }
        if rng.chance(0.03) {
            // An element that is no head: the first character of a paragraph.
            heads[0] = pid(1, h[rng.below(8)].counter + 1);
        }
        let (g, left, right) = match chain[p] {
            Some((g, left, right, _)) if rng.chance(0.95) => (g, left, Some(right)),
            _ => {
                let g = if rng.chance(0.5) { 0 } else { 1 + rng.below(8) };
                let list = &made[g];
                let pick = |rng: &mut Rng| -> Option<Id> {
                    if list.is_empty() || rng.chance(0.25) {
                        None
                    } else {
                        Some(list[rng.below(list.len())])
                    }
                };
                let (mut left, mut right) = (pick(&mut rng), pick(&mut rng));
                if rng.chance(0.05) {
                    // What no writer names: a position of another gap, a head.
                    let other = &made[rng.below(9)];
                    if !other.is_empty() {
                        left = Some(other[rng.below(other.len())]);
                    } else {
                        right = Some(h[rng.below(8)]);
                    }
                }
                (g, left, right)
            }
        };
        let gap = if g == 0 { None } else { Some(h[g - 1]) };
        c.move_op(peer, counter, lamport, &heads, &[], gap, left, right);
        next[p] += k as u64;
        moves_of[p].push((counter, k as u64));
        for i in 0..k as u64 {
            made[g].push(pid(peer, counter + i));
        }
        // (The next one of a chain goes right before this one's first position; a new chain is
        // 3, 40 or 80 moves long, so that some run past where the labels between two positions
        // run out of room, about 32 halvings.)
        chain[p] = match chain[p] {
            Some((cg, cl, _, more)) if cg == g && cl == left && more > 0 => {
                Some((g, left, pid(peer, counter), more - 1))
            }
            _ if rng.chance(0.7) => Some((g, left, pid(peer, counter), [3, 40, 80][rng.below(3)])),
            _ => None,
        };
        updates.push(c.bytes());
    }
    let mut results = Vec::new();
    for r in 0..2u64 {
        let mut order: Vec<usize> = (0..updates.len()).collect();
        if r == 1 {
            for i in (1..order.len()).rev() {
                let j = rng.below(i + 1);
                order.swap(i, j);
            }
        }
        let mut d = load(&snap, 2 + r);
        for (n, &i) in order.iter().enumerate() {
            d.import(&updates[i])
                .map_err(|e| format!("seed {seed}: import: {e:?}"))?;
            sound(&d).map_err(|e| format!("seed {seed}, order {r}, after {n}: {e}"))?;
            if rng.chance(0.03) {
                d = load(&d.snapshot(), 2 + r);
                sound(&d).map_err(|e| format!("seed {seed}, order {r}, reloaded: {e}"))?;
            }
        }
        if d.pending().ops != 0 {
            return Err(format!("seed {seed}: operations still wait"));
        }
        results.push(shown(&d));
    }
    if results[0] != results[1] {
        return Err(format!(
            "seed {seed}: two orders differ: {:?} against {:?}",
            results[0].sections, results[1].sections
        ));
    }
    Ok(())
}

#[test]
fn crafted_moves_in_any_order() {
    let mut failed = Vec::new();
    for seed in 1..=40u64 {
        if let Err(e) = crafted_session(seed, 150) {
            failed.push(e);
        }
    }
    assert!(failed.is_empty(), "{failed:#?}");
}

/// The same at length (`CRDT_SESSIONS`, `CRDT_SEED`, `CRDT_STEPS`), in release.
#[test]
#[ignore = "long: CRDT_SESSIONS=20000 CRDT_SEED=1 cargo test -p iw-crdt --release --test attacked8 -- --ignored --nocapture crafted_moves_in_any_order_long"]
fn crafted_moves_in_any_order_long() {
    let env = |k: &str, d: u64| {
        std::env::var(k)
            .ok()
            .and_then(|s| s.parse().ok())
            .unwrap_or(d)
    };
    let n = env("CRDT_SESSIONS", 2_000);
    let from = env("CRDT_SEED", 1);
    let steps = env("CRDT_STEPS", 300) as usize;
    let mut failed = Vec::new();
    for seed in from..from + n {
        if let Err(e) = crafted_session(seed, steps) {
            println!("{e}");
            failed.push(seed);
        }
    }
    println!(
        "{} of {n} sessions failed from seed {from}: {failed:?}",
        failed.len()
    );
    assert!(failed.is_empty());
}

// ----- crafted moves into one gap ------------------------------------------------------------------

/// Crafted moves into one gap that a writer would not make, many of them, between two positions
/// (where the labels run out of room): with origins no writer makes (the right origin's own left
/// origin between the two, the left origin's own right origin between them), origins that are
/// positions of another gap, origins that are no positions, a left origin after the right one, and
/// moves of two peers each before the other's last one. No panic, the crate's checks hold, and two
/// replicas that take the moves in two orders agree.
#[test]
fn crafted_moves_into_one_place_between_two_positions() {
    let (base, h) = numbered(6);
    let snap = base.snapshot();
    let mut c = Craft::new(&[1, 8, 9]);
    // Peer 9: two positions in the gap of the end, then 300 moves each right before the last one,
    // after the first: the labels between the two halve until there is no room.
    c.move_op(9, 0, 100, &[h[0]], &[], None, None, None);
    c.move_op(9, 1, 101, &[h[1]], &[], None, Some(pid(9, 0)), None);
    let mut right = pid(9, 1);
    for i in 0..300u64 {
        let n = 2 + i;
        c.move_op(
            9,
            n,
            102 + i,
            &[h[2 + (i % 3) as usize]],
            &[],
            None,
            Some(pid(9, 0)),
            Some(right),
        );
        right = pid(9, n);
    }
    let nine = c.bytes();
    // Peer 8, at the same time (it saw only the first two): its own run between the same two.
    let mut c8 = Craft::new(&[1, 8, 9]);
    let mut right = pid(9, 1);
    for i in 0..300u64 {
        c8.move_op(
            8,
            i,
            102 + i,
            &[h[2 + ((i + 1) % 4) as usize]],
            &[],
            None,
            Some(pid(9, 0)),
            Some(right),
        );
        right = pid(8, i);
    }
    // Then moves no writer makes, and moves with origins of another gap or none at all.
    let k = 300u64;
    // (Peer 9's run is put each before the last: in the list p9.0, p9.301, p9.300, ..., p9.2, p9.1.)
    let odd: Vec<(Option<Id>, Option<Id>, Option<Id>)> = vec![
        // The right origin's own left origin, p9.0, is the left one: a writer makes it.
        (None, Some(pid(9, 0)), Some(pid(9, 150))),
        // The left origin's own right origin, p9.199, strictly between the two: no writer makes it.
        (None, Some(pid(9, 200)), Some(pid(9, 100))),
        // The left origin after the right one.
        (None, Some(pid(9, 100)), Some(pid(9, 200))),
        // An origin that is no position.
        (None, Some(h[3]), None),
        // Origins of the end's gap given to the gap of h[5].
        (Some(h[5]), Some(pid(9, 0)), Some(pid(9, 1))),
        // The right origin's own left origin, p9.0, strictly between the start and p9.1.
        (None, None, Some(pid(9, 1))),
        // The left origin's own right origin, p9.4, strictly between p9.5 and the end.
        (None, Some(pid(9, 5)), None),
        // A writer's: right after p9.0, before every other.
        (None, Some(pid(9, 0)), Some(pid(9, 301))),
    ];
    for (i, (gap, l, r)) in odd.iter().enumerate() {
        c8.move_op(8, k + i as u64, 500 + i as u64, &[h[4]], &[], *gap, *l, *r);
    }
    let eight_needs_nine_first_two = c8.bytes();
    let mut x = load(&snap, 2);
    x.import(&nine).unwrap();
    x.import(&eight_needs_nine_first_two).unwrap();
    sound(&x).unwrap();
    let mut y = load(&snap, 3);
    let r = y.import(&eight_needs_nine_first_two).unwrap();
    assert!(r.pending > 0, "peer 8's moves wait for peer 9's positions");
    y = load(&y.snapshot(), 3);
    y.import(&nine).unwrap();
    sound(&y).unwrap();
    assert_eq!(shown(&x), shown(&y));
}

/// Two peers' crafted runs of moves into one place of one gap, each before its own last one, both
/// between the same two positions, taken in turns (one of each, then again) by one replica and one
/// after the other by another: the scan puts each run together and the two runs in the order of
/// their first positions' ids, whatever the labels were when each came. 2,000 moves of each.
#[test]
fn two_crafted_runs_into_one_place_taken_in_turns() {
    let (base, h) = numbered(5);
    let snap = base.snapshot();
    let n = 2_000u64;
    let run = |peer: u64, first: u64| -> Vec<Vec<u8>> {
        let mut out = Vec::new();
        let mut right = pid(9, 1);
        for i in 0..n {
            let mut c = Craft::new(&[1, 7, 8, 9]);
            // (Each update carries what it needs: the two positions, then its own last move.)
            if i == 0 {
                c.move_op(9, 0, 100, &[h[0]], &[], None, None, None);
                c.move_op(9, 1, 101, &[h[1]], &[], None, Some(pid(9, 0)), None);
            }
            c.move_op(
                peer,
                first + i,
                200 + i,
                &[h[2 + (i % 3) as usize]],
                &[],
                None,
                Some(pid(9, 0)),
                Some(right),
            );
            right = pid(peer, first + i);
            out.push(c.bytes());
        }
        out
    };
    let a = run(7, 0);
    let b = run(8, 0);
    let mut turns = load(&snap, 2);
    for i in 0..n as usize {
        turns.import(&a[i]).unwrap();
        turns.import(&b[i]).unwrap();
        if i == n as usize / 2 {
            turns = load(&turns.snapshot(), 2);
        }
    }
    sound(&turns).unwrap();
    let mut runs = load(&snap, 3);
    for u in b.iter().chain(a.iter()) {
        runs.import(u).unwrap();
    }
    sound(&runs).unwrap();
    assert_eq!(shown(&turns), shown(&runs));
}

// ----- writers aimed at one place: a property test -----------------------------------------------

/// One session of writers aimed at the places where labels run out of room (seed `seed`, `steps`
/// steps): three replicas of a document of twelve paragraphs, two of them moved to the end first,
/// each replica moving its own sections one after another right before the one it moved last
/// (starting before the second of the two), pressing Enter again and again at one place of one
/// paragraph, typing into new paragraphs, undoing and redoing, aborting transactions with moves and
/// splits in them, taking some of the others' updates now and then, and loading itself again from
/// its snapshot. Every replica is held against the crate's checks after every step, every local
/// move against what it asked; at the end they meet and agree.
fn aimed_writers_session(seed: u64, steps: usize) -> Result<(), String> {
    let (snap, h, _y0, y1) = gap_with_two_positions(12);
    let mut rng = Rng(seed);
    let mut docs: Vec<Doc> = (0..3).map(|i| load(&snap, 2 + i as u64)).collect();
    let movers: [[Id; 3]; 3] = [[h[2], h[3], h[4]], [h[5], h[6], h[7]], [h[8], h[9], h[10]]];
    // (Enter is pressed in h[11]'s paragraph or in one of the movers', after its first character.)
    let at_place = [h[11], h[3], h[7]][(seed % 3) as usize];
    let mut last = [y1; 3];
    let mut turn = [0usize; 3];
    let mut sent: Vec<VersionVector> = vec![load(&snap, 60).version(); 3];
    let ctx =
        |r: usize, step: usize, e: String| format!("seed {seed}, replica {r}, step {step}: {e}");
    for step in 0..steps {
        let r = rng.below(3);
        let d = &mut docs[r];
        match rng.below(100) {
            0..=39 => {
                let mut x = movers[r][turn[r] % 3];
                turn[r] += 1;
                if x == last[r] {
                    x = movers[r][turn[r] % 3];
                    turn[r] += 1;
                }
                let to = Destination::Before(last[r]);
                if rng.chance(0.1) {
                    let mut t = d.transact();
                    t.move_sections(&[x], to)
                        .map_err(|e| ctx(r, step, format!("{e:?}")))?;
                    t.abort();
                } else {
                    d.transact()
                        .move_sections(&[x], to)
                        .map_err(|e| ctx(r, step, format!("{e:?}")))?;
                    d.close_group();
                    // (Among the sections whose heads are shown: an undone split of the moved
                    // paragraph's text goes with it, unseen.)
                    let s: Vec<Id> = d
                        .sections()
                        .into_iter()
                        .filter(|y| d.position_of(*y).is_some_and(|p| p.visible))
                        .collect();
                    let i = s.iter().position(|y| *y == x).unwrap();
                    if s.get(i + 1) != Some(&last[r]) {
                        return Err(ctx(r, step, "a move is not shown where it asked".into()));
                    }
                    last[r] = x;
                }
            }
            40..=64 => {
                let Some(p) = d.position_of(at_place) else {
                    continue;
                };
                let at = p.pos + 2;
                if at > d.len() {
                    continue;
                }
                if rng.chance(0.1) {
                    let mut t = d.transact();
                    t.insert_head(at, &[], InsertMarks::Exact(&[]))
                        .map_err(|e| ctx(r, step, format!("{e:?}")))?;
                    t.abort();
                } else {
                    let new = d
                        .transact()
                        .insert_head(at, &[], InsertMarks::Exact(&[]))
                        .map_err(|e| ctx(r, step, format!("{e:?}")))?;
                    if rng.chance(0.5) {
                        d.close_group();
                    }
                    if rng.chance(0.3) {
                        let q = d.position_of(new).unwrap().pos + 1;
                        d.transact()
                            .insert(q, &format!("{r}"), InsertMarks::Exact(&[]))
                            .map_err(|e| ctx(r, step, format!("{e:?}")))?;
                    }
                    d.close_group();
                }
            }
            65..=76 => {
                d.undo().map_err(|e| ctx(r, step, format!("{e:?}")))?;
            }
            77..=86 => {
                d.redo().map_err(|e| ctx(r, step, format!("{e:?}")))?;
            }
            87..=94 => {
                // Another replica's news: what it made since this one last took from it.
                let from = (r + 1 + rng.below(2)) % 3;
                let u = docs[from].export_since(&sent[r]);
                docs[r]
                    .import(&u)
                    .map_err(|e| ctx(r, step, format!("{e:?}")))?;
                let v = docs[r].version();
                sent[r] = v;
            }
            _ => {
                let s = docs[r].snapshot();
                docs[r] = load(&s, 2 + r as u64);
            }
        }
        sound(&docs[r]).map_err(|e| ctx(r, step, e))?;
    }
    let first = shown(&{
        let mut all = docs;
        meet(&mut all);
        all.swap_remove(0)
    });
    if first.sections.is_empty() {
        return Err(format!("seed {seed}: no section"));
    }
    Ok(())
}

#[test]
fn aimed_writers_in_any_order() {
    let mut failed = Vec::new();
    // (400 steps: about 33 splits at one place by each replica, past where the labels of the list's
    // order between two heads run out of room.)
    for seed in 1..=8u64 {
        if let Err(e) = aimed_writers_session(seed, 400) {
            failed.push(e);
        }
    }
    assert!(failed.is_empty(), "{failed:#?}");
}

/// The same at length (`CRDT_SESSIONS`, `CRDT_SEED`, `CRDT_STEPS`), in release.
#[test]
#[ignore = "long: CRDT_SESSIONS=5000 CRDT_SEED=1 cargo test -p iw-crdt --release --test attacked8 -- --ignored --nocapture aimed_writers_in_any_order_long"]
fn aimed_writers_in_any_order_long() {
    let env = |k: &str, d: u64| {
        std::env::var(k)
            .ok()
            .and_then(|s| s.parse().ok())
            .unwrap_or(d)
    };
    let n = env("CRDT_SESSIONS", 1_000);
    let from = env("CRDT_SEED", 1);
    let steps = env("CRDT_STEPS", 400) as usize;
    let mut failed = Vec::new();
    for seed in from..from + n {
        if let Err(e) = aimed_writers_session(seed, steps) {
            println!("{e}");
            failed.push(seed);
        }
    }
    println!(
        "{} of {n} sessions failed from seed {from}: {failed:?}",
        failed.len()
    );
    assert!(failed.is_empty());
}

// ----- time: a move of many sections, its undo and its redo ------------------------------------

/// What `run(size)` measures for each of `sizes`, each the least of `reps` runs taken in turns.
fn fastest_of<const N: usize>(
    reps: usize,
    sizes: &[u64],
    mut run: impl FnMut(u64) -> [f64; N],
) -> Vec<[f64; N]> {
    let mut best = vec![[f64::MAX; N]; sizes.len()];
    for _ in 0..reps {
        for (b, &n) in best.iter_mut().zip(sizes) {
            for (x, y) in b.iter_mut().zip(run(n)) {
                *x = x.min(y);
            }
        }
    }
    best
}

/// The slope of the least-squares line through (log size, log seconds): 1 in proportion, 2 the
/// square.
fn growth(points: &[(f64, f64)]) -> f64 {
    let n = points.len() as f64;
    let mx = points.iter().map(|p| p.0.ln()).sum::<f64>() / n;
    let my = points.iter().map(|p| p.1.max(1e-9).ln()).sum::<f64>() / n;
    let sxy: f64 = points
        .iter()
        .map(|p| (p.0.ln() - mx) * (p.1.max(1e-9).ln() - my))
        .sum();
    let sxx: f64 = points.iter().map(|p| (p.0.ln() - mx).powi(2)).sum();
    sxy / sxx
}

const SQUARE: f64 = 1.5;

/// A move of every section of a document of `n` sections (in the reverse order) made by a writer,
/// its undo and its redo, here and at another replica that takes each as an update: seconds of the
/// writer's move, the other replica's import of it, the writer's undo, the import of the undo, the
/// writer's redo, the import of the redo.
fn a_move_of_every_section(snap: &[u8], h: &[Id]) -> [f64; 6] {
    let mut d = load(snap, 2);
    let mut r = load(snap, 3);
    let rev: Vec<Id> = h.iter().rev().copied().collect();
    let mut out = [0.0; 6];
    let v = d.version();
    let t = std::time::Instant::now();
    mv(&mut d, &rev, Destination::End);
    out[0] = t.elapsed().as_secs_f64();
    let u = d.export_since(&v);
    let t = std::time::Instant::now();
    r.import(&u).unwrap();
    out[1] = t.elapsed().as_secs_f64();
    let v = d.version();
    let t = std::time::Instant::now();
    assert!(d.undo().unwrap());
    out[2] = t.elapsed().as_secs_f64();
    let u = d.export_since(&v);
    let t = std::time::Instant::now();
    r.import(&u).unwrap();
    out[3] = t.elapsed().as_secs_f64();
    let v = d.version();
    let t = std::time::Instant::now();
    assert!(d.redo().unwrap());
    out[4] = t.elapsed().as_secs_f64();
    let u = d.export_since(&v);
    let t = std::time::Instant::now();
    r.import(&u).unwrap();
    out[5] = t.elapsed().as_secs_f64();
    assert_eq!(d.text(), r.text());
    out
}

/// What a move of many sections costs to make, to undo and to redo, here and at the other replicas,
/// judged by how it grows over four sizes (2,000 to 16,000 sections, the least of three runs taken
/// in turns): the import of the move grows in proportion to the sections (held, with a move of
/// every section of a document, by the crate's own tests), and so must the rest. Measured in
/// release on the code this file was written against: the writer's move 4.1, 10.5, 31.6 and 102 ms
/// (growth 1.55), its undo 6.9 to 189 ms (1.59) and the other replica's import of the undo 4.8 to
/// 169 ms (1.72), the redo alike (1.63, 1.72), where the import of the move takes 2.6 to 30 ms
/// (1.19); at 32,000 sections the undo is 0.67 s and its import 0.63 s, the import of the move
/// 77 ms. The writer looked each head up among those it
/// already took (`plan_move`: a scan of a list for each head), and an undo or a redo looked each
/// register of the move up among those it already listed (`registers_of`: a scan of a list for each
/// head). With a set in both places: the writer's move 3.0 to 34 ms (growth 1.17), its import 2.5
/// to 31 ms (1.20), the undo 4.8 to 58 ms (1.20) and its import 2.9 to 38 ms (1.23), the redo 4.2 to
/// 56 ms (1.24) and its import 2.9 to 43 ms (1.30).
#[test]
#[ignore = "a time of the machine's: cargo test -p iw-crdt --release --test attacked8 -- --ignored --nocapture a_move_of_many_sections_its_undo_and_its_redo_cost_in_proportion"]
fn a_move_of_many_sections_its_undo_and_its_redo_cost_in_proportion() {
    let sizes = [2_000u64, 4_000, 8_000, 16_000];
    let docs: Vec<(u64, Vec<u8>, Vec<Id>)> = sizes
        .iter()
        .map(|&n| {
            let (d, h) = numbered(n as usize);
            (n, d.snapshot(), h)
        })
        .collect();
    let took = fastest_of(3, &sizes, |n| {
        let (_, snap, h) = docs.iter().find(|d| d.0 == n).unwrap();
        a_move_of_every_section(snap, h)
    });
    let names = [
        "the writer's move",
        "the import of the move",
        "the writer's undo",
        "the import of the undo",
        "the writer's redo",
        "the import of the redo",
    ];
    let mut wrong = Vec::new();
    for (i, what) in names.iter().enumerate() {
        let points: Vec<(f64, f64)> = sizes
            .iter()
            .zip(&took)
            .map(|(n, t)| (*n as f64, t[i]))
            .collect();
        let g = growth(&points);
        println!(
            "{what}: {} growth {g:.2}",
            points
                .iter()
                .map(|(n, t)| format!("{n} sections {:.1} ms,", t * 1e3))
                .collect::<Vec<_>>()
                .join(" ")
        );
        if g >= SQUARE {
            wrong.push(format!(
                "{what} grows as the sections to the power {g:.2} (held under {SQUARE})"
            ));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// What other replicas pay for undos and redos of a crafted move of every section of a document:
/// a move of `n` sections by peer 9, then 50 undo operations of it (each count one more: undone,
/// redone, undone, ...), 0.8 KB together. An import costs its operations and one pass over what its
/// undos name however often they name it (README, Limits, "Time"): judged by how it grows with the
/// sections over four sizes, held under [`SQUARE`]. Measured in release on the code this file was
/// written against: 2,000 sections 0.14 s, 4,000 0.48 s, 8,000 1.8 s, 16,000 6.9 s (growth 1.89),
/// from an update of 618 bytes beside the move's: every undo operation a scan of a list for each
/// section of the move (`registers_of`). With a set there: 0.037, 0.081, 0.18 and 0.38 s (growth
/// 1.12). Each undo operation still reads every register it turns on or off (README, Limits,
/// "Time"): 50 of them cost 50 such passes.
#[test]
#[ignore = "a time of the machine's: cargo test -p iw-crdt --release --test attacked8 -- --ignored --nocapture undos_of_a_crafted_move_of_many_sections_cost_in_proportion"]
fn undos_of_a_crafted_move_of_many_sections_cost_in_proportion() {
    let sizes = [2_000u64, 4_000, 8_000, 16_000];
    let mut prepared = Vec::new();
    for &n in &sizes {
        let (d, h) = numbered(n as usize);
        let rev: Vec<Id> = h.iter().rev().copied().collect();
        let mut c = Craft::new(&[1, 9]);
        c.move_op(9, 0, 1_000_000, &rev, &[], None, None, None);
        let the_move = c.bytes();
        let mut c = Craft::new(&[9]);
        for i in 0..50u64 {
            c.undo_op(9, n + i, 2_000_000 + i, &[(0, n, 1 + i)]);
        }
        prepared.push((n, d.snapshot(), the_move, c.bytes()));
    }
    let took = fastest_of(2, &sizes, |n| {
        let (_, snap, the_move, undos) = prepared.iter().find(|p| p.0 == n).unwrap();
        let mut d = load(snap, 2);
        d.import(the_move).unwrap();
        let t = std::time::Instant::now();
        let r = d.import(undos).unwrap();
        let e = t.elapsed().as_secs_f64();
        assert_eq!((r.integrated, r.pending), (50, 0));
        [e]
    });
    let points: Vec<(f64, f64)> = sizes
        .iter()
        .zip(&took)
        .map(|(n, t)| (*n as f64, t[0]))
        .collect();
    let g = growth(&points);
    for ((n, t), p) in points.iter().zip(&prepared) {
        println!(
            "{n} sections, 50 undo operations of {} bytes: {:.3} s",
            p.3.len(),
            t
        );
    }
    println!("growth {g:.2}");
    assert!(
        g < SQUARE,
        "the undos grow as the sections to the power {g:.2}: {points:?}"
    );
}

/// Moves into one place of one gap by two replicas at once, each before its own last one, then met:
/// the cost of the meeting grows as the product of the two runs (README, Limits, "Time":
/// insertions and moves at one place at the same time are compared with each other); and after
/// it, moves one after another into the same place cost in proportion again. Printed; held only
/// to finish (the meeting of 4,000 and 4,000 is a few hundred milliseconds in release).
#[test]
#[ignore = "long: cargo test -p iw-crdt --release --test attacked8 -- --ignored --nocapture moves_at_one_place_after_a_concurrent_meeting"]
fn moves_at_one_place_after_a_concurrent_meeting() {
    let (base, h, _y0, y1) = gap_with_two_positions(9);
    for k in [1_000usize, 2_000, 4_000] {
        let mut a = load(&base, 2);
        let mut b = load(&base, 3);
        let (mut la, mut lb) = (y1, y1);
        for i in 0..k {
            let xa = h[2 + i % 3];
            let xb = h[5 + i % 3];
            mv(&mut a, &[xa], Destination::Before(la));
            la = xa;
            mv(&mut b, &[xb], Destination::Before(lb));
            lb = xb;
        }
        let ub = b.export_since(&load(&base, 60).version());
        let t = std::time::Instant::now();
        a.import(&ub).unwrap();
        let met = t.elapsed().as_secs_f64();
        let t = std::time::Instant::now();
        let mut last = la;
        for i in 0..k {
            let x = h[2 + (i + 1) % 6];
            if x != last {
                mv(&mut a, &[x], Destination::Before(last));
                last = x;
            }
        }
        let after = t.elapsed().as_secs_f64();
        sound(&a).unwrap();
        println!(
            "{k} and {k} at once: met in {met:.3} s; {k} more one after another: {after:.3} s"
        );
    }
}

/// A move of every section of a document of 32,000 and 64,000 sections (in the reverse order, as
/// an update) against the load of the document, measured right before it: placing every section
/// again cuts each section out while the one after it is still there, so the cut ends at the next
/// head; cut from the last, each cut walks over every leaf the cuts after it emptied. Measured in
/// release on the code this file was written against: the move costs 1.1 to 1.2 and 1.4 to 1.5
/// times the load (78 to 82 and 221 to 223 ms); cut from the last, 2.3 and 3.2 times (154 and
/// 487 ms). The crate's own test of
/// a move of every section stops at 16,000 sections, where the two differ by 1.0 and 1.7 times
/// the load, under the 3 it holds. Held under 2.5 at 64,000 (the least of three runs each).
#[test]
#[ignore = "a time of the machine's: cargo test -p iw-crdt --release --test attacked8 -- --ignored --nocapture a_move_of_every_section_of_a_long_document_against_its_load"]
fn a_move_of_every_section_of_a_long_document_against_its_load() {
    let mut ratios = Vec::new();
    for n in [32_000usize, 64_000] {
        let (d, h) = numbered(n);
        let snap = d.snapshot();
        let rev: Vec<Id> = h.iter().rev().copied().collect();
        let mut c = Craft::new(&[1, 9]);
        c.move_op(9, 0, 1_000_000, &rev, &[], None, None, None);
        let u = c.bytes();
        let (mut moved, mut loaded) = (f64::MAX, f64::MAX);
        for _ in 0..3 {
            let t = std::time::Instant::now();
            let mut x = load(&snap, 2);
            loaded = loaded.min(t.elapsed().as_secs_f64());
            let t = std::time::Instant::now();
            x.import(&u).unwrap();
            moved = moved.min(t.elapsed().as_secs_f64());
        }
        println!(
            "{n} sections: load {:.1} ms, the move {:.1} ms, {:.2} times",
            loaded * 1e3,
            moved * 1e3,
            moved / loaded
        );
        ratios.push(moved / loaded);
    }
    assert!(
        ratios[1] < 2.5,
        "the move costs {:.2} times the load at 64,000 sections",
        ratios[1]
    );
}
