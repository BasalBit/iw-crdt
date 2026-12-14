//! H9 (g), round 3's engine cases that the 0.2.0 release left unwritten (the spike's report,
//! "Open after this run": §R3.13's m1 and `undo_and_redo_decide_as_the_rule_reads_now`), written
//! for Inner Word's Release A (C3, M4) as tests only. A field `f` of one embed; writers on
//! replicas of one snapshot; every case in both orders of peers.

use iw_crdt::{Doc, DocId, DocOptions, Id, InsertMarks, PeerId, Value};

fn send(from: &Doc, to: &mut Doc) {
    let u = from.export_since(&to.version());
    to.import(&u).unwrap();
}

/// m1: a redo of a step that cleared a field and then kept it (one step, one register). A writes
/// the clear and then the keep (yielding) in one step while C clears at once; A undoes the step;
/// C undoes her clear; A, having C's undo, redoes. What the group gives now is A's keep (C's
/// clear is gone): the redo shows `true`, in one operation (no back), every replica alike and a
/// replica read from a snapshot too. With A's clock pushed ahead or not.
fn m1(pa: u64, pc: u64, push: usize) -> (Option<Value>, u64) {
    let mut o = Doc::new(
        PeerId::new(1).unwrap(),
        DocId::new(7),
        DocOptions::default(),
    );
    let e = o
        .transact()
        .insert_embed(0, &[], InsertMarks::Exact(&[]))
        .unwrap();
    o.close_group();
    let s = o.snapshot();
    let mk =
        |p: u64| Doc::from_snapshot(PeerId::new(p).unwrap(), DocOptions::default(), &s).unwrap();
    let (mut a, mut c) = (mk(pa), mk(pc));
    if push > 0 {
        a.transact()
            .insert(1, &"a".repeat(push), InsertMarks::Exact(&[]))
            .unwrap();
        a.close_group();
    }
    {
        let mut t = a.transact();
        t.set_field(e, "f", Value::Null).unwrap();
        t.set_field_yielding(e, "f", Value::Bool(true)).unwrap();
    }
    a.close_group();
    c.transact().set_field(e, "f", Value::Null).unwrap();
    c.close_group();
    send(&c, &mut a);
    assert!(a.undo().unwrap());
    assert!(c.undo().unwrap());
    send(&c, &mut a);
    let before = a.version().get(a.peer());
    assert!(a.redo().unwrap());
    let ops = a.version().get(a.peer()) - before;
    for _ in 0..2 {
        send(&a, &mut c);
        send(&c, &mut a);
    }
    assert_eq!(a.field(e, "f"), c.field(e, "f"), "converged");
    let n = Doc::from_snapshot(
        PeerId::new(90).unwrap(),
        DocOptions::default(),
        &a.snapshot(),
    )
    .unwrap();
    assert_eq!(n.field(e, "f"), a.field(e, "f"), "read from a snapshot");
    a.check_invariants().unwrap();
    c.check_invariants().unwrap();
    (a.field(e, "f"), ops)
}

#[test]
fn a_redo_puts_back_what_the_group_gives_now() {
    for (pa, pc) in [(30, 31), (31, 30)] {
        for push in [0usize, 3] {
            let (v, ops) = m1(pa, pc, push);
            assert_eq!(v, Some(Value::Bool(true)), "A {pa} C {pc} push {push}");
            assert_eq!(
                ops, 1,
                "A {pa} C {pc} push {push}: the redo is one operation"
            );
        }
    }
}

/// One embed with a field `f`, written by peer 1 (`Int(base)` when given), and replicas of it.
fn start(base: Option<i64>, peers: &[u64]) -> (Id, Vec<Doc>) {
    let mut o = Doc::new(
        PeerId::new(1).unwrap(),
        DocId::new(7),
        DocOptions::default(),
    );
    let e = o
        .transact()
        .insert_embed(0, &[], InsertMarks::Exact(&[]))
        .unwrap();
    if let Some(v) = base {
        o.transact().set_field(e, "f", Value::Int(v)).unwrap();
    }
    o.close_group();
    let s = o.snapshot();
    let ds = peers
        .iter()
        .map(|p| Doc::from_snapshot(PeerId::new(*p).unwrap(), DocOptions::default(), &s).unwrap())
        .collect();
    (e, ds)
}

