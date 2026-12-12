//! Transactions taken back, typing that goes on in one record across others'
//! operations, registers undone by choices that stand, digests, what a server
//! asks of an update, bounds on what is kept.

use super::rng::Rng;
use iw_crdt::{
    Change, Chunk, Doc, DocId, DocOptions, Error, Expand, InsertMarks, LimitKind, Limits,
    MarkRules, PeerId, Unit, Value, VersionVector, update_info,
};

const ORDERS: [(u64, u64); 2] = [(1, 2), (2, 1)];

fn options() -> DocOptions {
    DocOptions {
        unit: Unit::Char,
        marks: MarkRules::new(Expand::After).with_key("link", Expand::None),
        ..DocOptions::default()
    }
}

fn new_doc(peer: u64) -> Doc {
    Doc::new(PeerId::new(peer).unwrap(), DocId::new(5), options())
}

fn replica(of: &Doc, peer: u64) -> Doc {
    Doc::from_snapshot(
        PeerId::new(peer).unwrap(),
        of.options().clone(),
        &of.snapshot(),
    )
    .unwrap()
}

fn sync(a: &mut Doc, b: &mut Doc) {
    let to_b = a.export_since(&b.version());
    let to_a = b.export_since(&a.version());
    b.import(&to_b).unwrap();
    a.import(&to_a).unwrap();
    for d in [a, b] {
        d.check_invariants().unwrap();
        d.check_marks_naively().unwrap();
    }
}

fn units(d: &Doc) -> Vec<String> {
    let mut out = Vec::new();
    for c in d.chunks() {
        match c {
            Chunk::Text { text, marks, .. } => {
                let m: Vec<String> = marks.iter().map(|(k, v)| format!("{k}={v:?}")).collect();
                out.extend(text.chars().map(|c| format!("{c}[{}]", m.join(","))));
            }
            Chunk::Embed { id, marks, .. } => {
                let m: Vec<String> = marks.iter().map(|(k, v)| format!("{k}={v:?}")).collect();
                out.push(format!("<{id} {:?}>[{}]", d.fields(id), m.join(",")));
            }
        }
    }
    out
}

type State = (
    Vec<String>,
    Vec<(String, Vec<(std::sync::Arc<str>, Value)>)>,
    VersionVector,
    Vec<u8>,
    u64,
    bool,
    bool,
);

fn state(d: &Doc) -> State {
    (
        units(d),
        d.map_names()
            .into_iter()
            .map(|n| (n.to_string(), d.map_entries(&n)))
            .collect(),
        d.version(),
        d.snapshot(),
        d.lamport(),
        d.can_undo(),
        d.can_redo(),
    )
}

fn edit(t: &mut iw_crdt::Transaction<'_>, rng: &mut Rng) {
    let len = t.doc().len();
    match rng.below(9) {
        0..=2 => {
            let pos = rng.between(0, len);
            let s = ["a", "bé", "xyz"][rng.below(3)];
            t.insert(pos, s, InsertMarks::Inherit).unwrap();
        }
        // Typing that goes on.
        3 => {
            let start = rng.between(0, len);
            for pos in start..start + 3 {
                t.insert(pos, "t", InsertMarks::Exact(&[])).unwrap();
            }
        }
        4 if len > 1 => {
            let a = rng.below(len - 1);
            let b = (a + 1 + rng.below(4)).min(len);
            t.delete(a..b).unwrap();
        }
        5 if len > 1 => {
            let a = rng.below(len - 1);
            let b = (a + 1 + rng.below(6)).min(len);
            let key = ["bold", "link"][rng.below(2)];
            t.mark(a..b, key, Value::Int(rng.below(3) as i64)).unwrap();
        }
        6 => {
            let pos = rng.between(0, len);
            t.insert_embed(pos, &[("k", Value::Int(1))], InsertMarks::Inherit)
                .unwrap();
        }
        7 if t.doc().embed_count() > 0 => {
            let (id, _) = t.doc().nth_embed(rng.below(t.doc().embed_count())).unwrap();
            t.set_fields(
                id,
                &[
                    ("k", Value::Int(rng.below(9) as i64)),
                    ("l", Value::Int(rng.below(9) as i64)),
                ],
            )
            .unwrap();
        }
        _ => t
            .map_set(
                "m",
                ["a", "b"][rng.below(2)],
                Value::Int(rng.below(9) as i64),
            )
            .unwrap(),
    }
}

