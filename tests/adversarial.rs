//! Attacks on the engine through its public API: cases written to break what the README, the
//! docs and Peritext promise, and what an editor needs of it (no character lost, convergence,
//! bounded memory), beside the tests of each part in `tests/suite`.
//!
//! Most run by default. The measurements, and the cases that are heavy in debug, are
//! `#[ignore]`d:
//!
//! ```text
//! cargo test --release --test adversarial -- --include-ignored --nocapture --test-threads=1
//! ```
//!
//! Two cases ask for what `Reach::Seen` and `with_stop` do (an embed or a chosen character
//! stops a mark's growth), and say so.
//!
//! In order: convergence of replicas configured otherwise, hostile input and the memory it
//! takes, snapshots read again, undo, marks over tombstones, cursors, random sessions delivered
//! in slices cut anywhere, change sets, what the history costs; then aborted transactions, the
//! time of small updates and of operations known already, memory a byte of input, crafted
//! operations of every kind among honest edits, what waits, a restart from an older snapshot;
//! then crafted writers with peer ids below, between and above the honest ones, the change sets
//! as a UTF-16 editor applies them (also with frequent resets), two operations of one id in one
//! input (refused whole, `Error::Conflict`, FORMAT.md "One operation an id"), the book-size
//! paths, everything undone and redone at the engine, a mark set's id kept for a document's
//! life, what a cursor costs, the format's own refusals and what an insertion inherits.
//!
//! Longer runs take their sizes from the environment: `CRDT_CRAFTED` (rounds of crafted
//! origins, 4,000 by default), `CRDT_SESSIONS` and `CRDT_SEED` (random sessions), and the others
//! named at each test.

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;
use std::collections::BTreeMap;

use iw_crdt::{
    Assoc, Change, Chunk, Content, Doc, DocId, DocOptions, Error, Expand, InsertMarks, Limits,
    MarkRules, PeerId, Reach, Unit, Value, VersionVector,
};

// ----- memory, counted -----------------------------------------------------------

/// Counts what the thread that asks allocated (other tests of this file allocate and
/// free beside a measurement, on threads of their own).
struct Counting;

thread_local! {
    static NOW: Cell<isize> = const { Cell::new(0) };
}

fn now_allocated() -> usize {
    NOW.with(|n| n.get()).max(0) as usize
}

fn count(by: isize) {
    let _ = NOW.try_with(|n| n.set(n.get() + by));
}

unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, l: Layout) -> *mut u8 {
        let p = unsafe { System.alloc(l) };
        if !p.is_null() {
            count(l.size() as isize);
        }
        p
    }
    unsafe fn dealloc(&self, p: *mut u8, l: Layout) {
        unsafe { System.dealloc(p, l) };
        count(-(l.size() as isize));
    }
}

#[global_allocator]
static ALLOC: Counting = Counting;

// ----- helpers --------------------------------------------------------------------

/// A SplitMix64 of this file's own.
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
        (self.next() % n.max(1) as u64) as usize
    }
    fn chance(&mut self, p: f64) -> bool {
        (self.next() >> 11) as f64 / (1u64 << 53) as f64 <= p
    }
}

fn peer(p: u64) -> PeerId {
    PeerId::new(p).unwrap()
}

fn opts(rules: MarkRules) -> DocOptions {
    DocOptions {
        unit: Unit::Char,
        marks: rules,
        ..DocOptions::default()
    }
}

fn new_doc(p: u64) -> Doc {
    Doc::new(peer(p), DocId::new(5), opts(MarkRules::new(Expand::After)))
}

fn same_doc(p: u64, of: &Doc) -> Doc {
    Doc::from_snapshot(peer(p), of.options().clone(), &of.snapshot()).unwrap()
}

/// The visible units, each with its marks, embeds with their fields.
fn units(d: &Doc) -> Vec<String> {
    let mut out = Vec::new();
    for c in d.chunks() {
        match c {
            Chunk::Text { text, marks, .. } => {
                let m: Vec<String> = marks.iter().map(|(k, v)| format!("{k}={v:?}")).collect();
                for ch in text.chars() {
                    out.push(format!("{ch}[{}]", m.join(",")));
                }
            }
            Chunk::Embed { id, marks, .. } => {
                let m: Vec<String> = marks.iter().map(|(k, v)| format!("{k}={v:?}")).collect();
                out.push(format!("<{id} {:?}>[{}]", d.fields(id), m.join(",")));
            }
        }
    }
    out
}

fn meet(a: &mut Doc, b: &mut Doc) {
    let to_b = a.export_since(&b.version());
    let to_a = b.export_since(&a.version());
    b.import(&to_b).unwrap();
    a.import(&to_a).unwrap();
}

fn shuffled(n: usize, rng: &mut Rng) -> Vec<usize> {
    let mut v: Vec<usize> = (0..n).collect();
    for k in (1..n).rev() {
        v.swap(k, rng.below(k + 1));
    }
    v
}

/// Which characters show `key`.
fn marked(d: &Doc, key: &str) -> String {
    let mut s = String::new();
    for c in d.chunks() {
        if let Chunk::Text { text, marks, .. } = c
            && marks.get(key).is_some()
        {
            s.push_str(text);
        }
    }
    s
}

/// A writer of raw bytes in the format of FORMAT.md.
#[derive(Default)]
struct Raw {
    strings: Vec<String>,
    peers: Vec<u64>,
    ops: u64,
    body: Vec<u8>,
}

type At = (u64, u64);

impl Raw {
    fn vi(v: u64, out: &mut Vec<u8>) {
        let mut v = v;
        while v >= 0x80 {
            out.push(v as u8 | 0x80);
            v >>= 7;
        }
        out.push(v as u8);
    }
    fn peer(&mut self, p: u64) -> u64 {
        if let Some(i) = self.peers.iter().position(|x| *x == p) {
            return i as u64;
        }
        self.peers.push(p);
        self.peers.len() as u64 - 1
    }
    fn string(&mut self, s: &str) -> u64 {
        if let Some(i) = self.strings.iter().position(|x| x == s) {
            return i as u64;
        }
        self.strings.push(s.to_string());
        self.strings.len() as u64 - 1
    }
    fn head(&mut self, tag: u8, at: At, lamport: u64) {
        self.ops += 1;
        let p = self.peer(at.0);
        self.body.push(tag);
        Self::vi(p, &mut self.body);
        Self::vi(at.1, &mut self.body);
        Self::vi(lamport, &mut self.body);
    }
    fn id(&mut self, id: Option<At>) {
        match id {
            None => Self::vi(0, &mut self.body),
            Some((p, c)) => {
                let p = self.peer(p) + 1;
                Self::vi(p, &mut self.body);
                Self::vi(c, &mut self.body);
            }
        }
    }
    fn vv(&mut self, vv: &[At]) {
        Self::vi(vv.len() as u64, &mut self.body);
        for (p, c) in vv {
            let p = self.peer(*p);
            Self::vi(p, &mut self.body);
            Self::vi(*c, &mut self.body);
        }
    }
    #[allow(clippy::too_many_arguments)]
    fn text(
        &mut self,
        at: At,
        lamport: u64,
        left: Option<At>,
        right: Option<At>,
        rv: Option<At>,
        vv: &[At],
        text: &str,
    ) {
        self.head(1, at, lamport);
        self.id(left);
        self.id(right);
        self.id(rv);
        self.vv(vv);
        Self::vi(0, &mut self.body);
        Self::vi(text.len() as u64, &mut self.body);
        self.body.extend_from_slice(text.as_bytes());
    }
    fn mark(&mut self, at: At, lamport: u64, key: &str, rule: u8, vv: &[At], ranges: &[(At, u64)]) {
        self.head(4, at, lamport);
        let k = self.string(key);
        Self::vi(k, &mut self.body);
        self.body.push(2); // true
        self.body.push(rule);
        self.vv(vv);
        Self::vi(ranges.len() as u64, &mut self.body);
        for ((p, c), len) in ranges {
            let p = self.peer(*p);
            Self::vi(p, &mut self.body);
            Self::vi(*c, &mut self.body);
            Self::vi(*len, &mut self.body);
        }
    }
    fn map_set(&mut self, at: At, lamport: u64, map: &str, key: &str, v: i64) {
        self.head(6, at, lamport);
        let m = self.string(map);
        Self::vi(m, &mut self.body);
        let k = self.string(key);
        Self::vi(k, &mut self.body);
        self.body.push(3);
        Self::vi((v << 1) as u64, &mut self.body);
    }
    fn bytes(&self) -> Vec<u8> {
        let mut out = b"RTCU".to_vec();
        Self::vi(1, &mut out);
        out.extend_from_slice(&5u64.to_le_bytes());
        Self::vi(0, &mut out);
        Self::vi(self.strings.len() as u64, &mut out);
        for s in &self.strings {
            Self::vi(s.len() as u64, &mut out);
            out.extend_from_slice(s.as_bytes());
        }
        Self::vi(self.peers.len() as u64, &mut out);
        for p in &self.peers {
            Self::vi(*p, &mut out);
        }
        Self::vi(self.ops, &mut out);
        out.extend_from_slice(&self.body);
        out
    }
}

// ----- convergence -----------------------------------------------------------------

/// `MarkRules`: "It is kept by each replica, never in the document: the rule
/// is written into each mark operation when it is made, so replicas configured
/// differently still converge". A character marks stop at is part of
/// `MarkRules`, and is written into each mark operation with the rest of its rule:
/// every rule against every other.
#[test]
fn replicas_with_other_boundaries_converge() {
    let with = opts(MarkRules::new(Expand::After).with_stop('\n'));
    let without = opts(MarkRules::new(Expand::After));
    let mut a = Doc::new(peer(1), DocId::new(5), with.clone());
    a.transact()
        .insert(0, "ab\ncd", InsertMarks::Exact(&[]))
        .unwrap();
    let mut b = Doc::from_snapshot(peer(2), without, &a.snapshot()).unwrap();
    // A makes "ab\n" bold; B, not having seen it, types after the line break.
    a.transact().mark(0..3, "bold", Value::Bool(true)).unwrap();
    b.transact()
        .insert(3, "X", InsertMarks::Exact(&[]))
        .unwrap();
    meet(&mut a, &mut b);
    assert_eq!(a.version(), b.version());
    assert_eq!(a.text(), b.text());
    assert_eq!(
        units(&a),
        units(&b),
        "the same operations, another document"
    );
    assert!(!marked(&a, "bold").contains('X'), "A's rule stops there");
    let mut all = Vec::new();
    for e in [Expand::None, Expand::Before, Expand::After, Expand::Both] {
        for r in [Reach::Inside, Reach::Seen] {
            all.push(MarkRules::new(e).with_reach(r));
            all.push(MarkRules::new(e).with_reach(r).with_stop('\n'));
        }
    }
    for ra in &all {
        for rb in &all {
            let mut a = Doc::new(peer(1), DocId::new(5), opts(ra.clone()));
            a.transact()
                .insert(0, "ab\ncd", InsertMarks::Exact(&[]))
                .unwrap();
            let mut b = Doc::from_snapshot(peer(2), opts(rb.clone()), &a.snapshot()).unwrap();
            // Each deletes one and marks a range; each, not having seen the
            // other's, types at both ends of it, inside it and after the break.
            a.transact().delete(1..2).unwrap();
            a.transact().mark(0..3, "bold", Value::Bool(true)).unwrap();
            b.transact().mark(1..4, "bold", Value::Int(2)).unwrap();
            for d in [&mut a, &mut b] {
                for at in [0, 1, 3, 4, 6] {
                    let at = at.min(d.len());
                    d.transact()
                        .insert(at, "X\nY", InsertMarks::Exact(&[]))
                        .unwrap();
                }
                d.transact()
                    .insert_embed(2, &[], InsertMarks::Exact(&[]))
                    .unwrap();
            }
            meet(&mut a, &mut b);
            assert_eq!(units(&a), units(&b), "{ra:?}, {rb:?}");
            assert_eq!(a.digest(), b.digest());
            a.check_marks_naively().unwrap();
            b.check_marks_naively().unwrap();
        }
    }
}

/// README, guarantee 1: "an operation a malicious writer crafts with origins no
/// writer of this crate makes is refused its effect (it is inert, the same on
/// every replica)". Random crafted origins among honest text, every
/// character different, every replica another order of delivery.
fn crafted_round(round: u64) -> Result<(), String> {
    let mut rng = Rng(round.wrapping_mul(7919).wrapping_add(11));
    // Honest text by three peers, each having seen a random part.
    let mut docs: Vec<Doc> = (1..=3).map(new_doc).collect();
    let mut ops: Vec<Vec<u8>> = Vec::new();
    let mut made: Vec<At> = Vec::new();
    let honest = 2 + rng.below(4);
    for ch in (b'a'..).take(honest) {
        let i = rng.below(3);
        if rng.chance(0.6) {
            for u in ops.clone() {
                if rng.chance(0.7) {
                    docs[i].import(&u).unwrap();
                }
            }
        }
        let v = docs[i].version();
        let pos = rng.below(docs[i].len() + 1);
        docs[i]
            .transact()
            .insert(pos, &(ch as char).to_string(), InsertMarks::Exact(&[]))
            .unwrap();
        made.push((i as u64 + 1, v.get(peer(i as u64 + 1))));
        ops.push(docs[i].export_since(&v));
    }
    // Crafted ones of a fourth and a fifth peer.
    let crafted = 1 + rng.below(3);
    let mut counters = [0u64; 2];
    for up in (b'A'..).take(crafted) {
        let w = rng.below(2);
        let pick = |rng: &mut Rng, made: &[At]| {
            if rng.chance(0.25) {
                None
            } else {
                Some(made[rng.below(made.len())])
            }
        };
        let l = pick(&mut rng, &made);
        let r = pick(&mut rng, &made);
        let mut raw = Raw::default();
        let at = (8 + w as u64, counters[w]);
        raw.text(
            at,
            50 + counters[w],
            l,
            r,
            None,
            &[],
            &(up as char).to_string(),
        );
        counters[w] += 1;
        ops.push(raw.bytes());
        made.push(at);
    }
    let mut seen: BTreeMap<String, Vec<usize>> = BTreeMap::new();
    for k in 0..6 {
        let mut d = new_doc(90 + k);
        let order = shuffled(ops.len(), &mut rng);
        for &i in &order {
            d.import(&ops[i]).map_err(|e| format!("{e}"))?;
        }
        d.check_invariants()?;
        if d.pending().ops > 0 {
            return Ok(());
        }
        seen.insert(d.text(), order);
    }
    if seen.len() > 1 {
        return Err(format!("round {round}: {seen:?}"));
    }
    Ok(())
}

#[test]
fn crafted_origins_never_fork() {
    let rounds: u64 = std::env::var("CRDT_CRAFTED")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(4_000);
    let mut forks = Vec::new();
    for round in 0..rounds {
        if let Err(e) = crafted_round(round) {
            forks.push(e);
        }
    }
    assert!(
        forks.is_empty(),
        "{} of {rounds} rounds forked; the first: {}",
        forks.len(),
        forks[0]
    );
}

/// The same with honest writers going on after the crafted operations
/// reached some of them, crafted runs of several characters, and crafted
/// operations of the honest peers' own ids' neighbours.
fn crafted_and_honest_round(round: u64) -> Result<(), String> {
    let mut rng = Rng(round.wrapping_mul(104_729).wrapping_add(3));
    let mut docs: Vec<Doc> = (1..=3).map(new_doc).collect();
    let mut ops: Vec<Vec<u8>> = Vec::new();
    let mut made: Vec<At> = Vec::new();
    let mut ch = b'a';
    let mut up = b'A';
    let mut counters = [0u64; 2];
    let steps = 4 + rng.below(9);
    for _ in 0..steps {
        if made.len() < 2 || rng.chance(0.6) {
            let i = rng.below(3);
            for u in ops.clone() {
                if rng.chance(0.5) {
                    docs[i].import(&u).unwrap();
                }
            }
            let v = docs[i].version();
            let c = v.get(peer(i as u64 + 1));
            if rng.chance(0.15) && !docs[i].is_empty() {
                let at = rng.below(docs[i].len());
                docs[i].transact().delete(at..at + 1).unwrap();
            } else {
                let pos = rng.below(docs[i].len() + 1);
                let n = 1 + rng.below(2);
                let s: String = (0..n).map(|k| (ch + k as u8) as char).collect();
                ch += n as u8;
                docs[i]
                    .transact()
                    .insert(pos, &s, InsertMarks::Exact(&[]))
                    .unwrap();
                for k in 0..n as u64 {
                    made.push((i as u64 + 1, c + k));
                }
            }
            ops.push(docs[i].export_since(&v));
        } else {
            let w = rng.below(2);
            let pick = |rng: &mut Rng, made: &[At]| {
                if rng.chance(0.2) {
                    None
                } else {
                    Some(made[rng.below(made.len())])
                }
            };
            let l = pick(&mut rng, &made);
            let r = pick(&mut rng, &made);
            let n = 1 + rng.below(2) as u64;
            let s: String = (0..n).map(|k| (up + k as u8) as char).collect();
            up += n as u8;
            let mut raw = Raw::default();
            let at = (8 + w as u64, counters[w]);
            raw.text(at, 50 + counters[w], l, r, None, &[], &s);
            for k in 0..n {
                made.push((at.0, at.1 + k));
            }
            counters[w] += n;
            ops.push(raw.bytes());
        }
    }
    let mut seen: BTreeMap<String, Vec<usize>> = BTreeMap::new();
    for k in 0..6 {
        let mut d = new_doc(90 + k);
        let order = shuffled(ops.len(), &mut rng);
        for &i in &order {
            d.import(&ops[i]).map_err(|e| format!("{e}"))?;
        }
        d.check_invariants()?;
        if d.pending().ops > 0 {
            return Ok(());
        }
        seen.insert(d.text(), order);
    }
    if seen.len() > 1 {
        return Err(format!("round {round}: {seen:?}"));
    }
    Ok(())
}