/// The operations `d` wrote while `f` ran.
fn ops_of(d: &mut Doc, f: impl FnOnce(&mut Doc)) -> u64 {
    let before = d.version().get(d.peer());
    f(d);
    d.version().get(d.peer()) - before
}

fn converge(ds: &mut [Doc], e: Id) -> Option<Value> {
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
    let v = ds[0].field(e, "f");
    for d in ds.iter() {
        assert_eq!(d.field(e, "f"), v, "converged");
        d.check_invariants().unwrap();
    }
    let n = Doc::from_snapshot(
        PeerId::new(90).unwrap(),
        DocOptions::default(),
        &ds[0].snapshot(),
    )
    .unwrap();
    assert_eq!(n.field(e, "f"), v, "read from a snapshot");
    v
}

/// No. 4: what showed before the group was a yielding keep, which yields now to a plain clear
/// its writer had not seen and which came back (was redone) since. The undo of the group leaves
/// the register to the rule: the clear shows, and the undo writes nothing but itself.
#[test]
fn an_undo_leaves_a_register_whose_old_value_yields_now_to_the_rule() {
    for (pa, pb, pd) in [(30, 31, 32), (32, 31, 30), (31, 32, 30)] {
        let (e, mut ds) = start(None, &[pa, pb, pd]);
        let (a, b, d) = (0, 1, 2);
        ds[b].transact().set_field(e, "f", Value::Null).unwrap();
        ds[b].close_group();
        assert!(ds[b].undo().unwrap());
        ds[a]
            .transact()
            .set_field_yielding(e, "f", Value::Bool(true))
            .unwrap();
        ds[a].close_group();
        let (from_a, from_b) = (
            ds[a].export_since(&ds[d].version()),
            ds[b].export_since(&ds[d].version()),
        );
        ds[d].import(&from_b).unwrap();
        ds[d].import(&from_a).unwrap();
        assert_eq!(ds[d].field(e, "f"), Some(Value::Bool(true)));
        ds[d].transact().set_field(e, "f", Value::Int(5)).unwrap();
        assert!(ds[d].close_group());
        assert!(ds[b].redo().unwrap());
        let u = ds[b].export_since(&ds[d].version());
        ds[d].import(&u).unwrap();
        assert_eq!(ds[d].field(e, "f"), Some(Value::Int(5)));
        let ops = ops_of(&mut ds[d], |x| assert!(x.undo().unwrap()));
        assert_eq!(
            ds[d].field(e, "f"),
            Some(Value::Null),
            "peers {pa} {pb} {pd}: the clear shows"
        );
        assert_eq!(
            ops, 1,
            "peers {pa} {pb} {pd}: the undo writes nothing but itself"
        );
        assert_eq!(converge(&mut ds, e), Some(Value::Null));
    }
}

/// No. 5: a group's plain write undone, a yielding keep written meanwhile by one who never saw
/// it, the group redone. The keep yields to the group's write once the group is on, so it is
/// no rival: the redo shows the group's value, in one operation.
#[test]
fn a_redo_judges_its_rivals_with_its_group_on() {
    for (pa, pd) in [(30, 31), (31, 30)] {
        let (e, mut ds) = start(None, &[pa, pd]);
        let (a, d) = (0, 1);
        ds[d].transact().set_field(e, "f", Value::Int(5)).unwrap();
        ds[d].close_group();
        assert!(ds[d].undo().unwrap());
        ds[a]
            .transact()
            .set_field_yielding(e, "f", Value::Bool(true))
            .unwrap();
        ds[a].close_group();
        let u = ds[a].export_since(&ds[d].version());
        ds[d].import(&u).unwrap();
        assert_eq!(ds[d].field(e, "f"), Some(Value::Bool(true)));
        let ops = ops_of(&mut ds[d], |x| assert!(x.redo().unwrap()));
        assert_eq!(ds[d].field(e, "f"), Some(Value::Int(5)), "peers {pa} {pd}");
        assert_eq!(ops, 1, "peers {pa} {pd}: the redo is one operation");
        assert_eq!(converge(&mut ds, e), Some(Value::Int(5)));
    }
}