/// A transaction that is aborted never was: the content, the marks, the
/// registers, the version, the bytes of a snapshot, the Lamport time, what can
/// be undone and redone (also what the open group held), and what comes after.
#[test]
fn an_aborted_transaction_never_was() {
    for seed in 0..400u64 {
        let mut rng = Rng::new(seed * 7 + 1);
        let mut a = new_doc(1);
        let mut b = new_doc(2);
        // A twin that makes the same edits without the aborted ones.
        let mut twin = new_doc(1);
        for _ in 0..25 {
            let same = rng.between(0, usize::MAX >> 1) as u64;
            for d in [&mut a, &mut twin] {
                let mut r = Rng::new(same);
                let mut t = d.transact();
                for _ in 0..1 + r.below(3) {
                    edit(&mut t, &mut r);
                }
            }
            if rng.chance(0.3) {
                let mut t = b.transact();
                edit(&mut t, &mut rng);
                drop(t);
                let u = b.export_since(&a.version());
                a.import(&u).unwrap();
                twin.import(&u).unwrap();
            }
            if rng.chance(0.4) {
                a.close_group();
                twin.close_group();
            }
            if rng.chance(0.2) {
                a.undo().unwrap();
                twin.undo().unwrap();
            }
            if rng.chance(0.5) {
                a.take_changes();
                let before = state(&a);
                let mut t = a.transact();
                for _ in 0..1 + rng.below(6) {
                    edit(&mut t, &mut rng);
                }
                t.abort();
                assert_eq!(state(&a), before, "seed {seed}");
                assert!(a.take_changes().is_empty(), "seed {seed}");
                a.check_invariants()
                    .unwrap_or_else(|e| panic!("seed {seed}: {e}"));
                a.check_marks_naively().unwrap();
            }
        }
        for _ in 0..4 {
            a.undo().unwrap();
            twin.undo().unwrap();
            assert_eq!(units(&a), units(&twin), "seed {seed}: undone");
        }
        a.redo().unwrap();
        twin.redo().unwrap();
        assert_eq!(state(&a), state(&twin), "seed {seed}");
        let mut c = new_doc(3);
        c.import(&a.export_since(&VersionVector::new())).unwrap();
        assert_eq!(units(&c), units(&a));
    }
}

