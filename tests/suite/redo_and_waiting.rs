//! Undos and redos of registers and deletions in every order, parameters that go with
//! their values, two operations of one id, what waits for its causes, imports one by one
//! and in a batch, exports, the bounds on undo. (More cases of these, written to break
//! them, are in `tests/adversarial.rs`.)

use iw_crdt::{
    Change, Doc, DocId, DocOptions, Error, Expand, ImportPolicy, InsertMarks, LimitKind, Limits,
    MarkRules, Origin, PeerId, RedoDeletion, Unit, Value, VersionVector,
};

use super::rng::Rng;

const ORDERS: [(u64, u64); 2] = [(1, 2), (2, 1)];

fn options() -> DocOptions {
    DocOptions {
        unit: Unit::Char,
        marks: MarkRules::new(Expand::After),
        ..DocOptions::default()
    }
}

fn peer(p: u64) -> PeerId {
    PeerId::new(p).unwrap()
}

fn new_doc(p: u64) -> Doc {
    Doc::new(peer(p), DocId::new(8), options())
}

fn replica(of: &Doc, p: u64) -> Doc {
    Doc::from_snapshot(peer(p), of.options().clone(), &of.snapshot()).unwrap()
}

fn typed(d: &mut Doc, at: usize, text: &str) {
    d.transact()
        .insert(at, text, InsertMarks::Exact(&[]))
        .unwrap();
}

fn meet(all: &mut [&mut Doc]) {
    for _ in 0..2 {
        for a in 0..all.len() {
            for b in 0..all.len() {
                if a != b {
                    let u = all[a].export_since(&all[b].version());
                    all[b].import(&u).unwrap();
                }
            }
        }
    }
    let first = (all[0].text(), all[0].digest());
    for d in all.iter() {
        d.check_invariants().unwrap();
        assert_eq!((d.text(), d.digest()), first);
    }
}

fn number(d: &Doc) -> Option<Value> {
    d.map_get("m", "k")
}

fn write(d: &mut Doc, v: i64) {
    d.transact().map_set("m", "k", Value::Int(v)).unwrap();
    d.close_group();
}

/// Three changes of one register, each seen before the next, undone in every order
/// and redone in every order: undone it is what it was, redone in the reverse
/// order it is what it was before each undo, and at the end in any order it is the
/// last change.
#[test]
fn every_order_of_undos_and_redos_of_a_register() {
    let orders = [
        [0, 1, 2],
        [0, 2, 1],
        [1, 0, 2],
        [1, 2, 0],
        [2, 0, 1],
        [2, 1, 0],
    ];
    for undone in orders {
        for redone in orders {
            let mut a = new_doc(5);
            a.transact().map_set("m", "k", Value::Int(0)).unwrap();
            a.clear_undo();
            let mut b = replica(&a, 3);
            let mut c = replica(&a, 4);
            write(&mut a, 1);
            meet(&mut [&mut a, &mut b, &mut c]);
            write(&mut b, 2);
            meet(&mut [&mut a, &mut b, &mut c]);
            write(&mut c, 3);
            meet(&mut [&mut a, &mut b, &mut c]);
            let mut shown = vec![number(&a)];
            for k in undone {
                let mut all = [&mut a, &mut b, &mut c];
                assert!(all[k].undo().unwrap());
                meet(&mut all);
                shown.push(number(all[0]));
            }
            assert_eq!(number(&a), Some(Value::Int(0)), "{undone:?}");
            let reverse = redone.iter().eq(undone.iter().rev());
            for (i, k) in redone.into_iter().enumerate() {
                let mut all = [&mut a, &mut b, &mut c];
                assert!(all[k].redo().unwrap());
                meet(&mut all);
                if reverse {
                    assert_eq!(number(all[0]), shown[2 - i], "{undone:?} {redone:?} {i}");
                }
            }
            assert_eq!(number(&a), Some(Value::Int(3)), "{undone:?} {redone:?}");
        }
    }
}

