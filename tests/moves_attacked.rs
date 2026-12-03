//! Attacks on sections and moves, from outside the crate: every scenario run in every order of
//! delivery of its updates (and with a reload from a snapshot in the middle of each order), the
//! result compared with the one the replicas reach when they meet, and held against what
//! DESIGN.md, "Sections and moves", says a move does; crafted moves for panics, loops and memory;
//! and a property test of convergence over the public API with moves, splits, joins, styles and
//! undo and redo, whose replicas also take every update in the reverse order of its making.
//!
//! What is checked beyond convergence, everywhere:
//!
//! - **No element is shown twice** (by id; in the property test every character typed is also
//!   a character of its own, and none is shown twice).
//! - **Nothing is lost**: a character typed by a replica that never undoes, and that no deletion
//!   ever covered, is shown at the end.
//! - **A section is shown whole**: walking the order shown, a section once left is never entered
//!   again, and the elements before every head come first.
//! - **A local move shows what it names where it says**: right after `move_sections`, the visible
//!   heads it names are shown one after the other, in that order, right before the destination.
//! - **A move taken back at once** (its own step, undone before anything else) gives back the
//!   order of the sections and the text it found.
//!
//! ```text
//! cargo test --test moves_attacked
//! ATTACK_SESSIONS=20000 ATTACK_SEED=1 cargo test --release --test moves_attacked -- --ignored --nocapture attacked_long
//! ATTACK_N=8000 cargo test --release --test moves_attacked -- --nocapture a_move_of_many_heads_with_a_long_prefix
//! ```

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;
use std::collections::{BTreeMap, HashSet};

use iw_crdt::{
    Chunk, Destination, Doc, DocId, DocOptions, Expand, Id, InsertMarks, MarkRules, PeerId,
    RedoDeletion, Unit, Value, VersionVector,
};

// ----- memory, counted ---------------------------------------------------------------------------

/// Counts what the thread that asks allocated, and the most it held since it last asked
/// (other tests allocate and free beside a measurement, on threads of their own).
struct Counting;

thread_local! {
    static NOW: Cell<isize> = const { Cell::new(0) };
    static PEAK: Cell<isize> = const { Cell::new(0) };
}

fn now_allocated() -> usize {
    NOW.with(|n| n.get()).max(0) as usize
}

/// The most this thread held since the last call, then the count starts again from now.
fn peak_allocated() -> usize {
    let now = NOW.with(|n| n.get());
    PEAK.with(|p| p.replace(now)).max(0) as usize
}

fn counted(by: isize) {
    let _ = NOW.try_with(|n| {
        let v = n.get() + by;
        n.set(v);
        let _ = PEAK.try_with(|p| p.set(p.get().max(v)));
    });
}

unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, l: Layout) -> *mut u8 {
        let p = unsafe { System.alloc(l) };
        if !p.is_null() {
            counted(l.size() as isize);
        }
        p
    }
    unsafe fn dealloc(&self, p: *mut u8, l: Layout) {
        unsafe { System.dealloc(p, l) };
        counted(-(l.size() as isize));
    }
}

#[global_allocator]
static ALLOC: Counting = Counting;

// ----- time, judged by how it grows --------------------------------------------------------------

/// What `run(size)` measures (seconds, or a ratio of two), for each of `sizes`, each measure the
/// least of `reps` runs, taken in turns (one run of every size, then again), so that a shared
/// machine, which adds time to a run and never takes it away, and a machine whose speed drifts
/// weigh on every size alike.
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

/// How time grows with size: the slope of the least-squares line through the points (log size,
/// log seconds), so 1 is a cost in proportion and 2 the square, judged over every size at once
/// and not over one pair.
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

/// From this growth on, a cost is taken for the square of its size: a cost in proportion is about
/// 1, the square 2.
const SQUARE: f64 = 1.5;

// ----- documents ---------------------------------------------------------------------------------

fn options() -> DocOptions {
    DocOptions {
        unit: Unit::Char,
        marks: MarkRules::new(Expand::After).with_key("link", Expand::None),
        ..DocOptions::default()
    }
}

fn new_doc(peer: u64) -> Doc {
    Doc::new(PeerId::new(peer).unwrap(), DocId::new(7), options())
}

/// A replica of `bytes` (a snapshot) for peer `p`.
fn load(bytes: &[u8], p: u64) -> Doc {
    Doc::from_snapshot(PeerId::new(p).unwrap(), options(), bytes).unwrap()
}