/// No. 5 where it decides: the register starts at `Int(2)`; D's group writes `Int(5)` plainly
/// and is undone; a back of the first value crafted by another peer, writing `Int(9)` at a large
/// Lamport time, comes (firm: it names a plain write), and A, who saw it and never saw D's
/// write, keeps `true` yieldingly, which shows. D redoes: A's keep yields to D's write once the
/// group is on, so it is no rival, and the redo puts the group's value back, `Int(5)`, over the
/// crafted back. (Judged with the group off, the keep was a rival, the redo left the register to
/// the rule, and the crafted `Int(9)` showed.)
#[test]
fn a_redo_judges_its_rivals_with_its_group_on_over_a_back() {
    for (pa, pd) in [(30, 31), (31, 30)] {
        let mut o = Doc::new(
            PeerId::new(1).unwrap(),
            DocId::new(7),
            DocOptions::default(),
        );
        let e = o
            .transact()
            .insert_embed(0, &[], InsertMarks::Exact(&[]))
            .unwrap();
        o.close_group();
        let w0 = Id::new(o.peer(), o.version().get(o.peer()));
        o.transact().set_field(e, "f", Value::Int(2)).unwrap();
        o.close_group();
        let snap = o.snapshot();
        let mut ds: Vec<Doc> = [pa, pd]
            .iter()
            .map(|p| {
                Doc::from_snapshot(PeerId::new(*p).unwrap(), DocOptions::default(), &snap).unwrap()
            })
            .collect();
        let (a, d) = (0, 1);
        ds[d].transact().set_field(e, "f", Value::Int(5)).unwrap();
        ds[d].close_group();
        assert!(ds[d].undo().unwrap());
        let back = crafted_back(50, 0, 1_000, e, 9, w0);
        ds[a].import(&back).unwrap();
        ds[a]
            .transact()
            .set_field_yielding(e, "f", Value::Bool(true))
            .unwrap();
        ds[a].close_group();
        let u = ds[a].export_since(&ds[d].version());
        ds[d].import(&u).unwrap();
        assert_eq!(ds[d].field(e, "f"), Some(Value::Bool(true)));
        assert!(ds[d].redo().unwrap());
        assert_eq!(ds[d].field(e, "f"), Some(Value::Int(5)), "peers {pa} {pd}");
        assert_eq!(converge(&mut ds, e), Some(Value::Int(5)));
    }
}

/// Nos. 8 and 9's layout: D's open group writes `Int(5)` plainly; meanwhile B, who never saw it,
/// writes `Int(2)` (the value before the group) later by its clock, and A, who saw B's and not
/// D's, keeps `true` yieldingly. With the group on `Int(2)` shows and D's write, not shown,
/// holds A's keep down; without it the keep shows. Returns D's replica with the group open.
fn held_down(pa: u64, pb: u64, pd: u64) -> (Id, Vec<Doc>) {
    let (e, mut ds) = start(Some(2), &[pa, pb, pd]);
    let (a, b, d) = (0, 1, 2);
    ds[d].transact().set_field(e, "f", Value::Int(5)).unwrap();
    ds[b]
        .transact()
        .insert(1, "bbbbbbbbbb", InsertMarks::Exact(&[]))
        .unwrap();
    ds[b].close_group();
    ds[b].transact().set_field(e, "f", Value::Int(2)).unwrap();
    ds[b].close_group();
    let u = ds[b].export_since(&ds[a].version());
    ds[a].import(&u).unwrap();
    ds[a]
        .transact()
        .set_field_yielding(e, "f", Value::Bool(true))
        .unwrap();
    ds[a].close_group();
    let u = ds[a].export_since(&ds[d].version());
    ds[d].import(&u).unwrap();
    assert_eq!(
        ds[d].field(e, "f"),
        Some(Value::Int(2)),
        "peers {pa} {pb} {pd}"
    );
    (e, ds)
}

/// No. 8: the group's plain write does not show, but holds a yielding keep down; its undo would
/// show the keep, so closing the group makes a step (round 2 compared what shows, `Int(2)`, with
/// the value before the group, `Int(2)`, and joined it to the step before).
#[test]
fn a_group_that_holds_a_yielding_choice_down_has_an_effect() {
    for (pa, pb, pd) in [(30, 31, 32), (32, 31, 30), (31, 30, 32)] {
        let (e, mut ds) = held_down(pa, pb, pd);
        assert!(ds[2].close_group(), "peers {pa} {pb} {pd}: a step");
        assert!(ds[2].undo().unwrap());
        assert_eq!(
            ds[2].field(e, "f"),
            Some(Value::Bool(true)),
            "peers {pa} {pb} {pd}"
        );
        assert_eq!(converge(&mut ds, e), Some(Value::Bool(true)));
    }
}