#[test]
fn crafted_origins_and_honest_writers_never_fork() {
    let rounds: u64 = std::env::var("CRDT_CRAFTED")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(4_000);
    let mut forks = Vec::new();
    for round in 0..rounds {
        if let Err(e) = crafted_and_honest_round(round) {
            forks.push(e);
        }
    }
    assert!(
        forks.is_empty(),
        "{} of {rounds} rounds forked; the first: {}",
        forks.len(),
        forks[0]
    );
}

/// A crafted mark operation whose direct set names elements beyond its own
/// version (no writer of this crate makes one): the same three operations, a run of text
/// delivered in one part or in two.
#[test]
fn a_mark_that_names_more_than_its_version_does_not_fork() {
    let mut text = new_doc(1);
    text.transact()
        .insert(0, "abc", InsertMarks::Exact(&[]))
        .unwrap();
    let part = text.export_since(&VersionVector::new());
    let v = text.version();
    text.transact()
        .insert(3, "def", InsertMarks::Exact(&[]))
        .unwrap();
    let rest = text.export_since(&v);
    let whole = text.export_since(&VersionVector::new());
    // A bold over "abc" by peer 2, whose version says it has seen only "a".
    let mut m = Raw::default();
    m.mark((2, 0), 9, "bold", 2, &[(1, 1)], &[((1, 0), 3)]);
    let m = m.bytes();
    let mut one = new_doc(8);
    one.import(&whole).unwrap();
    one.import(&m).unwrap();
    let mut two = new_doc(9);
    two.import(&part).unwrap();
    two.import(&m).unwrap();
    two.import(&rest).unwrap();
    assert_eq!(one.version(), two.version());
    assert_eq!(units(&one), units(&two));
}

// ----- hostile input ----------------------------------------------------------------

/// An update of `n` marks, each over the first k characters of a run: what it
/// makes a replica hold.
fn staircase(n: u64) -> (usize, usize, f64) {
    let mut raw = Raw::default();
    let text: String = "x".repeat(n as usize);
    raw.text((1, 0), 1, None, None, None, &[], &text);
    for k in 0..n {
        raw.mark((2, k), n + 1 + k, "bold", 2, &[(1, n)], &[((1, 0), k + 1)]);
    }
    let bytes = raw.bytes();
    let before = now_allocated();
    let t = std::time::Instant::now();
    let mut d = new_doc(9);
    let r = d.import(&bytes);
    let secs = t.elapsed().as_secs_f64();
    let held = now_allocated().saturating_sub(before);
    println!(
        "{n} marks, {} bytes of input: {r:?}; {:.1} MB held after the import, {:.2} s; {:?}",
        bytes.len(),
        held as f64 / 1048576.0,
        secs,
        d.stats()
    );
    (bytes.len(), held, secs)
}

/// Memory stays bounded: at most 256 MB for the import of one input (the bound
/// of the first user's own checks).
#[test]
fn a_small_update_holds_bounded_memory() {
    let mut worst = 0.0f64;
    for n in [100, 200, 400, 800] {
        let (bytes, held, _) = staircase(n);
        worst = worst.max(held as f64);
        println!(
            "  {:.0} bytes held for each byte read",
            held as f64 / bytes as f64
        );
    }
    assert!(
        worst < (256 << 20) as f64,
        "{:.0} MB held after the import of one update of a few KB",
        worst / 1048576.0
    );
}

/// The same at 1,600 marks (about 30 KB of input), to see how it grows; not
/// run by default (gigabytes).
#[test]
#[ignore = "heavy in debug"]
fn a_thirty_kilobyte_update() {
    let (_, held, _) = staircase(1600);
    assert!(held < 256 << 20, "{:.0} MB", held as f64 / 1048576.0);
}

/// The other shapes in which marks, runs and undos could multiply each other: what
/// an update of about 60 KB makes a replica hold, read once, with the changes it
/// tells. Near linear in the input.
#[test]
fn shapes_of_marks_hold_memory_in_proportion() {
    let mut worst: Vec<String> = Vec::new();
    let mut measure = |name: &str, raw: Raw| {
        let bytes = raw.bytes();
        let before = now_allocated();
        let t = std::time::Instant::now();
        let mut d = new_doc(9);
        d.import(&bytes).unwrap();
        let held = now_allocated().saturating_sub(before);
        let import = t.elapsed().as_secs_f64();
        let mut n = 0usize;
        for c in d.chunks() {
            if let Chunk::Text { marks, .. } = c {
                n += marks.len();
            }
        }
        d.check_invariants().unwrap();
        println!(
            "{name}: {} bytes of input, {:.1} MB held ({:.0} a byte), import {import:.2} s, read {:.2} s ({n} marks of pieces), {} pieces, {} nodes",
            bytes.len(),
            held as f64 / 1048576.0,
            held as f64 / bytes.len() as f64,
            t.elapsed().as_secs_f64() - import,
            d.stats().pieces,
            d.stats().overlay_nodes
        );
        // (60 bytes a byte of input, and 2 MB beside it: the sets keep up to 16,384
        // nodes that nothing needs, whatever the document.)
        if held > 60 * bytes.len() + (2 << 20) {
            worst.push(format!("{name}: {held} bytes for {}", bytes.len()));
        }
    };
    let n = if cfg!(debug_assertions) {
        500u64
    } else {
        2_000
    };
    let run = |raw: &mut Raw, n: u64| {
        raw.text((1, 0), 1, None, None, None, &[], &"x".repeat(n as usize));
    };
    // Each mark another key.
    let mut raw = Raw::default();
    run(&mut raw, n);
    for k in 0..n {
        raw.mark(
            (2, k),
            n + 1 + k,
            &format!("k{k}"),
            2,
            &[(1, n)],
            &[((1, 0), k + 1)],
        );
    }
    measure("a staircase of keys", raw);
    // Downwards, from both ends, with another peer's between.
    let mut raw = Raw::default();
    run(&mut raw, n);
    for k in 0..n {
        let p = 2 + k % 5;
        let (a, len) = if k % 2 == 0 {
            (k / 2, n - k)
        } else {
            (0, n - k)
        };
        raw.mark(
            (p, k / 5),
            n + 1 + k,
            "bold",
            0,
            &[(1, n)],
            &[((1, a), len.max(1))],
        );
    }
    measure("two staircases of five peers", raw);
    // Marks over one character, and insertions after it by people who have seen
    // some of them.
    let mut raw = Raw::default();
    run(&mut raw, 2);
    for k in 0..n {
        raw.mark(
            (2 + k % 7, k / 7),
            10 + k,
            "bold",
            2,
            &[(1, 2)],
            &[((1, 0), 1)],
        );
    }
    let mut rng = Rng(3);
    for k in 0..n {
        let mut seen: Vec<At> = Vec::new();
        for p in 2..9u64 {
            if rng.chance(0.5) {
                seen.push((p, rng.next() % (n / 7) + 1));
            }
        }
        raw.text(
            (20 + k, 0),
            5_000,
            Some((1, 0)),
            Some((1, 1)),
            Some((1, 1)),
            &seen,
            "y",
        );
    }
    measure("insertions that have seen some of two thousand marks", raw);
    // A chain of insertions each inside the last, under nested marks.
    let mut raw = Raw::default();
    run(&mut raw, 2);
    for k in 0..n {
        raw.mark((2, k), 10 + k, "link", 0, &[(1, 2)], &[((1, 0), 2)]);
        raw.text(
            (30 + k, 0),
            9_000,
            Some(if k == 0 { (1, 0) } else { (29 + k, 0) }),
            Some((1, 1)),
            Some((1, 1)),
            &[],
            "zz",
        );
    }
    measure("a chain under links", raw);
    assert!(worst.is_empty(), "{worst:#?}");
}

/// After one crafted operation with a Lamport time at the cap, an honest
/// writer's later write of a register it wrote stands (or the operation was
/// refused): the README says that ties **between peers** decide there.
#[test]
fn a_lamport_time_at_the_cap_loses_no_write_of_ones_own() {
    let cap = (1u64 << 53) - 1;
    let mut raw = Raw::default();
    raw.map_set((7, 0), cap, "junk", "x", 1);
    let mut a = new_doc(1);
    a.transact().map_set("s", "k", Value::Int(0)).unwrap();
    if a.import(&raw.bytes()).is_err() {
        return;
    }
    a.transact().map_set("s", "k", Value::Int(1)).unwrap();
    a.transact().map_set("s", "k", Value::Int(2)).unwrap();
    assert_eq!(a.map_get("s", "k"), Some(Value::Int(2)));
}

// ----- what a replica writes it can read again ----------------------------------------

/// Typing on in one place makes one operation of any length; the decoder
/// refuses a text longer than `max_string_bytes` (16 MiB by default), also
/// the document's own snapshot.
#[test]
fn a_document_can_always_be_loaded_again() {
    let options = DocOptions {
        limits: Limits {
            max_string_bytes: 64,
            ..Limits::default()
        },
        ..DocOptions::default()
    };
    let mut d = Doc::new(peer(1), DocId::new(5), options.clone());
    for _ in 0..4 {
        let end = d.len();
        d.transact()
            .insert(end, "twenty four characters!!", InsertMarks::Exact(&[]))
            .unwrap();
    }
    let loaded = Doc::from_snapshot(peer(1), options.clone(), &d.snapshot());
    assert!(
        loaded.is_ok(),
        "every edit was taken, and the snapshot cannot be loaded: {:?}",
        loaded.err()
    );
}

/// The same for the number of marks of an insertion (`max_fields`).
#[test]
fn an_insertion_with_many_marks_can_be_loaded_again() {
    let options = DocOptions {
        limits: Limits {
            max_fields: 4,
            ..Limits::default()
        },
        ..DocOptions::default()
    };
    let mut d = Doc::new(peer(1), DocId::new(5), options.clone());
    let keys: Vec<String> = (0..6).map(|i| format!("comment:{i}")).collect();
    let marks: Vec<(&str, Value)> = keys
        .iter()
        .map(|k| (k.as_str(), Value::Bool(true)))
        .collect();
    let r = d.transact().insert(0, "abc", InsertMarks::Exact(&marks));
    if r.is_err() {
        return;
    }
    let loaded = Doc::from_snapshot(peer(1), options, &d.snapshot());
    assert!(
        loaded.is_ok(),
        "the insertion was taken, and the snapshot cannot be loaded: {:?}",
        loaded.err()
    );
}

/// The 16 MiB default, met by pasting twice.
#[test]
#[ignore = "heavy in debug"]
fn two_pastes_of_nine_megabytes_can_be_loaded_again() {
    let mut d = Doc::new(peer(1), DocId::new(5), DocOptions::default());
    let text = "lorem ipsum ".repeat(800_000);
    for _ in 0..2 {
        let end = d.len();
        d.transact()
            .insert(end, &text, InsertMarks::Exact(&[]))
            .unwrap();
    }
    let loaded = Doc::from_snapshot(peer(1), DocOptions::default(), &d.snapshot());
    assert!(loaded.is_ok(), "{:?}", loaded.err());
}

// ----- undo ------------------------------------------------------------------------------

/// Every removal is taken back: A undoes and redoes its typing, B undoes its
/// deletion. The text is there (README, guarantee 4: "no character
/// lost"), in every order of the four steps that each writer's own order
/// allows.
#[test]
fn text_whose_every_removal_is_taken_back_is_there() {
    // The steps after A typed and B deleted: A undoes, A redoes, B undoes.
    let mut wrong = Vec::new();
    for order in ["ury", "uyr", "yur"] {
        let mut a = new_doc(1);
        a.transact()
            .insert(0, "abc", InsertMarks::Exact(&[]))
            .unwrap();
        a.clear_undo();
        let mut b = same_doc(2, &a);
        a.transact()
            .insert(3, "WORD", InsertMarks::Exact(&[]))
            .unwrap();
        a.close_group();
        meet(&mut a, &mut b);
        b.transact().delete(3..7).unwrap();
        b.close_group();
        meet(&mut a, &mut b);
        let mut said = Vec::new();
        for step in order.chars() {
            said.push(match step {
                'u' => ("A undoes", a.undo().unwrap()),
                'r' => ("A redoes", a.redo().unwrap()),
                _ => ("B undoes", b.undo().unwrap()),
            });
            meet(&mut a, &mut b);
        }
        assert_eq!(a.text(), b.text());
        if a.text() != "abcWORD" {
            wrong.push(format!("{said:?}: {:?}", a.text()));
        }
    }
    assert!(wrong.is_empty(), "the typed text is gone: {wrong:#?}");
}

// ----- marks over tombstones -----------------------------------------------------------

/// Bold over "a c" where "b" between them is deleted; text typed by someone
/// who had not seen either, between "b" and "c", is strictly inside the bold
/// (Peritext: between two characters the mark covers).
#[test]
fn text_typed_beside_a_tombstone_inside_a_mark_takes_it() {
    for (key, rule) in [("bold", Expand::After), ("link", Expand::None)] {
        let rules = MarkRules::new(Expand::After).with_key("link", Expand::None);
        let mut a = Doc::new(peer(1), DocId::new(5), opts(rules));
        a.transact()
            .insert(0, "xabcy", InsertMarks::Exact(&[]))
            .unwrap();
        let mut b = same_doc(2, &a);
        // B types between "b" and "c".
        b.transact()
            .insert(3, "Z", InsertMarks::Exact(&[]))
            .unwrap();
        // A deletes "b", then marks "ac".
        a.transact().delete(2..3).unwrap();
        a.transact().mark(1..3, key, Value::Bool(true)).unwrap();
        meet(&mut a, &mut b);
        assert_eq!(a.text(), "xaZcy");
        assert_eq!(units(&a), units(&b));
        assert_eq!(
            marked(&a, key),
            "aZc",
            "{key} ({rule:?}): a hole strictly inside the marked range"
        );
    }
}

/// The same for text an undo brings back inside a range somebody formatted
/// meanwhile.
#[test]
fn text_brought_back_inside_a_mark_takes_it() {
    let mut a = new_doc(1);
    a.transact()
        .insert(0, "xabcy", InsertMarks::Exact(&[]))
        .unwrap();
    a.clear_undo();
    let mut b = same_doc(2, &a);
    a.transact().delete(2..3).unwrap();
    a.close_group();
    meet(&mut a, &mut b);
    b.transact().mark(1..3, "bold", Value::Bool(true)).unwrap();
    meet(&mut a, &mut b);
    assert!(a.undo().unwrap());
    meet(&mut a, &mut b);
    assert_eq!(a.text(), "xabcy");
    assert_eq!(units(&a), units(&b));
    assert_eq!(marked(&a, "bold"), "abc");
}

/// A promise of an earlier README (guarantee 3): "An embed and a character set as a boundary ...
/// stop a mark's growth". A marks a range that holds an embed; B, not having seen
/// it, types right after the embed. With the boundary character in the embed's
/// place the typed text stays plain.
///
/// The promise is now `Reach::Seen`'s and `with_stop`'s (they replaced
/// `with_boundary`, which was in no operation), and the case runs with those; the
/// default does not make it (the next test).
#[test]
fn an_embed_stops_a_marks_growth_as_a_boundary_character_does() {
    let rules = MarkRules::new(Expand::After)
        .with_reach(Reach::Seen)
        .with_stop('\n');
    let mut got = Vec::new();
    for embed in [true, false] {
        let mut a = Doc::new(peer(1), DocId::new(5), opts(rules.clone()));
        a.transact()
            .insert(0, "abcd", InsertMarks::Exact(&[]))
            .unwrap();
        if embed {
            a.transact()
                .insert_embed(2, &[], InsertMarks::Exact(&[]))
                .unwrap();
        } else {
            a.transact()
                .insert(2, "\n", InsertMarks::Exact(&[]))
                .unwrap();
        }
        let mut b = same_doc(2, &a);
        a.transact().mark(0..5, "bold", Value::Bool(true)).unwrap();
        b.transact()
            .insert(3, "Z", InsertMarks::Exact(&[]))
            .unwrap();
        meet(&mut a, &mut b);
        assert_eq!(units(&a), units(&b));
        got.push(marked(&a, "bold").contains('Z'));
    }
    assert_eq!(
        got,
        [false, false],
        "bold reached the text after (the embed, the boundary character)"
    );
}

