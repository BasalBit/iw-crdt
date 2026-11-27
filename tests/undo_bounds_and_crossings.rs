//! Undo at its edges, through the public API only: the bounded undo history (at exactly the
//! bound, the bound reached while remote changes interleave, a redo across it, no step kept),
//! `undo_keeping` (kept, redone, undone again), crossing undos of three replicas (every subset
//! of undoers, every delivery order, a snapshot taken in the middle), an undo after another's
//! redo, backs of withdrawn choices, what the history weighs after many undos and redos, and
//! the rule of one operation an id.
//!
//! ```text
//! cargo test --test undo_bounds_and_crossings -- --nocapture
//! ```

use iw_crdt::{Doc, DocId, DocOptions, Error, Expand, InsertMarks, MarkRules, PeerId, Unit, Value};

fn opts(steps: usize, bytes: usize) -> DocOptions {
    DocOptions {
        unit: Unit::Char,
        marks: MarkRules::new(Expand::After),
        undo: iw_crdt::UndoLimits { steps, bytes },
        ..DocOptions::default()
    }
}

fn doc_with(peer: u64, o: DocOptions) -> Doc {
    Doc::new(PeerId::new(peer).unwrap(), DocId::new(5), o)
}

fn new_doc(peer: u64) -> Doc {
    doc_with(peer, opts(1000, 32 << 20))
}

fn replica(from: &Doc, peer: u64) -> Doc {
    Doc::from_snapshot(
        PeerId::new(peer).unwrap(),
        from.options().clone(),
        &from.snapshot(),
    )
    .unwrap()
}

/// `to` takes what `from` has.
fn send(from: &Doc, to: &mut Doc) {
    let u = from.export_since(&to.version());
    to.import(&u).unwrap();
}

fn sync_all(ds: &mut [Doc]) {
    for _ in 0..2 {
        for i in 0..ds.len() {
            for j in 0..ds.len() {
                if i != j {
                    let u = ds[i].export_since(&ds[j].version());
                    ds[j].import(&u).unwrap();
                }
            }
        }
    }
    for d in ds.iter() {
        d.check_invariants().unwrap();
    }
}

fn append(d: &mut Doc, s: &str) {
    let at = d.len();
    d.transact().insert(at, s, InsertMarks::Exact(&[])).unwrap();
}

fn put(d: &mut Doc, key: &str, v: i64) {
    d.transact().map_set("m", key, Value::Int(v)).unwrap();
}

fn get(d: &Doc, key: &str) -> Option<i64> {
    match d.map_get("m", key) {
        Some(Value::Int(v)) => Some(v),
        None => None,
        other => panic!("{other:?}"),
    }
}

const PERMS: [[u64; 3]; 6] = [
    [1, 2, 3],
    [1, 3, 2],
    [2, 1, 3],
    [2, 3, 1],
    [3, 1, 2],
    [3, 2, 1],
];

// ----- the bounded history ------------------------------------------------------------------

/// Exactly at the bound: `steps` steps can all be undone, and the next undo does nothing;
/// one step more, and the oldest stays.
#[test]
fn exactly_at_the_bound() {
    for n in [5usize, 6] {
        let mut d = doc_with(1, opts(5, usize::MAX));
        for i in 0..n {
            append(&mut d, &char::from(b'a' + i as u8).to_string());
            d.close_group();
        }
        let mut undone = 0;
        while d.undo().unwrap() {
            undone += 1;
            assert!(undone <= 5, "more undos than the bound keeps");
        }
        assert_eq!(undone, 5, "{n} steps");
        let want = if n == 5 { "" } else { "a" };
        assert_eq!(d.text(), want, "{n} steps");
        assert!(!d.can_undo());
        for _ in 0..5 {
            assert!(d.redo().unwrap());
        }
        assert!(!d.redo().unwrap());
        assert_eq!(d.text(), &"abcdef"[..n]);
        d.check_invariants().unwrap();
    }
}