/// No. 9: read without the open group, the same layout shows the keep, which is what its undo
/// leaves (round 2 read "leave" as what shows with the group on, `Int(2)`).
#[test]
fn read_without_open_group_shows_what_the_undo_leaves() {
    for (pa, pb, pd) in [(30, 31, 32), (32, 31, 30), (31, 30, 32)] {
        let (e, mut ds) = held_down(pa, pb, pd);
        let without = ds[2].read_without_open_group(|x| x.field(e, "f"));
        assert_eq!(without, Some(Value::Bool(true)), "peers {pa} {pb} {pd}");
        assert!(ds[2].close_group());
        assert!(ds[2].undo().unwrap());
        assert_eq!(ds[2].field(e, "f"), without);
    }
}

fn varint(out: &mut Vec<u8>, mut v: u64) {
    loop {
        let b = (v & 0x7f) as u8;
        v >>= 7;
        if v == 0 {
            out.push(b);
            return;
        }
        out.push(b | 0x80);
    }
}

/// A crafted update (FORMAT.md, version 4) of document 7 holding one `FieldBack` (tag 8) of peer
/// `peer` at `counter` and Lamport time `lamport`, writing `Int(value)` into the field `f` of the
/// embed `embed`, naming the choice `of`: what no honest writer of another peer writes.
fn crafted_back(peer: u64, counter: u64, lamport: u64, embed: Id, value: i64, of: Id) -> Vec<u8> {
    let mut peers = vec![embed.peer.get()];
    for p in [peer, of.peer.get()] {
        if !peers.contains(&p) {
            peers.push(p);
        }
    }
    let idx = |p: u64| peers.iter().position(|&x| x == p).unwrap() as u64;
    let mut out = Vec::new();
    out.extend_from_slice(b"RTCU");
    varint(&mut out, 4);
    out.extend_from_slice(&7u64.to_le_bytes());
    varint(&mut out, 0);
    varint(&mut out, 1);
    varint(&mut out, 1);
    out.push(b'f');
    varint(&mut out, peers.len() as u64);
    for &p in &peers {
        varint(&mut out, p);
    }
    varint(&mut out, 1);
    out.push(8);
    varint(&mut out, idx(peer));
    varint(&mut out, counter);
    varint(&mut out, lamport);
    varint(&mut out, idx(embed.peer.get()) + 1);
    varint(&mut out, embed.counter);
    varint(&mut out, 0);
    out.push(3);
    varint(&mut out, ((value << 1) ^ (value >> 63)) as u64);
    varint(&mut out, idx(of.peer.get()) + 1);
    varint(&mut out, of.counter);
    out
}

/// No. 10: a yielding keep, then D's group writes `Int(5)` plainly over it (having seen it), then
/// a back of D's choice crafted by another peer (firm: it names a plain write) comes, which the
/// keep's writer never saw. D's undo turns its choice off, and the back of it is off with it: the
/// keep shows again, everywhere, and the undo writes nothing but itself.
#[test]
fn a_back_of_a_groups_choice_is_off_with_it() {
    for (pa, pd) in [(30, 31), (31, 30)] {
        let (e, mut ds) = start(None, &[pa, pd]);
        let (a, d) = (0, 1);
        ds[a]
            .transact()
            .set_field_yielding(e, "f", Value::Bool(true))
            .unwrap();
        ds[a].close_group();
        let u = ds[a].export_since(&ds[d].version());
        ds[d].import(&u).unwrap();
        let x = Id::new(ds[d].peer(), ds[d].version().get(ds[d].peer()));
        ds[d].transact().set_field(e, "f", Value::Int(5)).unwrap();
        assert!(ds[d].close_group());
        let back = crafted_back(50, 0, 1_000, e, 5, x);
        ds[d].import(&back).unwrap();
        assert_eq!(ds[d].field(e, "f"), Some(Value::Int(5)));
        let ops = ops_of(&mut ds[d], |r| assert!(r.undo().unwrap()));
        assert_eq!(
            ds[d].field(e, "f"),
            Some(Value::Bool(true)),
            "peers {pa} {pd}"
        );
        assert_eq!(
            ops, 1,
            "peers {pa} {pd}: the undo writes nothing but itself"
        );
        assert_eq!(converge(&mut ds, e), Some(Value::Bool(true)));
    }
}