/// What the README says of the default instead (`Reach::Inside`): an embed and a
/// line break strictly inside a range carry the mark alike, as bold across blocks
/// and text typed after a line break of the range ask.
#[test]
fn an_embed_and_a_line_break_inside_a_range_carry_a_mark_alike() {
    let rules = MarkRules::new(Expand::After).with_key("link", Expand::None);
    for key in ["bold", "link"] {
        let mut got = Vec::new();
        for embed in [true, false] {
            let mut a = Doc::new(peer(1), DocId::new(5), opts(rules.clone()));
            a.transact()
                .insert(0, "abcd", InsertMarks::Exact(&[]))
                .unwrap();
            if embed {
                a.transact()
                    .insert_embed(2, &[], InsertMarks::Exact(&[]))
                    .unwrap();
            } else {
                a.transact()
                    .insert(2, "\n", InsertMarks::Exact(&[]))
                    .unwrap();
            }
            let mut b = same_doc(2, &a);
            a.transact().mark(0..5, key, Value::Bool(true)).unwrap();
            b.transact()
                .insert(3, "Z", InsertMarks::Exact(&[]))
                .unwrap();
            meet(&mut a, &mut b);
            assert_eq!(units(&a), units(&b));
            got.push(marked(&a, key).contains('Z'));
        }
        assert_eq!(
            got,
            [true, true],
            "{key} reached the text after (the embed, the line break)"
        );
    }
}

// ----- cursors ---------------------------------------------------------------------------

/// `Assoc::Before`: "text inserted exactly at the position goes after the
/// cursor (the end of a selection)", "Stays valid for the life of the
/// document: an element that is deleted keeps its place".
#[test]
fn a_before_cursor_stays_before_text_typed_at_it_when_its_anchor_is_deleted() {
    let mut a = new_doc(1);
    a.transact()
        .insert(0, "abc", InsertMarks::Exact(&[]))
        .unwrap();
    let c = a.cursor(2, Assoc::Before).unwrap();
    a.transact().delete(1..2).unwrap();
    assert_eq!(a.resolve(&c), Some(1));
    a.transact()
        .insert(1, "X", InsertMarks::Exact(&[]))
        .unwrap();
    assert_eq!(a.text(), "aXc");
    assert_eq!(a.resolve(&c), Some(1), "the cursor went over the new text");
}

/// A position inside a character is refused on both sides.
#[test]
fn a_cursor_inside_a_character_is_refused() {
    let mut a = Doc::new(peer(1), DocId::new(5), DocOptions::default());
    a.transact()
        .insert(0, "é", InsertMarks::Exact(&[]))
        .unwrap();
    assert_eq!(
        a.cursor(1, Assoc::After).unwrap_err(),
        Error::NotABoundary { pos: 1 }
    );
    assert!(
        a.cursor(1, Assoc::Before).is_err(),
        "position 1 of a 2-byte character taken"
    );
}

// ----- random sessions, delivered in slices -------------------------------------------------

fn rules() -> MarkRules {
    MarkRules::new(Expand::After)
        .with_key("link", Expand::None)
        .with_key("before", Expand::Before)
        .with_key("both", Expand::Both)
        .with_stop('q')
}

/// The same for replica `i`, of which some reach otherwise.
fn rules_of(i: usize) -> MarkRules {
    match i % 3 {
        0 => rules(),
        1 => rules().with_reach(Reach::Seen),
        _ => MarkRules::new(Expand::After)
            .with_key("link", Expand::None)
            .with_key("before", Expand::Before)
            .with_key("both", Expand::Both),
    }
}

const KEYS: [&str; 5] = ["bold", "color", "link", "before", "both"];

fn edit(d: &mut Doc, rng: &mut Rng) {
    let len = d.len();
    match rng.below(24) {
        0..=8 => {
            let pos = rng.below(len + 1);
            let n = 1 + rng.below(5);
            let s: String = (0..n)
                .map(|_| {
                    char::from_u32(
                        *[0x61, 0x71, 0xe9, 0x1F600, 0x62][rng.below(5)..]
                            .first()
                            .unwrap(),
                    )
                    .unwrap()
                })
                .collect();
            if rng.chance(0.5) {
                d.transact().insert(pos, &s, InsertMarks::Inherit).unwrap();
            } else {
                let k = KEYS[rng.below(KEYS.len())];
                d.transact()
                    .insert(
                        pos,
                        &s,
                        InsertMarks::Exact(&[(k, Value::Int(rng.below(3) as i64))]),
                    )
                    .unwrap();
            }
        }
        // A run typed on.
        9..=11 => {
            let start = rng.below(len + 1);
            let count = 1 + rng.below(4);
            for pos in start..start + count {
                d.transact()
                    .insert(pos, "r", InsertMarks::Exact(&[]))
                    .unwrap();
            }
        }
        12..=14 if len > 0 => {
            let a = rng.below(len);
            let b = (a + 1 + rng.below(6)).min(len);
            d.transact().delete(a..b).unwrap();
        }
        15..=18 if len > 0 => {
            let a = rng.below(len);
            let b = (a + 1 + rng.below(8)).min(len);
            let k = KEYS[rng.below(KEYS.len())];
            let v = if rng.chance(0.3) {
                Value::Null
            } else {
                Value::Int(rng.below(3) as i64)
            };
            d.transact().mark(a..b, k, v).unwrap();
        }
        19 => {
            let pos = rng.below(len + 1);
            d.transact()
                .insert_embed(pos, &[("k", Value::Int(1))], InsertMarks::Inherit)
                .unwrap();
        }
        20 => {
            if d.embed_count() > 0 {
                let (id, _) = d.nth_embed(rng.below(d.embed_count())).unwrap();
                d.transact()
                    .set_field(id, "k", Value::Int(rng.below(9) as i64))
                    .unwrap();
            } else {
                d.transact()
                    .map_set("m", "a", Value::Int(rng.below(9) as i64))
                    .unwrap();
            }
        }
        21 | 22 => {
            d.undo().unwrap();
        }
        23 => {
            d.redo().unwrap();
        }
        _ => {
            d.transact()
                .map_set("m", "b", Value::Int(rng.below(9) as i64))
                .unwrap();
        }
    }
    if rng.chance(0.4) {
        d.close_group();
    }
}

/// Sessions in which every delivery is an export from a version cut at
/// random (so runs of typing arrive in slices of any size, with gaps), the
/// marks recounted naively at every step.
fn sliced_session(seed: u64, steps: usize) -> Result<(), String> {
    let mut rng = Rng(seed);
    let n = 2 + rng.below(3);
    let mut docs: Vec<Doc> = (0..n)
        .map(|i| {
            Doc::new(
                peer(10 - i as u64),
                DocId::new(5),
                opts(rules_of(i + seed as usize)),
            )
        })
        .collect();
    docs[0]
        .transact()
        .insert(0, "start", InsertMarks::Exact(&[]))
        .unwrap();
    docs[0].clear_undo();
    let s = docs[0].snapshot();
    for d in docs.iter_mut().skip(1) {
        d.import(&s).unwrap();
        d.clear_undo();
    }
    for step in 0..steps {
        let i = rng.below(n);
        edit(&mut docs[i], &mut rng);
        docs[i]
            .check_invariants()
            .map_err(|e| format!("step {step}: {e}"))?;
        for _ in 0..rng.below(3) {
            let (from, to) = (rng.below(n), rng.below(n));
            if from == to {
                continue;
            }
            // A version cut anywhere: between what the receiver has and what
            // the sender has, per peer.
            let mut cut = VersionVector::new();
            for (p, c) in docs[from].version().iter() {
                let have = docs[to].version().get(p);
                let lo = have.min(c);
                let at = if rng.chance(0.5) {
                    lo
                } else {
                    (lo + rng.below((c - lo + 1) as usize) as u64)
                        .saturating_sub(rng.below(2) as u64)
                };
                cut.set(p, at);
            }
            let u = docs[from].export_since(&cut);
            docs[to]
                .import(&u)
                .map_err(|e| format!("step {step}: {e}"))?;
            docs[to]
                .check_invariants()
                .map_err(|e| format!("step {step}: {e}"))?;
            docs[to]
                .check_marks_naively()
                .map_err(|e| format!("step {step}: {e}"))?;
            // Sometimes the receiver goes on from its own snapshot.
            if rng.chance(0.03) {
                let p = docs[to].peer();
                let o = docs[to].options().clone();
                let snap = docs[to].snapshot();
                docs[to] = Doc::from_snapshot(p, o, &snap).map_err(|e| e.to_string())?;
            }
        }
    }
    for _ in 0..2 {
        for i in 0..n {
            for j in 0..n {
                if i != j {
                    let u = docs[i].export_since(&docs[j].version());
                    docs[j].import(&u).map_err(|e| e.to_string())?;
                }
            }
        }
    }
    let want = (units(&docs[0]), docs[0].map_entries("m"));
    for (i, d) in docs.iter().enumerate() {
        d.check_invariants()?;
        d.check_marks_naively()?;
        if d.pending().ops != 0 {
            return Err(format!("replica {i}: {} pending", d.pending().ops));
        }
        if (units(d), d.map_entries("m")) != want {
            return Err(format!("replica {i} differs: {:?} / {want:?}", units(d)));
        }
    }
    // In one go, and from one operation at a time in a random order.
    let mut l = Doc::new(peer(77), DocId::new(5), opts(rules()));
    l.import(&docs[0].export_since(&VersionVector::new()))
        .unwrap();
    if (units(&l), l.map_entries("m")) != want {
        return Err("a full export gives another document".into());
    }
    Ok(())
}

#[test]
fn sliced_deliveries_converge() {
    let n: u64 = std::env::var("CRDT_SESSIONS")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(40);
    let seed0: u64 = std::env::var("CRDT_SEED")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(1);
    let mut failed = Vec::new();
    for seed in seed0..seed0 + n {
        if let Err(e) = sliced_session(seed, 60) {
            failed.push(format!("seed {seed}: {e}"));
        }
    }
    assert!(failed.is_empty(), "{} failed: {}", failed.len(), failed[0]);
}

/// What waits for its causes is in a snapshot and in a snapshot job, and is
/// integrated after a load when the cause arrives (no check of the crate or
/// of the first user's checks noticed a snapshot that forgets it).
#[test]
fn a_snapshot_keeps_what_waits() {
    let mut a = new_doc(1);
    a.transact()
        .insert(0, "ab", InsertMarks::Exact(&[]))
        .unwrap();
    let first = a.export_since(&VersionVector::new());
    let v = a.version();
    a.transact().mark(0..1, "bold", Value::Bool(true)).unwrap();
    a.transact()
        .insert(1, "X", InsertMarks::Exact(&[]))
        .unwrap();
    let second = a.export_since(&v);
    let mut b = new_doc(2);
    b.import(&second).unwrap();
    assert!(b.pending().ops > 0 && b.is_empty());
    for snap in [b.snapshot(), b.snapshot_job()()] {
        let mut c = Doc::from_snapshot(peer(3), b.options().clone(), &snap).unwrap();
        assert_eq!(c.pending().ops, b.pending().ops);
        c.import(&first).unwrap();
        assert_eq!(units(&c), units(&a));
        assert_eq!(c.pending().ops, 0);
    }
}

// ----- changes -------------------------------------------------------------------------------

/// A model that knows nothing but the change sets: the characters, and for
/// each the marks it has been told (`None`: to be read from the document).
#[derive(Default)]
struct Model {
    units: Vec<(String, Option<BTreeMap<String, Value>>)>,
}

impl Model {
    fn apply(&mut self, c: &Change) {
        match c {
            Change::Insert { at, len, content } => {
                let new: Vec<(String, Option<BTreeMap<String, Value>>)> = match content {
                    Content::Text { text, .. } => {
                        text.chars().map(|c| (c.to_string(), None)).collect()
                    }
                    Content::Embed { id } => vec![(format!("<{id}>"), None)],
                };
                assert_eq!(new.len(), *len);
                self.units.splice(*at..*at, new);
            }
            Change::Delete { at, len, .. } => {
                self.units.drain(*at..*at + *len);
            }
            Change::Format {
                at,
                len,
                key,
                value,
                ..
            } => {
                for u in &mut self.units[*at..*at + *len] {
                    if let Some(m) = &mut u.1 {
                        if value.is_null() {
                            m.remove(&**key);
                        } else {
                            m.insert(key.to_string(), value.clone());
                        }
                    }
                }
            }
            Change::Move { from, len, to, .. } => {
                let moved: Vec<_> = self.units.drain(*from..*from + *len).collect();
                self.units.splice(*to..*to, moved);
            }
            Change::Field { .. } | Change::Map { .. } => {}
            Change::Reset => panic!("too much changed"),
        }
    }

    /// Compares with the document, and takes the marks that are to be read.
    fn check(&mut self, d: &Doc) -> Result<(), String> {
        let mut now: Vec<(String, BTreeMap<String, Value>)> = Vec::new();
        for c in d.chunks() {
            match c {
                Chunk::Text { text, marks, .. } => {
                    let m: BTreeMap<String, Value> = marks
                        .iter()
                        .map(|(k, v)| (k.to_string(), v.clone()))
                        .collect();
                    for ch in text.chars() {
                        now.push((ch.to_string(), m.clone()));
                    }
                }
                Chunk::Embed { id, marks, .. } => {
                    let m: BTreeMap<String, Value> = marks
                        .iter()
                        .map(|(k, v)| (k.to_string(), v.clone()))
                        .collect();
                    now.push((format!("<{id}>"), m));
                }
            }
        }
        if now.len() != self.units.len() {
            return Err(format!("{} units against {}", self.units.len(), now.len()));
        }
        for (i, (u, n)) in self.units.iter_mut().zip(&now).enumerate() {
            if u.0 != n.0 {
                return Err(format!("unit {i}: {:?} against {:?}", u.0, n.0));
            }
            match &u.1 {
                None => u.1 = Some(n.1.clone()),
                Some(m) if *m != n.1 => {
                    return Err(format!("unit {i} {:?}: marks {m:?} against {:?}", u.0, n.1));
                }
                _ => {}
            }
        }
        Ok(())
    }
}

#[test]
fn change_sets_tell_everything_that_changed() {
    for seed in 0..120u64 {
        let mut rng = Rng(seed * 31 + 5);
        let mut docs: Vec<Doc> = (0..3)
            .map(|i| Doc::new(peer(i + 1), DocId::new(5), opts(rules())))
            .collect();
        let mut models: Vec<Model> = (0..3).map(|_| Model::default()).collect();
        for step in 0..60 {
            let i = rng.below(3);
            edit(&mut docs[i], &mut rng);
            if rng.chance(0.2) {
                // Reading without the open group tells nobody anything.
                docs[i].read_without_open_group(|_| ());
            }
            for _ in 0..rng.below(3) {
                let (f, t) = (rng.below(3), rng.below(3));
                if f != t {
                    let u = docs[f].export_since(&docs[t].version());
                    docs[t].import(&u).unwrap();
                }
            }
            for (k, d) in docs.iter_mut().enumerate() {
                for s in d.take_changes() {
                    for c in &s.changes {
                        models[k].apply(c);
                    }
                }
                models[k]
                    .check(d)
                    .unwrap_or_else(|e| panic!("seed {seed} step {step} replica {k}: {e}"));
            }
        }
    }
}

/// Reading without the open group leaves the document as it was.
#[test]
fn reading_without_the_open_group_changes_nothing() {
    for seed in 0..200u64 {
        let mut rng = Rng(seed * 17 + 3);
        let mut a = Doc::new(peer(1), DocId::new(5), opts(rules()));
        let mut b = Doc::new(peer(2), DocId::new(5), opts(rules()));
        for _ in 0..40 {
            edit(&mut a, &mut rng);
            edit(&mut b, &mut rng);
            if rng.chance(0.3) {
                meet(&mut a, &mut b);
            }
            let before = (units(&a), a.map_entries("m"), a.version());
            a.read_without_open_group(|d| d.check_invariants().map(|_| ()).err());
            assert_eq!((units(&a), a.map_entries("m"), a.version()), before);
            a.check_invariants().unwrap();
            a.check_marks_naively().unwrap();
        }
    }
}

// ----- what the history costs -------------------------------------------------------------------

/// `PeerId::random` is offered "when nothing binds peer ids to writers"; an
/// insertion carries its writer's whole version.
#[test]
#[ignore]
fn what_a_keystroke_costs_with_many_peers() {
    for peers in [1usize, 10, 100, 1000] {
        let mut d = new_doc(1);
        d.transact()
            .insert(0, "start", InsertMarks::Exact(&[]))
            .unwrap();
        for p in 0..peers {
            let mut o =
                Doc::from_snapshot(PeerId::random(), d.options().clone(), &d.snapshot()).unwrap();
            // Ten records a session.
            for k in 0..10 {
                let at = (k * 7 + p) % (o.len() + 1);
                o.transact()
                    .insert(at, "word ", InsertMarks::Exact(&[]))
                    .unwrap();
                o.transact().delete(0..1).unwrap();
            }
            let u = o.export_since(&d.version());
            d.import(&u).unwrap();
        }
        let v = d.version();
        let mut o =
            Doc::from_snapshot(PeerId::random(), d.options().clone(), &d.snapshot()).unwrap();
        o.transact()
            .insert(3, "x", InsertMarks::Exact(&[]))
            .unwrap();
        let key = o.export_since(&v).len();
        let t = std::time::Instant::now();
        let snap = d.snapshot();
        let l = Doc::from_snapshot(peer(1), d.options().clone(), &snap).unwrap();
        println!(
            "{peers} peers, 10 insertions and 10 deletions each: text {} bytes, snapshot {} bytes ({:.0}x), one keystroke's update {key} bytes, load {:.0} ms, {} records",
            l.text().len(),
            snap.len(),
            snap.len() as f64 / l.text().len() as f64,
            t.elapsed().as_secs_f64() * 1000.0,
            l.stats().records
        );
    }
}