/// The bound reached while another replica's typing interleaves with every step: an undo of
/// everything that can be undone takes out the last `bound` steps of A, never a character of
/// B's, and the replicas converge; the redos bring them back.
#[test]
fn the_bound_reached_while_remote_changes_interleave() {
    for (p, q) in [(1u64, 2u64), (2, 1)] {
        let bound = 10;
        let mut a = doc_with(p, opts(bound, usize::MAX));
        append(&mut a, "|");
        a.clear_undo();
        let mut b = Doc::from_snapshot(PeerId::new(q).unwrap(), a.options().clone(), &a.snapshot())
            .unwrap();
        for i in 0..25u8 {
            // A types at its end of the text, B at the start: both seen by each other.
            append(&mut a, &char::from(b'a' + i).to_string());
            a.close_group();
            b.transact()
                .insert(
                    0,
                    &char::from(b'A' + i).to_string(),
                    InsertMarks::Exact(&[]),
                )
                .unwrap();
            b.close_group();
            if i % 3 != 2 {
                send(&b, &mut a);
                send(&a, &mut b);
            }
        }
        let mut ds = [a, b];
        sync_all(&mut ds);
        let [mut a, b] = ds;
        assert_eq!(a.stats().undo_steps, bound);
        let mut n = 0;
        while a.undo().unwrap() {
            n += 1;
        }
        assert_eq!(n, bound);
        let mut ds = [a, b];
        sync_all(&mut ds);
        let t = ds[0].text();
        assert_eq!(t, ds[1].text());
        let bs: String = t.chars().filter(|c| c.is_ascii_uppercase()).collect();
        let as_: String = t.chars().filter(|c| c.is_ascii_lowercase()).collect();
        assert_eq!(bs.len(), 25, "B's characters: {t:?}");
        assert_eq!(as_, "abcdefghijklmno", "A's first 15 stay: {t:?}");
        let [mut a, b] = ds;
        let mut r = 0;
        while a.redo().unwrap() {
            r += 1;
        }
        assert_eq!(r, bound);
        let mut ds = [a, b];
        sync_all(&mut ds);
        let as_: String = ds[0]
            .text()
            .chars()
            .filter(|c| c.is_ascii_lowercase())
            .collect();
        assert_eq!(as_, "abcdefghijklmnopqrstuvwxy");
    }
}

/// The bound with registers: A writes a map's entry twelve times (12 steps, 10 kept), B
/// writes it once, having seen A's sixth. Everything A can undo undone: B's value shows
/// (it followed A's sixth, and A's 1 and 2 stand under it); with B's undone too: A's 2.
#[test]
fn the_bound_with_registers_and_anothers_write() {
    for (p, q) in [(1u64, 2u64), (2, 1)] {
        let mut a = doc_with(p, opts(10, usize::MAX));
        let mut b = Doc::from_snapshot(PeerId::new(q).unwrap(), a.options().clone(), &a.snapshot())
            .unwrap();
        for v in 1..=12 {
            put(&mut a, "k", v);
            a.close_group();
            if v == 6 {
                send(&a, &mut b);
                put(&mut b, "k", 100);
                b.close_group();
            }
        }
        let mut ds = [a, b];
        sync_all(&mut ds);
        let [mut a, b] = ds;
        assert_eq!(get(&a, "k"), Some(12));
        while a.undo().unwrap() {}
        let mut ds = [a, b];
        sync_all(&mut ds);
        assert_eq!(
            get(&ds[0], "k"),
            Some(100),
            "peers {p} {q}: after A undid all it can"
        );
        let [a, mut b2] = ds;
        assert!(b2.undo().unwrap());
        let mut ds = [a, b2];
        sync_all(&mut ds);
        assert_eq!(get(&ds[0], "k"), Some(2), "peers {p} {q}: B's undone too");
    }
}

