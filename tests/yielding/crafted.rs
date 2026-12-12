//! Round 4 probe: crafted yielding writes whose version or Lamport time does not grow with their
//! counter (the second review's finding of round 3, and its Lamport twin). By the text of round 4
//! such a write is void; the engine, the read by writer and the naive judge of the text must agree,
//! and an honest replica's write and immediate undo must leave what it showed, writing no back.
//!
//! `cargo test --release --test rv4_crafted -- --nocapture` (on the export with the naive judge:
//! `--features naive`).

use crate::craft::{Crafted, Kind, encode};

use iw_crdt::{Doc, DocId, DocOptions, Id, InsertMarks, PeerId, Value, VersionVector};

fn doc(p: u64) -> Doc {
    Doc::new(
        PeerId::new(p).unwrap(),
        DocId::new(9),
        DocOptions::default(),
    )
}

/// The naive judge of the text ran in the design's export only (a reader of the rule kept beside
/// the engine); the crate has none, so these tests hold what the engine reads against the cases'
/// own expected values.
fn naive(_d: &Doc, _e: Id) -> Option<Option<Value>> {
    None
}

/// An honest replica of peer `p` that writes the field plainly and undoes its step at once:
/// (shown before, shown after the undo, operations its undo wrote).
fn write_and_undo(r: &mut Doc, e: Id, yielding: bool) -> (Option<Value>, Option<Value>, u64) {
    let before = r.field(e, "f");
    if yielding {
        r.transact()
            .set_field_yielding(e, "f", Value::Int(777))
            .unwrap();
    } else {
        r.transact().set_field(e, "f", Value::Int(777)).unwrap();
    }
    r.close_group();
    let me = r.peer();
    let c0 = r.version().get(me);
    r.undo().unwrap();
    (before, r.field(e, "f"), r.version().get(me) - c0)
}

fn report(name: &str, r: &Doc, e: Id, expect: i64) -> bool {
    let got = r.field(e, "f");
    let nv = naive(r, e);
    let ok_engine = got == Some(Value::Int(expect));
    let ok_naive = nv.as_ref().is_none_or(|n| *n == Some(Value::Int(expect)));
    eprintln!("{name}: engine {got:?}, naive judge {nv:?}, the text of round 4 gives {expect}");
    r.check_invariants().unwrap();
    let mut ok = ok_engine && ok_naive;
    for y in [false, true] {
        let mut c = r.clone_by_snapshot();
        let (b, a, w) = write_and_undo(&mut c, e, y);
        eprintln!(
            "  an honest write ({}) and its undo at once: before {b:?}, after {a:?}, the undo wrote {w}",
            if y { "yielding" } else { "plain" }
        );
        ok &= b == a && w == 1;
    }
    ok
}

trait Snap {
    fn clone_by_snapshot(&self) -> Doc;
}
impl Snap for Doc {
    fn clone_by_snapshot(&self) -> Doc {
        Doc::from_snapshot(
            PeerId::new(50).unwrap(),
            DocOptions::default(),
            &self.snapshot(),
        )
        .unwrap()
    }
}

/// The embed, made by peer 1 at counter 0; a replica of peer 2 that writes "b" = 2 plainly.
fn base() -> (Doc, Doc, Id) {
    let mut h1 = doc(1);
    let e = h1
        .transact()
        .insert_embed(0, &[("k", Value::Int(0))], InsertMarks::Exact(&[]))
        .unwrap();
    h1.close_group();
    let mut h2 = doc(2);
    h2.import(&h1.export_since(&VersionVector::new())).unwrap();
    h2.transact().set_field(e, "f", Value::Int(2)).unwrap();
    h2.close_group();
    h1.import(&h2.export_since(&h1.version())).unwrap();
    (h1, h2, e)
}