/// Two people typing at the same time, each keystroke seen by the other
/// before the next: what one character costs.
#[test]
#[ignore]
fn what_live_co_editing_costs() {
    let n = 50_000usize;
    let mut a = new_doc(1);
    a.transact()
        .insert(0, "A: |\nB: |\n", InsertMarks::Exact(&[]))
        .unwrap();
    a.clear_undo();
    let mut b = same_doc(2, &a);
    let before = now_allocated();
    let (mut pa, mut pb) = (3usize, 8usize);
    let t = std::time::Instant::now();
    for k in 0..n {
        a.transact()
            .insert(pa, "a", InsertMarks::Exact(&[]))
            .unwrap();
        pa += 1;
        pb += 1;
        let u = a.export_since(&b.version());
        b.import(&u).unwrap();
        b.transact()
            .insert(pb, "b", InsertMarks::Exact(&[]))
            .unwrap();
        pb += 1;
        let u = b.export_since(&a.version());
        a.import(&u).unwrap();
        if k % 5 == 4 {
            a.close_group();
            b.close_group();
        }
        a.take_changes();
        b.take_changes();
    }
    let held = now_allocated() - before;
    let took = t.elapsed().as_secs_f64();
    let snap = a.snapshot();
    let t = std::time::Instant::now();
    let l = Doc::from_snapshot(peer(3), a.options().clone(), &snap).unwrap();
    println!(
        "two writers, {n} characters each, interleaved: {:.1} s; text {} bytes; snapshot {} bytes ({:.1} bytes a character); {:.0} bytes held a character and replica; load {:.0} ms; {} pieces, {} records",
        took,
        l.text().len(),
        snap.len(),
        snap.len() as f64 / (2 * n) as f64,
        held as f64 / (4 * n) as f64,
        t.elapsed().as_secs_f64() * 1000.0,
        l.stats().pieces,
        l.stats().records
    );
}

// ----- aborts, the cost of updates, crafted operations of every kind, what waits ------------

/// `Transaction::abort`: "the document, its version, what can be undone and redone and
/// the changes to be taken are what they were before it". A transaction that changed
/// more than `max_change_bytes` before it is aborted; and the changes after it.
#[test]
fn changes_after_an_aborted_large_transaction() {
    let mut o = opts(MarkRules::new(Expand::After));
    o.limits.max_change_bytes = 1 << 10;
    let mut a = Doc::new(peer(1), DocId::new(5), o);
    a.transact()
        .insert(0, "one", InsertMarks::Exact(&[]))
        .unwrap();
    let mut b = same_doc(2, &a);
    let mut t = a.transact();
    t.insert(0, &"x".repeat(2 << 10), InsertMarks::Exact(&[]))
        .unwrap();
    t.abort();
    assert_eq!(a.text(), "one");
    // What was to be taken before it.
    b.transact()
        .insert(3, " two", InsertMarks::Exact(&[]))
        .unwrap();
    a.import(&b.export_since(&a.version())).unwrap();
    assert_eq!(a.text(), "one two");
    let got = a.take_changes();
    println!("{got:?}");
    // Either every change, or one `Reset` that stands for them.
    let reset = got.iter().any(|s| s.changes.contains(&Change::Reset));
    let inserted: usize = got
        .iter()
        .flat_map(|s| &s.changes)
        .filter(|c| matches!(c, Change::Insert { .. }))
        .count();
    assert!(
        reset || inserted == 2,
        "an editor that took every change shows another text: {got:?}"
    );
}

/// README, guarantee 5: "What a replica took it can load again, with the limits it
/// had." Operations that wait count their encoded size; in a snapshot the same
/// operation is encoded against a larger table.
#[test]
fn what_waits_can_be_loaded_again() {
    let mut raw = Raw::default();
    for k in 0..200u64 {
        raw.map_set((1, k), k + 1, &format!("map{k}"), "x", 1);
    }
    let known = raw.bytes();
    // Waits for peer 9's counter 4.
    let mut late = Raw::default();
    late.map_set((9, 5), 500, "somewhere", "else", 1);
    let late = late.bytes();
    // The smallest limit that takes it.
    let mut least = None;
    for limit in 1..4096usize {
        let mut o = opts(MarkRules::new(Expand::After));
        o.limits.max_pending_bytes = limit;
        let mut d = Doc::new(peer(2), DocId::new(5), o);
        d.import(&known).unwrap();
        if d.import(&late).is_ok() {
            least = Some((limit, d));
            break;
        }
    }
    let (limit, d) = least.unwrap();
    let again = Doc::from_snapshot(peer(3), d.options().clone(), &d.snapshot());
    println!(
        "limit {limit}: {:?}, loaded again: {:?}",
        d.pending(),
        again.as_ref().err()
    );
    assert!(again.is_ok(), "{:?}", again.err());
}

/// README, guarantee 5: no input makes "a replica hold memory out of proportion to it
/// (about 50 bytes a byte in the worst shapes known ...)".
#[test]
fn memory_a_byte_of_input() {
    let mut worst = (0usize, String::new());
    let mut measure = |name: &str, bytes: Vec<u8>| {
        let before = now_allocated();
        let mut o = opts(MarkRules::new(Expand::After));
        o.record_changes = false;
        let mut d = Doc::new(peer(9_999_999), DocId::new(5), o);
        let r = d.import(&bytes);
        let held = now_allocated().saturating_sub(before);
        println!(
            "{name}: {} bytes, {:?}: {:.1} MB held, {} a byte",
            bytes.len(),
            r.map(|i| (i.integrated, i.pending)),
            held as f64 / 1048576.0,
            held / bytes.len()
        );
        let per = held / bytes.len();
        if per > worst.0 {
            worst = (per, name.to_string());
        }
    };
    let n = 20_000u64;
    // A map of its own for every write.
    let mut body = Vec::new();
    let vi = Raw::vi;
    let frame = |strings: &[String], peers: &[u64], ops: u64, body: &[u8]| {
        let mut out = b"RTCU".to_vec();
        vi(1, &mut out);
        out.extend_from_slice(&5u64.to_le_bytes());
        vi(0, &mut out);
        vi(strings.len() as u64, &mut out);
        for s in strings {
            vi(s.len() as u64, &mut out);
            out.extend_from_slice(s.as_bytes());
        }
        vi(peers.len() as u64, &mut out);
        for p in peers {
            vi(*p, &mut out);
        }
        vi(ops, &mut out);
        out.extend_from_slice(body);
        out
    };
    let names: Vec<String> = (0..n)
        .map(|k| {
            let a = b"abcdefghijklmnopqrstuvwxyzABCDEF";
            [k & 31, k >> 5 & 31, k >> 10 & 31]
                .iter()
                .map(|i| a[*i as usize] as char)
                .collect()
        })
        .collect();
    for k in 0..n {
        body.push(6);
        vi(0, &mut body); // peer
        vi(k, &mut body); // counter
        vi(1, &mut body); // lamport
        vi(k, &mut body); // map
        vi(0, &mut body); // key
        body.push(0); // Null
    }
    measure("a map a write", frame(&names, &[1], n, &body));
    // A peer of its own for every mark operation of nothing.
    body.clear();
    for k in 0..n {
        body.push(4);
        vi(k, &mut body);
        vi(0, &mut body);
        vi(1, &mut body);
        vi(0, &mut body); // key
        body.push(0); // Null
        body.push(0); // None
        vi(0, &mut body); // vv
        vi(0, &mut body); // ranges
    }
    let peers: Vec<u64> = (1..=n).collect();
    measure("a peer a mark", frame(&["b".to_string()], &peers, n, &body));
    // A peer of its own for every write.
    body.clear();
    for k in 0..n {
        body.push(6);
        vi(k, &mut body);
        vi(0, &mut body);
        vi(1, &mut body);
        vi(0, &mut body);
        vi(0, &mut body);
        body.push(0);
    }
    measure(
        "a peer a write",
        frame(&["b".to_string()], &peers, n, &body),
    );
    // Operations that wait, each for another id.
    body.clear();
    for k in 0..n {
        body.push(6);
        vi(0, &mut body);
        vi(2 * k + 1, &mut body);
        vi(1, &mut body);
        vi(0, &mut body);
        vi(0, &mut body);
        body.push(0);
    }
    measure("waiting", frame(&["b".to_string()], &[1], n, &body));
    // Another shape whose cost grows fast: a peer a character, at one place (which takes time
    // by the square of them).
    let n = if cfg!(debug_assertions) { 4_000 } else { n };
    let peers = &peers[..n as usize];
    body.clear();
    let text_op = |body: &mut Vec<u8>, peer: u64, counter: u64, left: Option<(u64, u64)>| {
        body.push(1);
        vi(peer, body);
        vi(counter, body);
        vi(1, body);
        match left {
            Some((p, c)) => {
                vi(p + 1, body);
                vi(c, body);
            }
            None => vi(0, body),
        }
        // right, rv, vv, marks, one byte.
        body.extend_from_slice(&[0, 0, 0, 0, 1, b'x']);
    };
    for k in 0..n {
        text_op(&mut body, k, 0, None);
    }
    measure("a peer a character", frame(&[], peers, n, &body));
    // Each character an operation, after the one before it but two.
    body.clear();
    for k in 0..n {
        text_op(&mut body, 0, k, (k > 1).then(|| (0, k - 2)));
    }
    measure("an operation a character", frame(&[], &[1], n, &body));
    // Embeds with a field each, written again.
    body.clear();
    for k in 0..n {
        body.push(2);
        vi(0, &mut body);
        vi(2 * k, &mut body);
        vi(1, &mut body);
        body.extend_from_slice(&[0, 0, 0, 0, 0, 1, 0, 2]);
        body.push(5);
        vi(0, &mut body);
        vi(2 * k + 1, &mut body);
        vi(1, &mut body);
        vi(1, &mut body);
        vi(2 * k, &mut body);
        body.extend_from_slice(&[0, 1]);
    }
    measure(
        "an embed and a field",
        frame(&["k".into()], &[1], 2 * n, &body),
    );
    // One text, and deletions, undo counts and marks of every other character of it.
    let one = |body: &mut Vec<u8>| {
        body.push(1);
        vi(0, body);
        vi(0, body);
        vi(1, body);
        body.extend_from_slice(&[0, 0, 0, 0, 0]);
        vi(2 * n, body);
        body.extend(std::iter::repeat_n(b'x', 2 * n as usize));
    };
    body.clear();
    one(&mut body);
    body.push(3);
    vi(0, &mut body);
    vi(2 * n, &mut body);
    vi(1, &mut body);
    vi(n, &mut body);
    for k in 0..n {
        vi(0, &mut body);
        vi(2 * k, &mut body);
        vi(1, &mut body);
    }
    measure("every other character deleted", frame(&[], &[1], 2, &body));
    body.clear();
    one(&mut body);
    body.push(7);
    vi(0, &mut body);
    vi(2 * n, &mut body);
    vi(1, &mut body);
    vi(n, &mut body);
    for k in 0..n {
        vi(2 * k, &mut body);
        vi(1, &mut body);
        vi(1, &mut body);
    }
    measure("every other character undone", frame(&[], &[1], 2, &body));
    body.clear();
    one(&mut body);
    body.push(4);
    vi(0, &mut body);
    vi(2 * n, &mut body);
    vi(1, &mut body);
    body.extend_from_slice(&[0, 2, 0, 0]);
    vi(n, &mut body);
    for k in 0..n {
        vi(0, &mut body);
        vi(2 * k, &mut body);
        vi(1, &mut body);
    }
    measure(
        "every other character marked",
        frame(&["b".into()], &[1], 2, &body),
    );
    // Insertions that name marks of many peers they have seen.
    println!("worst: {worst:?}");
    assert!(worst.0 <= 60, "{worst:?}");
}

/// What one import of a small update takes, for the server's and an editor's time (the checks
/// above ask for memory and panics; the README for neither).
#[test]
#[ignore = "a measurement"]
fn time_of_small_updates() {
    // 100,000 operations that wait for one id.
    let n = 100_000u64;
    let vi = Raw::vi;
    let mut out = b"RTCU".to_vec();
    vi(1, &mut out);
    out.extend_from_slice(&5u64.to_le_bytes());
    vi(0, &mut out);
    vi(0, &mut out);
    vi(n + 1, &mut out);
    for p in 0..=n {
        vi(p + 1, &mut out);
    }
    vi(n, &mut out);
    for k in 0..n {
        out.push(3);
        vi(k + 1, &mut out);
        vi(0, &mut out);
        vi(1, &mut out);
        vi(1, &mut out);
        vi(0, &mut out);
        vi(7, &mut out);
        vi(1, &mut out);
    }
    let mut d = new_doc(500_000);
    let t = std::time::Instant::now();
    let r = d.import(&out).unwrap();
    println!(
        "{} bytes, {r:?}: {:.2} s",
        out.len(),
        t.elapsed().as_secs_f64()
    );
    let mut e = new_doc(1 << 40);
    e.transact()
        .insert(0, "a", InsertMarks::Exact(&[]))
        .unwrap();
    let u = e.export_since(&VersionVector::new());
    let t = std::time::Instant::now();
    d.import(&u).unwrap();
    println!(
        "one keystroke of another while they wait: {:.1} ms",
        t.elapsed().as_secs_f64() * 1e3
    );
    // A document of 40,000 pieces, and deletions of all of it.
    let mut raw = Raw::default();
    let pieces = 40_000u64;
    raw.text(
        (1, 0),
        1,
        None,
        None,
        None,
        &[],
        &"x".repeat(2 * pieces as usize),
    );
    let mut d = new_doc(9);
    d.import(&raw.bytes()).unwrap();
    {
        let mut t = d.transact();
        for k in 0..pieces as usize {
            t.delete(k..k + 1).unwrap();
        }
    }
    println!("{} pieces", d.stats().pieces);
    for (name, tag) in [("deletions", 3u8), ("undos", 7)] {
        let mut raw = Raw::default();
        raw.peer(1);
        for k in 0..2_000u64 {
            let c = 2 * pieces + k;
            raw.head(tag, (1, c), 2 * pieces + 10 + k);
            Raw::vi(1, &mut raw.body);
            if tag == 3 {
                Raw::vi(0, &mut raw.body);
            }
            Raw::vi(0, &mut raw.body);
            Raw::vi(2 * pieces, &mut raw.body);
            if tag == 7 {
                Raw::vi(k + 1, &mut raw.body);
            }
        }
        let bytes = raw.bytes();
        let mut o = d.options().clone();
        o.record_changes = false;
        let mut x = Doc::from_snapshot(peer(8), o, &d.snapshot()).unwrap();
        let t = std::time::Instant::now();
        let r = x.import(&bytes).unwrap();
        println!(
            "2,000 {name} of everything: {} bytes, {r:?}: {:.1} ms",
            bytes.len(),
            t.elapsed().as_secs_f64() * 1e3
        );
    }
}

/// The same of what an import compares and visits: operations known already (a long
/// text that is not ASCII, named a character at a time from its end), and marks of everything.
#[test]
#[ignore = "a measurement"]
fn time_of_known_operations_and_marks() {
    let mut a = new_doc(1);
    let long = "é".repeat(4 << 20);
    a.transact()
        .insert(0, &long, InsertMarks::Exact(&[]))
        .unwrap();
    let mut raw = Raw::default();
    let last = (4u64 << 20) - 1;
    for _ in 0..100_000 {
        raw.text(
            (1, last),
            last + 1,
            Some((1, last - 1)),
            None,
            None,
            &[],
            "é",
        );
    }
    let bytes = raw.bytes();
    let t = std::time::Instant::now();
    let r = a.import(&bytes).unwrap();
    println!(
        "100,000 times the last character of a text of 8 MB: {} bytes, {r:?}: {:.2} s",
        bytes.len(),
        t.elapsed().as_secs_f64()
    );
    let mut raw = Raw::default();
    let pieces = 40_000u64;
    raw.text(
        (1, 0),
        1,
        None,
        None,
        None,
        &[],
        &"x".repeat(2 * pieces as usize),
    );
    let mut d = new_doc(9);
    d.import(&raw.bytes()).unwrap();
    {
        let mut t = d.transact();
        for k in 0..pieces as usize {
            t.delete(k..k + 1).unwrap();
        }
    }
    let mut raw = Raw::default();
    for k in 0..100u64 {
        raw.mark(
            (2, k),
            2 * pieces + 10 + k,
            "bold",
            2,
            &[(1, 2 * pieces)],
            &[((1, 0), 2 * pieces)],
        );
    }
    let bytes = raw.bytes();
    let t = std::time::Instant::now();
    d.import(&bytes).unwrap();
    println!(
        "100 marks of everything, {} pieces: {} bytes, {:.2} s",
        d.stats().pieces,
        bytes.len(),
        t.elapsed().as_secs_f64()
    );
}