trait CloneDoc {
    fn clone_doc(&self) -> Doc;
}

impl CloneDoc for Doc {
    fn clone_doc(&self) -> Doc {
        Doc::from_snapshot(self.peer(), self.options().clone(), &self.snapshot()).unwrap()
    }
}

/// With no step kept (`steps` 0), `can_undo` says what `undo` does: nothing, also for an
/// open group with an effect.
#[test]
fn no_step_kept_can_undo_says_so() {
    let mut d = doc_with(1, opts(0, usize::MAX));
    append(&mut d, "abc");
    let says = d.can_undo();
    let did = d.undo().unwrap();
    assert_eq!(says, did, "can_undo {says}, undo {did}");
}

/// A step that has no net effect joined to the step before it, when that step is the oldest
/// kept and the bound then drops it: the joined changes go with it, in force, and no undo
/// reaches below the bound.
#[test]
fn a_joined_group_at_the_bound() {
    let mut d = doc_with(1, opts(2, usize::MAX));
    append(&mut d, "a");
    d.close_group();
    append(&mut d, "b");
    d.close_group();
    // Bold set and cleared again over "b": no net effect, joined to the step of "b".
    d.transact().mark(1..2, "bold", Value::Bool(true)).unwrap();
    d.transact().mark(1..2, "bold", Value::Null).unwrap();
    assert!(!d.close_group());
    append(&mut d, "c");
    d.close_group();
    append(&mut d, "d");
    d.close_group();
    assert!(d.undo().unwrap());
    assert!(d.undo().unwrap());
    assert!(!d.undo().unwrap());
    assert_eq!(d.text(), "ab");
    d.check_invariants().unwrap();
}

// ----- undo_keeping -----------------------------------------------------------------------

/// Kept, redone, undone again keeping it, then undone again keeping nothing, with another
/// replica's write of the kept entry in between: the other's write is never hidden, and the
/// replicas converge after every step.
#[test]
fn kept_redone_undone_again() {
    for (p, q) in [(1u64, 2u64), (2, 1)] {
        let mut a = new_doc(p);
        {
            let mut t = a.transact();
            t.map_set("box", "there", Value::Bool(true)).unwrap();
            t.map_set("box", "label", Value::Str("mine".into()))
                .unwrap();
        }
        a.close_group();
        let mut b = replica(&a, q);
        let keep = |_: &Doc, map: &str, key: &str| map == "box" && key == "there";
        assert!(a.undo_keeping(keep).unwrap());
        send(&a, &mut b);
        assert_eq!(b.map_get("box", "there"), Some(Value::Bool(true)));
        assert_eq!(b.map_get("box", "label"), None);
        assert!(a.redo().unwrap());
        send(&a, &mut b);
        assert_eq!(b.map_get("box", "label"), Some(Value::Str("mine".into())));
        // B writes a label of its own, having seen A's redo.
        b.transact()
            .map_set("box", "label", Value::Str("B's".into()))
            .unwrap();
        b.close_group();
        send(&b, &mut a);
        assert!(a.undo_keeping(keep).unwrap());
        let mut ds = [a, b];
        sync_all(&mut ds);
        assert_eq!(ds[0].map_get("box", "there"), Some(Value::Bool(true)));
        assert_eq!(
            ds[0].map_get("box", "label"),
            Some(Value::Str("B's".into())),
            "peers {p} {q}: A's undo hid B's later label"
        );
        let [mut a, b] = ds;
        assert!(a.redo().unwrap());
        assert!(a.undo().unwrap());
        let mut ds = [a, b];
        sync_all(&mut ds);
        assert_eq!(ds[0].map_get("box", "there"), None, "peers {p} {q}");
        assert_eq!(
            ds[0].map_get("box", "label"),
            Some(Value::Str("B's".into()))
        );
    }
}

// ----- crossing undos of three replicas --------------------------------------------------------