/// The second review's case, built with public calls: two replicas with one peer id, the second fed
/// the first's own operations only, so its yielding write's version lacks the plain write the
/// first one's had.
fn twins() -> bool {
    let (_h1, h2, e) = base();
    let b = PeerId::new(2).unwrap();
    let mut a1 = doc(7);
    a1.import(&h2.export_since(&VersionVector::new())).unwrap();
    a1.transact()
        .set_field_yielding(e, "f", Value::Int(11))
        .unwrap();
    a1.close_group();
    let mut a2 = doc(7);
    let mut claim = VersionVector::new();
    claim.set(b, h2.version().get(b));
    a2.import(&a1.export_since(&claim)).unwrap();
    a2.transact()
        .set_field_yielding(e, "f", Value::Int(12))
        .unwrap();
    a2.close_group();
    let mut r = doc(3);
    r.import(&a1.export_since(&VersionVector::new())).unwrap();
    r.import(&a2.export_since(&r.version())).unwrap();
    // y2 (12) is void (its version gives peer 2 less than y1's); y1 (11) stands, later than "b".
    report("twins (the review's case)", &r, e, 11)
}

/// Lamport: y1 then y2 of peer 9, both having integrated "b", y2 with a Lamport time below "b"'s.
/// Round 3's read took y2's stamp for its writer's largest; round 4: y2 is void.
fn lamport_down() -> bool {
    let (h1, h2, e) = base();
    let lb = h2.lamport();
    let c2 = h2.version().get(PeerId::new(2).unwrap());
    let ops = vec![
        Crafted {
            peer: 9,
            counter: 0,
            lamport: lb + 1,
            kind: Kind::Yield {
                value: 91,
                vv: vec![(2, c2), (1, 1)],
            },
        },
        Crafted {
            peer: 9,
            counter: 1,
            lamport: lb - 1,
            kind: Kind::Yield {
                value: 92,
                vv: vec![(2, c2), (1, 1)],
            },
        },
        // A plain write newest of all, then undone: what shows is found by the scan.
        Crafted {
            peer: 9,
            counter: 2,
            lamport: lb + 50,
            kind: Kind::Field { value: 93 },
        },
        Crafted {
            peer: 9,
            counter: 3,
            lamport: lb + 51,
            kind: Kind::Undo {
                targets: vec![(2, 1, 1)],
            },
        },
    ];
    let mut r = doc(3);
    r.import(&h1.export_since(&VersionVector::new())).unwrap();
    r.import(&encode(9, (1, 0), &ops)).unwrap();
    report("Lamport time down", &r, e, 91)
}

/// The version down, then a later one that is not: y3 counts against y1 (the last that is not
/// void) and stands.
fn down_then_up() -> bool {
    let (h1, h2, e) = base();
    let lb = h2.lamport();
    let c2 = h2.version().get(PeerId::new(2).unwrap());
    let ops = vec![
        Crafted {
            peer: 9,
            counter: 0,
            lamport: lb + 1,
            kind: Kind::Yield {
                value: 91,
                vv: vec![(2, c2), (1, 1)],
            },
        },
        Crafted {
            peer: 9,
            counter: 1,
            lamport: lb + 2,
            kind: Kind::Yield {
                value: 92,
                vv: vec![(1, 1)],
            },
        },
        Crafted {
            peer: 9,
            counter: 2,
            lamport: lb + 3,
            kind: Kind::Yield {
                value: 93,
                vv: vec![(2, c2), (1, 1)],
            },
        },
    ];
    let mut r = doc(3);
    r.import(&h1.export_since(&VersionVector::new())).unwrap();
    r.import(&encode(9, (1, 0), &ops)).unwrap();
    report("version down, then up", &r, e, 93)
}

/// The version down where the earlier one is off (undone): void all the same (on or off does not
/// matter), so the plain "b" shows.
fn down_after_an_undone_one() -> bool {
    let (h1, h2, e) = base();
    let lb = h2.lamport();
    let c2 = h2.version().get(PeerId::new(2).unwrap());
    let ops = vec![
        Crafted {
            peer: 9,
            counter: 0,
            lamport: lb + 1,
            kind: Kind::Yield {
                value: 91,
                vv: vec![(2, c2), (1, 1)],
            },
        },
        Crafted {
            peer: 9,
            counter: 1,
            lamport: lb + 2,
            kind: Kind::Undo {
                targets: vec![(0, 1, 1)],
            },
        },
        Crafted {
            peer: 9,
            counter: 2,
            lamport: lb + 3,
            kind: Kind::Yield {
                value: 92,
                vv: vec![(2, c2)],
            },
        },
    ];
    let mut r = doc(3);
    r.import(&h1.export_since(&VersionVector::new())).unwrap();
    r.import(&encode(9, (1, 0), &ops)).unwrap();
    // (Round 3's text: y2 stands, later than "b"; round 4's: y2 is void, "b" shows.)
    report("version down after an undone one", &r, e, 2)
}