/// Undos that cross (each made without having seen the other): a register shows its
/// latest write that stands, so when every write that followed a value is undone the value
/// shows again, not the other's value, which its writer had taken back (a heading where
/// both had undone). Two and three writers, every
/// order of meeting, both peer orders; a writer whose change is not undone keeps it; a redo
/// after crossing undos shows its own value again.
#[test]
fn undos_that_cross_show_what_was_there_before_both() {
    for (p, q) in [(1u64, 2u64), (2, 1)] {
        // Two: A writes 1, B (having seen it) 2; both undo at once.
        let mut a = new_doc(p);
        a.transact().map_set("m", "k", Value::Int(0)).unwrap();
        a.clear_undo();
        let mut b = replica(&a, q);
        write(&mut a, 1);
        meet(&mut [&mut a, &mut b]);
        write(&mut b, 2);
        meet(&mut [&mut a, &mut b]);
        assert!(a.undo().unwrap());
        assert!(b.undo().unwrap());
        meet(&mut [&mut a, &mut b]);
        assert_eq!(number(&a), Some(Value::Int(0)), "peers {p} {q}");
        assert_eq!(number(&b), Some(Value::Int(0)), "peers {p} {q}");
        // A redoes: its value again; B redoes then: B's, which followed A's.
        assert!(a.redo().unwrap());
        meet(&mut [&mut a, &mut b]);
        assert_eq!(number(&a), Some(Value::Int(1)), "peers {p} {q}");
        assert!(b.redo().unwrap());
        meet(&mut [&mut a, &mut b]);
        assert_eq!(number(&a), Some(Value::Int(2)), "peers {p} {q}");
        // Three: A 1, B 2, C 3, each having seen the one before; A and B undo at once,
        // C does not: 3. Then C undoes too: 0.
        let mut a = new_doc(p);
        a.transact().map_set("m", "k", Value::Int(0)).unwrap();
        a.clear_undo();
        let mut b = replica(&a, q);
        let mut c = replica(&a, 7);
        write(&mut a, 1);
        meet(&mut [&mut a, &mut b, &mut c]);
        write(&mut b, 2);
        meet(&mut [&mut a, &mut b, &mut c]);
        write(&mut c, 3);
        meet(&mut [&mut a, &mut b, &mut c]);
        assert!(a.undo().unwrap());
        assert!(b.undo().unwrap());
        meet(&mut [&mut a, &mut b, &mut c]);
        assert_eq!(number(&a), Some(Value::Int(3)), "peers {p} {q}");
        assert!(c.undo().unwrap());
        meet(&mut [&mut a, &mut b, &mut c]);
        assert_eq!(number(&c), Some(Value::Int(0)), "peers {p} {q}");
        // The undos of B and C cross, A's does not: A's 1 shows (it was there before both).
        let mut a = new_doc(p);
        a.transact().map_set("m", "k", Value::Int(0)).unwrap();
        a.clear_undo();
        let mut b = replica(&a, q);
        let mut c = replica(&a, 7);
        write(&mut a, 1);
        meet(&mut [&mut a, &mut b, &mut c]);
        write(&mut b, 2);
        meet(&mut [&mut a, &mut b, &mut c]);
        write(&mut c, 3);
        meet(&mut [&mut a, &mut b, &mut c]);
        assert!(b.undo().unwrap());
        assert!(c.undo().unwrap());
        meet(&mut [&mut a, &mut b, &mut c]);
        assert_eq!(number(&a), Some(Value::Int(1)), "peers {p} {q}");
        for d in [&a, &b, &c] {
            d.check_invariants().unwrap();
        }
    }
}

/// A group writes a register, another replica's choice of it arrives while the group is
/// open, and the group writes over that: its undo shows the other's choice (what the
/// register shows without the group), not the value before the group's first write, which
/// would put that back over the other's change (found by a random session of an editor on top
/// of the engine: code, another's paragraph, code again in the same group, undone, must not
/// show the quote of before both).
#[test]
fn an_undo_shows_anothers_choice_its_group_wrote_over() {
    for (p, q) in [(1u64, 2u64), (2, 1)] {
        let mut a = new_doc(p);
        a.transact().map_set("m", "k", Value::Int(0)).unwrap();
        a.clear_undo();
        let mut b = replica(&a, q);
        a.transact().map_set("m", "k", Value::Int(1)).unwrap();
        write(&mut b, 2);
        a.import(&b.export_since(&a.version())).unwrap();
        a.transact().map_set("m", "k", Value::Int(3)).unwrap();
        a.close_group();
        assert_eq!(number(&a), Some(Value::Int(3)));
        assert!(a.undo().unwrap());
        meet(&mut [&mut a, &mut b]);
        assert_eq!(number(&a), Some(Value::Int(2)), "peers {p} {q}");
        assert!(a.redo().unwrap());
        meet(&mut [&mut a, &mut b]);
        assert_eq!(number(&a), Some(Value::Int(3)), "peers {p} {q}");
    }
}