/// A sets 1, B (having seen it) 2, C (having seen both) 3; then every subset of the three
/// undoes at once (none having seen another's undo), the undos delivered in every order, and
/// sometimes one replica goes on from its own snapshot in the middle: the register shows the
/// latest choice nobody took back (C's, B's, A's), or nothing, in all 1,008 runs. Then the
/// undoers redo at once (`redo: true`): the latest choice that stands again. The hard runs are
/// those where A and C undid and A redoes: A's 1 must not show over B's 2 (C's undone) nor over
/// C's 3 (C's redone at the same time), in any order of peer ids (a redo leaves a later choice
/// of another that stands, `Doc::redo_shows`).
fn three_crossing_undos(redo: bool) -> Vec<String> {
    let mut wrong = Vec::new();
    for perm in PERMS {
        for subset in 1u8..8 {
            for order in 0..6usize {
                for reload in [None, Some(0usize), Some(1), Some(2)] {
                    let mut a = new_doc(perm[0]);
                    put(&mut a, "k", 1);
                    a.close_group();
                    let mut b = replica(&a, perm[1]);
                    put(&mut b, "k", 2);
                    b.close_group();
                    let mut c = replica(&b, perm[2]);
                    put(&mut c, "k", 3);
                    c.close_group();
                    let mut ds = [a, b, c];
                    sync_all(&mut ds);
                    // The undos, each with the update it sends.
                    let mut updates: Vec<Vec<u8>> = Vec::new();
                    for (i, d) in ds.iter_mut().enumerate() {
                        if subset & (1 << i) != 0 {
                            let v = d.version();
                            assert!(d.undo().unwrap());
                            updates.push(d.export_since(&v));
                        }
                    }
                    let n = updates.len();
                    let sequence: Vec<usize> = match order % 2 {
                        0 => (0..n).collect(),
                        _ => (0..n).rev().collect(),
                    };
                    for (k, &u) in sequence.iter().enumerate() {
                        for d in ds.iter_mut() {
                            d.import(&updates[u]).unwrap();
                        }
                        if k == 0
                            && let Some(r) = reload
                        {
                            let again = ds[r].clone_doc();
                            ds[r] = again;
                        }
                    }
                    sync_all(&mut ds);
                    let want = if subset & 4 == 0 {
                        Some(3)
                    } else if subset & 2 == 0 {
                        Some(2)
                    } else if subset & 1 == 0 {
                        Some(1)
                    } else {
                        None
                    };
                    let got = get(&ds[0], "k");
                    for d in &ds[1..] {
                        assert_eq!(get(d, "k"), got, "diverged");
                    }
                    if got != want {
                        wrong.push(format!(
                            "peers {perm:?}, undoers {subset:03b}, order {order}, reload {reload:?}: {got:?}, want {want:?}"
                        ));
                        continue;
                    }
                    if !redo {
                        continue;
                    }
                    // Every undoer redoes at once (a reloaded one has nothing to redo).
                    let mut updates: Vec<Vec<u8>> = Vec::new();
                    let mut redone = 0u8;
                    for (i, d) in ds.iter_mut().enumerate() {
                        if subset & (1 << i) != 0 && reload != Some(i) {
                            let v = d.version();
                            assert!(d.redo().unwrap());
                            updates.push(d.export_since(&v));
                            redone |= 1 << i;
                        }
                    }
                    for u in &updates {
                        for d in ds.iter_mut() {
                            d.import(u).unwrap();
                        }
                    }
                    sync_all(&mut ds);
                    let off = subset & !redone;
                    let want = if off & 4 == 0 {
                        Some(3)
                    } else if off & 2 == 0 {
                        Some(2)
                    } else if off & 1 == 0 {
                        Some(1)
                    } else {
                        None
                    };
                    let got = get(&ds[0], "k");
                    if got != want {
                        wrong.push(format!(
                            "peers {perm:?}, undoers {subset:03b}, order {order}, reload {reload:?}, redone {redone:03b}: {got:?}, want {want:?}"
                        ));
                    }
                }
            }
        }
    }
    wrong
}