/// Two people typing at the same time, each keystroke seen by the other before
/// the next: every replica holds a run per place, and so does a server that
/// got every keystroke by itself. A mark set in between is seen by what is
/// typed after it and covers what was typed before.
#[test]
fn live_co_editing_is_a_run_per_place() {
    let mut a = new_doc(1);
    a.transact()
        .insert(0, "A: |B: |", InsertMarks::Exact(&[]))
        .unwrap();
    a.clear_undo();
    let mut b = replica(&a, 2);
    let mut server = replica(&a, 9);
    let (mut pa, mut pb) = (3usize, 7usize);
    let round = |a: &mut Doc, b: &mut Doc, server: &mut Doc, pa: &mut usize, pb: &mut usize| {
        a.transact()
            .insert(*pa, "a", InsertMarks::Exact(&[]))
            .unwrap();
        *pa += 1;
        *pb += 1;
        let u = a.export_since(&b.version());
        b.import(&u).unwrap();
        server.import(&u).unwrap();
        b.transact()
            .insert(*pb, "b", InsertMarks::Exact(&[]))
            .unwrap();
        *pb += 1;
        let u = b.export_since(&a.version());
        a.import(&u).unwrap();
        server.import(&u).unwrap();
    };
    for _ in 0..500 {
        round(&mut a, &mut b, &mut server, &mut pa, &mut pb);
    }
    for d in [&a, &b, &server] {
        assert!(d.stats().records < 8, "{:?}", d.stats());
        assert!(d.stats().pieces < 8, "{:?}", d.stats());
        assert!(d.snapshot().len() < 1_400, "{}", d.snapshot().len());
        assert_eq!(d.text(), a.text());
    }
    // B bolds what A has typed so far, while A goes on without having seen it:
    // bold grows over A's next characters, then A sees it and types plain.
    b.transact().mark(3..pa, "bold", Value::Bool(true)).unwrap();
    a.transact()
        .insert(pa, "xy", InsertMarks::Exact(&[]))
        .unwrap();
    sync(&mut a, &mut b);
    pa += 2;
    a.transact()
        .insert(pa, "z", InsertMarks::Exact(&[]))
        .unwrap();
    sync(&mut a, &mut b);
    sync(&mut a, &mut server);
    assert_eq!(units(&a), units(&b));
    assert_eq!(units(&a), units(&server));
    assert_eq!(a.digest(), server.digest());
    let bold = |pos: usize| a.marks_at(pos).unwrap().get("bold").is_some();
    assert!(bold(pa - 1) && bold(pa - 2) && !bold(pa));
    // Loaded again, all of it.
    let l = replica(&server, 7);
    assert_eq!(units(&l), units(&a));
}

/// A register undone while others changed it: what shows is a choice somebody
/// made that still stands, the group's parameters go with their lead.
#[test]
fn an_undo_shows_a_choice_that_stands() {
    for (p, q) in ORDERS {
        // Concurrent: A's value hides B's (or B's A's); A undoes: B's shows.
        let mut a = new_doc(p);
        let e = a
            .transact()
            .insert_embed(0, &[("kind", "p".into())], InsertMarks::Exact(&[]))
            .unwrap();
        a.clear_undo();
        let mut b = replica(&a, q);
        a.transact()
            .set_fields(e, &[("kind", "h".into()), ("level", Value::Int(3))])
            .unwrap();
        a.close_group();
        b.transact().set_fields(e, &[("kind", "q".into())]).unwrap();
        b.close_group();
        sync(&mut a, &mut b);
        assert!(a.undo().unwrap());
        sync(&mut a, &mut b);
        assert_eq!(a.field(e, "kind"), Some("q".into()), "{p} {q}");
        // B undoes too: nobody's change stands.
        assert!(b.undo().unwrap());
        sync(&mut a, &mut b);
        assert_eq!(a.field(e, "kind"), Some("p".into()), "{p} {q}");
        assert_eq!(b.field(e, "kind"), Some("p".into()));
        assert_eq!(a.field(e, "level"), b.field(e, "level"));
        // A redoes: its kind with its level.
        assert!(a.redo().unwrap());
        sync(&mut a, &mut b);
        for d in [&a, &b] {
            assert_eq!(d.field(e, "kind"), Some("h".into()), "{p} {q}");
            assert_eq!(d.field(e, "level"), Some(Value::Int(3)), "{p} {q}");
        }
        // In sequence, undone in either order.
        for first in [true, false] {
            let mut a = new_doc(p);
            a.transact().map_set("m", "k", Value::Int(0)).unwrap();
            a.clear_undo();
            let mut b = replica(&a, q);
            a.transact()
                .map_set_all("m", &[("k", Value::Int(1)), ("param", Value::Int(11))])
                .unwrap();
            a.close_group();
            sync(&mut a, &mut b);
            b.transact().map_set("m", "k", Value::Int(2)).unwrap();
            b.close_group();
            sync(&mut a, &mut b);
            for b_now in [first, !first] {
                if b_now {
                    assert!(b.undo().unwrap());
                } else {
                    assert!(a.undo().unwrap());
                }
                sync(&mut a, &mut b);
            }
            for d in [&a, &b] {
                assert_eq!(d.map_get("m", "k"), Some(Value::Int(0)), "{p} {q} {first}");
            }
            // A's parameter went with A's value, whoever undid first (where A's undo left
            // its value to B's change, B's undo takes the parameter away; it must not stay
            // for good).
            for d in [&a, &b] {
                assert_eq!(d.map_get("m", "param"), None, "{p} {q} {first}");
            }
            assert!(a.redo().unwrap());
            sync(&mut a, &mut b);
            assert_eq!(a.map_get("m", "k"), b.map_get("m", "k"));
        }
        // A left value keeps its parameter: code in Rust, then a list by B; A
        // undoes; B undoes without having seen that: code in Rust, not code in
        // nothing.
        let mut a = new_doc(p);
        a.transact().map_set("m", "kind", "p".into()).unwrap();
        a.clear_undo();
        let mut b = replica(&a, q);
        a.transact()
            .map_set_all("m", &[("kind", "code".into()), ("lang", "rust".into())])
            .unwrap();
        a.close_group();
        sync(&mut a, &mut b);
        b.transact().map_set("m", "kind", "list".into()).unwrap();
        b.close_group();
        sync(&mut a, &mut b);
        assert!(a.undo().unwrap());
        assert!(b.undo().unwrap());
        sync(&mut a, &mut b);
        for d in [&a, &b] {
            if d.map_get("m", "kind") == Some("code".into()) {
                assert_eq!(d.map_get("m", "lang"), Some("rust".into()), "{p} {q}");
            }
        }
    }
}