/// README, guarantee 4: "A redo brings the step back". A types, B deletes it, A undoes, B
/// undoes, B redoes, A redoes, each seen by the other before the next: what B deleted is
/// deleted again.
#[test]
fn a_redone_deletion_is_a_deletion() {
    let mut a = new_doc(1);
    a.transact()
        .insert(0, "ab", InsertMarks::Exact(&[]))
        .unwrap();
    a.clear_undo();
    let mut b = same_doc(2, &a);
    a.transact()
        .insert(1, "WORD", InsertMarks::Exact(&[]))
        .unwrap();
    a.close_group();
    meet(&mut a, &mut b);
    b.transact().delete(1..5).unwrap();
    b.close_group();
    meet(&mut a, &mut b);
    let before = a.text();
    assert!(a.undo().unwrap());
    meet(&mut a, &mut b);
    assert!(b.undo().unwrap());
    meet(&mut a, &mut b);
    assert!(b.redo().unwrap());
    meet(&mut a, &mut b);
    assert!(a.redo().unwrap());
    meet(&mut a, &mut b);
    assert_eq!(a.text(), before);
}

/// README, guarantee 4: a register an undo leaves shows "never a value whose own writer has
/// taken it back, and never half of a change (a kind without its level)". A and B write a
/// register and its parameter at the same time, B's stands; A undoes, then B.
#[test]
fn a_parameter_left_with_its_lead_is_not_left_for_good() {
    for (pa, pb) in [(1u64, 2u64), (2, 1)] {
        let mut a = Doc::new(peer(pa), DocId::new(5), opts(MarkRules::new(Expand::After)));
        a.transact()
            .map_set_all("b", &[("kind", "heading".into()), ("level", Value::Int(3))])
            .unwrap();
        a.clear_undo();
        let mut b = same_doc(pb, &a);
        a.transact()
            .map_set_all("b", &[("kind", "heading".into()), ("level", Value::Int(2))])
            .unwrap();
        a.close_group();
        b.transact()
            .map_set_all("b", &[("kind", "quote".into())])
            .unwrap();
        b.close_group();
        meet(&mut a, &mut b);
        let met = a.map_get("b", "kind");
        assert!(a.undo().unwrap());
        meet(&mut a, &mut b);
        assert!(b.undo().unwrap());
        meet(&mut a, &mut b);
        let now = (a.map_get("b", "kind"), a.map_get("b", "level"));
        println!("peers {pa}, {pb}: met {met:?}; both undone: {now:?}");
        assert_eq!(
            now,
            (Some("heading".into()), Some(Value::Int(3))),
            "peers {pa}, {pb}: level 2 is A's, and A has taken it back"
        );
    }
}

/// Crafted operations of every kind (well formed, with ids, versions, Lamport times, undo
/// targets and ranges no writer of this crate makes), from two malicious peers, among
/// honest edits, marks, fields, undos, redos and aborted transactions of three replicas;
/// everything delivered in random order and cut into pieces; a replica goes on from its
/// snapshot now and then: no panic, the invariants, the marks against their definition,
/// and one document at the end (README, guarantees 1 and 5).
fn crafted_session(seed: u64, steps: usize) -> Result<(), String> {
    let mut rng = Rng(seed);
    let n = 3usize;
    let mut docs: Vec<Doc> = (0..n)
        .map(|i| {
            Doc::new(
                peer(10 + i as u64),
                DocId::new(5),
                opts(rules_of(i + seed as usize)),
            )
        })
        .collect();
    docs[0]
        .transact()
        .insert(0, "abqcde", InsertMarks::Exact(&[]))
        .map_err(|e| e.to_string())?;
    let mut crafted: Vec<Vec<u8>> = Vec::new();
    let mut next = [0u64; 2];
    for _ in 0..steps {
        let r = rng.below(n);
        match rng.below(10) {
            0..=3 => {
                let d = &mut docs[r];
                let len = d.len();
                let p = rng.below(len + 1);
                let q = (p + rng.below(4)).min(len);
                let key = KEYS[rng.below(KEYS.len())];
                let abort = rng.chance(0.2);
                let mut t = d.transact();
                for _ in 0..1 + rng.below(3) {
                    let len = t.doc().len();
                    let (p, q) = (p.min(len), q.min(len));
                    match rng.below(5) {
                        0 | 1 => {
                            let _ =
                                t.insert(p, ["x", "yq", "zz"][rng.below(3)], InsertMarks::Inherit);
                        }
                        2 => {
                            let _ = t.delete(p..q);
                        }
                        3 => {
                            let _ = t.mark(
                                p..q,
                                key,
                                [Value::Bool(true), Value::Null, Value::Int(3)][rng.below(3)]
                                    .clone(),
                            );
                        }
                        _ => {
                            if rng.chance(0.5) {
                                let _ = t.insert_embed(
                                    p,
                                    &[("k", Value::Int(1))],
                                    InsertMarks::Inherit,
                                );
                            } else {
                                let _ = t.map_set_all(
                                    "m",
                                    &[("a", Value::Int(rng.below(5) as i64)), ("b", Value::Null)],
                                );
                            }
                        }
                    }
                }
                if abort {
                    t.abort();
                } else {
                    drop(t);
                }
                if rng.chance(0.6) {
                    d.close_group();
                }
            }
            4 => {
                let _ = docs[r].undo().map_err(|e| e.to_string())?;
            }
            5 => {
                let _ = docs[r].redo().map_err(|e| e.to_string())?;
            }
            6 | 7 => {
                // A crafted update of one or a few operations.
                let who = rng.below(2);
                let mut raw = Raw::default();
                for _ in 0..1 + rng.below(3) {
                    let me = 100 + who as u64;
                    let c = next[who];
                    let lamport = match rng.below(12) {
                        0 => (1u64 << 53) - 1,
                        1 => 0,
                        _ => rng.below(200) as u64,
                    };
                    let pick = |rng: &mut Rng| -> At {
                        let d = &docs[rng.below(n)];
                        let v: Vec<(PeerId, u64)> = d.version().iter().collect();
                        if v.is_empty() || rng.chance(0.1) {
                            return (100 + rng.below(2) as u64, rng.below(12) as u64);
                        }
                        let (p, c) = v[rng.below(v.len())];
                        // (Also what an honest writer has not made yet, as in the
                        // case below.)
                        let c = c + if rng.chance(0.1) { 3 } else { 0 };
                        (p.get(), rng.next() % c.max(1))
                    };
                    let mut seen: Vec<At> = Vec::new();
                    for p in [10u64, 11, 12, 100, 101] {
                        if p != me && rng.chance(0.4) {
                            let most = match p {
                                10..=12 => {
                                    let made = docs[p as usize - 10].version().get(peer(p));
                                    made as usize + if rng.chance(0.1) { 2 } else { 0 }
                                }
                                _ => 20,
                            };
                            seen.push((p, rng.below(most + 1) as u64));
                        }
                    }
                    let mut took = 1u64;
                    match rng.below(8) {
                        0 | 1 => {
                            let o = |rng: &mut Rng, at: At| rng.chance(0.7).then_some(at);
                            let (l, rr, v) = (pick(&mut rng), pick(&mut rng), pick(&mut rng));
                            let (l, rr, v) = (o(&mut rng, l), o(&mut rng, rr), o(&mut rng, v));
                            let text = ["m", "nq", "ééo"][rng.below(3)];
                            raw.text((me, c), lamport.min((1 << 53) - 4), l, rr, v, &seen, text);
                            took = text.chars().count() as u64;
                        }
                        2 => {
                            raw.head(3, (me, c), lamport);
                            let k = 1 + rng.below(3);
                            Raw::vi(k as u64, &mut raw.body);
                            for _ in 0..k {
                                let (p, c) = pick(&mut rng);
                                let p = raw.peer(p);
                                Raw::vi(p, &mut raw.body);
                                Raw::vi(c, &mut raw.body);
                                Raw::vi(1, &mut raw.body);
                            }
                        }
                        3 | 4 => {
                            let ranges: Vec<(At, u64)> = (0..1 + rng.below(3))
                                .map(|_| (pick(&mut rng), 1 + rng.below(4) as u64))
                                .collect();
                            raw.mark(
                                (me, c),
                                lamport,
                                KEYS[rng.below(KEYS.len())],
                                (rng.below(4) | rng.below(2) << 2) as u8,
                                &seen,
                                &ranges,
                            );
                        }
                        5 => {
                            // A field, or an undo's write of it naming any write.
                            let back = rng.chance(0.5);
                            let at = pick(&mut rng);
                            raw.head(if back { 8 } else { 5 }, (me, c), lamport);
                            raw.id(Some(at));
                            let k = raw.string("k");
                            Raw::vi(k, &mut raw.body);
                            raw.body.push(if back { 7 } else { 1 });
                            if back {
                                let of = pick(&mut rng);
                                let of = rng.chance(0.7).then_some(of);
                                raw.id(of);
                            }
                        }
                        6 => {
                            let back = rng.chance(0.5);
                            raw.head(if back { 9 } else { 6 }, (me, c), lamport);
                            let m = raw.string("m");
                            Raw::vi(m, &mut raw.body);
                            let k = raw.string(["a", "b"][rng.below(2)]);
                            Raw::vi(k, &mut raw.body);
                            raw.body.push(if back { 7 } else { 2 });
                            if back {
                                let of = pick(&mut rng);
                                let of = rng.chance(0.7).then_some(of);
                                raw.id(of);
                            }
                        }
                        _ => {
                            if c == 0 {
                                continue;
                            }
                            raw.head(7, (me, c), lamport);
                            let k = 1 + rng.below(3);
                            Raw::vi(k as u64, &mut raw.body);
                            for _ in 0..k {
                                let t = rng.next() % c;
                                Raw::vi(t, &mut raw.body);
                                Raw::vi(1 + rng.next() % (c - t), &mut raw.body);
                                Raw::vi([1, 2, 3, (1 << 53) - 1][rng.below(4)], &mut raw.body);
                            }
                        }
                    }
                    next[who] += took;
                }
                crafted.push(raw.bytes());
                if rng.chance(0.7) {
                    let u = crafted.last().cloned().unwrap_or_default();
                    let _ = docs[r].import(&u);
                }
            }
            8 => {
                let other = rng.below(n);
                let u = docs[other].export_since(&docs[r].version());
                let _ = docs[r].import(&u);
            }
            _ => {
                if !crafted.is_empty() {
                    let k = rng.below(crafted.len());
                    let _ = docs[r].import(&crafted[k].clone());
                }
                if rng.chance(0.2) {
                    let o = docs[r].options().clone();
                    let d = Doc::from_snapshot(docs[r].peer(), o, &docs[r].snapshot())
                        .map_err(|e| format!("reload: {e}"))?;
                    if d.digest() != docs[r].digest() || d.version() != docs[r].version() {
                        return Err(format!(
                            "a loaded snapshot is another document (versions {:?} {:?}, waiting {:?} {:?}, {:?}):\n{:?}\n{:?}\n{:?}\n{:?}",
                            docs[r].version(),
                            d.version(),
                            docs[r].pending(),
                            d.pending(),
                            docs[r].check_invariants(),
                            units(&docs[r]),
                            units(&d),
                            docs[r].map_entries("m"),
                            d.map_entries("m")
                        ));
                    }
                    docs[r] = d;
                }
            }
        }
    }
    // Everything to everybody.
    for d in docs.iter_mut() {
        for k in shuffled(crafted.len(), &mut rng) {
            let _ = d.import(&crafted[k]);
        }
    }
    for _ in 0..2 {
        for a in 0..n {
            for b in 0..n {
                if a != b {
                    let u = docs[a].export_since(&docs[b].version());
                    docs[b]
                        .import(&u)
                        .map_err(|e| format!("a sync refused: {e}"))?;
                }
            }
        }
    }
    let first = units(&docs[0]);
    for d in &docs {
        d.check_invariants()?;
        d.check_marks_naively()?;
        if d.version() != docs[0].version() {
            return Err("the versions differ".into());
        }
        if units(d) != first || d.digest() != docs[0].digest() {
            return Err(format!("divergence\n{:?}\n{:?}", first, units(d)));
        }
        if d.map_entries("m") != docs[0].map_entries("m") {
            return Err("the maps differ".into());
        }
        for p in 0..=d.len() {
            for assoc in [Assoc::Before, Assoc::After] {
                let c = d.cursor(p, assoc).map_err(|e| e.to_string())?;
                if d.resolve(&c) != Some(p) {
                    return Err(format!("a cursor at {p} resolves to {:?}", d.resolve(&c)));
                }
            }
        }
    }
    Ok(())
}

#[test]
fn crafted_operations_of_every_kind_among_honest_edits() {
    let n: u64 = std::env::var("CRDT_SESSIONS")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(400);
    let from: u64 = std::env::var("CRDT_SEED")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(1);
    let mut bad = Vec::new();
    for seed in from..from + n {
        if let Err(e) = crafted_session(seed, 60) {
            bad.push((seed, e));
        }
    }
    println!("{} of {n} fail", bad.len());
    for (s, e) in bad.iter().take(3) {
        println!("seed {s}: {}", e.chars().take(900).collect::<String>());
    }
    assert!(bad.is_empty());
}

/// README, guarantee 5: operations that wait "are retried after every import"; guarantee 1:
/// replicas that were handed the same operations hold the same document. A crafted insertion
/// names the next element of a writer who has not made it yet; every replica holds it back;
/// the writer types that element. Every other replica integrates the insertion with it; the
/// writer's own replica never does, whatever else arrives (an update kept waiting for ever,
/// here behind a local edit):
/// `check_invariants` says so itself ("a pending operation is ready").
#[test]
fn what_waits_for_ones_own_next_element() {
    let mut victim = new_doc(1);
    victim
        .transact()
        .insert(0, "ab", InsertMarks::Exact(&[]))
        .unwrap();
    let mut other = same_doc(2, &victim);
    let mut third = same_doc(3, &victim);
    let mut raw = Raw::default();
    raw.text((9, 0), 50, Some((1, 2)), None, None, &[], "X");
    let late = raw.bytes();
    assert_eq!(victim.import(&late).unwrap().pending, 1);
    assert_eq!(other.import(&late).unwrap().pending, 1);
    let v = victim.version();
    victim
        .transact()
        .insert(2, "c", InsertMarks::Exact(&[]))
        .unwrap();
    other.import(&victim.export_since(&v)).unwrap();
    // Somebody else goes on typing, and everybody gets it.
    for _ in 0..3 {
        let v = third.version();
        third
            .transact()
            .insert(0, "z", InsertMarks::Exact(&[]))
            .unwrap();
        let u = third.export_since(&v);
        victim.import(&u).unwrap();
        other.import(&u).unwrap();
    }
    println!(
        "the writer {:?} (waiting {:?}), another {:?}; {:?}",
        victim.text(),
        victim.pending(),
        other.text(),
        victim.check_invariants()
    );
    assert_eq!(victim.text(), other.text());
}

/// What a keystroke that goes on in an old run costs (the update included), when others wrote
/// much meanwhile elsewhere: the run is one record at its old place in the log, and an export
/// walks the log from there.
#[test]
#[ignore = "a measurement"]
fn a_keystroke_in_an_old_run() {
    for others in [1_000usize, 10_000, 100_000, 400_000] {
        let mut a = new_doc(1);
        a.transact()
            .insert(0, "ab", InsertMarks::Exact(&[]))
            .unwrap();
        let mut b = same_doc(2, &a);
        // B writes in many places: every insertion is a record of its own.
        let mut rng = Rng(5);
        for _ in 0..others {
            let at = rng.below(b.len().min(1 << 30)).min(1);
            b.transact()
                .insert(at, "x", InsertMarks::Exact(&[]))
                .unwrap();
        }
        a.import(&b.export_since(&a.version())).unwrap();
        let mut worst = 0f64;
        let mut all = Vec::new();
        for _ in 0..200 {
            let t = std::time::Instant::now();
            let v = a.version();
            let end = a.len();
            a.transact()
                .insert(end, "c", InsertMarks::Exact(&[]))
                .unwrap();
            let u = a.export_since(&v);
            let ms = t.elapsed().as_secs_f64() * 1e3;
            worst = worst.max(ms);
            all.push(ms);
            assert!(u.len() < 200);
        }
        all.sort_by(|x, y| x.total_cmp(y));
        println!(
            "{others} operations of another: {} records, a keystroke with its update: p50 {:.3} ms, p99 {:.3} ms, max {worst:.3} ms",
            a.stats().records,
            all[100],
            all[198]
        );
    }
}

/// `Doc::from_snapshot`: "`peer` may be one the document has operations of: it goes on from that
/// peer's next counter". A process is restarted from a snapshot older than what it had sent (a
/// crash between the send and the save) and goes on typing with its peer id: two operations of one
/// id, and either the replicas agree or an import says so. (README, Limits: two writers with one id fork a document; the engine refuses two
/// operations of one id where they meet.)
#[test]
fn a_restart_from_an_older_snapshot_is_told() {
    let mut a = new_doc(1);
    a.transact()
        .insert(0, "one", InsertMarks::Exact(&[]))
        .unwrap();
    let stored = a.snapshot();
    let mut b = same_doc(2, &a);
    a.transact()
        .insert(3, " two", InsertMarks::Exact(&[]))
        .unwrap();
    b.import(&a.export_since(&b.version())).unwrap();
    // The crash, the restart, typing on before the first sync.
    let mut a = Doc::from_snapshot(peer(1), a.options().clone(), &stored).unwrap();
    a.transact()
        .insert(3, " ten", InsertMarks::Exact(&[]))
        .unwrap();
    let to_b = b.import(&a.export_since(&b.version()));
    let to_a = a.import(&b.export_since(&a.version()));
    // A whole snapshot, too, which holds both.
    let whole = b.import(&a.snapshot());
    println!(
        "{to_b:?} {to_a:?} {whole:?}: {:?} and {:?}, versions equal: {}",
        a.text(),
        b.text(),
        a.version() == b.version()
    );
    assert!(
        a.text() == b.text() || to_b.is_err() || to_a.is_err() || whole.is_err(),
        "forked, and nothing said so"
    );
}