#[test]
fn three_crossing_undos_every_subset_every_order() {
    let wrong = three_crossing_undos(false);
    assert!(wrong.is_empty(), "{} wrong: {wrong:#?}", wrong.len());
}

#[test]
fn three_crossing_undos_then_redos() {
    let wrong = three_crossing_undos(true);
    assert!(wrong.is_empty(), "{} wrong: {wrong:#?}", wrong.len());
}

/// No undo crosses another: A sets 1, B (having seen it) 2, C (having seen both) 3; A undoes
/// (nothing shows of it: C's 3 is shown), everybody sees it; C undoes (B's 2 shows),
/// everybody sees it; A redoes. A's step had no effect when it was undone, and B's 2, which
/// followed A's 1 and nobody took back, is later than it: the register shows 2, not A's 1
/// (`Doc::redo_shows`).
#[test]
fn a_redo_after_undos_in_turn_keeps_a_later_choice() {
    let mut wrong = Vec::new();
    for perm in PERMS {
        let mut a = new_doc(perm[0]);
        put(&mut a, "k", 1);
        a.close_group();
        let mut b = replica(&a, perm[1]);
        put(&mut b, "k", 2);
        b.close_group();
        let mut c = replica(&b, perm[2]);
        put(&mut c, "k", 3);
        c.close_group();
        let mut ds = [a, b, c];
        sync_all(&mut ds);
        assert!(ds[0].undo().unwrap());
        sync_all(&mut ds);
        assert_eq!(get(&ds[0], "k"), Some(3));
        assert!(ds[2].undo().unwrap());
        sync_all(&mut ds);
        assert_eq!(get(&ds[0], "k"), Some(2));
        assert!(ds[0].redo().unwrap());
        sync_all(&mut ds);
        let got = get(&ds[0], "k");
        if got != Some(2) {
            wrong.push(format!("peers {perm:?}: {got:?}, want Some(2)"));
        }
    }
    assert!(wrong.is_empty(), "{} of 6 wrong: {wrong:#?}", wrong.len());
}

// ----- an undo after another's redo, as a map's entry ---------------------------------------------

/// r2 sets the entry and undoes and redoes it; r0, which had r2's set and its undo but not the
/// redo, sets the same value over the nothing it saw, then takes r2's redo, then undoes its own
/// set. r2's redo stands (nobody took it back): the entry shows r2's value, not a back of
/// "before any write": a choice of another integrated before the group that stands again (a
/// redo of it came since) is what the register shows without the group (`Doc::put_back`).
/// Found by a random session of an editor on top of the engine, with a block's alignment.
#[test]
fn an_undo_after_anothers_redo_keeps_the_redone_value() {
    let mut wrong = Vec::new();
    for perm in PERMS {
        for same_value in [true, false] {
            let base = new_doc(9);
            let mut r0 = replica(&base, perm[0]);
            let mut r1 = replica(&base, perm[1]);
            let mut r2 = replica(&base, perm[2]);
            let v0 = r2.version();
            put(&mut r2, "k", 7);
            let u_set = r2.export_since(&v0);
            r1.import(&u_set).unwrap();
            let v1 = r2.version();
            assert!(r2.undo().unwrap());
            let u_undo = r2.export_since(&v1);
            let v2 = r2.version();
            assert!(r2.redo().unwrap());
            let u_redo = r2.export_since(&v2);
            // r0 has the undo before the set it undoes, then the set from r1.
            r0.import(&u_undo).unwrap();
            send(&r1, &mut r0);
            assert_eq!(get(&r0, "k"), None);
            put(&mut r0, "k", if same_value { 7 } else { 8 });
            r0.close_group();
            r0.import(&u_redo).unwrap();
            assert!(r0.undo().unwrap());
            let mut ds = [r0, r1, r2];
            sync_all(&mut ds);
            let got = get(&ds[0], "k");
            if got != Some(7) {
                wrong.push(format!(
                    "peers {perm:?}, r0 set {}: {got:?}",
                    if same_value { 7 } else { 8 }
                ));
            }
        }
    }
    assert!(wrong.is_empty(), "{} of 12 wrong: {wrong:#?}", wrong.len());
}