/// A digest is the same on replicas that hold the same document, however their
/// pieces are cut, and another when anything that shows is another (the elements shown too).
#[test]
fn a_digest_tells_a_fork() {
    let mut a = new_doc(1);
    a.transact()
        .insert(0, "abcdef", InsertMarks::Exact(&[]))
        .unwrap();
    let mut b = new_doc(2);
    // The same in three updates.
    let mut v = VersionVector::new();
    for n in [2u64, 4, 6] {
        let mut t = new_doc(1);
        t.import(&a.export_since(&VersionVector::new())).unwrap();
        let u = t.export_since(&v);
        b.import(&u).unwrap();
        v.set(PeerId::new(1).unwrap(), n);
    }
    assert_eq!(a.digest(), b.digest(), "cut otherwise, the same document");
    let same = a.digest();
    // The same text from other elements is another document (0.2.0: the digest reads the ids
    // of what is shown).
    b.transact().delete(2..3).unwrap();
    b.transact()
        .insert(2, "c", InsertMarks::Exact(&[]))
        .unwrap();
    assert_eq!(a.text(), b.text());
    assert_ne!(a.digest(), b.digest(), "the same text, other elements");
    a.transact().mark(1..2, "bold", Value::Bool(true)).unwrap();
    assert_ne!(a.digest(), same);
    a.transact().mark(1..2, "bold", Value::Null).unwrap();
    assert_eq!(a.digest(), same);
    a.transact().map_set("m", "k", Value::Null).unwrap();
    assert_ne!(a.digest(), same);
    // Two writers with one peer id: nothing but the digest says so.
    let mut c = new_doc(7);
    let mut d = new_doc(7);
    c.transact()
        .insert(0, "x", InsertMarks::Exact(&[]))
        .unwrap();
    d.transact()
        .insert(0, "y", InsertMarks::Exact(&[]))
        .unwrap();
    let u = c.export_since(&VersionVector::new());
    assert_eq!(c.version(), d.version());
    assert_ne!(c.digest(), d.digest());
    // (Or the operations themselves, where they meet.)
    assert_eq!(
        d.import(&u).unwrap_err(),
        Error::Conflict(iw_crdt::Id {
            peer: PeerId::new(7).unwrap(),
            counter: 0
        })
    );
}