/// A redo of a deletion deletes what its undo brought back or only the typist's undo
/// hid, and what is hidden when it is made; what another replica had deleted too and
/// brought back meanwhile goes again (the step repeated, `RedoDeletion::Repeat`) or stays
/// (`RedoDeletion::LeaveRestored`).
#[test]
fn what_a_redone_deletion_deletes() {
    for (p, q) in ORDERS {
        // Hidden at the redo by another deletion, which is taken back later.
        let mut a = new_doc(p);
        typed(&mut a, 0, "abcdef");
        a.clear_undo();
        let mut b = replica(&a, q);
        a.transact().delete(1..3).unwrap();
        a.close_group();
        meet(&mut [&mut a, &mut b]);
        assert!(a.undo().unwrap());
        meet(&mut [&mut a, &mut b]);
        b.transact().delete(1..3).unwrap();
        b.close_group();
        meet(&mut [&mut a, &mut b]);
        assert!(a.redo().unwrap());
        meet(&mut [&mut a, &mut b]);
        assert!(b.undo().unwrap());
        meet(&mut [&mut a, &mut b]);
        assert_eq!(a.text(), "adef", "A's deletion is in force");
        assert!(a.undo().unwrap());
        meet(&mut [&mut a, &mut b]);
        assert_eq!(a.text(), "abcdef");
        // Typed by A, deleted by B, both undone, and redone in either order.
        for undone in ["ab", "ba"] {
            for redone in ["ab", "ba"] {
                let mut a = new_doc(p);
                typed(&mut a, 0, "ad");
                a.clear_undo();
                let mut b = replica(&a, q);
                typed(&mut a, 1, "bc");
                a.close_group();
                meet(&mut [&mut a, &mut b]);
                b.transact().delete(1..3).unwrap();
                b.close_group();
                meet(&mut [&mut a, &mut b]);
                for (order, undo) in [(undone, true), (redone, false)] {
                    for who in order.chars() {
                        let d = if who == 'a' { &mut a } else { &mut b };
                        assert!(if undo { d.undo() } else { d.redo() }.unwrap());
                        meet(&mut [&mut a, &mut b]);
                    }
                    assert_eq!(a.text(), "ad", "{undone} {redone} {undo}");
                }
            }
        }
        // Brought back by another's undo, and not by its own.
        for (how, want) in [
            (RedoDeletion::Repeat, "adef"),
            (RedoDeletion::LeaveRestored, "abcdef"),
        ] {
            let mut a = new_doc(p);
            a.set_redo_deletion(how);
            typed(&mut a, 0, "abcdef");
            a.clear_undo();
            let mut b = replica(&a, q);
            a.transact().delete(1..3).unwrap();
            a.close_group();
            b.transact().delete(1..3).unwrap();
            b.close_group();
            meet(&mut [&mut a, &mut b]);
            assert!(a.undo().unwrap());
            meet(&mut [&mut a, &mut b]);
            assert_eq!(a.text(), "adef");
            assert!(b.undo().unwrap());
            meet(&mut [&mut a, &mut b]);
            assert_eq!(a.text(), "abcdef");
            assert!(a.redo().unwrap());
            meet(&mut [&mut a, &mut b]);
            assert_eq!(a.text(), want, "B brought it back ({how:?})");
        }
    }
}