/// One group that writes many registers (every paragraph of a book made a heading: a kind and its
/// level each), its close, its undo and redo; and one that replaces many words of one's own.
#[test]
#[ignore = "a measurement"]
fn large_groups() {
    for n in [1_000usize, 5_000, 10_000, 20_000] {
        let mut a = new_doc(1);
        let t = std::time::Instant::now();
        for k in 0..n {
            a.transact()
                .map_set_all(
                    &format!("block:{}", 4_000_000_000_000_000u64 + k as u64),
                    &[("kind", "heading".into()), ("level", Value::Int(2))],
                )
                .unwrap();
        }
        let write = t.elapsed().as_secs_f64();
        let t = std::time::Instant::now();
        a.close_group();
        let close = t.elapsed().as_secs_f64();
        let t = std::time::Instant::now();
        a.undo().unwrap();
        let undo = t.elapsed().as_secs_f64();
        let t = std::time::Instant::now();
        a.redo().unwrap();
        println!(
            "{n} headings in one group: written in {write:.2} s, closed in {close:.3} s, undone in {undo:.2} s, redone in {:.2} s",
            t.elapsed().as_secs_f64()
        );
    }
    for n in [5_000usize, 20_000, 50_000] {
        let mut a = new_doc(1);
        a.transact()
            .insert(0, &"one two ".repeat(n), InsertMarks::Exact(&[]))
            .unwrap();
        a.close_group();
        let t = std::time::Instant::now();
        for k in 0..n {
            let mut t = a.transact();
            t.delete(k * 8..k * 8 + 3).unwrap();
            t.insert(k * 8, "ONE", InsertMarks::Exact(&[])).unwrap();
        }
        let write = t.elapsed().as_secs_f64();
        a.close_group();
        let t = std::time::Instant::now();
        a.undo().unwrap();
        let undo = t.elapsed().as_secs_f64();
        let t = std::time::Instant::now();
        a.redo().unwrap();
        println!(
            "{n} words replaced in one group: {write:.2} s, undone in {undo:.2} s, redone in {:.2} s",
            t.elapsed().as_secs_f64()
        );
    }
}

// ----- crafted writers with peer ids below, between and above the honest ones ------------
//
// The crafted origins above give the crafted writers the larger peer ids (8 and 9 over 1 to
// 3; 100 and 101 over 10 to 12), so of two elements that tie in the scan the crafted one never
// goes first. Here crafted writers have ids below, between and above the honest ones, honest
// writers go on beside crafted text, and every replica takes the whole set in another order.

/// A character of its own for the n-th element made, so that `text` is the order.
fn nth_char(n: u32) -> char {
    char::from_u32(0x4E00 + n).unwrap()
}

/// The visible elements in order, each by its id (what `text` shows, by identity).
fn visible_ids(d: &Doc) -> Vec<(u64, u64)> {
    let mut out = Vec::new();
    for c in d.chunks() {
        match c {
            Chunk::Text { first, text, .. } => {
                for k in 0..text.chars().count() as u64 {
                    out.push((first.peer.get(), first.counter + k));
                }
            }
            Chunk::Embed { id, .. } => out.push((id.peer.get(), id.counter)),
        }
    }
    out
}

/// Crafted elements that took effect, and all elements shown, over the rounds (the attack's
/// power: crafted insertions that are all inert would prove nothing).
static CRAFTED_SHOWN: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
static ALL_SHOWN: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

fn crafted_round_low_and_middle_ids(seed: u64) -> Result<(), String> {
    let mut rng = Rng(seed.wrapping_mul(0x2545_F491_4F6C_DD1D).wrapping_add(17));
    const HONEST: [u64; 3] = [10, 20, 30];
    const CRAFTED: [u64; 4] = [1, 15, 25, 40];
    let mut docs: Vec<Doc> = HONEST.iter().map(|&p| new_doc(p)).collect();
    let mut ops: Vec<Vec<u8>> = Vec::new();
    let mut made: Vec<At> = Vec::new();
    let mut next_char = 0u32;
    let mut counters = [0u64; 4];
    let steps = 6 + rng.below(14);
    for _ in 0..steps {
        if made.len() < 2 || rng.chance(0.55) {
            let i = rng.below(3);
            for u in ops.clone() {
                if rng.chance(0.6) {
                    let _ = docs[i].import(&u);
                }
            }
            let v = docs[i].version();
            let c0 = v.get(peer(HONEST[i]));
            if rng.chance(0.15) && !docs[i].is_empty() {
                let at = rng.below(docs[i].len());
                docs[i].transact().delete(at..at + 1).unwrap();
            } else {
                let pos = rng.below(docs[i].len() + 1);
                let n = 1 + rng.below(2) as u32;
                let s: String = (0..n).map(|k| nth_char(next_char + k)).collect();
                next_char += n;
                docs[i]
                    .transact()
                    .insert(pos, &s, InsertMarks::Exact(&[]))
                    .unwrap();
                for k in 0..n as u64 {
                    made.push((HONEST[i], c0 + k));
                }
            }
            ops.push(docs[i].export_since(&v));
        } else {
            let w = rng.below(CRAFTED.len());
            let pick = |rng: &mut Rng, made: &[At]| {
                if rng.chance(0.2) {
                    None
                } else {
                    Some(made[rng.below(made.len())])
                }
            };
            let l = pick(&mut rng, &made);
            let r = pick(&mut rng, &made);
            let rv = if rng.chance(0.5) {
                r
            } else {
                pick(&mut rng, &made)
            };
            let n = 1 + rng.below(3) as u32;
            let s: String = (0..n).map(|k| nth_char(next_char + k)).collect();
            next_char += n;
            let at = (CRAFTED[w], counters[w]);
            let mut raw = Raw::default();
            raw.text(at, 1 + rng.below(60) as u64, l, r, rv, &[], &s);
            for k in 0..n as u64 {
                made.push((at.0, at.1 + k));
            }
            counters[w] += n as u64;
            ops.push(raw.bytes());
        }
    }
    // What each replica ended with (the visible ids in the document's order), with its
    // digest and the order of delivery it took.
    type Ends = BTreeMap<Vec<(u64, u64)>, (u64, Vec<usize>)>;
    let mut seen: Ends = BTreeMap::new();
    for k in 0..10 {
        let mut d = new_doc(90 + k);
        let order = shuffled(ops.len(), &mut rng);
        for &i in &order {
            d.import(&ops[i]).map_err(|e| format!("seed {seed}: {e}"))?;
        }
        d.check_invariants()
            .map_err(|e| format!("seed {seed}: {e}"))?;
        if d.pending().ops > 0 {
            return Err(format!(
                "seed {seed}: something waits with every operation there"
            ));
        }
        seen.insert(visible_ids(&d), (d.digest(), order));
    }
    // The honest replicas, given everything too.
    for d in docs.iter_mut() {
        for k in shuffled(ops.len(), &mut rng) {
            let _ = d.import(&ops[k]);
        }
        seen.insert(visible_ids(d), (d.digest(), Vec::new()));
    }
    let digests: std::collections::BTreeSet<u64> = seen.values().map(|v| v.0).collect();
    if let Some(ids) = seen.keys().next() {
        let crafted = ids.iter().filter(|(p, _)| CRAFTED.contains(p)).count();
        CRAFTED_SHOWN.fetch_add(crafted as u64, std::sync::atomic::Ordering::Relaxed);
        ALL_SHOWN.fetch_add(ids.len() as u64, std::sync::atomic::Ordering::Relaxed);
    }
    if seen.len() > 1 || digests.len() > 1 {
        return Err(format!(
            "seed {seed}: {} orders, {} digests: {seen:?}",
            seen.len(),
            digests.len()
        ));
    }
    Ok(())
}

/// README guarantee 1, "an operation with origins no writer of this crate makes has no effect
/// (the same on every replica)", with crafted writers whose ids are lower than, between and
/// higher than the honest writers' (`CRDT_CRAFTED3` rounds, `CRDT_SEED` the first).
#[test]
fn crafted_origins_of_low_and_middle_peer_ids_never_fork() {
    let rounds: u64 = std::env::var("CRDT_CRAFTED3")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(3_000);
    let from: u64 = std::env::var("CRDT_SEED")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(1);
    let mut forks = Vec::new();
    for seed in from..from + rounds {
        if let Err(e) = crafted_round_low_and_middle_ids(seed) {
            forks.push(e);
        }
    }
    println!(
        "{} of {rounds} rounds forked; {} of {} elements shown were crafted",
        forks.len(),
        CRAFTED_SHOWN.load(std::sync::atomic::Ordering::Relaxed),
        ALL_SHOWN.load(std::sync::atomic::Ordering::Relaxed)
    );
    assert!(
        forks.is_empty(),
        "{} of {rounds} rounds forked; the first: {}",
        forks.len(),
        forks[0].chars().take(2000).collect::<String>()
    );
}

// ----- the change sets as an editor applies them, in UTF-16 ----------------------------

/// One unit of the editor's mirror: the element it belongs to, the UTF-16 code unit (an
/// embed: U+FFFC), and its marks.
type MirrorUnit = ((u64, u64), u16, BTreeMap<String, String>);

fn units16(d: &Doc) -> Vec<MirrorUnit> {
    let mut out = Vec::new();
    for c in d.chunks() {
        match c {
            Chunk::Text {
                first, text, marks, ..
            } => {
                let m: BTreeMap<String, String> = marks
                    .iter()
                    .map(|(k, v)| (k.to_string(), format!("{v:?}")))
                    .collect();
                for (i, ch) in text.chars().enumerate() {
                    let mut buf = [0u16; 2];
                    for u in ch.encode_utf16(&mut buf).iter() {
                        out.push(((first.peer.get(), first.counter + i as u64), *u, m.clone()));
                    }
                }
            }
            Chunk::Embed { id, marks, .. } => {
                let m: BTreeMap<String, String> = marks
                    .iter()
                    .map(|(k, v)| (k.to_string(), format!("{v:?}")))
                    .collect();
                out.push(((id.peer.get(), id.counter), 0xFFFC, m));
            }
        }
    }
    out
}

/// Applies every change set taken from `d` to `mirror`, as an editor would: insertions and
/// deletions by position, the marks of what is inserted read from the document, formats over
/// their range. `Err` names what did not fit.
fn apply_changes_to_mirror(
    mirror: &mut Vec<MirrorUnit>,
    d: &mut Doc,
    resets: &mut u64,
) -> Result<(), String> {
    let sets = d.take_changes();
    let now = units16(d);
    let marks_now: std::collections::HashMap<(u64, u64), BTreeMap<String, String>> =
        now.iter().map(|(id, _, m)| (*id, m.clone())).collect();
    for set in sets {
        for c in set.changes {
            match c {
                Change::Reset => {
                    *resets += 1;
                    *mirror = now.clone();
                    return Ok(());
                }
                Change::Insert { at, len, content } => {
                    let units: Vec<MirrorUnit> = match content {
                        Content::Text { elems, text } => {
                            let mut v = Vec::new();
                            for (i, ch) in text.chars().enumerate() {
                                let id = (elems.start.peer.get(), elems.start.counter + i as u64);
                                let m = marks_now.get(&id).cloned().unwrap_or_default();
                                let mut buf = [0u16; 2];
                                for u in ch.encode_utf16(&mut buf).iter() {
                                    v.push((id, *u, m.clone()));
                                }
                            }
                            v
                        }
                        Content::Embed { id } => {
                            let id = (id.peer.get(), id.counter);
                            vec![(id, 0xFFFC, marks_now.get(&id).cloned().unwrap_or_default())]
                        }
                    };
                    if units.len() != len {
                        return Err(format!("an insertion of {} units says {len}", units.len()));
                    }
                    if at > mirror.len() {
                        return Err(format!("an insertion at {at} past {}", mirror.len()));
                    }
                    for (i, u) in units.into_iter().enumerate() {
                        mirror.insert(at + i, u);
                    }
                }
                Change::Delete { at, len, .. } => {
                    if at + len > mirror.len() {
                        return Err(format!("a deletion {at}+{len} past {}", mirror.len()));
                    }
                    mirror.drain(at..at + len);
                }
                Change::Format {
                    at,
                    len,
                    key,
                    value,
                    ..
                } => {
                    if at + len > mirror.len() {
                        return Err(format!("a format {at}+{len} past {}", mirror.len()));
                    }
                    for u in &mut mirror[at..at + len] {
                        if value.is_null() {
                            u.2.remove(&*key);
                        } else {
                            u.2.insert(key.to_string(), format!("{value:?}"));
                        }
                    }
                }
                Change::Move { from, len, to, .. } => {
                    if from + len > mirror.len() {
                        return Err(format!("a move {from}+{len} past {}", mirror.len()));
                    }
                    let moved: Vec<MirrorUnit> = mirror.drain(from..from + len).collect();
                    if to > mirror.len() {
                        return Err(format!("a move to {to} past {}", mirror.len()));
                    }
                    mirror.splice(to..to, moved);
                }
                Change::Field { .. } | Change::Map { .. } => {}
            }
        }
    }
    if *mirror != now {
        let first = mirror
            .iter()
            .zip(&now)
            .position(|(a, b)| a != b)
            .unwrap_or(mirror.len().min(now.len()));
        return Err(format!(
            "the mirror is not the document: {} units against {}; first difference at {first}: {:?} against {:?}",
            mirror.len(),
            now.len(),
            mirror.get(first),
            now.get(first)
        ));
    }
    Ok(())
}

/// A boundary of the text in UTF-16 units, chosen among the boundaries of characters.
fn boundary(d: &Doc, rng: &mut Rng) -> usize {
    let chars = d.len_in(Unit::Char);
    let c = rng.below(chars + 1);
    d.convert(c, Unit::Char, Unit::Utf16).unwrap()
}

fn changes_session(seed: u64, steps: usize) -> Result<u64, String> {
    let mut rng = Rng(seed.wrapping_mul(0x9E37_79B9).wrapping_add(5));
    let rules = MarkRules::new(Expand::After)
        .with_key("link", Expand::None)
        .with_key("pre", Expand::Before)
        .with_key("hl", Expand::Both);
    let mut o = DocOptions {
        unit: Unit::Utf16,
        marks: rules,
        ..DocOptions::default()
    };
    // `CRDT_CHANGE_BYTES`: a small `max_change_bytes`, so that `Change::Reset` comes often.
    if let Some(b) = std::env::var("CRDT_CHANGE_BYTES")
        .ok()
        .and_then(|s| s.parse().ok())
    {
        o.limits = Limits {
            max_change_bytes: b,
            ..Limits::default()
        };
    }
    let n = 2 + rng.below(2);
    let mut docs: Vec<Doc> = Vec::new();
    let mut first = Doc::new(peer(1), DocId::new(7), o.clone());
    first
        .transact()
        .insert(0, "a😀b\u{e9}c", InsertMarks::Exact(&[]))
        .unwrap();
    let snap = first.snapshot();
    docs.push(first);
    for i in 1..n {
        docs.push(Doc::from_snapshot(peer(1 + i as u64), o.clone(), &snap).unwrap());
    }
    let mut mirrors: Vec<Vec<MirrorUnit>> = docs.iter().map(units16).collect();
    for d in docs.iter_mut() {
        let _ = d.take_changes();
    }
    let mut resets = 0u64;
    let mut updates: Vec<Vec<u8>> = Vec::new();
    const PIECES: [&str; 6] = ["x", "😀", "é", "\n", "ab", "🙂z"];
    const KEYS3: [&str; 5] = ["bold", "link", "pre", "hl", "color"];
    for step in 0..steps {
        let i = rng.below(n);
        let before = docs[i].version();
        match rng.below(12) {
            0..=3 => {
                let at = boundary(&docs[i], &mut rng);
                let s = PIECES[rng.below(PIECES.len())];
                let marks: Vec<(&str, Value)> = if rng.chance(0.3) {
                    vec![("bold", Value::Bool(true))]
                } else {
                    Vec::new()
                };
                let im = if rng.chance(0.5) {
                    InsertMarks::Inherit
                } else {
                    InsertMarks::Exact(&marks)
                };
                docs[i].transact().insert(at, s, im).unwrap();
            }
            4 => {
                let at = boundary(&docs[i], &mut rng);
                docs[i]
                    .transact()
                    .insert_embed(at, &[("k", Value::Int(1))], InsertMarks::Inherit)
                    .unwrap();
            }
            5 | 6 => {
                let a = boundary(&docs[i], &mut rng);
                let b = boundary(&docs[i], &mut rng);
                let (a, b) = (a.min(b), a.max(b));
                docs[i].transact().delete(a..b).unwrap();
            }
            7 | 8 => {
                let a = boundary(&docs[i], &mut rng);
                let b = boundary(&docs[i], &mut rng);
                let (a, b) = (a.min(b), a.max(b));
                let key = KEYS3[rng.below(KEYS3.len())];
                let v = [Value::Bool(true), Value::Null, Value::Int(1), Value::Int(2)]
                    [rng.below(4)]
                .clone();
                docs[i].transact().mark(a..b, key, v).unwrap();
            }
            9 => {
                docs[i].undo().map_err(|e| e.to_string())?;
            }
            10 => {
                docs[i].redo().map_err(|e| e.to_string())?;
            }
            _ => {
                docs[i].close_group();
            }
        }
        if rng.chance(0.4) {
            docs[i].close_group();
        }
        apply_changes_to_mirror(&mut mirrors[i], &mut docs[i], &mut resets)
            .map_err(|e| format!("seed {seed} step {step}, a local edit of {i}: {e}"))?;
        let u = docs[i].export_since(&before);
        if !u.is_empty() {
            updates.push(u);
        }
        for _ in 0..rng.below(3) {
            if updates.is_empty() {
                break;
            }
            let to = rng.below(n);
            if rng.chance(0.3) {
                // A whole sync from another replica.
                let from = rng.below(n);
                if from != to {
                    let u = docs[from].export_since(&docs[to].version());
                    docs[to].import(&u).map_err(|e| e.to_string())?;
                }
            } else {
                let k = rng.below(updates.len());
                docs[to]
                    .import(&updates[k].clone())
                    .map_err(|e| e.to_string())?;
            }
            apply_changes_to_mirror(&mut mirrors[to], &mut docs[to], &mut resets)
                .map_err(|e| format!("seed {seed} step {step}, an import into {to}: {e}"))?;
        }
    }
    for to in 0..n {
        for from in 0..n {
            if from != to {
                let u = docs[from].export_since(&docs[to].version());
                docs[to].import(&u).map_err(|e| e.to_string())?;
                apply_changes_to_mirror(&mut mirrors[to], &mut docs[to], &mut resets)
                    .map_err(|e| format!("seed {seed} the end, an import into {to}: {e}"))?;
            }
        }
    }
    Ok(resets)
}