// ----- one operation an id ----------------------------------------------------------------------

/// A writer's update as bytes (format version 1), for the cases of one id.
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
        Self::vi(text.chars().count() as u64, &mut self.body);
        self.body.extend_from_slice(text.as_bytes());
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

/// The honest start: peer 1 typed "ab".
fn honest_start() -> (Doc, Vec<u8>) {
    let mut honest = new_doc(1);
    honest
        .transact()
        .insert(0, "ab", InsertMarks::Exact(&[]))
        .unwrap();
    let start = honest.export_since(&iw_crdt::VersionVector::new());
    (honest, start)
}

/// Two operations of peer 9 counter 0 in one input that differ, the one that comes first in
/// the input taking three characters and waiting for an operation of peer 7 that has not
/// come, the other ready. Read with the input that brings peer 7's first: refused whole
/// (the input integrates both). Read the other way round, the same input is taken, and when
/// peer 7's arrives the waiting one is integrated past the counter the other took: the
/// replica holds parts of both writers' texts, without a word. The same input refused or
/// taken by what came before it.
#[test]
fn one_id_where_one_of_the_two_waits() {
    let (_, start) = honest_start();
    let mut pair = Raw::default();
    // "XYZ" after peer 7's "s" (it waits for it).
    pair.text((9, 0), 10, Some((7, 0)), None, None, &[], "XYZ");
    // "Q" after b, another writer of peer 9's counter 0.
    pair.text((9, 0), 10, Some((1, 1)), None, None, &[], "Q");
    let mut seven = Raw::default();
    seven.text((7, 0), 3, Some((1, 1)), None, None, &[], "s");
    let (pair, seven) = (pair.bytes(), seven.bytes());
    // First: peer 7's, then the pair.
    let mut first = new_doc(50);
    first.import(&start).unwrap();
    first.import(&seven).unwrap();
    let r_first = first.import(&pair);
    // Second: the pair, then peer 7's.
    let mut second = new_doc(51);
    second.import(&start).unwrap();
    let r_second = second.import(&pair);
    let r_second_7 = second.import(&seven);
    println!(
        "peer 7's first: {r_first:?}, text {:?}; the pair first: {r_second:?}, then 7: {r_second_7:?}, text {:?}",
        first.text(),
        second.text()
    );
    assert!(matches!(r_first, Err(Error::Conflict(_))), "{r_first:?}");
    assert!(
        r_second.is_err() || r_second_7.is_err(),
        "the same input taken after it was refused the other way round: {:?}",
        second.text()
    );
}

/// The rule's own case with three operations of one id in one input, the conflict between
/// the second and third only, the first reaching furthest: refused whole, in every order.
#[test]
fn one_id_three_operations_conflict_behind_the_longest() {
    let (_, start) = honest_start();
    let ops: [(At, Option<At>, &str); 3] = [
        ((9, 0), Some((1, 0)), "XYZW"),
        ((9, 1), Some((9, 0)), "YZ"),
        ((9, 2), Some((9, 1)), "Q"),
    ];
    for order in [
        [0usize, 1, 2],
        [2, 1, 0],
        [1, 0, 2],
        [1, 2, 0],
        [2, 0, 1],
        [0, 2, 1],
    ] {
        let mut raw = Raw::default();
        for i in order {
            let (at, left, t) = ops[i];
            raw.text(at, 10 + at.1, left, Some((1, 1)), Some((1, 1)), &[], t);
        }
        let mut d = new_doc(50);
        d.import(&start).unwrap();
        let r = d.import(&raw.bytes());
        assert!(
            matches!(r, Err(Error::Conflict(_))),
            "order {order:?}: {r:?}, text {:?}",
            d.text()
        );
        assert_eq!(d.text(), "ab", "order {order:?}");
    }
}