/// A parameter that was left with its kind, to another's change of the kind, is put back
/// with the kind by that other's undo; left where the undos cross; put back at once
/// where no other's change stands in the kind's place.
#[test]
fn parameters_go_with_what_leads_them() {
    let start = |p: u64| {
        let mut a = new_doc(p);
        a.transact()
            .map_set_all("m", &[("kind", "h".into()), ("level", Value::Int(3))])
            .unwrap();
        a.transact().map_set("m", "other", Value::Int(1)).unwrap();
        a.clear_undo();
        a
    };
    let state = |d: &Doc| (d.map_get("m", "kind"), d.map_get("m", "level"));
    let was = (Some("h".into()), Some(Value::Int(3)));
    for (p, q) in ORDERS {
        for seen in [true, false] {
            for a_first in [true, false] {
                let mut a = start(p);
                let mut b = replica(&a, q);
                a.transact()
                    .map_set_all("m", &[("kind", "h".into()), ("level", Value::Int(2))])
                    .unwrap();
                a.close_group();
                if seen {
                    meet(&mut [&mut a, &mut b]);
                }
                b.transact().map_set("m", "kind", "q".into()).unwrap();
                b.close_group();
                b.transact().map_set("m", "other", Value::Int(2)).unwrap();
                b.close_group();
                meet(&mut [&mut a, &mut b]);
                // (A step of B's about something else puts nothing back.)
                assert!(b.undo().unwrap());
                meet(&mut [&mut a, &mut b]);
                let full = state(&a);
                let mut shown = vec![full.clone()];
                for a_now in [a_first, !a_first] {
                    assert!(if a_now { a.undo() } else { b.undo() }.unwrap());
                    meet(&mut [&mut a, &mut b]);
                    shown.push(state(&a));
                }
                assert_eq!(state(&a), was, "{p} {q} seen {seen} a first {a_first}");
                assert_eq!(a.map_get("m", "other"), Some(Value::Int(1)));
                // And redone, in either order, it is what it was.
                for a_now in [a_first, !a_first] {
                    assert!(if a_now { a.redo() } else { b.redo() }.unwrap());
                    meet(&mut [&mut a, &mut b]);
                }
                assert_eq!(state(&a), full, "{p} {q} seen {seen} a first {a_first}");
            }
        }
        // B's undo put the kind back to what it was, with a later stamp than A's change of it:
        // what shows of A's change is its level, and A's undo takes it back.
        let mut a = start(p);
        let mut b = replica(&a, q);
        for _ in 0..3 {
            b.transact().map_set("m", "kind", "q".into()).unwrap();
            b.close_group();
            b.undo().unwrap();
        }
        a.transact()
            .map_set_all("m", &[("kind", "h".into()), ("level", Value::Int(2))])
            .unwrap();
        a.close_group();
        meet(&mut [&mut a, &mut b]);
        assert_eq!(state(&a), (Some("h".into()), Some(Value::Int(2))));
        assert!(a.undo().unwrap());
        meet(&mut [&mut a, &mut b]);
        assert_eq!(state(&a), was);
    }
}

/// Two operations of one id are refused, whole, where the second meets the first; the
/// same operation again never is, however a run was cut on the way.
#[test]
fn two_operations_of_one_id_are_refused() {
    let mut a = new_doc(1);
    typed(&mut a, 0, "one");
    let stored = a.snapshot();
    let mut b = replica(&a, 2);
    typed(&mut a, 3, " two");
    b.import(&a.export_since(&b.version())).unwrap();
    // The same peer, from the older state.
    let mut again = Doc::from_snapshot(peer(1), options(), &stored).unwrap();
    typed(&mut again, 3, " ten");
    let forked = again.export_since(&VersionVector::new());
    let before = b.snapshot();
    assert!(matches!(b.import(&forked), Err(Error::Conflict(_))));
    assert_eq!(b.snapshot(), before, "nothing changed");
    typed(&mut again, 0, "x");
    let more = again.export_since(&VersionVector::new());
    assert!(matches!(b.import(&more), Err(Error::Conflict(_))));
    assert_eq!(b.text(), "one two");
    // What only waits stands in nobody's way: the operation that is integrated is the one that
    // was there first.
    let (mut since, two, ten) = (VersionVector::new(), &a, &again);
    since.set(peer(1), 3);
    let mut c = Doc::new(peer(3), a.id(), options());
    assert_eq!(c.import(&ten.export_since(&since)).unwrap().pending, 2);
    c.import(&two.export_since(&VersionVector::new())).unwrap();
    // (The "x" after " ten" is nobody else's id.)
    assert_eq!(c.text(), "xone two");
    assert_eq!(c.pending().ops, 0);
    assert!(matches!(c.import(&forked), Err(Error::Conflict(_))));
    c.check_invariants().unwrap();
    // Again, in parts, in any cut: never a conflict.
    let mut e = Doc::new(peer(5), a.id(), options());
    for from in [0u64, 2, 5] {
        since.set(peer(1), from);
        e.import(&a.export_since(&since)).unwrap();
    }
    for from in 0..7u64 {
        since.set(peer(1), from);
        e.import(&a.export_since(&since)).unwrap();
        e.import(&a.snapshot()).unwrap();
    }
    assert_eq!(e.text(), a.text());
    // Floats that are not numbers are equal to themselves.
    let mut f = new_doc(6);
    f.transact()
        .map_set("m", "k", Value::Float(f64::NAN))
        .unwrap();
    let mut g = replica(&f, 7);
    assert_eq!(g.import(&f.snapshot()).unwrap().duplicates, 1);
}