/// The crate's docs of `Change`: "one change set per transaction, undo, redo or import, each a
/// sequential delta ... in the document's unit"; `Format`: "the value of mark key became value
/// over len visible units". An editor that applies every set to what it shows has the
/// document, units and marks, at every step: here in UTF-16 (a web editor's unit), with
/// characters of two units, embeds, every expand rule, undo and redo (the crate's own test
/// of change sets is in chars and looks at the text only). `CRDT_SESSIONS`, `CRDT_SEED`.
#[test]
fn change_sets_keep_an_editors_mirror_in_utf16_with_marks() {
    let n: u64 = std::env::var("CRDT_SESSIONS")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(150);
    let from: u64 = std::env::var("CRDT_SEED")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(1);
    let mut bad = Vec::new();
    let mut resets = 0;
    for seed in from..from + n {
        match changes_session(seed, 80) {
            Ok(r) => resets += r,
            Err(e) => bad.push(e),
        }
    }
    println!(
        "{} of {n} sessions: the mirror is not the document; {resets} resets",
        bad.len()
    );
    for e in bad.iter().take(4) {
        println!("{}", e.chars().take(600).collect::<String>());
    }
    assert!(bad.is_empty());
}

// ----- one id, two operations, in one input ---------------------------------------------

/// README guarantee 1: "Of two operations of one id the second is refused where the first is
/// integrated (`Error::Conflict`)", FORMAT.md: "a reader that has integrated one refuses an
/// input with the other, whole". Here both come in one input (one update, or one batch of two):
/// the reader must refuse it, or take the same one of the two whichever is first, never both.
#[test]
fn two_operations_of_one_id_in_one_input() {
    let base = |d: &mut Doc| {
        d.transact()
            .insert(0, "ab", InsertMarks::Exact(&[]))
            .unwrap();
    };
    let mut honest = new_doc(1);
    base(&mut honest);
    let start = honest.export_since(&VersionVector::new());
    // Two texts of peer 9, counter 0: "X" after "a", "Y" after "b".
    let mut one = Raw::default();
    one.text(
        (9, 0),
        10,
        Some((1, 0)),
        Some((1, 1)),
        Some((1, 1)),
        &[],
        "X",
    );
    let mut two = Raw::default();
    two.text((9, 0), 10, Some((1, 1)), None, None, &[], "Y");
    let mut both = Raw::default();
    both.text(
        (9, 0),
        10,
        Some((1, 0)),
        Some((1, 1)),
        Some((1, 1)),
        &[],
        "X",
    );
    both.text((9, 0), 10, Some((1, 1)), None, None, &[], "Y");
    let mut both_rev = Raw::default();
    both_rev.text((9, 0), 10, Some((1, 1)), None, None, &[], "Y");
    both_rev.text(
        (9, 0),
        10,
        Some((1, 0)),
        Some((1, 1)),
        Some((1, 1)),
        &[],
        "X",
    );
    let mut out = Vec::new();
    let mut texts = Vec::new();
    for (name, inputs) in [
        ("one update, X then Y", vec![both.bytes()]),
        ("one update, Y then X", vec![both_rev.bytes()]),
    ] {
        let mut d = new_doc(50);
        d.import(&start).unwrap();
        let r = d.import(&inputs[0]);
        let inv = d.check_invariants();
        out.push(format!(
            "{name}: {r:?}, text {:?}, invariants {inv:?}",
            d.text()
        ));
        texts.push((r.is_ok(), d.text(), inv.is_ok()));
    }
    for (name, a, b) in [
        ("a batch, X then Y", one.bytes(), two.bytes()),
        ("a batch, Y then X", two.bytes(), one.bytes()),
    ] {
        let mut d = new_doc(50);
        d.import(&start).unwrap();
        let r = d.import_batch(&[&a, &b]);
        let inv = d.check_invariants();
        out.push(format!(
            "{name}: {r:?}, text {:?}, invariants {inv:?}",
            d.text()
        ));
        texts.push((r.is_ok(), d.text(), inv.is_ok()));
    }
    // One after the other: the second is refused.
    let mut d = new_doc(50);
    d.import(&start).unwrap();
    d.import(&one.bytes()).unwrap();
    let second = d.import(&two.bytes());
    out.push(format!(
        "two inputs: the second {second:?}, text {:?}",
        d.text()
    ));
    // What a replica that took "X then Y" hands on, and what one that holds Y makes of it.
    // (Such an input is refused whole, so the replica has neither and hands on neither.)
    let mut x_first = new_doc(51);
    x_first.import(&start).unwrap();
    let took = x_first.import(&both.bytes());
    out.push(format!("the input with both, alone: {took:?}"));
    let handed = x_first.export_since(&VersionVector::new());
    let mut holds_y = new_doc(52);
    holds_y.import(&start).unwrap();
    holds_y.import(&two.bytes()).unwrap();
    let r = holds_y.import(&handed);
    out.push(format!(
        "the export of the replica that took X then Y ({} operations of peer 9 in its version: {}), imported where Y is: {r:?}",
        handed.len(),
        x_first.version().get(peer(9))
    ));
    println!("{out:#?}");
    assert!(matches!(second, Err(Error::Conflict { .. })), "{out:#?}");
    // FORMAT.md, "One operation an id": an input that holds both is refused whole, and
    // nothing of it is taken.
    assert!(matches!(took, Err(Error::Conflict { .. })), "{out:#?}");
    assert_eq!(x_first.text(), "ab", "{out:#?}");
    // Whatever was taken holds its invariants, holds one of the two, and is the same
    // whichever came first in the input.
    for (ok, text, inv) in &texts {
        assert!(*inv, "{out:#?}");
        if *ok {
            assert!(text == "aXb" || text == "abY", "{out:#?}");
        }
    }
    let taken: Vec<&String> = texts.iter().filter(|t| t.0).map(|t| &t.1).collect();
    assert!(
        taken.windows(2).all(|w| w[0] == w[1]),
        "two replicas took one input each, of the same two operations in another order, and hold two documents without a word: {out:#?}"
    );
}

// ----- the book-size paths ---------------------------------------------------------

/// A document of many pieces in many leaves (typing at `places` places, a paste past the
/// cap of a piece), three replicas from its snapshot, each with `offline` random edits of
/// every kind (long pastes and marks over long ranges among them), delivered to each other
/// in parts and in random order; then the invariants, the marks against their definition,
/// one document, and a snapshot that loads as the same document. Small sessions never
/// split leaves or cap pieces often; this does both thousands of times.
fn book_session(seed: u64, places: usize, offline: usize) -> Result<(usize, usize), String> {
    let mut rng = Rng(seed.wrapping_mul(0xD134_2543_DE82_EF95).wrapping_add(1));
    let mut a = Doc::new(peer(1), DocId::new(5), opts(rules_of(0)));
    for k in 0..places {
        let len = a.len();
        let at = if rng.chance(0.7) {
            len
        } else {
            rng.below(len + 1)
        };
        let s: String = (0..1 + rng.below(30))
            .map(|i| ['a', 'b', 'q', 'é', '😀', '\n'][(k + i) % 6])
            .collect();
        a.transact().insert(at, &s, InsertMarks::Inherit).unwrap();
        if rng.chance(0.05) && a.len() > 10 {
            let x = rng.below(a.len() - 5);
            a.transact()
                .mark(x..x + 1 + rng.below(4), "bold", Value::Bool(true))
                .unwrap();
        }
    }
    // A paste past a piece's cap.
    let big: String = (0..9_000).map(|i| ['m', 'n', 'ü'][i % 3]).collect();
    let mid = a.len() / 2;
    a.transact()
        .insert(mid, &big, InsertMarks::Exact(&[]))
        .unwrap();
    a.close_group();
    let snap = a.snapshot();
    let mut docs: Vec<Doc> = vec![a];
    for i in 1..3 {
        docs.push(Doc::from_snapshot(peer(1 + i as u64), opts(rules_of(i)), &snap).unwrap());
    }
    let mut updates: Vec<Vec<Vec<u8>>> = vec![Vec::new(); 3];
    for (i, d) in docs.iter_mut().enumerate() {
        for _ in 0..offline {
            let v = d.version();
            match rng.below(40) {
                0 => {
                    // A long paste.
                    let s: String = (0..5_000 + rng.below(4_000))
                        .map(|j| ['x', 'y'][j % 2])
                        .collect();
                    let at = rng.below(d.len() + 1);
                    d.transact().insert(at, &s, InsertMarks::Inherit).unwrap();
                }
                1 => {
                    // A mark over a long range.
                    let x = rng.below(d.len());
                    let y = (x + rng.below(20_000)).min(d.len());
                    let k = KEYS[rng.below(KEYS.len())];
                    d.transact()
                        .mark(x..y, k, Value::Int(rng.below(3) as i64))
                        .unwrap();
                }
                2 => {
                    let x = rng.below(d.len());
                    let y = (x + rng.below(3_000)).min(d.len());
                    d.transact().delete(x..y).unwrap();
                }
                _ => edit(d, &mut rng),
            }
            let u = d.export_since(&v);
            if !u.is_empty() {
                updates[i].push(u);
            }
        }
    }
    // Each takes the others' updates in parts, in random order, some twice.
    for (to, d) in docs.iter_mut().enumerate().take(3) {
        let mut all: Vec<Vec<u8>> = Vec::new();
        for (from, us) in updates.iter().enumerate() {
            if from != to {
                all.extend(us.iter().cloned());
            }
        }
        for k in shuffled(all.len(), &mut rng) {
            d.import(&all[k]).map_err(|e| format!("seed {seed}: {e}"))?;
            if rng.chance(0.02) {
                let k2 = rng.below(all.len());
                d.import(&all[k2])
                    .map_err(|e| format!("seed {seed}: {e}"))?;
            }
        }
    }
    let first = units(&docs[0]);
    for (i, d) in docs.iter().enumerate() {
        d.check_invariants()
            .map_err(|e| format!("seed {seed}, {i}: {e}"))?;
        if d.pending().ops > 0 {
            return Err(format!("seed {seed}, {i}: {:?} wait", d.pending()));
        }
        if d.digest() != docs[0].digest() || units(d) != first {
            let u = units(d);
            let at = u.iter().zip(&first).position(|(x, y)| x != y);
            return Err(format!(
                "seed {seed}: replica {i} is another document ({} units against {}, first difference at {at:?})",
                u.len(),
                first.len()
            ));
        }
    }
    docs[1]
        .check_marks_naively()
        .map_err(|e| format!("seed {seed}: {e}"))?;
    let again = Doc::from_snapshot(peer(9), opts(rules_of(0)), &docs[2].snapshot())
        .map_err(|e| format!("seed {seed}: reload {e}"))?;
    if again.digest() != docs[0].digest() {
        return Err(format!(
            "seed {seed}: a reloaded snapshot is another document"
        ));
    }
    Ok((docs[0].len(), docs[0].stats().pieces))
}

/// `CRDT_BOOK` sessions (2 by default, at a size that runs in debug), `CRDT_PLACES` places,
/// `CRDT_OFFLINE` offline edits a replica.
#[test]
fn book_size_paths_converge() {
    let env = |k: &str, d: usize| {
        std::env::var(k)
            .ok()
            .and_then(|s| s.parse().ok())
            .unwrap_or(d)
    };
    let (n, places, offline) = (
        env("CRDT_BOOK", 2),
        env("CRDT_PLACES", 600),
        env("CRDT_OFFLINE", 120),
    );
    let from = env("CRDT_SEED", 1) as u64;
    let mut bad = Vec::new();
    for seed in from..from + n as u64 {
        match book_session(seed, places, offline) {
            Ok((len, pieces)) => {
                if seed == from {
                    println!("seed {seed}: {len} units in {pieces} pieces");
                }
            }
            Err(e) => bad.push(e),
        }
    }
    println!("{} of {n} book-size sessions fail", bad.len());
    assert!(bad.is_empty(), "{bad:#?}");
}

// ----- everything undone, everything redone, at the engine ---------------------------------

/// The whole document as a reader sees it: units with marks, embeds with fields, the map.
fn state(d: &Doc) -> (Vec<String>, Vec<(String, String)>) {
    let m = d
        .map_entries("m")
        .into_iter()
        .map(|(k, v)| (k.to_string(), format!("{v:?}")))
        .collect();
    (units(d), m)
}

fn meet_all(docs: &mut [Doc]) {
    for _ in 0..2 {
        for a in 0..docs.len() {
            for b in 0..docs.len() {
                if a != b {
                    let u = docs[a].export_since(&docs[b].version());
                    docs[b].import(&u).unwrap();
                }
            }
        }
    }
}

/// One edit of every kind but undo and redo, as one group.
fn edit_of_every_kind(d: &mut Doc, rng: &mut Rng) {
    let len = d.len();
    match rng.below(14) {
        0..=3 => {
            let pos = rng.below(len + 1);
            let s = ["a", "qq", "é😀", "\nb"][rng.below(4)];
            let k = KEYS[rng.below(KEYS.len())];
            let marks = [(k, Value::Int(1 + rng.below(2) as i64))];
            let im = if rng.chance(0.5) {
                InsertMarks::Inherit
            } else {
                InsertMarks::Exact(&marks)
            };
            d.transact().insert(pos, s, im).unwrap();
        }
        4 | 5 if len > 0 => {
            let a = rng.below(len);
            let b = (a + 1 + rng.below(5)).min(len);
            d.transact().delete(a..b).unwrap();
        }
        6..=8 if len > 0 => {
            let a = rng.below(len);
            let b = (a + 1 + rng.below(6)).min(len);
            let k = KEYS[rng.below(KEYS.len())];
            let v = if rng.chance(0.25) {
                Value::Null
            } else {
                Value::Int(rng.below(3) as i64)
            };
            d.transact().mark(a..b, k, v).unwrap();
        }
        9 => {
            let pos = rng.below(len + 1);
            d.transact()
                .insert_embed(
                    pos,
                    &[("k", Value::Int(0)), ("j", Value::Int(0))],
                    InsertMarks::Inherit,
                )
                .unwrap();
        }
        10 if d.embed_count() > 0 => {
            let (id, _) = d.nth_embed(rng.below(d.embed_count())).unwrap();
            if rng.chance(0.5) {
                d.transact()
                    .set_field(id, "k", Value::Int(1 + rng.below(9) as i64))
                    .unwrap();
            } else {
                d.transact()
                    .set_fields(
                        id,
                        &[
                            ("k", Value::Int(1 + rng.below(9) as i64)),
                            ("j", Value::Int(1 + rng.below(9) as i64)),
                        ],
                    )
                    .unwrap();
            }
        }
        11 => {
            d.transact()
                .map_set(
                    "m",
                    ["a", "b"][rng.below(2)],
                    Value::Int(1 + rng.below(9) as i64),
                )
                .unwrap();
        }
        12 => {
            d.transact()
                .map_set_all(
                    "m",
                    &[
                        ("a", Value::Int(1 + rng.below(9) as i64)),
                        ("b", Value::Int(1 + rng.below(9) as i64)),
                    ],
                )
                .unwrap();
        }
        _ => {
            let pos = rng.below(len + 1);
            d.transact()
                .insert(pos, "z", InsertMarks::Exact(&[]))
                .unwrap();
        }
    }
    d.close_group();
}