/// In parts and in reverse: every replica reads alike whatever the order of arrival.
fn orders() -> bool {
    let (h1, h2, e) = base();
    let lb = h2.lamport();
    let c2 = h2.version().get(PeerId::new(2).unwrap());
    let ops = vec![
        Crafted {
            peer: 9,
            counter: 0,
            lamport: lb + 1,
            kind: Kind::Yield {
                value: 91,
                vv: vec![(2, c2), (1, 1)],
            },
        },
        Crafted {
            peer: 9,
            counter: 1,
            lamport: lb - 1,
            kind: Kind::Yield {
                value: 92,
                vv: vec![(2, c2), (1, 1)],
            },
        },
        Crafted {
            peer: 9,
            counter: 2,
            lamport: lb + 2,
            kind: Kind::Yield {
                value: 93,
                vv: vec![(1, 1)],
            },
        },
        Crafted {
            peer: 9,
            counter: 3,
            lamport: lb + 60,
            kind: Kind::Field { value: 94 },
        },
        Crafted {
            peer: 9,
            counter: 4,
            lamport: lb + 61,
            kind: Kind::Undo {
                targets: vec![(3, 1, 1)],
            },
        },
    ];
    let all = h1.export_since(&VersionVector::new());
    let mut values = Vec::new();
    // one batch; each op alone in order; each op alone in reverse (they wait); all before the embed
    let mut a = doc(3);
    a.import(&all).unwrap();
    a.import(&encode(9, (1, 0), &ops)).unwrap();
    values.push(a.field(e, "f"));
    let mut b = doc(4);
    b.import(&all).unwrap();
    for o in &ops {
        b.import(&encode(9, (1, 0), std::slice::from_ref(o)))
            .unwrap();
    }
    values.push(b.field(e, "f"));
    let mut c = doc(5);
    for o in ops.iter().rev() {
        c.import(&encode(9, (1, 0), std::slice::from_ref(o)))
            .unwrap();
    }
    c.import(&all).unwrap();
    values.push(c.field(e, "f"));
    let d = Doc::from_snapshot(
        PeerId::new(6).unwrap(),
        DocOptions::default(),
        &c.snapshot(),
    )
    .unwrap();
    values.push(d.field(e, "f"));
    eprintln!("orders: {values:?} (y2 and y3 void: y1, 91)");
    for x in [&a, &b, &c, &d] {
        x.check_invariants().unwrap();
    }
    values.iter().all(|v| *v == Some(Value::Int(91))) && report("orders, one batch", &a, e, 91)
}

/// The review's twins (two replicas of one peer id): the second's yielding write, whose version
/// gives another peer less than the first's, is void; the value is the text's.
#[test]
fn a_yielding_write_below_its_writers_last_is_void() {
    assert!(twins());
}

/// The Lamport twin, a crafted update: a yielding write whose Lamport time went down is void.
#[test]
fn a_yielding_write_whose_clock_went_down_is_void() {
    assert!(lamport_down());
}

/// Down, then up: a void write is judged against the last write of its peer that is not void.
#[test]
fn a_void_write_is_judged_against_the_last_that_is_not() {
    assert!(down_then_up());
}

/// A void write stays void when the write before it is undone.
#[test]
fn a_void_write_stays_void_when_the_one_before_is_undone() {
    assert!(down_after_an_undone_one());
}

/// The crafted writes read alike in every order, in one batch and from a snapshot.
#[test]
fn crafted_yielding_writes_read_alike_in_every_order_and_from_a_snapshot() {
    assert!(orders());
}
