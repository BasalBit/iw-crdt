//! Review of round 4 (h9rev4r): a Lamport time at the cap. README, "A writer can push the clock":
//! an operation with a Lamport time of 2^53 - 1 is valid, and from then on "a peer's own [writes]
//! follow each other" (the fix of F6, `a_lamport_time_at_the_cap_loses_no_write_of_ones_own`).
//! A local Lamport time then stays at the cap (`next_lamport`), so a writer's second yielding
//! write of a register has the same Lamport time as its first: round 4's rule ("a Lamport time at
//! least its own") makes it void. Every case below is honest but for one crafted plain write of
//! another peer with the Lamport time at the cap (accepted by `DocOptions::default()`).
//!
//! `cargo test --release --test rv4r_cap -- --nocapture`

use crate::craft::{Crafted, Kind, encode};

use iw_crdt::{Doc, DocId, DocOptions, Id, InsertMarks, PeerId, Value, VersionVector};

const CAP: u64 = (1u64 << 53) - 1;

fn doc(p: u64) -> Doc {
    Doc::new(
        PeerId::new(p).unwrap(),
        DocId::new(9),
        DocOptions::default(),
    )
}

/// The embed (peer 1, counter 0) and a crafted plain write of peer 9, at the cap, to the field "f"
/// of a second embed (it pushes every replica's clock and touches nothing the cases read).
fn base(push: bool) -> (Doc, Id, Vec<u8>) {
    let mut h1 = doc(1);
    let e = h1
        .transact()
        .insert_embed(0, &[("k", Value::Int(0))], InsertMarks::Exact(&[]))
        .unwrap();
    let e2 = h1
        .transact()
        .insert_embed(1, &[("k", Value::Int(0))], InsertMarks::Exact(&[]))
        .unwrap();
    h1.close_group();
    let lamport = if push { CAP } else { 5 };
    // (The crafted write is of another embed's field "f": it only pushes the clock.)
    let crafted = encode(
        9,
        (1, e2.counter),
        &[Crafted {
            peer: 9,
            counter: 0,
            lamport,
            kind: Kind::Field { value: 99 },
        }],
    );
    (h1, e, crafted)
}

fn replica(p: u64, h1: &Doc, crafted: &[u8]) -> Doc {
    let mut d = doc(p);
    d.import(&h1.export_since(&VersionVector::new())).unwrap();
    d.import(crafted).unwrap();
    d
}

fn write(d: &mut Doc, e: Id, yielding: bool, v: i64) {
    if yielding {
        d.transact()
            .set_field_yielding(e, "f", Value::Int(v))
            .unwrap();
    } else {
        d.transact().set_field(e, "f", Value::Int(v)).unwrap();
    }
    d.close_group();
}

fn sync(a: &mut Doc, b: &mut Doc) {
    let ab = a.export_since(&b.version());
    let ba = b.export_since(&a.version());
    b.import(&ab).unwrap();
    a.import(&ba).unwrap();
}

fn show(name: &str, got: Option<Value>, expect: i64) -> bool {
    let ok = got == Some(Value::Int(expect));
    eprintln!(
        "{name}: shows {got:?}, its writer's last write was {expect} {}",
        if ok { "ok" } else { "WRONG" }
    );
    ok
}

/// One writer writes the field twice, a step each.
fn twice(push: bool, yielding: bool) -> bool {
    let (h1, e, crafted) = base(push);
    let mut a = replica(3, &h1, &crafted);
    let l0 = a.lamport();
    write(&mut a, e, yielding, 10);
    write(&mut a, e, yielding, 20);
    a.check_invariants().unwrap();
    let name = format!(
        "one writer, {} twice (clock {} at {l0})",
        if yielding { "yielding" } else { "plain" },
        if push {
            "pushed to the cap"
        } else {
            "not pushed"
        }
    );
    let mut ok = show(&name, a.field(e, "f"), 20);
    // Another replica reads the same.
    let mut c = replica(5, &h1, &crafted);
    c.import(&a.export_since(&c.version())).unwrap();
    ok &= show("  read by another replica", c.field(e, "f"), 20);
    // And from a snapshot.
    let s = Doc::from_snapshot(
        PeerId::new(50).unwrap(),
        DocOptions::default(),
        &a.snapshot(),
    )
    .unwrap();
    ok &= show("  read from a snapshot", s.field(e, "f"), 20);
    ok
}