/// README guarantee 4: "When everybody has undone everything, each having seen the others'
/// undos, the document is what it was; and a redo does its step again: redone in the reverse
/// order, the document is at every step what it was before that step's undo, and redone in any
/// order it is what it was at the end." The edits are made with partial knowledge (each
/// replica sees a random part of the others' before it edits), every rule of marks, embeds
/// with fields written one and two at a time, a map. Returns whether it was judged (a
/// session in which some group had no effect is not: it joins the step before it).
fn undo_all_session(seed: u64, steps: usize, reverse: bool) -> Result<bool, String> {
    let mut rng = Rng(seed.wrapping_mul(0x5851_F42D_4C95_7F2D).wrapping_add(9));
    let n = 2 + rng.below(2);
    let mut first = Doc::new(peer(1), DocId::new(5), opts(rules_of(0)));
    first
        .transact()
        .insert(0, "abcdefgh", InsertMarks::Exact(&[]))
        .unwrap();
    first
        .transact()
        .insert_embed(
            4,
            &[("k", Value::Int(0)), ("j", Value::Int(0))],
            InsertMarks::Exact(&[]),
        )
        .unwrap();
    first.transact().mark(1..6, "bold", Value::Int(1)).unwrap();
    first.transact().map_set("m", "a", Value::Int(0)).unwrap();
    first.clear_undo();
    let snap = first.snapshot();
    let mut docs = vec![first];
    for i in 1..n {
        docs.push(Doc::from_snapshot(peer(1 + i as u64), opts(rules_of(i)), &snap).unwrap());
    }
    let start = state(&docs[0]);
    let mut steps_of = vec![0usize; n];
    for _ in 0..steps {
        let i = rng.below(n);
        // What of the others' this replica has seen.
        for j in 0..n {
            if j != i && rng.chance(0.4) {
                let u = docs[j].export_since(&docs[i].version());
                docs[i].import(&u).unwrap();
            }
        }
        let before = state(&docs[i]);
        edit_of_every_kind(&mut docs[i], &mut rng);
        if state(&docs[i]) == before {
            // No effect: not a step of its own.
            return Ok(false);
        }
        steps_of[i] += 1;
    }
    meet_all(&mut docs);
    let total: usize = steps_of.iter().sum();
    // Who undid, and the state before that undo.
    type State = (Vec<String>, Vec<(String, String)>);
    let mut before_undo: Vec<(usize, State)> = Vec::new();
    for k in 0..total {
        let mut can: Vec<usize> = (0..n).filter(|&i| steps_of[i] > 0).collect();
        let i = can.remove(rng.below(can.len()));
        let was = state(&docs[0]);
        if !docs[i].undo().map_err(|e| e.to_string())? {
            return Err(format!(
                "seed {seed}: undo {k} of replica {i} found nothing to undo"
            ));
        }
        steps_of[i] -= 1;
        before_undo.push((i, was));
        meet_all(&mut docs);
    }
    let end = state(&docs[0]);
    if end != start {
        return Err(format!(
            "seed {seed}: everything undone is not the start\n start {start:?}\n now   {end:?}"
        ));
    }
    if reverse {
        for (k, (i, was)) in before_undo.into_iter().rev().enumerate() {
            if !docs[i].redo().map_err(|e| e.to_string())? {
                return Err(format!(
                    "seed {seed}: redo {k} of replica {i} found nothing"
                ));
            }
            meet_all(&mut docs);
            let now = state(&docs[0]);
            if now != was {
                return Err(format!(
                    "seed {seed}: redo {k} (replica {i}) in the reverse order is not what was before its undo\n was {was:?}\n now {now:?}"
                ));
            }
        }
    }
    Ok(true)
}

/// `CRDT_SESSIONS` (300 by default), `CRDT_SEED`, `CRDT_STEPS` (8).
#[test]
fn everything_undone_then_redone_in_reverse_at_the_engine() {
    let env = |k: &str, d: u64| {
        std::env::var(k)
            .ok()
            .and_then(|s| s.parse().ok())
            .unwrap_or(d)
    };
    let (n, from, steps) = (
        env("CRDT_SESSIONS", 300),
        env("CRDT_SEED", 1),
        env("CRDT_STEPS", 8),
    );
    let mut bad = Vec::new();
    let mut judged = 0;
    for seed in from..from + n {
        match undo_all_session(seed, steps as usize, true) {
            Ok(true) => judged += 1,
            Ok(false) => {}
            Err(e) => bad.push(e),
        }
    }
    println!("{} of {judged} judged sessions fail (of {n})", bad.len());
    for e in bad.iter().take(3) {
        println!("{}", e.chars().take(1500).collect::<String>());
    }
    assert!(bad.is_empty());
}

// ----- a mark set's id, kept by a consumer for the life of the document ---------------------

/// `Marks::set`: "Equal ids, equal marks, for the life of the document (an id is never given to
/// other marks), so a consumer may cache what it made of a mark set by this id." A consumer
/// may keep such a cache for a replica's life. Each replica here keeps one for the whole session
/// (undo, redo, aborted transactions, imports, sweeps) and checks every chunk against it after
/// every step.
#[test]
fn a_mark_set_id_is_never_given_to_other_marks() {
    let n: u64 = std::env::var("CRDT_SESSIONS")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(200);
    let mut bad = Vec::new();
    let mut ids_seen = 0usize;
    for seed in 1..=n {
        let mut rng = Rng(seed.wrapping_mul(0x1234_5678_9ABC_DEF1).wrapping_add(3));
        let k = 2 + rng.below(2);
        let mut docs: Vec<Doc> = Vec::new();
        let mut first = Doc::new(peer(1), DocId::new(5), opts(rules_of(0)));
        first
            .transact()
            .insert(0, "abcdefghij", InsertMarks::Exact(&[]))
            .unwrap();
        let snap = first.snapshot();
        docs.push(first);
        for i in 1..k {
            docs.push(Doc::from_snapshot(peer(1 + i as u64), opts(rules_of(i)), &snap).unwrap());
        }
        let mut caches: Vec<std::collections::HashMap<iw_crdt::MarkSetId, Vec<String>>> =
            vec![Default::default(); k];
        'steps: for step in 0..120 {
            let i = rng.below(k);
            match rng.below(10) {
                0 => {
                    let j = rng.below(k);
                    if j != i {
                        let u = docs[j].export_since(&docs[i].version());
                        docs[i].import(&u).unwrap();
                    }
                }
                1 => {
                    // An aborted transaction of marks.
                    let len = docs[i].len();
                    if len > 0 {
                        let a = rng.below(len);
                        let mut t = docs[i].transact();
                        let _ = t.mark(a..len, "bold", Value::Int(7));
                        t.abort();
                    }
                }
                _ => edit(&mut docs[i], &mut rng),
            }
            for (r, d) in docs.iter().enumerate() {
                for c in d.chunks() {
                    let marks = match &c {
                        Chunk::Text { marks, .. } | Chunk::Embed { marks, .. } => marks,
                    };
                    let mut now: Vec<String> =
                        marks.iter().map(|(k, v)| format!("{k}={v:?}")).collect();
                    now.sort();
                    match caches[r].get(&marks.set()) {
                        Some(was) if *was != now => {
                            bad.push(format!(
                                "seed {seed} step {step}, replica {r}: id {:?} was {was:?}, is {now:?}",
                                marks.set()
                            ));
                            break 'steps;
                        }
                        Some(_) => {}
                        None => {
                            caches[r].insert(marks.set(), now);
                        }
                    }
                }
            }
        }
        ids_seen += caches.iter().map(|c| c.len()).sum::<usize>();
    }
    println!(
        "{} of {n} sessions gave an id to other marks; {ids_seen} ids kept",
        bad.len()
    );
    assert!(bad.is_empty(), "{:#?}", &bad[..bad.len().min(3)]);
}

// ----- what a cursor costs ------------------------------------------------------------

/// `Doc::resolve`: "O(log n), and with a deleted anchor before the cursor what was typed in its
/// place". A text whose every character was replaced one by one (select a character, type
/// another: what overtyping, or a replace of every match of one letter, leaves), and a cursor
/// that held on, from behind, to the last of the characters replaced. How long one resolve
/// takes, against the length.
#[test]
#[ignore = "a measurement"]
fn a_cursor_behind_a_replaced_text() {
    for n in [1_000usize, 4_000, 16_000] {
        let mut a = new_doc(1);
        let s: String = (0..n).map(|i| ['a', 'b'][i % 2]).collect();
        // Typed backwards, so that each character is a piece of its own.
        for ch in s.chars().rev() {
            a.transact()
                .insert(0, &ch.to_string(), InsertMarks::Exact(&[]))
                .unwrap();
        }
        let c = a.cursor(n, Assoc::Before).unwrap();
        for i in 0..n {
            let mut t = a.transact();
            t.delete(i..i + 1).unwrap();
            t.insert(i, "x", InsertMarks::Exact(&[])).unwrap();
        }
        let t = std::time::Instant::now();
        let at = a.resolve(&c);
        let took = t.elapsed().as_secs_f64();
        let t2 = std::time::Instant::now();
        let p = a.cursor(n / 2, Assoc::Before).unwrap();
        let _ = a.resolve(&p);
        println!(
            "{n} characters replaced one by one ({} pieces): a cursor behind the last resolves to {at:?} in {:.3} ms (one on a live character: {:.4} ms)",
            a.stats().pieces,
            took * 1e3,
            t2.elapsed().as_secs_f64() * 1e3
        );
    }
}

// ----- the format's own rules ------------------------------------------------------

/// FORMAT.md: "varint ... in its shortest form (a needless `0x80 0x00` is refused)", "`peers` is
/// ... each id once", "`flags` ... must be 0", "Any other bytes after the operations are
/// refused". Each rule broken once in an otherwise valid update: refused, and nothing changed.
#[test]
fn the_format_refuses_what_it_says_it_refuses() {
    let mut raw = Raw::default();
    raw.text((7, 0), 1, None, None, None, &[], "ab");
    let good = raw.bytes();
    let mut d = new_doc(1);
    assert!(d.import(&good).is_ok(), "the update itself is valid");
    // Where the peer table is: magic 4, version 1, doc id 8, flags 1, strings 1 (none).
    assert_eq!(&good[..4], b"RTCU");
    let flags_at = 4 + 1 + 8;
    let peers_at = flags_at + 1 + 1;
    assert_eq!(good[peers_at], 1, "one peer");
    let mut cases: Vec<(&str, Vec<u8>)> = Vec::new();
    // A second, identical peer in the table.
    let mut dup = good.clone();
    dup[peers_at] = 2;
    dup.insert(peers_at + 2, 7);
    cases.push(("a peer twice in the table", dup));
    // The flags as a needless two-byte varint.
    let mut long = good.clone();
    long[flags_at] = 0x80;
    long.insert(flags_at + 1, 0x00);
    cases.push(("a varint not in its shortest form", long));
    let mut flags = good.clone();
    flags[flags_at] = 1;
    cases.push(("flags not 0", flags));
    let mut tail = good.clone();
    tail.push(0);
    cases.push(("a byte after the operations", tail));
    let mut out = Vec::new();
    for (name, bytes) in cases {
        let mut d = new_doc(1);
        let r = d.import(&bytes);
        out.push(format!("{name}: {r:?}, text {:?}", d.text()));
        if r.is_ok() || !d.text().is_empty() {
            out.push(format!("  ^ TAKEN: {name}"));
        }
    }
    println!("{out:#?}");
    assert!(!out.iter().any(|l| l.contains("TAKEN")), "{out:#?}");
}

// ----- what an insertion inherits ---------------------------------------------------------

/// `InsertMarks::Inherit`: "a key that grows at its end: the value before; at its start: the
/// value after; at neither: the value both sides share; at both: the value before, else
/// after." Each rule at the start of a range, at its end, inside it, and beside a range of
/// another value of the same key.
#[test]
fn inherit_does_what_its_doc_says() {
    let rules = MarkRules::new(Expand::After)
        .with_key("none", Expand::None)
        .with_key("before", Expand::Before)
        .with_key("both", Expand::Both);
    let mut bad = Vec::new();
    for (key, rule) in [
        ("after", Expand::After),
        ("none", Expand::None),
        ("before", Expand::Before),
        ("both", Expand::Both),
    ] {
        // "ab[cd]ef" marked 1, then "[gh]" marked 2 right after: "ab[cd]ef[gh]".
        for (at, label) in [
            (2usize, "at its start"),
            (4, "at its end"),
            (3, "inside"),
            (6, "between ef and gh"),
            (8, "at the end of gh"),
        ] {
            let mut d = Doc::new(peer(1), DocId::new(5), opts(rules.clone()));
            d.transact()
                .insert(0, "abcdefgh", InsertMarks::Exact(&[]))
                .unwrap();
            d.transact().mark(2..4, key, Value::Int(1)).unwrap();
            d.transact().mark(6..8, key, Value::Int(2)).unwrap();
            let before = (at > 0)
                .then(|| d.marks_at(at - 1).unwrap().get(key).cloned())
                .flatten();
            let after = (at < d.len())
                .then(|| d.marks_at(at).unwrap().get(key).cloned())
                .flatten();
            let want = match rule {
                Expand::After => before.clone(),
                Expand::Before => after.clone(),
                Expand::None => (before == after).then(|| before.clone()).flatten(),
                Expand::Both => before.clone().or(after.clone()),
            };
            d.transact().insert(at, "Z", InsertMarks::Inherit).unwrap();
            let got = d.marks_at(at).unwrap().get(key).cloned();
            if got != want {
                bad.push(format!(
                    "{key} ({rule:?}) {label}: inherits {got:?}, the doc says {want:?}"
                ));
            }
        }
    }
    assert!(bad.is_empty(), "{bad:#?}");
}

/// The crate's own `marks::two_colours_the_later_stamp_on_every_replica` asserts
/// `m[0].1 == m[0].1` (a value compared with itself, `tests/suite/marks.rs` line 178), so that
/// "every character shows one colour" is not checked, and then looks at the first character
/// only. Here it is checked: every character, both replicas, both peer orders, and with the
/// two ranges overlapping in part.
#[test]
fn two_colours_every_character_one_and_the_same() {
    for (p, q) in [(1u64, 2u64), (2, 1)] {
        for (ra, rb) in [(0..3, 0..3), (0..2, 1..3)] {
            let mut a = Doc::new(peer(p), DocId::new(5), opts(MarkRules::new(Expand::After)));
            a.transact()
                .insert(0, "abc", InsertMarks::Exact(&[]))
                .unwrap();
            let mut b = same_doc(q, &a);
            a.transact()
                .mark(ra.clone(), "color", Value::from("red"))
                .unwrap();
            b.transact()
                .mark(rb.clone(), "color", Value::from("blue"))
                .unwrap();
            meet(&mut a, &mut b);
            assert_eq!(units(&a), units(&b));
            let want = if p > q { "red" } else { "blue" };
            for i in 0..3 {
                let in_a = ra.contains(&i);
                let in_b = rb.contains(&i);
                let got = a.marks_at(i).unwrap().get("color").cloned();
                let expect = match (in_a, in_b) {
                    (true, true) => Some(Value::from(want)),
                    (true, false) => Some(Value::from("red")),
                    (false, true) => Some(Value::from("blue")),
                    (false, false) => None,
                };
                assert_eq!(
                    got, expect,
                    "peers {p},{q}, ranges {ra:?} {rb:?}, character {i}"
                );
            }
        }
    }
}

/// An operation counts once per element however its ranges repeat. A deletion that
/// names one element three times, turned off by its writer's undo: the element shows again,
/// as it does for a deletion that names it once; and a second writer's deletion of it still
/// hides it.
#[test]
fn a_deletion_that_names_an_element_three_times_is_one_deletion() {
    let mut base = new_doc(1);
    base.transact()
        .insert(0, "abc", InsertMarks::Exact(&[]))
        .unwrap();
    let start = base.export_since(&VersionVector::new());
    let mut out = Vec::new();
    for times in [1u64, 3, 70_000] {
        // Peer 9: a deletion of "b" naming it `times` times, then an undo of it.
        let mut raw = Raw::default();
        raw.head(3, (9, 0), 10);
        Raw::vi(times, &mut raw.body);
        for _ in 0..times {
            let p = raw.peer(1);
            Raw::vi(p, &mut raw.body);
            Raw::vi(1, &mut raw.body);
            Raw::vi(1, &mut raw.body);
        }
        let del = raw.bytes();
        let mut raw = Raw::default();
        raw.head(7, (9, 1), 11);
        Raw::vi(1, &mut raw.body);
        Raw::vi(0, &mut raw.body);
        Raw::vi(1, &mut raw.body);
        Raw::vi(1, &mut raw.body);
        let undo = raw.bytes();
        // Peer 8 deletes "b" too.
        let mut raw = Raw::default();
        raw.head(3, (8, 0), 12);
        Raw::vi(1, &mut raw.body);
        let p = raw.peer(1);
        Raw::vi(p, &mut raw.body);
        Raw::vi(1, &mut raw.body);
        Raw::vi(1, &mut raw.body);
        let other = raw.bytes();
        let mut d = new_doc(50);
        d.import(&start).unwrap();
        let r1 = d.import(&del).map(|_| d.text());
        let r2 = d.import(&undo).map(|_| d.text());
        let r3 = d.import(&other).map(|_| d.text());
        let inv = d.check_invariants();
        out.push(format!(
            "named {times} times: deleted {r1:?}, undone {r2:?}, deleted by another {r3:?}, {inv:?}"
        ));
        if let (Ok(a), Ok(b), Ok(c)) = (&r1, &r2, &r3)
            && (a != "ac" || b != "abc" || c != "ac" || inv.is_err())
        {
            out.push("  ^ WRONG".into());
        }
    }
    println!("{out:#?}");
    assert!(!out.iter().any(|l| l.contains("WRONG")), "{out:#?}");
}