/// Two replicas that hold one operation of one id each, whose documents differ only in which
/// element is shown, are told apart by the digest (0.2.0; 0.1.0 hashed no id and missed it). The
/// case a review met: a crafted update whose deletion of a paragraph break took the id of its
/// writer's honest deletion of the break beside it, so one replica showed the one break and the
/// other the other, with the same text, fields and version.
#[test]
fn a_digest_tells_apart_forks_that_show_another_element() {
    let mut a = new_doc(1);
    {
        let mut t = a.transact();
        t.insert(0, "pp", InsertMarks::Exact(&[])).unwrap();
        t.insert_head(2, &[], InsertMarks::Exact(&[])).unwrap();
        t.insert_head(3, &[], InsertMarks::Exact(&[])).unwrap();
        t.insert(4, "qq", InsertMarks::Exact(&[])).unwrap();
    }
    let base = a.version();
    // One writer with peer id 7 on two replicas: each deletes one of the two breaks with its
    // first operation, so both deletions have the id (7, 0).
    let mut c = replica(&a, 7);
    let mut d = replica(&a, 7);
    c.transact().delete(2..3).unwrap();
    d.transact().delete(3..4).unwrap();
    assert_eq!(c.text(), d.text());
    assert_eq!(c.version(), d.version());
    assert_ne!(c.digest(), d.digest(), "another break shown");
    // A replica that took one of them refuses the other; two that took one each have one version
    // and two digests.
    let uc = c.export_since(&base);
    let ud = d.export_since(&base);
    let mut e = replica(&a, 3);
    let mut f = replica(&a, 4);
    e.import(&uc).unwrap();
    f.import(&ud).unwrap();
    assert!(matches!(e.import(&ud), Err(Error::Conflict(_))));
    assert!(matches!(f.import(&uc), Err(Error::Conflict(_))));
    assert_eq!(e.version(), f.version());
    assert_eq!(e.text(), f.text());
    assert_ne!(e.digest(), f.digest());
    // And a replica that holds what another holds has its digest, from a snapshot too.
    let g = replica(&e, 5);
    assert_eq!(g.digest(), e.digest());
}

/// What a server asks of an update before it takes it, and the limit on Lamport
/// times as it is set there.
#[test]
fn a_server_reads_an_update_and_refuses_a_clock_far_ahead() {
    let mut a = new_doc(1);
    a.transact()
        .insert(0, "abc", InsertMarks::Exact(&[]))
        .unwrap();
    let mut b = replica(&a, 2);
    b.transact()
        .insert(3, "de", InsertMarks::Exact(&[]))
        .unwrap();
    let u = b.export_since(&VersionVector::new());
    let info = update_info(&u, &Limits::default()).unwrap();
    assert_eq!(info.doc, a.id());
    assert!(!info.snapshot);
    assert_eq!(info.operations, 2);
    let p = |n| PeerId::new(n).unwrap();
    assert_eq!(info.peers, vec![(p(1), 0, 3), (p(2), 0, 2)]);
    assert_eq!(info.max_lamport, b.lamport());
    assert!(
        update_info(&b.snapshot(), &Limits::default())
            .unwrap()
            .snapshot
    );
    assert!(update_info(b"no", &Limits::default()).is_err());
    let small = Limits {
        max_input_bytes: 10,
        ..Limits::default()
    };
    assert_eq!(
        update_info(&u, &small).unwrap_err(),
        Error::Limit(LimitKind::InputBytes)
    );
    // A server that lets a clock run 1,000 ahead takes honest work, offline work
    // too, and refuses a jump, whole.
    let mut server = Doc::new(
        p(9),
        a.id(),
        DocOptions {
            limits: Limits {
                max_lamport_ahead: 1_000,
                ..Limits::default()
            },
            ..options()
        },
    );
    for k in 0..5_000 {
        b.transact()
            .insert(k % 7, "x", InsertMarks::Exact(&[]))
            .unwrap();
    }
    server
        .import(&b.export_since(&VersionVector::new()))
        .unwrap();
    let v = server.version();
    let mut ahead = replica(&b, 3);
    // Typed in a replica whose clock was pushed on by a forged operation.
    let far = {
        let mut raw = b"RTCU".to_vec();
        raw.push(1);
        raw.extend_from_slice(&5u64.to_le_bytes());
        raw.extend_from_slice(&[0, 2, 1, b'm', 1, b'k', 1, 8, 1, 6, 0, 0]);
        let mut l: u64 = 1 << 40;
        while l >= 0x80 {
            raw.push(l as u8 | 0x80);
            l >>= 7;
        }
        raw.push(l as u8);
        raw.extend_from_slice(&[0, 1, 2]);
        raw
    };
    ahead.import(&far).unwrap();
    assert_eq!(
        server.import(&far).unwrap_err(),
        Error::Limit(LimitKind::Lamport)
    );
    assert_eq!(server.version(), v);
}