/// In **one** input (an update, a batch) two operations of one id that it integrates and
/// that differ are refused whole, whichever comes first (FORMAT.md, "One operation an id");
/// the parts of one run, cut anywhere, overlapping and repeated in one batch, are one
/// operation and are taken. (Taking such an input, the first kept and the second dropped
/// without a word, would fork replicas that had them in another order.)
#[test]
fn one_input_with_two_operations_of_one_id_is_refused_whole() {
    let mut a = new_doc(1);
    typed(&mut a, 0, "one");
    let stored = a.snapshot();
    typed(&mut a, 3, " two");
    let mut again = Doc::from_snapshot(peer(1), options(), &stored).unwrap();
    typed(&mut again, 3, " ten");
    let (two, ten) = (
        a.export_since(&VersionVector::new()),
        again.export_since(&VersionVector::new()),
    );
    for batch in [[&two, &ten], [&ten, &two]] {
        let mut b = new_doc(2);
        let before = b.snapshot();
        let r = b.import_batch(&[batch[0].as_slice(), batch[1].as_slice()]);
        assert!(matches!(r, Err(Error::Conflict(_))), "{r:?}");
        assert_eq!(b.snapshot(), before, "nothing changed");
    }
    // The same run in parts, overlapping, and again: one operation.
    let mut since = VersionVector::new();
    let mut parts = Vec::new();
    for from in [0u64, 2, 5, 1, 0, 6] {
        since.set(peer(1), from);
        parts.push(a.export_since(&since));
    }
    parts.push(a.snapshot());
    let refs: Vec<&[u8]> = parts.iter().map(|p| p.as_slice()).collect();
    let mut c = new_doc(3);
    c.import_batch(&refs).unwrap();
    assert_eq!(c.text(), "one two");
    c.check_invariants().unwrap();
}

/// Two made-up operations that overlap and say different things wait together; the
/// replica can be loaded again, and what is integrated of them leaves nothing waiting
/// (found by changed input, 1 of 400,000: a replica that could not load its own
/// snapshot). One input that holds them is refused whole, whatever came before it
/// (`one_id_where_one_of_the_two_waits` in `tests/undo_bounds_and_crossings.rs`); in separate
/// inputs they still wait together,
/// and when they wake, one that differs from what was integrated of its id is dropped
/// whole, not cut (a cut made a text of two writers).
#[test]
fn what_overlaps_and_waits_can_be_loaded_again() {
    let update = |ops: &[(u64, &str)]| {
        let mut raw = b"RTCU".to_vec();
        raw.push(1);
        raw.extend_from_slice(&8u64.to_le_bytes());
        raw.extend_from_slice(&[0, 0, 1, 9, ops.len() as u8]);
        for (c, t) in ops {
            raw.extend_from_slice(&[1, 0, *c as u8, *c as u8 + 1, 0, 0, 0, 0, 0, t.len() as u8]);
            raw.extend_from_slice(t.as_bytes());
        }
        raw
    };
    let late = update(&[(4, "abc"), (5, "zz"), (5, "yyy")]);
    let mut d = new_doc(2);
    assert!(matches!(d.import(&late), Err(iw_crdt::Error::Conflict(_))));
    assert_eq!(d.pending().ops, 0);
    for part in [&[(4, "abc")][..], &[(5, "zz")], &[(5, "yyy")]] {
        d.import(&update(part)).unwrap();
    }
    // (Two of one first id wait as one, the longer.)
    assert_eq!(d.pending().ops, 2);
    d.check_invariants().unwrap();
    let mut e = Doc::from_snapshot(peer(3), options(), &d.snapshot()).unwrap();
    assert_eq!(e.pending(), d.pending());
    for x in [&mut d, &mut e] {
        x.import(&update(&[(0, "wxyz")])).unwrap();
        assert_eq!(x.pending().ops, 0);
        x.check_invariants().unwrap();
        // "abc" wakes first (it waits for counter 3, the others for 4): the two that
        // differ from it where their counters meet are dropped whole.
        assert_eq!(x.version().get(peer(9)), 7);
        assert_eq!(x.text(), "wxyzabc");
    }
    assert_eq!(d.digest(), e.digest());
}