/// No. 3: a yielding keep of A's, a back of it crafted by another peer that writes `Int(9)` (a
/// value the keep never gave: what no honest writer writes) and so shows; then D's group keeps
/// `Int(5)` yieldingly over it, is undone, redone and undone again. The redone group's own
/// choice stands before the redo's first write in its entry; it is never "another's choice in
/// force again", so the second undo puts back what showed before the redo, the back's `Int(9)`,
/// as the first undo did (counted as another's, it would leave the latest choice standing
/// without the group, A's keep).
#[test]
fn a_redone_groups_own_choice_is_not_in_force_again() {
    for (pa, pd) in [(30, 31), (31, 30)] {
        let (e, mut ds) = start(None, &[pa, pd]);
        let (a, d) = (0, 1);
        let y = Id::new(ds[a].peer(), ds[a].version().get(ds[a].peer()));
        ds[a]
            .transact()
            .set_field_yielding(e, "f", Value::Bool(true))
            .unwrap();
        ds[a].close_group();
        let u = ds[a].export_since(&ds[d].version());
        ds[d].import(&u).unwrap();
        let back = crafted_back(50, 0, 1_000, e, 9, y);
        ds[d].import(&back).unwrap();
        ds[a].import(&back).unwrap();
        assert_eq!(ds[d].field(e, "f"), Some(Value::Int(9)));
        ds[d]
            .transact()
            .set_field_yielding(e, "f", Value::Int(5))
            .unwrap();
        assert!(ds[d].close_group());
        assert!(ds[d].undo().unwrap());
        assert_eq!(
            ds[d].field(e, "f"),
            Some(Value::Int(9)),
            "peers {pa} {pd}: undone"
        );
        assert!(ds[d].redo().unwrap());
        assert_eq!(
            ds[d].field(e, "f"),
            Some(Value::Int(5)),
            "peers {pa} {pd}: redone"
        );
        assert!(ds[d].undo().unwrap());
        assert_eq!(
            ds[d].field(e, "f"),
            Some(Value::Int(9)),
            "peers {pa} {pd}: undone again"
        );
        assert_eq!(converge(&mut ds, e), Some(Value::Int(9)));
    }
}

// ----- `undo_and_redo_decide_as_the_rule_reads_now` (round 3's mutant probe, kind `open`) -----

struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
    fn below(&mut self, n: u64) -> u64 {
        self.next() % n
    }
}

fn vals(d: &Doc, es: &[Id]) -> Vec<Option<Value>> {
    es.iter().map(|e| d.field(*e, "home")).collect()
}

#[derive(Default, Debug)]
struct Counts {
    sessions: u64,
    steps_read: u64,
    undone_after_read: u64,
    read_wrong: u64,
    join_with_effect: u64,
    step_without_effect: u64,
    diverged: u64,
}

/// Closes the open group of `d`: reads it first without the open group (`read_without_open_group`),
/// and when the close made a step, sometimes undoes it at once: the undo must show what that
/// reading said, and the redo puts the step back.
fn close(d: &mut Doc, es: &[Id], c: &mut Counts, r: &mut Rng) {
    let with = vals(d, es);
    let without = d.read_without_open_group(|x| vals(x, es));
    let step = d.close_group();
    let effect = with != without;
    c.steps_read += 1;
    if step && !effect {
        c.step_without_effect += 1;
    }
    if !step && effect {
        c.join_with_effect += 1;
    }
    if step && r.below(4) == 0 {
        assert!(d.undo().unwrap());
        c.undone_after_read += 1;
        if vals(d, es) != without {
            c.read_wrong += 1;
        }
        assert!(d.redo().unwrap());
    }
}