/// A document of paragraphs `texts`, made by peer 1 (each a head and its text); its heads.
fn paragraphs(texts: &[&str]) -> (Doc, Vec<Id>) {
    let mut d = new_doc(1);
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

/// The paragraphs shown: a visible head starts one; a section whose head is not visible continues
/// the paragraph shown before it; text before every visible head is "^…" (left out when empty).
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

/// Everything a replica shows that two replicas must agree on.
#[derive(Debug, PartialEq, Clone)]
struct Shown {
    text: String,
    digest: u64,
    sections: Vec<Id>,
    styled: Vec<String>,
}

/// What differs between two `Shown`.
fn differ(a: &Shown, b: &Shown) -> String {
    let mut out = Vec::new();
    if a.text != b.text {
        out.push(format!("text {:?} against {:?}", a.text, b.text));
    }
    if a.sections != b.sections {
        out.push(format!(
            "sections {:?} against {:?}",
            a.sections, b.sections
        ));
    }
    if a.styled != b.styled {
        out.push(format!("styled {:?} against {:?}", a.styled, b.styled));
    }
    if a.digest != b.digest {
        out.push("the digest".into());
    }
    out.join("; ")
}

fn shown(d: &Doc) -> Shown {
    let mut styled: Vec<String> = Vec::new();
    for c in d.chunks() {
        match c {
            Chunk::Text { text, marks, .. } => {
                // (Text of one set of marks may come in several chunks: joined.)
                let m: Vec<String> = marks.iter().map(|(k, v)| format!("{k}={v:?}")).collect();
                let m = format!("|{}", m.join(","));
                match styled.last_mut() {
                    Some(l) if l.ends_with(&m) && !l.starts_with('<') => {
                        let at = l.len() - m.len();
                        l.insert_str(at, text);
                    }
                    _ => styled.push(format!("{text}{m}")),
                }
            }
            Chunk::Embed { id, .. } => {
                let f: Vec<String> = d
                    .fields(id)
                    .iter()
                    .map(|(k, v)| format!("{k}={v:?}"))
                    .collect();
                styled.push(format!("<{id:?} {}>", f.join(",")));
            }
        }
    }
    Shown {
        text: d.text(),
        digest: d.digest(),
        sections: d.sections(),
        styled,
    }
}

/// The place right after `offset` characters of the text of the section of `head`.
fn at(d: &Doc, head: Id, offset: usize) -> usize {
    d.position_of(head).unwrap().pos + 1 + offset
}

fn mv(d: &mut Doc, heads: &[Id], to: Destination) {
    d.transact().move_sections(heads, to).unwrap();
    d.close_group();
    d.check_invariants().unwrap();
}

fn typed(d: &mut Doc, pos: usize, s: &str) {
    d.transact()
        .insert(pos, s, InsertMarks::Exact(&[]))
        .unwrap();
    d.close_group();
}

fn split(d: &mut Doc, pos: usize) -> Id {
    let h = d
        .transact()
        .insert_head(pos, &[], InsertMarks::Exact(&[]))
        .unwrap();
    d.close_group();
    h
}

/// Every visible element as (id, the character; U+FFFC for an embed), in the order shown.
fn elems(d: &Doc) -> Vec<(Id, char)> {
    let mut out = Vec::new();
    for c in d.chunks() {
        match c {
            Chunk::Text { first, text, .. } => {
                for (i, ch) in text.chars().enumerate() {
                    out.push((Id::new(first.peer, first.counter + i as u64), ch));
                }
            }
            Chunk::Embed { id, .. } => out.push((id, '\u{FFFC}')),
        }
    }
    out
}

/// The checks every document must pass: the crate's own, no character twice, every section
/// shown whole.
fn sound(d: &Doc) -> Result<(), String> {
    d.check_invariants()?;
    d.check_marks_naively()?;
    let mut seen = HashSet::new();
    for (id, _) in elems(d) {
        if !seen.insert(id) {
            return Err(format!("element {id:?} is shown twice: {:?}", d.text()));
        }
    }
    // A section, once left, is never entered again; the first section comes first.
    let mut left: HashSet<Option<Id>> = HashSet::new();
    let mut cur: Option<Option<Id>> = None;
    for (id, _) in elems(d) {
        let s = d.section_of(id).ok_or("an element shown is no element")?;
        if cur != Some(s) {
            if left.contains(&s) {
                return Err(format!(
                    "section {s:?} is shown in two pieces: {:?}",
                    para(d)
                ));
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

// ----- every order of delivery -------------------------------------------------------------------

/// Replicas of one base document, what each sent, and the result in every order of delivery.
struct World {
    base: Vec<u8>,
    docs: Vec<Doc>,
    updates: Vec<Vec<u8>>,
    last: Vec<VersionVector>,
}

impl World {
    /// `n` replicas of `base`, for peers 2, 3, …
    fn new(base: &Doc, n: usize) -> World {
        let s = base.snapshot();
        let docs: Vec<Doc> = (0..n).map(|i| load(&s, i as u64 + 2)).collect();
        let last = docs.iter().map(|d| d.version()).collect();
        World {
            base: s,
            docs,
            updates: Vec::new(),
            last,
        }
    }

    /// Replica `i` acts (its group closed after), and what it did is sent.
    fn act(&mut self, i: usize, f: impl FnOnce(&mut Doc)) {
        f(&mut self.docs[i]);
        self.docs[i].close_group();
        self.docs[i].check_invariants().unwrap();
        let u = self.docs[i].export_since(&self.last[i]);
        self.last[i] = self.docs[i].version();
        self.updates.push(u);
    }

    /// Replica `to` takes what replica `from` has.
    fn give(&mut self, from: usize, to: usize) {
        let u = self.docs[from].export_since(&self.docs[to].version());
        self.docs[to].import(&u).unwrap();
        self.docs[to].check_invariants().unwrap();
    }

    /// The replicas meet; they must agree. What they show.
    fn meet(&mut self) -> Shown {
        let n = self.docs.len();
        for _ in 0..2 {
            for i in 0..n {
                for j in 0..n {
                    if i != j {
                        self.give(j, i);
                    }
                }
            }
        }
        let first = shown(&self.docs[0]);
        for d in &self.docs {
            assert_eq!(shown(d), first, "the replicas differ");
            sound(d).unwrap();
        }
        first
    }

    /// Every order of delivery of the updates (all of them up to 6 updates, else `samples`
    /// random ones), each to a fresh replica of the base, and again with a reload from a snapshot
    /// after half of them: each must show `want`.
    fn every_order(&self, want: &Shown) {
        let n = self.updates.len();
        let orders: Vec<Vec<usize>> = if n <= 6 {
            permutations(n)
        } else {
            let mut rng = Rng::new(n as u64 * 7919);
            (0..400)
                .map(|_| {
                    let mut v: Vec<usize> = (0..n).collect();
                    for i in (1..n).rev() {
                        v.swap(i, rng.below(i + 1));
                    }
                    v
                })
                .collect()
        };
        for order in orders {
            for reload in [false, true] {
                let mut d = load(&self.base, 50);
                for (k, &u) in order.iter().enumerate() {
                    if reload && k == n / 2 {
                        let s = d.snapshot();
                        d = load(&s, 50);
                        d.check_invariants().unwrap();
                    }
                    d.import(&self.updates[u]).unwrap();
                    d.check_invariants()
                        .unwrap_or_else(|e| panic!("order {order:?} reload {reload}: {e}"));
                }
                let got = shown(&d);
                assert_eq!(
                    &got,
                    want,
                    "order {order:?} reload {reload}: {:?}",
                    para(&d)
                );
                sound(&d).unwrap();
            }
        }
    }

    /// The replicas meet, every order of delivery is held to what they show, which is returned.
    fn settle(&mut self) -> Shown {
        let s = self.meet();
        self.every_order(&s);
        s
    }

    fn para(&self) -> Vec<String> {
        para(&self.docs[0])
    }
}

fn permutations(n: usize) -> Vec<Vec<usize>> {
    fn go(prefix: &mut Vec<usize>, rest: &mut Vec<usize>, out: &mut Vec<Vec<usize>>) {
        if rest.is_empty() {
            out.push(prefix.clone());
            return;
        }
        for i in 0..rest.len() {
            let x = rest.remove(i);
            prefix.push(x);
            go(prefix, rest, out);
            prefix.pop();
            rest.insert(i, x);
        }
    }
    let mut out = Vec::new();
    go(&mut Vec::new(), &mut (0..n).collect(), &mut out);
    out
}

/// How often `s` is a paragraph of `p`.
fn count(p: &[String], s: &str) -> usize {
    p.iter().filter(|x| *x == s).count()
}

// ----- concurrent moves --------------------------------------------------------------------------

/// Two and three replicas move one section at once, a fourth types into it: it is shown once, at
/// one of the movers' places, with the typing; the same in every order.
#[test]
fn two_and_three_moves_of_one_section() {
    for movers in [2usize, 3] {
        let (base, h) = paragraphs(&["aa", "bb", "cc", "dd"]);
        let mut w = World::new(&base, movers + 1);
        let dests = [
            Destination::End,
            Destination::Before(h[0]),
            Destination::Before(h[3]),
        ];
        for (i, to) in dests.iter().enumerate().take(movers) {
            w.act(i, |d| mv(d, &[h[1]], *to));
        }
        w.act(movers, |d| {
            let p = at(d, h[1], 1);
            typed(d, p, "X")
        });
        w.settle();
        let p = w.para();
        assert_eq!(count(&p, "bXb"), 1, "{movers} movers: {p:?}");
        assert_eq!(p.len(), 4, "{p:?}");
    }
}

/// Moves of overlapping runs: one replica moves b and c before a, another c and d to the end:
/// b, c and d are each shown once, b where its only mover put it, d at the end, c with the
/// winner, and a move's sections are never interleaved with another's.
#[test]
fn moves_of_overlapping_runs() {
    let (base, h) = paragraphs(&["a", "b", "c", "d", "e"]);
    let mut w = World::new(&base, 2);
    w.act(0, |d| mv(d, &[h[1], h[2]], Destination::Before(h[0])));
    w.act(1, |d| mv(d, &[h[2], h[3]], Destination::End));
    w.settle();
    let p = w.para();
    for s in ["a", "b", "c", "d", "e"] {
        assert_eq!(count(&p, s), 1, "{p:?}");
    }
    assert_eq!(p.first().map(|x| x.as_str()), Some("b"), "{p:?}");
    assert_eq!(p.last().map(|x| x.as_str()), Some("d"), "{p:?}");
}

/// Two moves of two sections each into one place at once: the result is one move's pair then
/// the other's, never interleaved (DESIGN.md: the positions of one move are kept together).
#[test]
fn two_moves_into_one_place_do_not_interleave() {
    for dest in [None, Some(0usize)] {
        let (base, h) = paragraphs(&["a", "b", "c", "d", "e"]);
        let to = match dest {
            None => Destination::End,
            Some(i) => Destination::Before(h[i]),
        };
        let mut w = World::new(&base, 3);
        w.act(0, |d| mv(d, &[h[1], h[2]], to));
        w.act(1, |d| mv(d, &[h[3], h[4]], to));
        // A third, which saw both, moves a section between the two pairs' places.
        w.give(0, 2);
        w.give(1, 2);
        w.settle();
        let p = w.para().join("");
        assert!(
            p.contains("bc") && p.contains("de"),
            "interleaved into {dest:?}: {p}"
        );
    }
}

/// Two concurrent moves of two sections to one place, each with the same origins: their
/// positions are ordered as two insertions at one place of a text are (FORMAT.md: a position of
/// the lower peer and counter goes first), the same in every order of delivery. A rule of the
/// format: a reader that orders them the other way shows another document.
#[test]
fn two_moves_to_one_place_are_ordered_by_the_rule() {
    for dest in [None, Some(0usize)] {
        for swap in [false, true] {
            let (base, h) = paragraphs(&["a", "b", "c", "d"]);
            let to = match dest {
                None => Destination::End,
                Some(i) => Destination::Before(h[i]),
            };
            let (first, second) = if swap { (h[2], h[1]) } else { (h[1], h[2]) };
            // Peer 2 moves `first`, peer 3 moves `second`, neither seeing the other.
            let mut w = World::new(&base, 2);
            w.act(0, |d| mv(d, &[first], to));
            w.act(1, |d| mv(d, &[second], to));
            w.settle();
            let (f, s) = if swap { ("c", "b") } else { ("b", "c") };
            let want: Vec<&str> = match dest {
                None => vec!["a", "d", f, s],
                Some(_) => vec![f, s, "a", "d"],
            };
            assert_eq!(w.para(), want, "into {dest:?}, swap {swap}");
        }
    }
}

/// A move into a section that is moved at the same time, and the destination's own move undone:
/// every section once, the same everywhere.
#[test]
fn a_move_before_a_section_that_moves_at_the_same_time() {
    let (base, h) = paragraphs(&["a", "b", "c", "d"]);
    let mut w = World::new(&base, 2);
    w.act(0, |d| mv(d, &[h[0]], Destination::Before(h[3])));
    w.act(1, |d| mv(d, &[h[3]], Destination::Before(h[1])));
    let s1 = w.settle();
    let p = w.para();
    for s in ["a", "b", "c", "d"] {
        assert_eq!(count(&p, s), 1, "{p:?}");
    }
    // "a" was put right before d's place in the list, between c and the end: flat.
    assert_eq!(p, ["d", "b", "c", "a"], "{p:?}");
    w.act(1, |d| assert!(d.undo().unwrap()));
    let s2 = w.settle();
    assert_ne!(s1.sections, s2.sections);
    assert_eq!(w.para(), ["b", "c", "a", "d"]);
}

/// Cycles: "b before d" and "d before b" at once, and "a before c", "c before e", "e before a"
/// among three: nothing lost, nothing twice, the same everywhere.
#[test]
fn cycles_of_two_and_three_moves() {
    let (base, h) = paragraphs(&["a", "b", "c", "d", "e"]);
    let mut w = World::new(&base, 2);
    w.act(0, |d| mv(d, &[h[1]], Destination::Before(h[3])));
    w.act(1, |d| mv(d, &[h[3]], Destination::Before(h[1])));
    w.settle();
    let p = w.para();
    for s in ["a", "b", "c", "d", "e"] {
        assert_eq!(count(&p, s), 1, "{p:?}");
    }
    let mut w = World::new(&base, 3);
    w.act(0, |d| mv(d, &[h[0]], Destination::Before(h[2])));
    w.act(1, |d| mv(d, &[h[2]], Destination::Before(h[4])));
    w.act(2, |d| mv(d, &[h[4]], Destination::Before(h[0])));
    w.settle();
    let p = w.para();
    for s in ["a", "b", "c", "d", "e"] {
        assert_eq!(count(&p, s), 1, "{p:?}");
    }
}

// ----- a move and a split, a join, typing at the edges --------------------------------------------

/// A move and a split of the moved section at once: the first half at the new place, the second
/// at the old one; a split by somebody who saw the move follows it.
#[test]
fn a_move_and_a_split_at_once() {
    let (base, h) = paragraphs(&["a", "bbBB", "c"]);
    let mut w = World::new(&base, 2);
    w.act(0, |d| mv(d, &[h[1]], Destination::End));
    w.act(1, |d| {
        let p = at(d, h[1], 2);
        split(d, p);
    });
    w.settle();
    assert_eq!(w.para(), ["a", "BB", "c", "bb"]);
    // Somebody who saw it splits again at the new place.
    w.act(0, |d| {
        let p = at(d, h[1], 1);
        split(d, p);
    });
    w.settle();
    assert_eq!(w.para(), ["a", "BB", "c", "b", "b"]);
}

/// A move and a join of the moved section into the one before it (its head deleted), and of the
/// next section into the moved one, at once: no text lost or doubled, the same everywhere.
#[test]
fn a_move_and_a_join_at_once() {
    for joined in [2usize, 3] {
        let (base, h) = paragraphs(&["a", "b", "c", "d"]);
        let mut w = World::new(&base, 2);
        w.act(0, |d| mv(d, &[h[2]], Destination::Before(h[0])));
        w.act(1, |d| {
            let p = d.position_of(h[joined]).unwrap().pos;
            d.transact().delete(p..p + 1).unwrap();
        });
        w.settle();
        let all: String = w.para().concat().replace('^', "");
        let mut chars: Vec<char> = all.chars().collect();
        chars.sort_unstable();
        assert_eq!(
            chars,
            ['a', 'b', 'c', 'd'],
            "joined {joined}: {:?}",
            w.para()
        );
    }
}

/// Typing at both edges of a moved section at the same time as the move: at its start and at
/// its end it goes with it; at the end of the section before it and at the start of the one
/// after it, it stays with those.
#[test]
fn typing_at_both_edges_of_a_moved_section() {
    let (base, h) = paragraphs(&["aa", "bb", "cc", "dd"]);
    let mut w = World::new(&base, 2);
    w.act(0, |d| mv(d, &[h[2]], Destination::Before(h[0])));
    w.act(1, |d| {
        // Right before c's head (the end of b), right after it (the start of c), at the end of
        // c, right after d's head.
        let pc = d.position_of(h[2]).unwrap().pos;
        typed(d, pc, "W");
        let pc = at(d, h[2], 0);
        typed(d, pc, "Z");
        let pe = at(d, h[2], 3);
        typed(d, pe, "X");
        let pd = at(d, h[3], 0);
        typed(d, pd, "Y");
    });
    w.settle();
    assert_eq!(w.para(), ["ZccX", "aa", "bbW", "Ydd"]);
}

/// The same with the move of two sections, typing between them.
#[test]
fn typing_between_two_sections_moved_together() {
    let (base, h) = paragraphs(&["aa", "bb", "cc", "dd"]);
    let mut w = World::new(&base, 2);
    w.act(0, |d| mv(d, &[h[1], h[2]], Destination::End));
    w.act(1, |d| {
        let p = d.position_of(h[2]).unwrap().pos;
        typed(d, p, "Q");
    });
    w.settle();
    assert_eq!(w.para(), ["aa", "dd", "bbQ", "cc"]);
}

// ----- undo ----------------------------------------------------------------------------------------

/// A move undone and redone around a concurrent move of the same section and a concurrent field
/// change: an undo of the move that was not shown changes nothing, one that was shown gives way
/// to the other's move, a redo shows it again; the field is never touched by any of it.
#[test]
fn a_move_undone_and_redone_around_a_concurrent_move_and_field() {
    for swap in [false, true] {
        let (base, h) = paragraphs(&["a", "b", "c", "d"]);
        let mut w = World::new(&base, 2);
        let (x, y) = if swap { (1, 0) } else { (0, 1) };
        w.act(x, |d| mv(d, &[h[1]], Destination::End));
        w.act(y, |d| {
            d.transact().set_field(h[1], "k", Value::Int(5)).unwrap();
            d.close_group();
            mv(d, &[h[1]], Destination::Before(h[0]));
        });
        w.settle();
        let winner = w.para();
        // Peer 3 (index 1) has the larger stamp at equal Lamport times only by its id; the
        // Lamport times are equal here, so the winner is the larger peer's move.
        let x_won = winner.last().map(|s| s.as_str()) == Some("b");
        w.act(x, |d| assert!(d.undo().unwrap()));
        w.settle();
        let after_x = w.para();
        if x_won {
            assert_eq!(
                after_x,
                ["b", "a", "c", "d"],
                "swap {swap}: the other's move comes into force"
            );
        } else {
            assert_eq!(
                after_x, winner,
                "swap {swap}: the undo of a move not shown changes nothing"
            );
        }
        w.act(x, |d| assert!(d.redo().unwrap()));
        w.settle();
        assert_eq!(w.para(), winner, "swap {swap}: a redo shows it again");
        w.act(y, |d| {
            assert!(d.undo().unwrap());
        });
        w.settle();
        for d in &w.docs {
            assert_eq!(
                d.field(h[1], "k"),
                Some(Value::Int(5)),
                "the field is untouched"
            );
        }
    }
}

/// Characters deleted in a section, the section moved (at the same time by another, or
/// before the deletion by the deleter), then the deletion undone: they come back in the moved
/// section, between their neighbours, never at the old place.
#[test]
fn an_undone_deletion_comes_back_in_the_moved_section() {
    for by_other in [false, true] {
        let (base, h) = paragraphs(&["aa", "b123b", "cc"]);
        let mut w = World::new(&base, 2);
        let delete = |d: &mut Doc| {
            let p = at(d, h[1], 1);
            d.transact().delete(p..p + 3).unwrap();
        };
        if by_other {
            w.act(0, delete);
            w.act(1, |d| mv(d, &[h[1]], Destination::Before(h[0])));
            w.give(1, 0);
        } else {
            w.act(0, |d| mv(d, &[h[1]], Destination::Before(h[0])));
            w.act(0, delete);
        }
        w.act(0, |d| assert!(d.undo().unwrap()));
        w.settle();
        assert_eq!(w.para(), ["b123b", "aa", "cc"], "by other {by_other}");
    }
}

/// A style made at the same time as a move of its section stays on the text, and its undo
/// reaches it there; a link (expanding at neither edge) too.
#[test]
fn a_style_at_the_same_time_as_a_move() {
    let (base, h) = paragraphs(&["aa", "bbbb", "cc"]);
    let mut w = World::new(&base, 2);
    w.act(0, |d| mv(d, &[h[1]], Destination::End));
    w.act(1, |d| {
        let p = at(d, h[1], 1);
        d.transact()
            .mark(p..p + 2, "bold", Value::Bool(true))
            .unwrap();
        d.close_group();
        let q = at(d, h[1], 0);
        d.transact()
            .mark(q..q + 1, "link", Value::Str("x".into()))
            .unwrap();
    });
    w.settle();
    let d = &w.docs[0];
    let p = at(d, h[1], 0);
    assert_eq!(w.para(), ["aa", "cc", "bbbb"]);
    let marks = |i: usize| -> Vec<String> {
        d.marks_at(p + i)
            .unwrap()
            .iter()
            .map(|(k, _)| k.to_string())
            .collect()
    };
    assert_eq!(marks(0), ["link"]);
    assert_eq!(marks(1), ["bold"]);
    assert_eq!(marks(2), ["bold"]);
    assert!(marks(3).is_empty());
    w.act(1, |d| assert!(d.undo().unwrap()));
    w.act(1, |d| assert!(d.undo().unwrap()));
    w.settle();
    let d = &w.docs[0];
    let p = at(d, h[1], 0);
    for i in 0..4 {
        assert!(d.marks_at(p + i).unwrap().is_empty());
    }
}

/// A splits a section and types in the new one; C types in it too; D moves it at the same
/// time as A undoes making it: A's head and words go, C's word stays, shown once.
#[test]
fn a_section_moved_while_its_maker_undoes_making_it() {
    let (base, h) = paragraphs(&["aaaa", "bb"]);
    let mut w = World::new(&base, 3);
    let mut made = None;
    w.act(0, |d| {
        let p = at(d, h[0], 2);
        let n = d
            .transact()
            .insert_head(p, &[], InsertMarks::Exact(&[]))
            .unwrap();
        d.transact()
            .insert(p + 1, "AA", InsertMarks::Exact(&[]))
            .unwrap();
        made = Some(n);
    });
    let n = made.unwrap();
    w.give(0, 1);
    w.give(0, 2);
    w.act(1, |d| {
        let p = at(d, n, 2);
        typed(d, p, "C");
    });
    w.act(2, |d| mv(d, &[n], Destination::End));
    w.act(0, |d| assert!(d.undo().unwrap()));
    w.settle();
    let all = w.para().concat();
    assert_eq!(all.matches('C').count(), 1, "{:?}", w.para());
    assert!(!all.contains('A'), "{:?}", w.para());
    assert_eq!(all.matches('a').count(), 4, "{:?}", w.para());
    assert!(!w.docs[0].position_of(n).unwrap().visible);
}

// ----- an older document -------------------------------------------------------------------------

/// A document of format version 2 (no heads, a copy among its elements), read, then given heads
/// and moved: its text and its copy stay, the same in every order.
#[test]
fn a_document_of_version_2_with_copies_read_then_moved() {
    let mut d = new_doc(1);
    d.transact()
        .insert(0, "hello world", InsertMarks::Exact(&[]))
        .unwrap();
    d.close_group();
    let src = d.elem_at(0).unwrap();
    d.transact()
        .insert_copy(
            11,
            "hel",
            InsertMarks::Exact(&[]),
            &[iw_crdt::IdRange::new(src, 3)],
        )
        .unwrap();
    d.close_group();
    d.clear_undo();
    assert_eq!(d.text(), "hello worldhel");
    // The same bytes said to be version 2 (nothing in them is version 3's), with a checksum.
    let mut s = d.snapshot();
    assert_eq!(&s[..5], b"RTCS\x03");
    s[4] = 2;
    let n = s.len();
    let crc = crc32(&s[..n - 4]);
    s[n - 4..].copy_from_slice(&crc.to_le_bytes());
    let old = load(&s, 1);
    assert_eq!(old.text(), "hello worldhel");
    assert!(old.sections().is_empty());
    let mut w = World::new(&old, 2);
    let mut heads = Vec::new();
    w.act(0, |d| {
        heads.push(split(d, 0));
        heads.push(split(d, 6));
        heads.push(split(d, 13));
    });
    w.give(0, 1);
    w.act(1, |d| mv(d, &[heads[1]], Destination::Before(heads[0])));
    w.act(0, |d| typed(d, 2, "Z"));
    w.settle();
    assert_eq!(w.para(), [" world", "hZello", "hel"]);
}

/// CRC-32 (IEEE 802.3).
fn crc32(b: &[u8]) -> u32 {
    let mut c = 0xFFFF_FFFFu32;
    for &x in b {
        c ^= x as u32;
        for _ in 0..8 {
            c = if c & 1 != 0 {
                (c >> 1) ^ 0xEDB8_8320
            } else {
                c >> 1
            };
        }
    }
    !c
}

// ----- crafted moves -----------------------------------------------------------------------------

/// The operations of an update, written by hand (FORMAT.md, version 3).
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
    fn key_back(&mut self, peer: u64, counter: u64, lamport: u64, head: Id, of: Option<Id>) {
        self.ops.push(14);
        let i = self.peer(peer);
        self.vi(i);
        self.vi(counter);
        self.vi(lamport);
        self.id(Some(head));
        self.id(of);
        self.n += 1;
    }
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
        out.extend(7u64.to_le_bytes());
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

fn pid(p: u64, c: u64) -> Id {
    Id::new(PeerId::new(p).unwrap(), c)
}

/// The update of one crafted move of `k` heads (of peer 8, none of which exists) whose prefix
/// names one position `m` times: `k` + `m` references, a few bytes each.
fn many_heads_long_prefix(k: u64, m: u64) -> Vec<u8> {
    let mut c = Craft::new(&[8, 9]);
    let heads: Vec<Id> = (0..k).map(|i| pid(8, 1000 + i)).collect();
    let prefix: Vec<Id> = (0..m).map(|_| pid(8, 0)).collect();
    c.move_op(9, 0, 1, &heads, &prefix, None, None, None);
    c.bytes()
}

/// A move of many heads with a long prefix is a few bytes a reference, and what a replica holds
/// of it, and the most it holds while it reads it, must be in proportion to them (DESIGN.md: "no
/// input makes a move large or long beyond its bytes"; README, promise 5: about 50 bytes a byte,
/// and for a move about 400 bytes a section it names, beside about a megabyte). The choices of a
/// move keep no copy of their keys and the keys of its heads share its prefix, so `k` heads and
/// `m` positions are `k + m` ids, whether the move waits for its heads (they do not exist), is
/// integrated without effect (its prefix is past the depth) or has effect (every section of a
/// document moved, with no prefix and with the deepest). `ATTACK_N` sets the size of those
/// (`ATTACK_N=8000 /usr/bin/time -l cargo test --release --test moves_attacked -- --nocapture
/// a_move_of_many_heads_with_a_long_prefix`).
///
/// The time is held too, by how it grows with the bytes over four sizes, each doubling the one
/// before, each the least of several runs taken in turns ([`fastest_of`], [`growth`]), and never by
/// a time of the machine's. A move that waits (1,000 to 8,000 heads with as long a prefix: the
/// decoding) grows as its bytes to the power 1.0, a decoding in the square of the heads 1.96: held
/// under [`SQUARE`]. A move of every section of a document in the reverse order (2,000 to 16,000
/// sections: the integration, every section placed again) grows as 1.0, also held under
/// [`SQUARE`], and is held against the load of its document, measured right before it and in
/// proportion to the sections too, so that what the machine does at that moment weighs on both
/// (the least of each): the move costs about as much as the load at every size (0.95 to 1.1
/// times; 0.6 to 1.5 on a machine running four times the tests beside fourteen loops on fourteen
/// cores), where looking each head up by a scan of the move's heads, as it was, cost 1.8 times
/// the load at 2,000 sections and 7 times at 16,000 (a growth of 1.56 alone): held under 3 times
/// at every size. These sizes are fixed, whatever `ATTACK_N` says: past about 64,000 sections
/// what the sequence costs to be made again shows (README, Limits, "Time").
#[test]
fn a_move_of_many_heads_with_a_long_prefix() {
    let n: u64 = std::env::var("ATTACK_N")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(2000);
    let held_at_most = |bytes: usize| 50 * bytes + (1 << 20);
    let mut wrong = Vec::new();
    for k in [n / 2, n] {
        let u = many_heads_long_prefix(k, k);
        let mut d = new_doc(1);
        let before = now_allocated();
        peak_allocated();
        let r = d.import(&u);
        let peak = peak_allocated().saturating_sub(before);
        let held = now_allocated().saturating_sub(before);
        println!(
            "k = m = {k}: {} bytes of input, import {:?}, {:.2} MB held, {:.2} MB at most",
            u.len(),
            r.as_ref().map(|i| (i.integrated, i.pending)),
            held as f64 / 1048576.0,
            peak as f64 / 1048576.0
        );
        if r.is_err() {
            wrong.push(format!("k = m = {k}: refused: {r:?}"));
        }
        if peak > held_at_most(u.len()) {
            wrong.push(format!(
                "k = m = {k}: {peak} bytes at most for {} of input",
                u.len()
            ));
        }
    }
    // Heads that exist: every one of them moved (in the reverse order) with a prefix that names
    // what is no position (integrated without effect), with none, with the deepest prefix that
    // has effect (62 positions: keys of 64 components) and with one more (63: without effect,
    // the format's depth).
    let texts: Vec<String> = (0..n).map(|i| format!("p{i}")).collect();
    let refs: Vec<&str> = texts.iter().map(|s| s.as_str()).collect();
    let (base, h) = paragraphs(&refs);
    let snap = base.snapshot();
    let reversed: Vec<Id> = h.iter().rev().copied().collect();
    for (m, effect) in [(n, false), (0, true), (62, true), (63, false)] {
        let mut d = load(&snap, 2);
        // (A section moved before: the order of the list is kept from the first move on, a
        // label a section, and is the document's, not the update's.)
        mv(&mut d, &[h[1]], Destination::Before(h[0]));
        // Positions of moves of peer 9's own, made first: a chain of moves of one head, each
        // with the positions of the ones before it as its prefix.
        let mut chain = Craft::new(&[1, 9]);
        let mut prefix = Vec::new();
        let mut counter = 0u64;
        if m == 62 || m == 63 {
            for i in 0..m {
                chain.move_op(9, counter, 500_000 + i, &[h[0]], &prefix, None, None, None);
                prefix.push(pid(9, counter));
                counter += 1;
            }
            d.import(&chain.bytes()).unwrap();
        } else if m > 0 {
            prefix = (0..m).map(|_| pid(1, 0)).collect();
        }
        let was = para(&d);
        let mut c = Craft::new(&[1, 9]);
        // (Later than every write of the document: its choices show.)
        c.move_op(9, counter, 1_000_000, &reversed, &prefix, None, None, None);
        let u = c.bytes();
        let before = now_allocated();
        peak_allocated();
        let r = d.import(&u);
        let peak = peak_allocated().saturating_sub(before);
        let held = now_allocated().saturating_sub(before);
        println!(
            "{n} heads that exist, a prefix of {m}: {} bytes of input, import {:?}, {:.2} MB held ({} a head, {} a byte), {:.2} MB at most",
            u.len(),
            r.as_ref().map(|i| (i.integrated, i.pending)),
            held as f64 / 1048576.0,
            held / n as usize,
            held / u.len(),
            peak as f64 / 1048576.0
        );
        if let Err(e) = d.check_invariants() {
            wrong.push(format!("a prefix of {m}: invariants: {e}"));
        }
        if r.is_err() {
            wrong.push(format!("a prefix of {m}: refused: {r:?}"));
        }
        let now = para(&d);
        let back: Vec<String> = texts.iter().rev().cloned().collect();
        if effect && now != back {
            wrong.push(format!(
                "a prefix of {m}: the move did not show the sections reversed"
            ));
        }
        if !effect && now != was {
            wrong.push(format!(
                "a prefix of {m}: a move without effect changed the order"
            ));
        }
        // (README, promise 5: a move of many sections is the worst shape known, each section it
        // names, two bytes or more of it, about 400 to 600 bytes: its place register, its key,
        // its position. The prefix adds nothing a section.)
        if held > held_at_most(u.len()) + 500 * n as usize {
            wrong.push(format!(
                "a prefix of {m}: {held} bytes held for {} of input",
                u.len()
            ));
        }
        let again = load(&d.snapshot(), 3);
        if shown(&again) != shown(&d) {
            wrong.push(format!(
                "a prefix of {m}: its snapshot shows another document"
            ));
        }
    }
    // The time: a move that waits (decoded, its heads looked for), and one that moves every
    // section of a document (integrated, every section placed again).
    let waiting: Vec<(u64, Vec<u8>)> = [1_000u64, 2_000, 4_000, 8_000]
        .iter()
        .map(|&k| (k, many_heads_long_prefix(k, k)))
        .collect();
    let sizes: Vec<u64> = waiting.iter().map(|w| w.0).collect();
    let took = fastest_of(7, &sizes, |k| {
        let u = &waiting.iter().find(|w| w.0 == k).unwrap().1;
        let mut d = new_doc(1);
        let t = std::time::Instant::now();
        d.import(u).unwrap();
        [t.elapsed().as_secs_f64()]
    });
    let points: Vec<(f64, f64)> = waiting
        .iter()
        .zip(&took)
        .map(|((_, u), t)| (u.len() as f64, t[0]))
        .collect();
    // (Its size, the document's snapshot, its heads, the move.)
    type Reversal = (u64, Vec<u8>, Vec<Id>, Vec<u8>);
    let all: Vec<Reversal> = [2_000u64, 4_000, 8_000, 16_000]
        .iter()
        .map(|&n| {
            let texts: Vec<String> = (0..n).map(|i| format!("p{i}")).collect();
            let refs: Vec<&str> = texts.iter().map(|s| s.as_str()).collect();
            let (base, h) = paragraphs(&refs);
            let reversed: Vec<Id> = h.iter().rev().copied().collect();
            let mut c = Craft::new(&[1, 9]);
            c.move_op(9, 0, 1_000_000, &reversed, &[], None, None, None);
            (n, base.snapshot(), h, c.bytes())
        })
        .collect();
    let sizes: Vec<u64> = all.iter().map(|a| a.0).collect();
    // (The move, and the load of its document right before it, which costs about as much, in
    // proportion to the sections, and shares the machine of that moment with it: the least of
    // each, and the one against the other.)
    let took_all = fastest_of(4, &sizes, |n| {
        let (_, snap, h, u) = all.iter().find(|a| a.0 == n).unwrap();
        let t = std::time::Instant::now();
        let mut d = load(snap, 2);
        let loaded = t.elapsed().as_secs_f64();
        d.transact()
            .move_sections(&[h[1]], Destination::Before(h[0]))
            .unwrap();
        d.close_group();
        let t = std::time::Instant::now();
        let r = d.import(u).unwrap();
        let e = t.elapsed().as_secs_f64();
        assert_eq!((r.integrated, r.pending), (1, 0));
        [e, loaded]
    });
    let points_all: Vec<(f64, f64)> = all
        .iter()
        .zip(&took_all)
        .map(|((_, _, _, u), t)| (u.len() as f64, t[0]))
        .collect();
    let against_load: Vec<(f64, f64)> = all
        .iter()
        .zip(&took_all)
        .map(|((_, _, _, u), t)| (u.len() as f64, t[0] / t[1].max(1e-9)))
        .collect();
    println!("a move of every section against the load of its document: {against_load:?}");
    if let Some((bytes, r)) = against_load.iter().find(|p| p.1 >= 3.0) {
        wrong.push(format!(
            "a move of every section, {bytes} bytes, costs {r:.1} times the load of its document (held under 3): {against_load:?}"
        ));
    }
    for (what, points) in [
        ("a move that waits", &points),
        ("a move of every section", &points_all),
    ] {
        let g = growth(points);
        for (bytes, t) in points.iter() {
            println!("{what}: {bytes} bytes, {:.3} ms", t * 1e3);
        }
        println!("{what}: growth {g:.2} (1: in proportion to its bytes, 2: their square)");
        if g >= SQUARE {
            wrong.push(format!(
                "the cost of {what} grows as its bytes to the power {g:.2} (held under {SQUARE}): {points:?}"
            ));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// A `KeyBack` that names a choice travels whole: what an undo writes when what is to be shown
/// is another move's place (FORMAT.md, tag 14, its `of`). Peer 9 moves `a` to the end, then
/// before `c`, then writes a back of its first move: the first place shows (a back of none
/// would show `a` where it was made, and no back the second place). The replica that took the
/// crafted update hands it on in its own bytes, by an export and by a snapshot, and the
/// others show the same.
#[test]
fn a_key_back_that_names_a_choice_travels_whole() {
    let (base, h) = paragraphs(&["a", "b", "c"]);
    let mut c = Craft::new(&[1, 9]);
    c.move_op(9, 0, 100, &[h[0]], &[], None, None, None);
    c.move_op(9, 1, 101, &[h[0]], &[], Some(h[2]), None, None);
    c.key_back(9, 2, 102, h[0], Some(pid(9, 0)));
    let mut x = load(&base.snapshot(), 2);
    x.import(&c.bytes()).unwrap();
    sound(&x).unwrap();
    assert_eq!(
        para(&x),
        ["b", "c", "a"],
        "the back shows the first move's place"
    );
    let mut y = load(&base.snapshot(), 3);
    y.import(&x.export_since(&base.version())).unwrap();
    sound(&y).unwrap();
    assert_eq!(shown(&y), shown(&x), "an export of it");
    let z = load(&x.snapshot(), 4);
    assert_eq!(shown(&z), shown(&x), "a snapshot of it");
    // A back of none, for the difference.
    let mut c = Craft::new(&[1, 9]);
    c.move_op(9, 0, 100, &[h[0]], &[], None, None, None);
    c.move_op(9, 1, 101, &[h[0]], &[], Some(h[2]), None, None);
    c.key_back(9, 2, 102, h[0], None);
    let mut w = load(&base.snapshot(), 5);
    w.import(&c.bytes()).unwrap();
    assert_eq!(
        para(&w),
        ["a", "b", "c"],
        "a back of none shows the initial key"
    );
}

/// Crafted moves for panics and loops: a head moved before itself, a prefix of positions of
/// other gaps in any order, a back naming what is no choice, a move of heads that do not exist
/// (it waits), and ten thousand moves into one gap from one peer.
#[test]
fn crafted_moves_do_no_harm() {
    let (base, h) = paragraphs(&["a", "b", "c"]);
    let mut x = load(&base.snapshot(), 2);
    mv(&mut x, &[h[0]], Destination::End);
    mv(&mut x, &[h[1]], Destination::Before(h[2]));
    let mut y = load(&x.snapshot(), 3);
    let mut c = Craft::new(&[1, 2, 9]);
    // Before itself; with a prefix of two positions of other gaps, in the wrong order.
    c.move_op(9, 0, 50, &[h[2]], &[], Some(h[2]), None, None);
    c.move_op(
        9,
        1,
        51,
        &[h[1]],
        &[pid(2, 1), pid(2, 0)],
        Some(h[0]),
        None,
        None,
    );
    c.key_back(9, 2, 52, h[1], Some(h[2]));
    c.key_back(9, 3, 53, h[0], Some(pid(9, 1)));
    let u = c.bytes();
    x.import(&u).unwrap();
    let mut order: Vec<Vec<u8>> = vec![u];
    // Heads that do not exist: the move waits.
    let mut c = Craft::new(&[1, 2, 7, 9]);
    c.move_op(9, 4, 54, &[pid(7, 5), h[0]], &[], None, None, None);
    let waiting = c.bytes();
    x.import(&waiting).unwrap();
    order.push(waiting);
    sound(&x).unwrap();
    for u in order.iter().rev() {
        y.import(u).unwrap();
    }
    sound(&y).unwrap();
    assert_eq!(shown(&x), shown(&y));
    // Ten thousand moves into the end's gap, each after the last: in proportion.
    let mut c = Craft::new(&[1, 2, 10]);
    let k = 10_000u64;
    for i in 0..k {
        let left = (i > 0).then(|| pid(10, i - 1));
        c.move_op(
            10,
            i,
            100 + i,
            &[h[(i % 3) as usize]],
            &[],
            None,
            left,
            None,
        );
    }
    let many = c.bytes();
    let mut z = load(&x.snapshot(), 4);
    let waiting_before = z.pending().ops;
    let t = std::time::Instant::now();
    z.import(&many).unwrap();
    let e = t.elapsed();
    sound(&z).unwrap();
    assert_eq!(z.pending().ops, waiting_before, "the moves are integrated");
    println!("10,000 moves into one gap: {:.3} s", e.as_secs_f64());
}

/// The update of `k` crafted moves of peer 9 into the gap of the end of the list, each of one of
/// the three sections of `h`: at the start of the gap, each before the last one (its left none, its
/// right the last move's position); in its middle, each before the last one (after 1,000 moves
/// appended, each next one between the 500th position and the last one put there); or at its end,
/// each after the last one. A writer makes each of them: a move right before a section whose key
/// ends with the gap's first position, or with the position put last there, or to the end.
fn moves_into_one_gap(h: &[Id], k: u64, place: &str) -> Vec<u8> {
    let mut c = Craft::new(&[1, 9]);
    let head = |i: u64| [h[(i % 3) as usize]];
    let mut counter = 0u64;
    if place == "middle" {
        for i in 0..1000u64 {
            let left = (i > 0).then(|| pid(9, i - 1));
            c.move_op(9, i, 10 + i, &head(i), &[], None, left, None);
        }
        counter = 1000;
    }
    for i in 0..k {
        let n = counter + i;
        let (left, right) = match place {
            "start" => (None, (i > 0).then(|| pid(9, n - 1))),
            "middle" => (
                Some(pid(9, 499)),
                Some(pid(9, if i == 0 { 500 } else { n - 1 })),
            ),
            _ => ((n > 0).then(|| pid(9, n - 1)), None),
        };
        c.move_op(9, n, 10 + n, &head(n), &[], None, left, right);
    }
    c.bytes()
}

/// Moves into one gap, each before the last one at its start or in its middle, or each after
/// the last one at its end: each finds its place in the gap's list from its left origin and puts
/// its position there, labelling a few positions again where there is no room between two labels
/// (`src/labels.rs`), so that the time grows in proportion to the moves. Until positions had
/// labels, each was an index in the gap's list and a move put before the others renumbered every
/// one after it: 10,000 moves at the start took 0.58 s and 20,000 2.4 s in release (a growth of
/// 2.04), where they take 0.015 s and 0.032 s now.
///
/// Judged by how the time grows over four sizes, each doubling the one before, each the least of
/// several runs taken in turns ([`fastest_of`], [`growth`]), and never by a time of the machine's:
/// held under [`SQUARE`]. A document of the smallest size at each place is held against the
/// crate's checks, which make every gap's list again from scratch by FORMAT.md's scan.
#[test]
fn moves_into_one_gap_at_its_start() {
    let (base, h) = paragraphs(&["a", "b", "c"]);
    let snap = base.snapshot();
    let sizes = [1_250u64, 2_500, 5_000, 10_000];
    let mut wrong = Vec::new();
    for place in ["start", "middle", "end"] {
        let updates: Vec<(u64, Vec<u8>)> = sizes
            .iter()
            .map(|&k| (k, moves_into_one_gap(&h, k, place)))
            .collect();
        let mut checked = false;
        let took = fastest_of(4, &sizes, |k| {
            let u = &updates.iter().find(|w| w.0 == k).unwrap().1;
            let mut z = load(&snap, 4);
            let t = std::time::Instant::now();
            let r = z.import(u).unwrap();
            let e = t.elapsed().as_secs_f64();
            assert_eq!(r.pending, 0, "the moves are integrated");
            if !checked {
                sound(&z).unwrap();
                checked = true;
            }
            [e]
        });
        let points: Vec<(f64, f64)> = updates
            .iter()
            .zip(&took)
            .map(|((k, _), t)| (*k as f64, t[0]))
            .collect();
        let g = growth(&points);
        for (k, t) in &points {
            println!("{k} moves into one gap, at its {place}: {:.3} ms", t * 1e3);
        }
        println!("moves into one gap, at its {place}: growth {g:.2}");
        if g >= SQUARE {
            wrong.push(format!(
                "moves into one gap at its {place}: the time grows as their number to the power \
                 {g:.2} (held under {SQUARE}): {points:?}"
            ));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// Heads made one after another at one place (Enter pressed again and again inside a paragraph),
/// in a document whose list's order is kept (a section was moved): each new head takes a label
/// right after the one before it, labelling a few heads again where there is no room
/// (`src/labels.rs`). Until the list's order had these labels, a head that found no room between
/// two labels labelled every head of the document again, which happened every 32 heads made at
/// one place: in release, 10,000 heads took 0.088 s and 40,000 1.25 s in a document of three
/// sections (a growth of 1.9), and 20,000 heads 0.97 s in one of 20,000 sections, where they take
/// 0.035 s, 0.17 s and 0.097 s now.
///
/// Judged by how the time grows over four sizes, as above, held under [`SQUARE`]; the document of
/// the smallest size is held against the crate's checks.
#[test]
fn heads_made_one_after_another_at_one_place() {
    let (mut base, h) = paragraphs(&["abc", "def", "ghi"]);
    mv(&mut base, &[h[1]], Destination::Before(h[0]));
    let snap = base.snapshot();
    let sizes = [2_500u64, 5_000, 10_000, 20_000];
    let mut checked = false;
    let took = fastest_of(3, &sizes, |n| {
        let mut z = load(&snap, 4);
        let t = std::time::Instant::now();
        // (From inside "abc": "def" is shown first.)
        for at in 6..6 + n as usize {
            z.transact()
                .insert_head(at, &[], InsertMarks::Exact(&[]))
                .unwrap();
            z.close_group();
        }
        let e = t.elapsed().as_secs_f64();
        if !checked {
            sound(&z).unwrap();
            assert_eq!(para(&z).len(), n as usize + 3);
            checked = true;
        }
        [e]
    });
    let points: Vec<(f64, f64)> = sizes
        .iter()
        .zip(&took)
        .map(|(n, t)| (*n as f64, t[0]))
        .collect();
    let g = growth(&points);
    for (n, t) in &points {
        println!("{n} heads made at one place: {:.3} ms", t * 1e3);
    }
    println!("heads made at one place: growth {g:.2}");
    assert!(
        g < SQUARE,
        "the time grows as the heads to the power {g:.2} (held under {SQUARE}): {points:?}"
    );
}

// ----- transactions abandoned, reading without the open group -------------------------------------

/// A transaction that splits a section and moves the new half (and types), then is abandoned:
/// nothing of it may stay (README: "an aborted transaction never was"), with the rope out of the
/// list's order before it or not; a reload shows the same. When the new half was moved, the
/// split's second half stays where the move put it, in the run of another section: the text of
/// the section is cut in two and the replica shows what its own snapshot does not.
#[test]
fn an_abandoned_split_and_move_leaves_nothing() {
    let mut wrong = Vec::new();
    for moved_before in [false, true] {
        for to in [None, Some(1usize), Some(2)] {
            let (base, h) = paragraphs(&["aaaa", "bb", "cc"]);
            let mut d = load(&base.snapshot(), 2);
            if moved_before {
                mv(&mut d, &[h[2]], Destination::Before(h[0]));
            }
            let before = shown(&d);
            let dest = match to {
                None => Destination::End,
                Some(i) => Destination::Before(h[i]),
            };
            {
                let mut t = d.transact();
                let p = t.doc().position_of(h[0]).unwrap().pos + 3;
                let n = t.insert_head(p, &[], InsertMarks::Exact(&[])).unwrap();
                t.move_sections(&[n], dest).unwrap();
                let q = t.doc().position_of(n).unwrap().pos + 1;
                t.insert(q, "q", InsertMarks::Exact(&[])).unwrap();
                t.abort();
            }
            let case = format!("split then moved; moved before {moved_before}, to {to:?}");
            if let Err(e) = d.check_invariants() {
                wrong.push(format!("{case}: invariants: {e}"));
                continue;
            }
            let reloaded = shown(&load(&d.snapshot(), 3));
            let now = shown(&d);
            if now != before || reloaded != before {
                wrong.push(format!(
                    "{case}: shows {:?} (its snapshot shows {:?}), was {:?}",
                    now.text, reloaded.text, before.text
                ));
            }
            // The other way round: the section moved, then split, then abandoned.
            let mut d = load(&base.snapshot(), 2);
            if moved_before {
                mv(&mut d, &[h[2]], Destination::Before(h[0]));
            }
            let target = if to == Some(0) { h[1] } else { h[0] };
            {
                let mut t = d.transact();
                if Destination::Before(target) != dest {
                    t.move_sections(&[target], dest).unwrap();
                }
                let p = t.doc().position_of(target).unwrap().pos + 2;
                t.insert_head(p, &[], InsertMarks::Exact(&[])).unwrap();
                t.abort();
            }
            let case = format!("moved then split; moved before {moved_before}, to {to:?}");
            if let Err(e) = d.check_invariants() {
                wrong.push(format!("{case}: invariants: {e}"));
                continue;
            }
            let now = shown(&d);
            if now != before {
                wrong.push(format!(
                    "{case}: shows {:?}, was {:?}",
                    now.text, before.text
                ));
            }
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// Reading without the open group shows the document as it was before the group's moves and
/// splits, and leaves it as it is after.
#[test]
fn reading_without_an_open_group_of_moves_and_splits() {
    let (base, h) = paragraphs(&["aaaa", "bb", "cc"]);
    let mut d = load(&base.snapshot(), 2);
    let was = (d.text(), d.sections());
    d.transact()
        .move_sections(&[h[0]], Destination::End)
        .unwrap();
    let p = at(&d, h[0], 2);
    let n = d
        .transact()
        .insert_head(p, &[], InsertMarks::Exact(&[]))
        .unwrap();
    d.transact()
        .move_sections(&[n, h[1]], Destination::Before(h[2]))
        .unwrap();
    let now = (d.text(), d.sections(), para(&d));
    let seen = d.read_without_open_group(|d| {
        (
            d.text(),
            d.sections()
                .into_iter()
                .filter(|x| *x != n)
                .collect::<Vec<_>>(),
        )
    });
    assert_eq!(seen, was);
    d.check_invariants().unwrap();
    assert_eq!((d.text(), d.sections(), para(&d)), now);
    sound(&d).unwrap();
}

// ----- undo among three movers, a redo after another's move ---------------------------------------

/// Three replicas move one section at once; their undos, in every order of the three, each
/// settled in every order of delivery: after all three the section is back where it was.
#[test]
fn three_moves_of_one_section_undone_in_every_order() {
    for undo_order in permutations(3) {
        let (base, h) = paragraphs(&["a", "b", "c", "d"]);
        let mut w = World::new(&base, 3);
        let dests = [
            Destination::End,
            Destination::Before(h[0]),
            Destination::Before(h[3]),
        ];
        for (i, to) in dests.iter().enumerate() {
            w.act(i, |d| mv(d, &[h[1]], *to));
        }
        w.meet();
        for &i in &undo_order {
            w.act(i, |d| assert!(d.undo().unwrap()));
            w.meet();
        }
        w.settle();
        assert_eq!(
            w.para(),
            ["a", "b", "c", "d"],
            "undos in the order {undo_order:?}"
        );
    }
}

/// A's move undone, B moves the section having seen the undo, A redoes: B chose since, so the
/// section stays where B put it.
#[test]
fn a_redo_after_another_moved_the_section_leaves_it() {
    let (base, h) = paragraphs(&["a", "b", "c", "d"]);
    let mut w = World::new(&base, 2);
    w.act(0, |d| mv(d, &[h[1]], Destination::End));
    w.act(0, |d| assert!(d.undo().unwrap()));
    w.give(0, 1);
    w.act(1, |d| mv(d, &[h[1]], Destination::Before(h[0])));
    w.give(1, 0);
    w.act(0, |d| {
        d.redo().unwrap();
    });
    w.settle();
    assert_eq!(w.para(), ["b", "a", "c", "d"]);
}

// ----- the first section ---------------------------------------------------------------------------

/// Text before every head, a head made before it (it takes that text), moves of it and before it
/// at the same time: nothing lost, the same everywhere.
#[test]
fn the_first_section_and_moves() {
    let (base, h) = paragraphs(&["a", "b"]);
    let mut d = load(&base.snapshot(), 2);
    typed(&mut d, 0, "^^");
    let mut w = World::new(&d, 2);
    w.act(0, |d| {
        split(d, 0);
    });
    w.act(1, |d| mv(d, &[h[1]], Destination::Before(h[0])));
    w.settle();
    let all = w.para().concat();
    assert_eq!(all.matches('^').count(), 2, "{:?}", w.para());
    w.act(1, |d| {
        let first = d.sections()[0];
        mv(d, &[first], Destination::End);
    });
    w.settle();
    assert_eq!(w.para().concat().matches('^').count(), 2, "{:?}", w.para());
}

// ----- an undo of a part of a move -------------------------------------------------------------------

/// A crafted `Undo` that names one counter of a move of two sections: the choice of that counter's
/// head is withdrawn, the other stands, the same in either order of delivery.
#[test]
fn an_undo_of_one_counter_of_a_move() {
    let (base, h) = paragraphs(&["a", "b", "c", "d"]);
    let mut c = Craft::new(&[1, 9]);
    c.move_op(9, 0, 100, &[h[0], h[1]], &[], None, None, None);
    let moved = c.bytes();
    let mut c = Craft::new(&[1, 9]);
    c.undo_op(9, 2, 102, &[(0, 1, 1)]);
    let undone = c.bytes();
    let mut x = load(&base.snapshot(), 2);
    let mut y = load(&base.snapshot(), 3);
    x.import(&moved).unwrap();
    x.import(&undone).unwrap();
    y.import(&undone).unwrap();
    y.import(&moved).unwrap();
    sound(&x).unwrap();
    sound(&y).unwrap();
    assert_eq!(shown(&x), shown(&y));
    assert_eq!(para(&x), ["a", "c", "d", "b"]);
}

// ----- what a split costs once splits were undone ------------------------------------------------

/// What a new head (a split), its undo and a move cost on a document of `n` sections once a move
/// was made, with each number of undone splits of `undone_splits` in its history (`Doc` keeps the
/// undone heads for good): for each, the fastest of nine rounds (seconds), each round a split at
/// another place, its undo, and a move with its undo.
fn split_costs(n: usize, undone_splits: &[usize]) -> Vec<(usize, [f64; 3])> {
    let texts: Vec<String> = (0..n)
        .map(|i| format!("paragraph {i} of a long text"))
        .collect();
    let refs: Vec<&str> = texts.iter().map(|s| s.as_str()).collect();
    let (base, h) = paragraphs(&refs);
    let mut d = load(&base.snapshot(), 2);
    mv(&mut d, &[h[n / 2]], Destination::Before(h[10]));
    let mut out = Vec::new();
    let mut undone = 0usize;
    for &target in undone_splits {
        while undone < target {
            let p = at(&d, h[(undone * 97 + 13) % n], 4);
            split(&mut d, p);
            assert!(d.undo().unwrap());
            undone += 1;
        }
        d.clear_undo();
        let mut times = [f64::MAX; 3];
        for round in 0..9 {
            let p = at(&d, h[(round * 1999 + 7) % n], 6);
            let t = std::time::Instant::now();
            split(&mut d, p);
            times[0] = times[0].min(t.elapsed().as_secs_f64());
            let t = std::time::Instant::now();
            assert!(d.undo().unwrap());
            times[1] = times[1].min(t.elapsed().as_secs_f64());
            let t = std::time::Instant::now();
            d.transact()
                .move_sections(
                    &[h[(round * 31 + 100) % n]],
                    Destination::Before(h[round + 1]),
                )
                .unwrap();
            d.close_group();
            times[2] = times[2].min(t.elapsed().as_secs_f64());
            assert!(d.undo().unwrap());
        }
        d.check_invariants().unwrap();
        println!(
            "{n} sections, {target} undone splits: a split {:.3} ms, its undo {:.3} ms, a move {:.3} ms",
            times[0] * 1e3,
            times[1] * 1e3,
            times[2] * 1e3
        );
        out.push((target, times));
    }
    out
}

/// A split, its undo and a move on a document of 10,000 sections, with none to 1,000 undone
/// splits in its history, stay about as cheap as on a document of 100 sections with none: each
/// is held to less than 40 times that, measured in the same run, so the speed of the machine does
/// not enter it (the fastest of nine rounds each, `split_costs`). Today at most about 8 times for
/// a split and its undo and 2 for a move, 10 on a machine running four times the tests beside
/// fourteen loops on fourteen cores (in a debug build on a laptop: a split 0.019 ms on the
/// short document, 0.026 ms on the long one with none, 0.14 ms with 1,000). Placing every undone
/// split again at every new head makes a split about 450 times as long from 40 undone splits on
/// (9 ms with 40, 21 ms with 1,000), and placing every section again at every split about 100
/// times (9 ms).
#[test]
fn a_split_on_a_long_document_with_undone_splits() {
    let short = split_costs(100, &[0])[0].1;
    let mut wrong = Vec::new();
    for (undone, times) in &split_costs(10_000, &[0, 10, 40, 200, 1000]) {
        for (i, what) in ["a split", "its undo", "a move"].iter().enumerate() {
            let ratio = times[i] / short[i].max(1e-9);
            if ratio >= 40.0 {
                wrong.push(format!(
                    "{what} with {undone} undone splits takes {ratio:.0} times as long as on a short document ({:.3} ms against {:.3} ms)",
                    times[i] * 1e3,
                    short[i] * 1e3
                ));
            }
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// The same held to a time: a split takes less than 0.25 ms at worst in a release build (today
/// about 0.02 ms on a laptop; placing every undone split again made it about 2 ms), 2.5 ms in a
/// debug build. Run with the long runs (`cargo test --release -- --ignored`), on one thread.
#[test]
#[ignore = "a time of the machine's: cargo test --release --test moves_attacked -- --ignored --test-threads=1 a_split_on_a_long_document_takes_a_bounded_time"]
fn a_split_on_a_long_document_takes_a_bounded_time() {
    let bound = if cfg!(debug_assertions) {
        2.5e-3
    } else {
        0.25e-3
    };
    let worst = split_costs(10_000, &[0, 10, 40, 200, 1000])
        .iter()
        .map(|c| c.1[0])
        .fold(0f64, f64::max);
    assert!(
        worst < bound,
        "a split takes {:.3} ms at worst",
        worst * 1e3
    );
}

// ----- the property test -------------------------------------------------------------------------

/// SplitMix64.
struct Rng(u64);

impl Rng {
    fn new(seed: u64) -> Rng {
        Rng(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ 0x5DEE_CE66_D1CE_4E5B)
    }
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }
    fn below(&mut self, n: usize) -> usize {
        (self.next() % n.max(1) as u64) as usize
    }
    fn between(&mut self, a: usize, b: usize) -> usize {
        a + self.below(b - a + 1)
    }
    fn chance(&mut self, p: f64) -> bool {
        (self.next() >> 11) as f64 / (1u64 << 53) as f64 <= p
    }
}

/// What a session knows besides its replicas.
struct Track {
    /// The next character to type (each typed once).
    next: u32,
    /// Characters a deletion covered, by anybody.
    deleted: HashSet<char>,
    /// Characters typed by replica 0, which never undoes or redoes.
    by_zero: HashSet<char>,
}

impl Track {
    fn fresh(&mut self, n: usize) -> String {
        (0..n)
            .map(|_| {
                let c = char::from_u32(0x4E00 + self.next).expect("a character");
                self.next += 1;
                c
            })
            .collect()
    }
}

/// The visible heads of `d`, in the order shown.
fn visible_heads(d: &Doc) -> Vec<Id> {
    d.sections()
        .into_iter()
        .filter(|h| d.position_of(*h).is_some_and(|p| p.visible))
        .collect()
}

/// Right after a local move: the visible heads it named are shown one after the other in its
/// order, right before `to` when `to` is visible, at the end for `End`.
fn moved_where_it_says(d: &Doc, heads: &[Id], to: Destination) -> Result<(), String> {
    let vis = visible_heads(d);
    let named: Vec<Id> = heads.iter().copied().filter(|h| vis.contains(h)).collect();
    if named.is_empty() {
        return Ok(());
    }
    let first = vis.iter().position(|x| *x == named[0]).expect("visible");
    if vis.len() < first + named.len() || vis[first..first + named.len()] != named[..] {
        return Err(format!(
            "a move of {heads:?} to {to:?} shows {:?} (visible heads {vis:?})",
            para(d)
        ));
    }
    let after = vis.get(first + named.len()).copied();
    let ok = match to {
        Destination::End => after.is_none(),
        Destination::Before(t) => !d.position_of(t).is_some_and(|p| p.visible) || after == Some(t),
    };
    if !ok {
        return Err(format!(
            "a move of {heads:?} to {to:?} is not right before it: {:?}",
            para(d)
        ));
    }
    Ok(())
}

/// One random local action of replica `i` on `d`.
fn act(d: &mut Doc, i: usize, rng: &mut Rng, tr: &mut Track) -> Result<String, String> {
    let len = d.len();
    let what = match rng.below(22) {
        0..=4 => {
            let pos = rng.between(0, len);
            let s = tr.fresh(rng.between(1, 3));
            if i == 0 {
                tr.by_zero.extend(s.chars());
            }
            let bold = [("bold", Value::Bool(true))];
            let marks: &[(&str, Value)] = if rng.chance(0.3) { &bold } else { &[] };
            d.transact()
                .insert(pos, &s, InsertMarks::Exact(marks))
                .unwrap();
            format!("type {s:?} at {pos}")
        }
        5 | 6 => {
            let pos = rng.between(0, len);
            d.transact()
                .insert_head(
                    pos,
                    &[("k", Value::Int(rng.below(9) as i64))],
                    InsertMarks::Exact(&[]),
                )
                .unwrap();
            format!("split at {pos}")
        }
        7 => {
            let vis = visible_heads(d);
            if vis.is_empty() {
                return Ok("no join".into());
            }
            let h = vis[rng.below(vis.len())];
            let p = d.position_of(h).unwrap().pos;
            d.transact().delete(p..p + 1).unwrap();
            format!("join {h:?}")
        }
        8 | 9 => {
            let a = rng.between(0, len);
            let b = (a + rng.between(1, 4)).min(len);
            let gone: Vec<char> = d.text().chars().skip(a).take(b - a).collect();
            tr.deleted.extend(gone);
            d.transact().delete(a..b).unwrap();
            format!("delete {a}..{b}")
        }
        10 => {
            let a = rng.between(0, len);
            let b = (a + rng.between(1, 5)).min(len);
            let (k, v) = if rng.chance(0.5) {
                (
                    "bold",
                    if rng.chance(0.3) {
                        Value::Null
                    } else {
                        Value::Bool(true)
                    },
                )
            } else {
                ("link", Value::Str(format!("u{}", rng.below(3)).into()))
            };
            d.transact().mark(a..b, k, v.clone()).unwrap();
            format!("{k}={v:?} {a}..{b}")
        }
        11..=14 => {
            let all = d.sections();
            if all.is_empty() {
                return Ok("no move".into());
            }
            // A random set, or a run of sections shown one after the other (a block of several).
            let mut heads: Vec<Id> = Vec::new();
            if rng.chance(0.5) {
                let s = rng.below(all.len());
                let k = rng.between(1, 3).min(all.len() - s);
                heads.extend(&all[s..s + k]);
            } else {
                for _ in 0..rng.between(1, 3) {
                    let h = all[rng.below(all.len())];
                    if !heads.contains(&h) {
                        heads.push(h);
                    }
                }
            }
            let rest: Vec<Id> = all.iter().copied().filter(|h| !heads.contains(h)).collect();
            let to = if rest.is_empty() || rng.chance(0.2) {
                Destination::End
            } else {
                Destination::Before(rest[rng.below(rest.len())])
            };
            d.transact().move_sections(&heads, to).unwrap();
            moved_where_it_says(d, &heads, to)?;
            format!("move {heads:?} to {to:?}")
        }
        15 => {
            // A move as a step of its own, taken back at once: the order and the text it found.
            let all = d.sections();
            if all.len() < 2 || i == 0 {
                return Ok("no move and back".into());
            }
            d.close_group();
            let before = (d.sections(), d.text(), para(d));
            let h = all[rng.below(all.len())];
            let to = if rng.chance(0.3) {
                Destination::End
            } else {
                let rest: Vec<Id> = all.iter().copied().filter(|x| *x != h).collect();
                Destination::Before(rest[rng.below(rest.len())])
            };
            d.transact().move_sections(&[h], to).unwrap();
            // (A move that changed nothing shown may be no step: then nothing is taken back.)
            if d.close_group() && d.undo().unwrap() {
                let after = (d.sections(), d.text(), para(d));
                if after != before {
                    return Err(format!(
                        "a move of {h:?} to {to:?} undone at once: {:?}, it was {:?}",
                        after.2, before.2
                    ));
                }
            }
            format!("move {h:?} to {to:?} and back")
        }
        16 | 17 if i != 0 => format!("undo {}", d.undo().unwrap()),
        18 if i != 0 => format!("redo {}", d.redo().unwrap()),
        19 => {
            if let Some(&h) = d.sections().get(rng.below(d.sections().len().max(1))) {
                d.transact()
                    .set_field(h, "k", Value::Int(rng.below(9) as i64))
                    .unwrap();
            }
            "field".into()
        }
        20 => {
            let all = d.sections();
            if let Some(&h) = all.first() {
                let mut t = d.transact();
                t.move_sections(&[h], Destination::End).unwrap();
                let at = t.doc().len();
                t.insert(at, "\u{2603}", InsertMarks::Exact(&[])).unwrap();
                t.abort();
            }
            "aborted move".into()
        }
        _ => "nothing".into(),
    };
    if rng.chance(0.7) {
        d.close_group();
    }
    Ok(what)
}

/// One session: two to four replicas (replica 0 never undoes), updates delivered in parts and
/// in random orders, replicas reloaded; at the end every replica, a replica that took every
/// update in the reverse order of its making and one that took them in a random order with a
/// reload in the middle must agree and be sound, and nothing replica 0 typed and nobody deleted
/// may be missing.
fn session(seed: u64, steps: usize) -> Result<(), String> {
    let mut rng = Rng::new(seed);
    let n = rng.between(2, 4);
    let (base, _) = paragraphs(&["ab", "cd", "ef", "gh"]);
    let bs = base.snapshot();
    let mut docs: Vec<Doc> = (0..n).map(|i| load(&bs, i as u64 + 2)).collect();
    for d in docs.iter_mut() {
        if rng.chance(0.3) {
            d.set_redo_deletion(RedoDeletion::LeaveRestored);
        }
    }
    let mut tr = Track {
        next: 0,
        deleted: HashSet::new(),
        by_zero: HashSet::new(),
    };
    let mut sent: Vec<Vec<Vec<u8>>> = vec![Vec::new(); n];
    let mut all: Vec<Vec<u8>> = Vec::new();
    let mut last: Vec<VersionVector> = docs.iter().map(|d| d.version()).collect();
    let mut log: Vec<String> = Vec::new();
    let trace = std::env::var("ATTACK_TRACE").is_ok();
    let fail = |what: String, log: &[String]| {
        if trace {
            format!("seed {seed}: {what}\n{}", log.join("\n"))
        } else {
            format!("seed {seed}: {what}")
        }
    };
    for step in 0..steps {
        let i = rng.below(n);
        match rng.below(10) {
            0..=5 => {
                let a = act(&mut docs[i], i, &mut rng, &mut tr)
                    .map_err(|e| fail(format!("step {step}, replica {i}: {e}"), &log))?;
                log.push(format!("#{step} r{i}: {a} -> {:?}", para(&docs[i])));
                let u = docs[i].export_since(&last[i]);
                last[i] = docs[i].version();
                sent[i].push(u.clone());
                all.push(u);
            }
            6..=8 => {
                let j = rng.below(n);
                if j != i && !sent[j].is_empty() {
                    let k = rng.below(sent[j].len());
                    let u = sent[j][k].clone();
                    docs[i]
                        .import(&u)
                        .map_err(|e| fail(format!("step {step}: {e}"), &log))?;
                    log.push(format!(
                        "#{step} r{i} takes r{j}'s {k} -> {:?}",
                        para(&docs[i])
                    ));
                }
            }
            _ => {
                if rng.chance(0.3) {
                    let s = docs[i].snapshot();
                    let peer = docs[i].peer();
                    let how = docs[i].options().redo_deletion;
                    docs[i] = Doc::from_snapshot(peer, options(), &s)
                        .map_err(|e| fail(format!("step {step}: reload: {e}"), &log))?;
                    docs[i].set_redo_deletion(how);
                    log.push(format!("#{step} r{i} reloaded"));
                } else {
                    let j = rng.below(n);
                    let u = docs[j].export_since(&docs[i].version());
                    docs[i]
                        .import(&u)
                        .map_err(|e| fail(format!("step {step}: {e}"), &log))?;
                    log.push(format!(
                        "#{step} r{i} syncs from r{j} -> {:?}",
                        para(&docs[i])
                    ));
                }
            }
        }
        docs[i]
            .check_invariants()
            .map_err(|e| fail(format!("step {step}, replica {i}: {e}"), &log))?;
    }
    // The open groups are closed and sent.
    for i in 0..n {
        docs[i].close_group();
        let u = docs[i].export_since(&last[i]);
        all.push(u);
    }
    for _ in 0..2 {
        for i in 0..n {
            for j in 0..n {
                if i != j {
                    let u = docs[j].export_since(&docs[i].version());
                    docs[i]
                        .import(&u)
                        .map_err(|e| fail(format!("the end: {e}"), &log))?;
                }
            }
        }
    }
    let want = shown(&docs[0]);
    for (i, d) in docs.iter().enumerate() {
        sound(d).map_err(|e| fail(format!("the end, replica {i}: {e}"), &log))?;
        if shown(d) != want {
            return Err(fail(
                format!("replica {i} differs: {}", differ(&shown(d), &want)),
                &log,
            ));
        }
    }
    // Every update in the reverse order of its making, then in a random order with a reload.
    let mut rev = load(&bs, 60);
    for u in all.iter().rev() {
        rev.import(u)
            .map_err(|e| fail(format!("in reverse: {e}"), &log))?;
    }
    sound(&rev).map_err(|e| fail(format!("in reverse: {e}"), &log))?;
    if shown(&rev) != want {
        return Err(fail(
            format!("in reverse order: {}", differ(&shown(&rev), &want)),
            &log,
        ));
    }
    let mut idx: Vec<usize> = (0..all.len()).collect();
    for k in (1..idx.len()).rev() {
        idx.swap(k, rng.below(k + 1));
    }
    let mut shuffled = load(&bs, 61);
    for (k, &u) in idx.iter().enumerate() {
        if k == idx.len() / 2 {
            let s = shuffled.snapshot();
            shuffled = load(&s, 61);
        }
        shuffled
            .import(&all[u])
            .map_err(|e| fail(format!("shuffled: {e}"), &log))?;
    }
    sound(&shuffled).map_err(|e| fail(format!("shuffled: {e}"), &log))?;
    if shown(&shuffled) != want {
        return Err(fail(
            format!("in a random order: {}", differ(&shown(&shuffled), &want)),
            &log,
        ));
    }
    // No character twice (each was typed once).
    let mut twice = HashSet::new();
    for c in want.text.chars().filter(|c| *c != '\u{FFFC}') {
        if !twice.insert(c) {
            return Err(fail(
                format!("{c:?} is shown twice: {:?}", para(&docs[0])),
                &log,
            ));
        }
    }
    // Nothing typed by replica 0 and covered by no deletion is missing.
    let text: HashSet<char> = want.text.chars().collect();
    let mut lost: Vec<char> = tr
        .by_zero
        .iter()
        .copied()
        .filter(|c| !tr.deleted.contains(c) && !text.contains(c))
        .collect();
    lost.sort_unstable();
    if !lost.is_empty() {
        return Err(fail(format!("lost {lost:?}: {:?}", para(&docs[0])), &log));
    }
    Ok(())
}

fn env(name: &str, default: u64) -> u64 {
    std::env::var(name)
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(default)
}

/// One session by its seed, traced (`ATTACK_TRACE=1 ATTACK_SEED=4`).
#[test]
#[ignore = "a replay"]
fn attacked_one() {
    if let Err(e) = session(env("ATTACK_SEED", 0), env("ATTACK_STEPS", 80) as usize) {
        panic!("{e}");
    }
}

#[test]
fn attacked() {
    let mut bad = Vec::new();
    for seed in 0..200 {
        if let Err(e) = session(seed, 80) {
            bad.push(e);
        }
    }
    assert!(
        bad.is_empty(),
        "{} of 200 failed:\n{}",
        bad.len(),
        bad[..bad.len().min(5)].join("\n")
    );
}

/// The same, long (`ATTACK_SESSIONS`, `ATTACK_SEED`, `ATTACK_STEPS`), counted by the first words
/// of the failure.
#[test]
#[ignore = "long: run in release"]
fn attacked_long() {
    let n = env("ATTACK_SESSIONS", 20_000);
    let seed = env("ATTACK_SEED", 1);
    let steps = env("ATTACK_STEPS", 120) as usize;
    let mut bad = Vec::new();
    let mut kinds: BTreeMap<String, usize> = BTreeMap::new();
    for s in seed..seed + n {
        if let Err(e) = session(s, steps) {
            println!("{e}");
            let k: String = e.split(':').nth(1).unwrap_or("").chars().take(40).collect();
            *kinds.entry(k).or_default() += 1;
            bad.push(s);
        }
        if (s - seed + 1).is_multiple_of(2000) {
            println!("{} of {n} sessions, {} failed", s - seed + 1, bad.len());
        }
    }
    println!(
        "{n} sessions from seed {seed}, {steps} steps: {} failed {kinds:?}",
        bad.len()
    );
    assert!(bad.is_empty(), "{bad:?}");
}