/// What waits for an element is integrated when this replica makes it, by an edit,
/// an undo or a redo, as a change set of its own.
#[test]
fn what_waits_for_a_local_edit() {
    // A restarted writer, of whose later typing the others know.
    let mut a = new_doc(1);
    typed(&mut a, 0, "ab");
    let stored = a.snapshot();
    let mut b = replica(&a, 2);
    typed(&mut a, 2, "c");
    b.import(&a.export_since(&b.version())).unwrap();
    typed(&mut b, 3, "X");
    let mut a = Doc::from_snapshot(peer(1), options(), &stored).unwrap();
    let mut since = b.version();
    since.set(peer(2), 0);
    assert_eq!(a.import(&b.export_since(&since)).unwrap().pending, 1);
    a.take_changes();
    // (The same operation made again: the same id.)
    typed(&mut a, 2, "c");
    assert_eq!(a.text(), "abcX");
    assert_eq!(a.pending().ops, 0);
    let sets = a.take_changes();
    assert_eq!(sets.len(), 2);
    assert_eq!(sets[0].origin, Origin::Local);
    assert_eq!(sets[1].origin, Origin::Remote);
    assert!(matches!(
        sets[1].changes[..],
        [Change::Insert { at: 3, .. }]
    ));
    a.check_invariants().unwrap();
    meet(&mut [&mut a, &mut b]);
}

/// What may wait is weighed by what it holds, the same on a replica loaded from a
/// snapshot; a full replica still takes what makes the waiting operations ready.
#[test]
fn what_may_wait_is_weighed_by_what_it_holds() {
    let mut a = new_doc(1);
    typed(&mut a, 0, "start");
    let mut from = Vec::new();
    for k in 0..50 {
        let v = a.version();
        typed(&mut a, 0, &"x".repeat(k + 1));
        from.push(a.export_since(&v));
    }
    let mut d = Doc::new(peer(2), a.id(), options());
    for u in &from {
        d.import(u).unwrap();
    }
    let held = d.pending();
    assert_eq!(held.ops, 50);
    let e = Doc::from_snapshot(peer(3), options(), &d.snapshot()).unwrap();
    assert_eq!(e.pending(), held);
    let full = DocOptions {
        limits: Limits {
            max_pending_bytes: held.bytes,
            max_pending_ops: 50,
            ..Limits::default()
        },
        ..options()
    };
    let mut f = Doc::from_snapshot(peer(4), full.clone(), &d.snapshot()).unwrap();
    let mut other = new_doc(9);
    typed(&mut other, 0, "q");
    let v = other.version();
    typed(&mut other, 0, "r");
    let late = other.export_since(&v);
    assert_eq!(
        f.import(&late).unwrap_err(),
        Error::Limit(LimitKind::PendingOps)
    );
    assert_eq!(f.pending(), held);
    // What waits again is no more than it was; what is ready is taken.
    f.import(&from[7]).unwrap();
    f.import(&from[49]).unwrap();
    let g = f.import(&a.export_since(&VersionVector::new())).unwrap();
    assert!(g.integrated > 0);
    assert_eq!(f.pending().ops, 0);
    assert_eq!(f.text(), a.text());
    f.check_invariants().unwrap();
    let mut h = Doc::from_snapshot(peer(5), full, &d.snapshot()).unwrap();
    assert!(matches!(
        h.import_with(&late, ImportPolicy::RejectIfPending),
        Err(Error::WouldWait { .. })
    ));
}