/// What is kept for `take_changes` is bounded: undos that show and hide a long
/// text sixty times, an update each, and nobody takes the changes.
#[test]
fn changes_kept_are_bounded() {
    let opts = DocOptions {
        limits: Limits {
            max_change_bytes: 1 << 16,
            ..Limits::default()
        },
        ..options()
    };
    let mut a = Doc::new(PeerId::new(1).unwrap(), DocId::new(5), options());
    a.transact()
        .insert(0, &"x".repeat(5_000), InsertMarks::Exact(&[]))
        .unwrap();
    a.close_group();
    let mut b = Doc::new(PeerId::new(2).unwrap(), DocId::new(5), opts.clone());
    b.import(&a.export_since(&VersionVector::new())).unwrap();
    for _ in 0..60 {
        a.undo().unwrap();
        b.import(&a.export_since(&b.version())).unwrap();
        a.redo().unwrap();
        b.import(&a.export_since(&b.version())).unwrap();
    }
    // All of them in one update tell what came of them.
    let mut c = Doc::new(PeerId::new(3).unwrap(), DocId::new(5), opts);
    c.import(&a.export_since(&VersionVector::new())).unwrap();
    let told = c.take_changes();
    assert_eq!(told.len(), 1);
    assert!(
        told[0]
            .changes
            .iter()
            .all(|x| matches!(x, Change::Insert { .. }))
    );
    let sets = b.take_changes();
    assert_eq!(sets.len(), 1);
    assert_eq!(sets[0].changes, vec![Change::Reset]);
    assert!(b.take_changes().is_empty());
    // Told one by one again.
    a.transact()
        .insert(0, "y", InsertMarks::Exact(&[]))
        .unwrap();
    b.import(&a.export_since(&b.version())).unwrap();
    assert!(matches!(
        b.take_changes()[0].changes[..],
        [Change::Insert { .. }]
    ));
}

/// A long text that is not ASCII is cut into pieces, so that a position in it is
/// found without reading all of it, and reads, splits and cursors are the same.
#[test]
fn a_long_paste_is_cut_into_pieces() {
    let text: String = "aé😀".repeat(5_000);
    for unit in [Unit::Utf8, Unit::Utf16, Unit::Char] {
        let mut a = Doc::new(
            PeerId::new(1).unwrap(),
            DocId::new(5),
            DocOptions { unit, ..options() },
        );
        a.transact()
            .insert(0, &text, InsertMarks::Exact(&[]))
            .unwrap();
        assert_eq!(a.stats().records, 1);
        assert!(a.stats().pieces >= 4);
        assert_eq!(a.text(), text);
        let end = a.len();
        a.transact()
            .insert(end, "z", InsertMarks::Exact(&[]))
            .unwrap();
        let mut b = Doc::new(
            PeerId::new(2).unwrap(),
            DocId::new(5),
            DocOptions { unit, ..options() },
        );
        b.import(&a.export_since(&VersionVector::new())).unwrap();
        assert_eq!(b.text(), a.text());
        assert!(b.stats().pieces >= 4);
        a.check_invariants().unwrap();
        b.check_invariants().unwrap();
        a.close_group();
        a.undo().unwrap();
        assert!(a.is_empty());
    }
}