/// Random sessions of yielding keeps (`true`) and plain clears (`null`) of a register `home` on
/// one or two embeds, two to five writers, groups of one to three writes, half of them left open
/// across imports, undo, redo, delivery in parts and as batches, reloads.
fn session(seed: u64, c: &mut Counts) {
    let mut r = Rng(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ 0x8EBC_6AF0_9C88_C6E3);
    let embeds = 1 + r.below(2) as usize;
    let mut o = Doc::new(
        PeerId::new(1).unwrap(),
        DocId::new(7),
        DocOptions::default(),
    );
    let mut es = Vec::new();
    for i in 0..embeds {
        es.push(
            o.transact()
                .insert_embed(i, &[("k", Value::Int(0))], InsertMarks::Exact(&[]))
                .unwrap(),
        );
    }
    o.close_group();
    let snap = o.snapshot();
    let n = 2 + r.below(4) as usize;
    let mut ds: Vec<Doc> = (0..n)
        .map(|i| {
            Doc::from_snapshot(
                PeerId::new(30 + i as u64).unwrap(),
                DocOptions::default(),
                &snap,
            )
            .unwrap()
        })
        .collect();
    let mut open = vec![false; n];
    let mut ups: Vec<Vec<u8>> = Vec::new();
    for _ in 0..20 + r.below(60) {
        let who = r.below(n as u64) as usize;
        match r.below(16) {
            0..=6 => {
                let v = ds[who].version();
                {
                    let mut t = ds[who].transact();
                    for _ in 0..1 + r.below(3) {
                        let e = es[r.below(es.len() as u64) as usize];
                        if r.below(10) < 6 {
                            t.set_field_yielding(e, "home", Value::Bool(true)).unwrap();
                        } else {
                            t.set_field(e, "home", Value::Null).unwrap();
                        }
                    }
                }
                if r.below(2) == 0 {
                    open[who] = true;
                } else {
                    open[who] = false;
                    close(&mut ds[who], &es, c, &mut r);
                }
                ups.push(ds[who].export_since(&v));
            }
            a @ 7..=9 => {
                if std::mem::take(&mut open[who]) {
                    close(&mut ds[who], &es, c, &mut r);
                }
                let v = ds[who].version();
                if a == 9 {
                    ds[who].redo().unwrap();
                } else {
                    ds[who].undo().unwrap();
                }
                ups.push(ds[who].export_since(&v));
            }
            10..=12 => {
                for _ in 0..1 + r.below(3) {
                    if !ups.is_empty() {
                        let k = r.below(ups.len() as u64) as usize;
                        ds[who].import(&ups[k]).unwrap();
                    }
                }
            }
            13 => {
                let from = r.below(n as u64) as usize;
                if from != who {
                    let u = ds[from].export_since(&ds[who].version());
                    ds[who].import_batch(&[u.as_slice()]).unwrap();
                }
            }
            _ => {
                if open[who] {
                    if !ups.is_empty() {
                        let k = r.below(ups.len() as u64) as usize;
                        ds[who].import(&ups[k]).unwrap();
                    }
                } else {
                    ds[who].close_group();
                    let s = ds[who].snapshot();
                    let p = ds[who].peer();
                    ds[who] = Doc::from_snapshot(p, DocOptions::default(), &s).unwrap();
                }
            }
        }
    }
    for i in 0..n {
        if std::mem::take(&mut open[i]) {
            close(&mut ds[i], &es, c, &mut r);
        }
    }
    for _ in 0..2 {
        for i in 0..n {
            for j in 0..n {
                if i != j {
                    let u = ds[i].export_since(&ds[j].version());
                    ds[j].import(&u).unwrap();
                }
            }
        }
    }
    let first = vals(&ds[0], &es);
    let loaded = Doc::from_snapshot(
        PeerId::new(90).unwrap(),
        DocOptions::default(),
        &ds[0].snapshot(),
    )
    .unwrap();
    if ds
        .iter()
        .any(|d| vals(d, &es) != first || d.check_invariants().is_err())
        || vals(&loaded, &es) != first
    {
        c.diverged += 1;
    }
    c.sessions += 1;
}

/// The undo of a step made of yielding and plain writes, closed after imports came in while its
/// group was open, shows exactly what `read_without_open_group` said before the close; the
/// replicas converge. (`H9_OPEN_N` sessions, 1,000 by default.) A group whose effect an import
/// took away while it was open is still a step (counted, 0.1.0's `net_effect`, §R3.14).
#[test]
fn undo_and_redo_decide_as_the_rule_reads_now() {
    let n: u64 = std::env::var("H9_OPEN_N")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(1_000);
    let mut c = Counts::default();
    for seed in 1..=n {
        session(seed, &mut c);
    }
    println!("{c:?}");
    assert!(c.undone_after_read > 0, "the probe undid steps");
    assert_eq!(c.read_wrong, 0, "{c:?}");
    assert_eq!(c.join_with_effect, 0, "{c:?}");
    assert_eq!(c.diverged, 0, "{c:?}");
}