/// Random histories delivered one operation at a time and all at once: the same
/// document, the same marks, and the changes told turn the text of before into the
/// text of after (deletions and undos are settled once an import).
#[test]
fn one_import_and_many_are_the_same() {
    for seed in 0..60u64 {
        let mut rng = Rng::new(seed);
        let mut a = new_doc(1);
        typed(&mut a, 0, "abcdefghij");
        let mut one = replica(&a, 7);
        let mut many = replica(&a, 8);
        for d in [&mut one, &mut many] {
            d.take_changes();
        }
        let mut text: Vec<char> = one.text().chars().collect();
        for _ in 0..30 {
            let n = a.len();
            let at = rng.below(n + 1);
            let to = (at + rng.below(4)).min(n);
            match rng.below(7) {
                0 | 1 => typed(&mut a, at, "xy"),
                2 | 3 => a.transact().delete(at..to).unwrap(),
                4 => a
                    .transact()
                    .mark(at..to, "bold", Value::Bool(true))
                    .unwrap(),
                5 => {
                    a.undo().unwrap();
                }
                _ => {
                    a.redo().unwrap();
                }
            }
            if rng.chance(0.6) {
                a.close_group();
            }
            if rng.chance(0.5) {
                many.import(&a.export_since(&many.version())).unwrap();
                many.check_invariants().unwrap();
            }
        }
        one.import(&a.export_since(&one.version())).unwrap();
        many.import(&a.export_since(&many.version())).unwrap();
        for d in [&one, &many] {
            d.check_invariants().unwrap();
            d.check_marks_naively().unwrap();
            assert_eq!(d.digest(), a.digest(), "seed {seed}");
        }
        for c in one.take_changes().iter().flat_map(|s| &s.changes) {
            match c {
                Change::Insert { at, content, .. } => {
                    let iw_crdt::Content::Text { text: t, .. } = content else {
                        panic!("text only");
                    };
                    text.splice(*at..*at, t.chars());
                }
                Change::Delete { at, len, .. } => {
                    text.splice(*at..at + len, []);
                }
                _ => {}
            }
        }
        assert_eq!(text.iter().collect::<String>(), one.text(), "seed {seed}");
    }
}

/// An export to any version gives what that replica lacks, few operations and
/// many, also where a run that goes on is at its old place in the log.
#[test]
fn an_export_gives_what_is_lacking() {
    let mut a = new_doc(1);
    typed(&mut a, 0, "run");
    let mut b = replica(&a, 2);
    let mut versions = vec![a.version()];
    let mut rng = Rng::new(4);
    for k in 0..3_000 {
        // Somewhere else each time: an operation of its own.
        let at = rng.below(b.len().saturating_sub(4) + 1);
        typed(&mut b, at, "x");
        if k % 300 == 7 {
            a.import(&b.export_since(&a.version())).unwrap();
            let end = a.len();
            typed(&mut a, end, "y");
            b.import(&a.export_since(&b.version())).unwrap();
            versions.push(b.version());
            let mut half = b.version();
            half.set(peer(2), b.version().get(peer(2)) / 2);
            versions.push(half);
        }
    }
    a.import(&b.export_since(&a.version())).unwrap();
    for v in versions {
        // A replica that has exactly `v`: the operations up to it, from a's log.
        let mut c = Doc::new(peer(9), a.id(), options());
        c.import(&a.export_since(&VersionVector::new())).unwrap();
        let direct = a.export_since(&v);
        assert_eq!((a.export_job(&v))(), direct);
        let mut d = Doc::new(peer(8), a.id(), options());
        let r = d.import(&direct).unwrap();
        // What it gave is everything past `v` and nothing of before it.
        let given: u64 = iw_crdt::update_info(&direct, &Limits::default())
            .unwrap()
            .peers
            .iter()
            .map(|(p, from, to)| {
                assert!(*from >= v.get(*p), "{p}: from {from}, has {}", v.get(*p));
                to - from
            })
            .sum();
        let lacking: u64 = a.version().iter().map(|(p, n)| n - v.get(p).min(n)).sum();
        assert_eq!(given, lacking, "{r:?}");
        assert_eq!(c.digest(), a.digest());
    }
}