// ----- backs of withdrawn choices, and what the history weighs ----------------------------------------

/// A back written by a redo stands while the choice it shows stands: A sets 1, B (having seen
/// it) 2, C (having seen both) 3; A undoes, C undoes, A redoes (the redo writes A's 1 as a
/// back, `a_redo_after_undos_in_turn_keeps_a_later_choice`), A undoes again: A's choice is
/// withdrawn, the back of it stands no more, and B's 2 shows (as it did before A's redo).
#[test]
fn a_back_of_a_withdrawn_choice_stands_no_more() {
    for perm in PERMS {
        let mut a = new_doc(perm[0]);
        put(&mut a, "k", 1);
        a.close_group();
        let mut b = replica(&a, perm[1]);
        put(&mut b, "k", 2);
        b.close_group();
        let mut c = replica(&b, perm[2]);
        put(&mut c, "k", 3);
        c.close_group();
        let mut ds = [a, b, c];
        sync_all(&mut ds);
        assert!(ds[0].undo().unwrap());
        sync_all(&mut ds);
        assert!(ds[2].undo().unwrap());
        sync_all(&mut ds);
        assert!(ds[0].redo().unwrap());
        sync_all(&mut ds);
        assert!(ds[0].undo().unwrap());
        sync_all(&mut ds);
        assert_eq!(get(&ds[0], "k"), Some(2), "peers {perm:?}");
    }
}

/// What the history holds is what its steps hold: after a hundred undos and redos of the
/// same steps the bytes counted are what they were (an undo takes its step's bytes out).
#[test]
fn the_bytes_of_the_history_after_undos_and_redos() {
    let mut d = doc_with(1, opts(1000, usize::MAX));
    for i in 0..20u8 {
        append(&mut d, &char::from(b'a' + i).to_string());
        d.close_group();
        put(&mut d, "k", i as i64);
        d.close_group();
    }
    let before = d.stats().undo_bytes;
    for _ in 0..100 {
        for _ in 0..10 {
            assert!(d.undo().unwrap());
        }
        for _ in 0..10 {
            assert!(d.redo().unwrap());
        }
    }
    let after = d.stats().undo_bytes;
    println!("history: {before} bytes, after 1,000 undos and redos {after}");
    assert!(after <= 2 * before, "{before} bytes became {after}");
}

/// The same, and then A's second undo and B's undo of its 2 at the same time (neither having
/// seen the other's): every choice of the register is withdrawn by its writer, and it shows
/// what it was before any (every write after that is undone). A back of a withdrawn choice
/// that stood would show 2.
#[test]
fn everything_undone_after_a_redo_and_crossing_undos() {
    for perm in PERMS {
        let mut a = new_doc(perm[0]);
        put(&mut a, "k", 1);
        a.close_group();
        let mut b = replica(&a, perm[1]);
        put(&mut b, "k", 2);
        b.close_group();
        let mut c = replica(&b, perm[2]);
        put(&mut c, "k", 3);
        c.close_group();
        let mut ds = [a, b, c];
        sync_all(&mut ds);
        assert!(ds[0].undo().unwrap());
        sync_all(&mut ds);
        assert!(ds[2].undo().unwrap());
        sync_all(&mut ds);
        assert!(ds[0].redo().unwrap());
        sync_all(&mut ds);
        assert!(ds[0].undo().unwrap());
        assert!(ds[1].undo().unwrap());
        sync_all(&mut ds);
        assert_eq!(get(&ds[0], "k"), None, "peers {perm:?}");
    }
}