/// One writer: a keep, a clear, a keep (the bridge's home kept, cleared, kept again).
fn keep_clear_keep(push: bool, yielding: bool) -> bool {
    let (h1, e, crafted) = base(push);
    let mut a = replica(3, &h1, &crafted);
    write(&mut a, e, yielding, 1);
    write(&mut a, e, false, 0);
    write(&mut a, e, yielding, 1);
    a.check_invariants().unwrap();
    show(
        &format!(
            "one writer, keep ({}) / clear (plain) / keep, clock {}",
            if yielding { "yielding" } else { "plain" },
            if push { "pushed" } else { "not pushed" }
        ),
        a.field(e, "f"),
        1,
    )
}

/// Writers in turns: A keeps, B (having it) clears, A (having the clear) keeps again. Not a case of
/// one writer: at the cap two writers' writes tie and the larger peer id wins (README), so B's clear
/// shows with plain writes too. What is checked: yielding and plain writes end alike.
fn turns(push: bool, yielding: bool) -> Option<Value> {
    let (h1, e, crafted) = base(push);
    let mut a = replica(3, &h1, &crafted);
    let mut b = replica(4, &h1, &crafted);
    write(&mut a, e, yielding, 1);
    sync(&mut a, &mut b);
    write(&mut b, e, false, 0);
    sync(&mut a, &mut b);
    write(&mut a, e, yielding, 1);
    sync(&mut a, &mut b);
    a.check_invariants().unwrap();
    b.check_invariants().unwrap();
    assert_eq!(a.field(e, "f"), b.field(e, "f"));
    eprintln!(
        "turns: A keeps ({}), B clears, A keeps again having seen it; clock {}: shows {:?}",
        if yielding { "yielding" } else { "plain" },
        if push {
            "pushed (the larger peer id wins a tie: B)"
        } else {
            "not pushed"
        },
        a.field(e, "f")
    );
    a.field(e, "f")
}

/// The undo of the second write: what shows before it is what its writer last saw.
fn undo_after(push: bool) -> bool {
    let (h1, e, crafted) = base(push);
    let mut a = replica(3, &h1, &crafted);
    write(&mut a, e, true, 10);
    write(&mut a, e, true, 20);
    let before = a.field(e, "f");
    a.undo().unwrap();
    let after_undo = a.field(e, "f");
    a.redo().unwrap();
    let after_redo = a.field(e, "f");
    eprintln!(
        "undo of the second yielding write, clock {}: before {before:?}, after the undo {after_undo:?}, after the redo {after_redo:?}",
        if push { "pushed" } else { "not pushed" }
    );
    after_undo == Some(Value::Int(10)) && after_redo == Some(Value::Int(20))
}

#[test]
fn a_writers_own_yielding_writes_follow_each_other_at_the_clocks_cap() {
    let mut all = true;
    for push in [false, true] {
        for yielding in [false, true] {
            all &= twice(push, yielding);
            all &= keep_clear_keep(push, yielding);
        }
        let (p, y) = (turns(push, false), turns(push, true));
        if p != y {
            eprintln!("  turns: yielding {y:?} against plain {p:?} WRONG");
            all = false;
        }
        all &= undo_after(push);
    }
    eprintln!("ALL {}", if all { "OK" } else { "NOT OK" });
    assert!(
        all,
        "a writer's own yielding writes do not follow each other at the cap"
    );
}