/// An undo count past 2^53 cannot be read (a second implementation in JavaScript
/// could not hold it).
#[test]
fn an_undo_count_is_bounded() {
    let update = |count: u64| {
        let mut raw = b"RTCU".to_vec();
        raw.push(1);
        raw.extend_from_slice(&8u64.to_le_bytes());
        // No string, peer 1, two operations: a text "x" and an undo of it.
        raw.extend_from_slice(&[0, 0, 1, 1, 2]);
        raw.extend_from_slice(&[1, 0, 0, 1, 0, 0, 0, 0, 0, 1, b'x']);
        raw.extend_from_slice(&[7, 0, 1, 2, 1, 0, 1]);
        let mut n = count;
        while n >= 0x80 {
            raw.push(n as u8 | 0x80);
            n >>= 7;
        }
        raw.push(n as u8);
        raw
    };
    let most = (1u64 << 53) - 1;
    let mut d = new_doc(2);
    assert!(matches!(d.import(&update(most + 1)), Err(Error::Decode(_))));
    d.import(&update(most)).unwrap();
    assert_eq!(d.text(), "", "odd: off");
    // Nobody can turn it again; nothing breaks.
    let mut owner = Doc::from_snapshot(peer(1), options(), &d.snapshot()).unwrap();
    typed(&mut owner, 0, "y");
    owner.close_group();
    assert!(owner.undo().unwrap());
    assert!(owner.redo().unwrap());
    assert_eq!(owner.text(), "y");
    owner.check_invariants().unwrap();
}

/// A transaction that is abandoned leaves the open group as it was, also what it
/// wrote over in it.
#[test]
fn an_abandoned_transaction_leaves_the_open_group() {
    let mut a = new_doc(1);
    a.transact().map_set("m", "k", Value::Int(0)).unwrap();
    a.clear_undo();
    let mut t = a.transact();
    t.insert(0, "ab", InsertMarks::Exact(&[])).unwrap();
    t.map_set("m", "k", Value::Int(1)).unwrap();
    drop(t);
    let mut t = a.transact();
    for v in 2..6 {
        t.map_set("m", "k", Value::Int(v)).unwrap();
        t.map_set("m", "other", Value::Int(v)).unwrap();
        t.insert(1, "zz", InsertMarks::Exact(&[])).unwrap();
        t.delete(0..1).unwrap();
        t.mark(0..1, "bold", Value::Bool(true)).unwrap();
    }
    t.abort();
    a.check_invariants().unwrap();
    assert_eq!(number(&a), Some(Value::Int(1)));
    assert_eq!(a.map_get("m", "other"), None);
    assert_eq!(a.text(), "ab");
    assert!(a.close_group());
    assert!(a.undo().unwrap());
    assert_eq!(number(&a), Some(Value::Int(0)));
    assert_eq!(a.text(), "");
    assert!(a.redo().unwrap());
    assert_eq!(number(&a), Some(Value::Int(1)));
    assert_eq!(a.text(), "ab");
    assert!(!a.redo().unwrap());
}

/// An undo shows what the register shows without its group: the latest choice that
/// stands, also where that is a choice integrated before the group's first write and a
/// choice integrated since is older. C has B's change (made over A's) before A's own
/// arrives, writes over B's, gets A's and undoes: B's value shows, never A's, which would
/// be put back over B's change of it (found by a random session of an editor on top of the
/// engine: A's code, B's paragraph over it, C's to-do over that; C's undo must not show the
/// code).
#[test]
fn an_undo_shows_the_latest_choice_that_stands_not_only_one_since() {
    let perms = [
        (1u64, 2u64, 3u64),
        (1, 3, 2),
        (2, 1, 3),
        (2, 3, 1),
        (3, 1, 2),
        (3, 2, 1),
    ];
    for (pa, pb, pc) in perms {
        let mut a = new_doc(pa);
        a.transact().map_set("m", "k", Value::Int(0)).unwrap();
        a.clear_undo();
        let mut b = replica(&a, pb);
        let mut c = replica(&a, pc);
        let before = a.version();
        write(&mut a, 1);
        let from_a = a.export_since(&before);
        b.import(&from_a).unwrap();
        let seen = b.version();
        write(&mut b, 2);
        c.import(&b.export_since(&seen)).unwrap();
        assert_eq!(number(&c), Some(Value::Int(2)), "{pa} {pb} {pc}: B's alone");
        write(&mut c, 3);
        c.import(&from_a).unwrap();
        assert_eq!(number(&c), Some(Value::Int(3)), "{pa} {pb} {pc}");
        assert!(c.undo().unwrap());
        assert_eq!(number(&c), Some(Value::Int(2)), "{pa} {pb} {pc}: undone");
        meet(&mut [&mut a, &mut b, &mut c]);
        assert_eq!(number(&a), Some(Value::Int(2)), "{pa} {pb} {pc}: met");
        assert!(c.redo().unwrap());
        meet(&mut [&mut a, &mut b, &mut c]);
        assert_eq!(number(&a), Some(Value::Int(3)), "{pa} {pb} {pc}: redone");
    }
}
