//! Undo and redo of one's own changes, with others typing beside: the cases
//! a collaborative editor must get right, and the bugs of the engines before.

use iw_crdt::{
    Doc, DocId, DocOptions, Expand, InsertMarks, MarkRules, PeerId, RedoDeletion, Unit, Value,
};

fn new_doc(peer: u64) -> Doc {
    Doc::new(
        PeerId::new(peer).unwrap(),
        DocId::new(6),
        DocOptions {
            unit: Unit::Char,
            marks: MarkRules::new(Expand::After).with_key("link", Expand::None),
            ..DocOptions::default()
        },
    )
}

fn replica(from: &Doc, peer: u64) -> Doc {
    Doc::from_snapshot(
        PeerId::new(peer).unwrap(),
        from.options().clone(),
        &from.snapshot(),
    )
    .unwrap()
}

fn start(peer: u64, text: &str) -> Doc {
    let mut d = new_doc(peer);
    d.transact()
        .insert(0, text, InsertMarks::Exact(&[]))
        .unwrap();
    d.clear_undo();
    d
}

fn sync(a: &mut Doc, b: &mut Doc) {
    let va = a.version();
    let vb = b.version();
    let ua = a.export_since(&vb);
    let ub = b.export_since(&va);
    a.import(&ub).unwrap();
    b.import(&ua).unwrap();
    a.check_invariants().unwrap();
    b.check_invariants().unwrap();
    assert_eq!(a.text(), b.text());
}

const ORDERS: [(u64, u64); 2] = [(1, 2), (2, 1)];

#[test]
fn anothers_words_stay() {
    for (p, q) in ORDERS {
        let mut a = start(p, "abc");
        let mut b = replica(&a, q);
        a.transact()
            .insert(1, "AA", InsertMarks::Exact(&[]))
            .unwrap();
        a.close_group();
        sync(&mut a, &mut b);
        b.transact()
            .insert(2, "BB", InsertMarks::Exact(&[]))
            .unwrap();
        sync(&mut a, &mut b);
        assert!(a.undo().unwrap());
        assert_eq!(a.text(), "aBBbc");
        sync(&mut a, &mut b);
        assert_eq!(a.text(), "aBBbc");
        assert!(a.redo().unwrap());
        // What comes back is where it was relative to what others typed: B's
        // words were typed inside A's.
        assert_eq!(a.text(), "aABBAbc");
        sync(&mut a, &mut b);
        b.check_invariants().unwrap();
    }
}

#[test]
fn a_group_is_one_step_and_imports_do_not_end_it() {
    let mut a = start(1, "x");
    let mut b = replica(&a, 2);
    a.transact()
        .insert(1, "1", InsertMarks::Exact(&[]))
        .unwrap();
    b.transact()
        .insert(0, "b", InsertMarks::Exact(&[]))
        .unwrap();
    sync(&mut a, &mut b);
    a.transact()
        .insert(2, "2", InsertMarks::Exact(&[]))
        .unwrap();
    a.transact()
        .insert(0, "0", InsertMarks::Exact(&[]))
        .unwrap();
    // An import in the middle of the group.
    b.transact()
        .insert(0, "B", InsertMarks::Exact(&[]))
        .unwrap();
    sync(&mut a, &mut b);
    assert!(a.close_group());
    assert!(!a.can_redo());
    assert!(a.undo().unwrap());
    assert_eq!(a.text(), "Bbx");
    assert!(a.redo().unwrap());
    assert!(a.undo().unwrap());
    assert!(!a.can_undo());
    assert!(a.can_redo());
}

/// A group the oracle does not count is no step: a split joined again, a
/// mark set and cleared, a field set to the value it has.
#[test]
fn a_group_that_changes_nothing_is_no_step() {
    let mut a = start(1, "abc");
    a.transact()
        .insert(3, "d", InsertMarks::Exact(&[]))
        .unwrap();
    assert!(a.close_group());
    a.transact()
        .insert(0, "z", InsertMarks::Exact(&[]))
        .unwrap();
    a.transact().delete(0..1).unwrap();
    assert!(!a.close_group(), "typed and deleted: nothing");
    a.transact().mark(0..3, "bold", Value::Bool(true)).unwrap();
    a.transact().mark(0..3, "bold", Value::Null).unwrap();
    assert!(!a.close_group(), "set and cleared: nothing");
    a.transact().mark(0..3, "bold", Value::Bool(true)).unwrap();
    assert!(a.close_group(), "a change");
    // A field set to the value it has, and to another.
    let e = a
        .transact()
        .insert_embed(0, &[("k", Value::Int(1))], InsertMarks::Exact(&[]))
        .unwrap();
    a.close_group();
    a.transact().set_field(e, "k", Value::Int(1)).unwrap();
    assert!(!a.close_group());
    a.transact().set_field(e, "k", Value::Int(2)).unwrap();
    assert!(a.close_group());
    // A map entry that is put back.
    a.transact().map_set("m", "a", Value::Int(1)).unwrap();
    a.close_group();
    a.transact().map_set("m", "a", Value::Int(2)).unwrap();
    a.transact().map_set("m", "a", Value::Int(1)).unwrap();
    assert!(!a.close_group());
    // An embed made, changed and deleted again in one group: nothing (the
    // sequential comparison with the oracle, seed 542).
    let f = a
        .transact()
        .insert_embed(0, &[("k", Value::Int(1))], InsertMarks::Exact(&[]))
        .unwrap();
    a.transact().set_field(f, "k", Value::Int(2)).unwrap();
    a.transact().delete(0..1).unwrap();
    assert!(!a.close_group());
    // The undos take the steps that there were, last first.
    assert!(a.undo().unwrap());
    assert_eq!(a.map_get("m", "a"), None, "as it never was written");
    assert!(a.undo().unwrap());
    assert_eq!(a.field(e, "k"), Some(Value::Int(1)));
}

/// A group that writes a register back to the value it showed before the group, over
/// another replica's choice that arrived meanwhile, has an effect: the choice would show
/// without it. It is a step, and its undo shows the other's choice; it is not joined to the
/// step before for its value being the one before the group. (Found by a random session of
/// an editor on top of the engine: A aligns right, B aligns centre, B imports A's right, B
/// aligns left, closing.)
#[test]
fn a_value_written_back_over_anothers_choice_is_a_step() {
    for (pa, pb) in [(1, 2), (2, 1)] {
        let mut a = start(pa, "abc");
        a.transact().map_set("m", "k", Value::from("left")).unwrap();
        a.clear_undo();
        let mut b = replica(&a, pb);
        a.transact()
            .map_set("m", "k", Value::from("right"))
            .unwrap();
        a.close_group();
        b.transact()
            .map_set("m", "k", Value::from("centre"))
            .unwrap();
        b.import(&a.export_since(&b.version())).unwrap();
        b.transact().map_set("m", "k", Value::from("left")).unwrap();
        assert!(b.close_group(), "{pa} {pb}: the group has an effect");
        assert_eq!(b.map_get("m", "k"), Some(Value::from("left")));
        assert!(b.undo().unwrap());
        sync(&mut a, &mut b);
        assert_eq!(b.map_get("m", "k"), Some(Value::from("right")), "{pa} {pb}");
        assert_eq!(a.map_get("m", "k"), Some(Value::from("right")), "{pa} {pb}");
    }
}

/// The local undo stack survives every import, between two undos too, and a batch
/// (an engine that clears it at an import loses a writer's undo whenever another types).
#[test]
fn imports_never_touch_the_stacks() {
    for batch in [false, true] {
        let mut a = start(1, "abcdef");
        let mut b = replica(&a, 2);
        for i in 0..4 {
            a.transact()
                .insert(i * 2, "x", InsertMarks::Exact(&[]))
                .unwrap();
            a.close_group();
        }
        let mut updates = Vec::new();
        for i in 0..3 {
            let v = b.version();
            b.transact()
                .insert(i, "Y", InsertMarks::Exact(&[]))
                .unwrap();
            updates.push(b.export_since(&v));
        }
        // Two undone, updates between.
        a.undo().unwrap();
        if batch {
            let refs: Vec<&[u8]> = updates.iter().map(|u| u.as_slice()).collect();
            a.import_batch(&refs).unwrap();
        } else {
            for u in &updates {
                a.import(u).unwrap();
            }
        }
        a.undo().unwrap();
        assert_eq!(a.text().matches('x').count(), 2);
        assert!(a.redo().unwrap() && a.redo().unwrap());
        assert_eq!(a.text().matches('x').count(), 4);
        a.check_invariants().unwrap();
    }
}

/// Upstream's #1229: A colours, B colours the same text otherwise, A undoes:
/// B's colour stays, and the answer is that a step was undone.
#[test]
fn an_undo_of_a_mark_leaves_anothers_mark() {
    for (p, q) in ORDERS {
        let mut a = start(p, "abcdef");
        let mut b = replica(&a, q);
        a.transact()
            .mark(1..4, "color", Value::from("red"))
            .unwrap();
        a.close_group();
        sync(&mut a, &mut b);
        b.transact()
            .mark(1..4, "color", Value::from("blue"))
            .unwrap();
        b.close_group();
        sync(&mut a, &mut b);
        assert!(a.undo().unwrap(), "a step was undone");
        sync(&mut a, &mut b);
        let m: Vec<Value> = (1..4)
            .map(|i| {
                a.marks_at(i)
                    .unwrap()
                    .get("color")
                    .cloned()
                    .unwrap_or(Value::Null)
            })
            .collect();
        assert_eq!(m, vec![Value::from("blue"); 3]);
        assert!(a.marks_at(0).unwrap().is_empty());
        // And the other undoes its own.
        assert!(b.undo().unwrap());
        assert!(b.marks_at(2).unwrap().is_empty());
        assert!(b.redo().unwrap());
        assert!(!b.marks_at(2).unwrap().is_empty());
    }
}

/// A deletion undone brings the same elements back, whatever others' updates
/// brought or however they arrived (#1297), and once when two undo it.
#[test]
fn a_deletion_comes_back_once() {
    for (p, q) in ORDERS {
        let mut a = start(p, "abcdef");
        let mut b = replica(&a, q);
        a.transact().delete(2..4).unwrap();
        a.close_group();
        sync(&mut a, &mut b);
        b.transact()
            .insert(2, "X", InsertMarks::Exact(&[]))
            .unwrap();
        assert!(a.undo().unwrap());
        assert_eq!(a.text(), "abcdef");
        sync(&mut a, &mut b);
        assert_eq!(a.text(), "abXcdef");
        // Two replicas that deleted the same text undo: back once.
        let mut c = start(p, "abcdef");
        let mut d = replica(&c, q);
        c.transact().delete(2..4).unwrap();
        c.close_group();
        d.transact().delete(2..5).unwrap();
        d.close_group();
        sync(&mut c, &mut d);
        assert_eq!(c.text(), "abf");
        assert!(c.undo().unwrap());
        sync(&mut c, &mut d);
        assert_eq!(c.text(), "abf", "the other's deletion stays");
        assert!(d.undo().unwrap());
        sync(&mut c, &mut d);
        assert_eq!(c.text(), "abcdef");
    }
}

/// A redo of a deletion repeats its step: it deletes again what another replica, which had
/// deleted it too, brought back in between (`RedoDeletion::Repeat`, the default); with
/// `RedoDeletion::LeaveRestored` it deletes again what its undo brought back and nothing another
/// replica brought back (the rule a random session asked for before).
#[test]
fn a_redo_does_not_take_back_what_another_brought_back() {
    for (how, want) in [
        (RedoDeletion::Repeat, "abef"),
        (RedoDeletion::LeaveRestored, "abcdef"),
    ] {
        let mut a = start(1, "abcdef");
        a.set_redo_deletion(how);
        let mut b = replica(&a, 2);
        // Both delete "cd".
        a.transact().delete(2..4).unwrap();
        a.close_group();
        b.transact().delete(2..4).unwrap();
        b.close_group();
        sync(&mut a, &mut b);
        assert_eq!(a.text(), "abef");
        a.undo().unwrap();
        assert_eq!(a.text(), "abef", "the other's deletion holds it");
        b.undo().unwrap();
        sync(&mut a, &mut b);
        assert_eq!(a.text(), "abcdef", "B brought it back");
        assert!(a.redo().unwrap());
        assert_eq!(a.text(), want, "{how:?}");
        sync(&mut a, &mut b);
        assert_eq!(b.text(), want, "{how:?}");
    }
    // And where its undo did bring it back, the redo takes it out again.
    let mut c = start(1, "abcdef");
    c.transact().delete(2..4).unwrap();
    c.close_group();
    c.undo().unwrap();
    assert_eq!(c.text(), "abcdef");
    c.redo().unwrap();
    assert_eq!(c.text(), "abef");
    c.undo().unwrap();
    assert_eq!(c.text(), "abcdef");
    c.redo().unwrap();
    assert_eq!(c.text(), "abef");
    c.check_invariants().unwrap();
}

/// A typed run cut by others' insertions is undone whole (not only a part of the
/// step taken out), restored ones keep their place.
#[test]
fn a_run_cut_into_pieces_is_taken_out_whole() {
    let mut a = start(1, "ab");
    let mut b = replica(&a, 2);
    for c in "hello".chars() {
        let at = a.len() - 1;
        a.transact()
            .insert(at, &c.to_string(), InsertMarks::Exact(&[]))
            .unwrap();
    }
    a.close_group();
    sync(&mut a, &mut b);
    b.transact()
        .insert(3, "B", InsertMarks::Exact(&[]))
        .unwrap();
    b.transact()
        .insert(6, "B", InsertMarks::Exact(&[]))
        .unwrap();
    sync(&mut a, &mut b);
    assert!(a.undo().unwrap());
    let t = a.text();
    assert!(
        !t.contains('h') && !t.contains('l') && t.matches('B').count() == 2,
        "{t}"
    );
    a.check_invariants().unwrap();
    assert!(a.redo().unwrap());
    assert_eq!(a.text().chars().filter(|c| "helo".contains(*c)).count(), 5);
}

/// A group undone and redone many times ends in the state it began in.
#[test]
fn undo_and_redo_cycle() {
    let mut a = start(1, "abc");
    let mut b = replica(&a, 2);
    a.transact()
        .insert(1, "XX", InsertMarks::Exact(&[]))
        .unwrap();
    a.transact().delete(3..4).unwrap();
    a.transact().mark(0..3, "bold", Value::Bool(true)).unwrap();
    a.close_group();
    let state = a.text();
    for _ in 0..6 {
        a.undo().unwrap();
        a.redo().unwrap();
        b.import(&a.export_since(&b.version())).unwrap();
        assert_eq!(a.text(), state);
        assert_eq!(b.text(), state);
    }
    a.check_invariants().unwrap();
}

/// A second undo over a register another replica wrote concurrently.
#[test]
fn an_undo_of_a_field_never_puts_an_old_value_over_a_change() {
    let mut x = new_doc(1);
    x.transact().map_set("m", "a", Value::from("v1")).unwrap();
    x.close_group();
    let mut y = replica(&x, 2);
    let mut z = replica(&x, 3);
    // Z writes it, not seen by Y yet; Y writes it over w1 and undoes.
    z.transact().map_set("m", "a", Value::from("v3")).unwrap();
    y.transact().map_set("m", "a", Value::from("v2")).unwrap();
    y.close_group();
    y.undo().unwrap();
    assert_eq!(y.map_get("m", "a"), Some(Value::from("v1")));
    // Everyone meets. v3 is the largest stamp among the concurrent writes or
    // v1 (Y's undone write was v2 over v1 and its undo wrote v1 again with a
    // larger stamp than v2's): the state is one of the last writes' values.
    let (mut xx, mut yy, mut zz) = (x, y, z);
    for _ in 0..2 {
        let u = xx.export_since(&yy.version());
        yy.import(&u).unwrap();
        let u = yy.export_since(&xx.version());
        xx.import(&u).unwrap();
        let u = zz.export_since(&xx.version());
        xx.import(&u).unwrap();
        let u = xx.export_since(&zz.version());
        zz.import(&u).unwrap();
        yy.import(&zz.export_since(&yy.version())).unwrap();
    }
    let v = xx.map_get("m", "a").unwrap();
    assert_eq!(yy.map_get("m", "a").unwrap(), v);
    assert_eq!(zz.map_get("m", "a").unwrap(), v);
    // X writes v4 over it and undoes: what it showed comes back.
    let before = xx.map_get("m", "a").unwrap();
    xx.transact().map_set("m", "a", Value::from("v4")).unwrap();
    xx.close_group();
    assert!(xx.undo().unwrap());
    assert_eq!(xx.map_get("m", "a").unwrap(), before);
    // And a concurrent write by Z between X's write and its undo is kept.
    xx.transact().map_set("m", "a", Value::from("v5")).unwrap();
    xx.close_group();
    zz.transact().map_set("m", "a", Value::from("v6")).unwrap();
    let u = zz.export_since(&xx.version());
    xx.import(&u).unwrap();
    xx.undo().unwrap();
    let v = xx.map_get("m", "a").unwrap();
    assert!(
        v == Value::from("v5") || v == Value::from("v6"),
        "{v:?}: X's write was replaced by Z's and stays"
    );
    assert_ne!(v, before, "the old value is never put back over Z's change");
}

/// Undo of a field of an embed, and of a field of an embed of the group.
#[test]
fn fields_come_back_with_their_object() {
    let mut a = start(1, "ab");
    let e = a
        .transact()
        .insert_embed(1, &[("k", Value::Int(1))], InsertMarks::Exact(&[]))
        .unwrap();
    a.transact().set_field(e, "k", Value::Int(2)).unwrap();
    a.close_group();
    assert_eq!(a.field(e, "k"), Some(Value::Int(2)));
    a.undo().unwrap();
    assert_eq!(a.embed_count(), 0);
    a.redo().unwrap();
    assert_eq!(a.field(e, "k"), Some(Value::Int(2)));
    a.transact().set_field(e, "k", Value::Int(3)).unwrap();
    a.transact().delete(1..2).unwrap();
    a.close_group();
    a.undo().unwrap();
    assert_eq!(a.embed_count(), 1);
    assert_eq!(a.field(e, "k"), Some(Value::Int(2)));
    // Without the open group: nothing recorded or sent, all put back.
    let v = a.version();
    a.transact()
        .insert(0, "Q", InsertMarks::Exact(&[]))
        .unwrap();
    a.transact().set_field(e, "k", Value::Int(9)).unwrap();
    let seen = a.read_without_open_group(|d| (d.text(), d.field(e, "k")));
    assert_eq!(seen.0, "a\u{FFFC}b");
    assert_eq!(seen.1, Some(Value::Int(2)));
    assert_eq!(a.text(), "Qa\u{FFFC}b");
    assert_eq!(a.field(e, "k"), Some(Value::Int(9)));
    assert_ne!(a.version(), v);
    a.discard_group();
    // Discarded: the last step of the undo stack is the one before it.
    assert!(a.undo().unwrap());
    a.check_invariants().unwrap();
}

/// A redo of typing turns it on again, whole: what another replica's deletion
/// hides stays hidden by that, and shows when that deletion is taken back (a random
/// session, seed 165374).
#[test]
fn a_redo_of_typing_brings_it_back() {
    let mut a = start(1, "abcd");
    let mut b = replica(&a, 2);
    a.transact()
        .insert(2, "XY", InsertMarks::Exact(&[]))
        .unwrap();
    a.close_group();
    sync(&mut a, &mut b);
    // B deletes the typed text, A undoes its typing (nothing it shows changes),
    // B undoes its deletion.
    b.transact().delete(2..4).unwrap();
    b.close_group();
    sync(&mut a, &mut b);
    assert!(a.undo().unwrap());
    assert!(b.undo().unwrap());
    sync(&mut a, &mut b);
    assert_eq!(a.text(), "abcd", "A undid its own typing");
    assert!(a.redo().unwrap());
    assert_eq!(a.text(), "abXYcd", "A's typing again, deleted by nobody");
    // And where its undo does hide it, the redo shows it again.
    let mut c = start(1, "abcd");
    c.transact()
        .insert(2, "XY", InsertMarks::Exact(&[]))
        .unwrap();
    c.close_group();
    c.undo().unwrap();
    c.redo().unwrap();
    assert_eq!(c.text(), "abXYcd");
    c.undo().unwrap();
    c.redo().unwrap();
    assert_eq!(c.text(), "abXYcd");
    // In part: half of it deleted by the other, its other half is shown.
    let mut d = start(1, "abcd");
    let mut e = replica(&d, 2);
    d.transact()
        .insert(2, "WXYZ", InsertMarks::Exact(&[]))
        .unwrap();
    d.close_group();
    sync(&mut d, &mut e);
    e.transact().delete(3..5).unwrap();
    sync(&mut d, &mut e);
    assert_eq!(d.text(), "abWZcd");
    d.undo().unwrap();
    assert_eq!(d.text(), "abcd");
    d.redo().unwrap();
    assert_eq!(d.text(), "abWZcd");
    d.check_invariants().unwrap();
}

/// An undo never brings back a value its own writer has taken back (a random
/// session, seed 137937): A writes a register; B, having seen it, writes over it; A
/// undoes (B's value stays: B wrote since); B undoes: what A wrote and undid
/// does not come back.
#[test]
fn an_undo_never_brings_back_what_its_writer_took_back() {
    for (p, q) in ORDERS {
        let mut a = start(p, "x");
        let e = a
            .transact()
            .insert_embed(0, &[("k", Value::Int(0))], InsertMarks::Exact(&[]))
            .unwrap();
        a.transact().map_set("m", "s", Value::Int(0)).unwrap();
        a.clear_undo();
        let mut b = replica(&a, q);
        a.transact().set_field(e, "k", Value::Int(40)).unwrap();
        a.transact().map_set("m", "s", Value::Int(40)).unwrap();
        a.close_group();
        sync(&mut a, &mut b);
        b.transact().set_field(e, "k", Value::Int(7)).unwrap();
        b.transact().map_set("m", "s", Value::Int(7)).unwrap();
        b.close_group();
        sync(&mut a, &mut b);
        assert!(a.undo().unwrap());
        assert_eq!(a.field(e, "k"), Some(Value::Int(7)), "B's change stays");
        sync(&mut a, &mut b);
        assert!(b.undo().unwrap());
        sync(&mut a, &mut b);
        for d in [&a, &b] {
            assert_ne!(d.field(e, "k"), Some(Value::Int(40)), "{p} {q}");
            assert_ne!(d.map_get("m", "s"), Some(Value::Int(40)));
        }
        assert_eq!(a.field(e, "k"), b.field(e, "k"));
        // Without A's undo, B's undo puts A's value back.
        let mut c = start(p, "x");
        c.transact().map_set("m", "s", Value::Int(0)).unwrap();
        c.clear_undo();
        let mut d = replica(&c, q);
        c.transact().map_set("m", "s", Value::Int(40)).unwrap();
        c.close_group();
        sync(&mut c, &mut d);
        d.transact().map_set("m", "s", Value::Int(7)).unwrap();
        d.close_group();
        d.undo().unwrap();
        assert_eq!(d.map_get("m", "s"), Some(Value::Int(40)));
    }
}

/// A field undone while another replica had deleted its object: the object
/// comes back without it.
#[test]
fn a_field_undone_on_a_deleted_object_is_undone() {
    let mut a = start(1, "xy");
    let e = a
        .transact()
        .insert_embed(1, &[("k", Value::Int(0))], InsertMarks::Exact(&[]))
        .unwrap();
    a.clear_undo();
    let mut b = replica(&a, 2);
    a.transact().set_field(e, "k", Value::Int(1)).unwrap();
    a.close_group();
    b.transact().delete(1..2).unwrap();
    b.close_group();
    sync(&mut a, &mut b);
    assert_eq!(a.embed_count(), 0);
    assert!(a.undo().unwrap());
    sync(&mut a, &mut b);
    assert!(b.undo().unwrap());
    sync(&mut a, &mut b);
    assert_eq!(a.embed_count(), 1);
    assert_eq!(a.field(e, "k"), Some(Value::Int(0)));
    assert_eq!(b.field(e, "k"), Some(Value::Int(0)));
}

/// A group that changes nothing is undone with the step before it: its
/// operations are in force and would keep that step's undo from showing.
#[test]
fn a_group_that_changes_nothing_hides_no_step_below_it() {
    let mut a = start(1, "abc");
    a.transact().mark(0..3, "bold", Value::Bool(true)).unwrap();
    assert!(a.close_group());
    a.transact().mark(0..3, "bold", Value::Null).unwrap();
    a.transact().mark(0..3, "bold", Value::Bool(true)).unwrap();
    assert!(!a.close_group());
    assert!(a.undo().unwrap());
    assert!(a.marks_at(1).unwrap().is_empty(), "the bold is undone");
    assert!(!a.undo().unwrap());
    assert!(a.redo().unwrap());
    assert!(!a.marks_at(1).unwrap().is_empty());
    assert!(!a.redo().unwrap());
    a.check_invariants().unwrap();
    // Text replaced by other elements of the same content, joined by the
    // editor: the step before it is undone whole.
    let mut b = start(1, "xy");
    b.transact()
        .insert(1, "AB", InsertMarks::Exact(&[]))
        .unwrap();
    b.close_group();
    b.transact().delete(1..3).unwrap();
    b.transact()
        .insert(1, "AB", InsertMarks::Exact(&[]))
        .unwrap();
    b.join_group();
    assert!(b.undo().unwrap());
    assert_eq!(b.text(), "xy");
    assert!(b.redo().unwrap());
    assert_eq!(b.text(), "xABy");
    assert!(b.undo().unwrap());
    assert_eq!(b.text(), "xy");
    b.check_invariants().unwrap();
}

/// A group without an effect that joined the step before it keeps the rule of
/// registers for each of the two: what another replica wrote between them
/// stays when they are undone.
#[test]
fn a_joined_group_leaves_what_another_wrote_between() {
    for (p, q) in ORDERS {
        let mut a = start(p, "x");
        a.transact().map_set("m", "s", Value::Int(1)).unwrap();
        a.clear_undo();
        let mut b = replica(&a, q);
        a.transact()
            .insert(1, "y", InsertMarks::Exact(&[]))
            .unwrap();
        a.transact().map_set("m", "s", Value::Int(2)).unwrap();
        assert!(a.close_group());
        sync(&mut a, &mut b);
        b.transact().map_set("m", "s", Value::Int(3)).unwrap();
        b.close_group();
        sync(&mut a, &mut b);
        a.transact().map_set("m", "s", Value::Int(4)).unwrap();
        a.transact().map_set("m", "s", Value::Int(3)).unwrap();
        assert!(!a.close_group(), "no effect: part of the step before it");
        assert!(a.undo().unwrap());
        sync(&mut a, &mut b);
        for d in [&a, &b] {
            assert_eq!(d.text(), "x");
            assert_eq!(d.map_get("m", "s"), Some(Value::Int(3)), "{p} {q}");
        }
        assert!(!a.undo().unwrap());
        assert!(a.redo().unwrap());
        assert_eq!(a.text(), "xy");
        assert_eq!(a.map_get("m", "s"), Some(Value::Int(3)));
        // With nothing between them the first value comes back.
        let mut c = start(p, "x");
        c.transact().map_set("m", "s", Value::Int(1)).unwrap();
        c.clear_undo();
        c.transact().map_set("m", "s", Value::Int(2)).unwrap();
        assert!(c.close_group());
        c.transact().map_set("m", "s", Value::Int(4)).unwrap();
        c.transact().map_set("m", "s", Value::Int(2)).unwrap();
        assert!(!c.close_group());
        assert!(c.undo().unwrap());
        assert_eq!(c.map_get("m", "s"), Some(Value::Int(1)));
        assert!(c.redo().unwrap());
        assert_eq!(c.map_get("m", "s"), Some(Value::Int(2)));
        assert!(c.undo().unwrap());
        assert_eq!(c.map_get("m", "s"), Some(Value::Int(1)));
    }
}

/// Who chose a register's value stays known through an undo that puts it back, and
/// while a group is read as if it had not been made.
#[test]
fn who_chose_a_value_is_known_through_an_undo() {
    let mut a = start(1, "abc");
    assert_eq!(a.map_source("m", "k"), None);
    a.transact().map_set("m", "k", Value::Int(1)).unwrap();
    a.close_group();
    let first = a.map_source("m", "k").unwrap();
    assert_eq!(first.peer, a.peer());
    let mut b = replica(&a, 2);
    assert_eq!(b.map_source("m", "k"), Some(first));
    b.transact().map_set("m", "k", Value::Int(2)).unwrap();
    let second = b.map_source("m", "k").unwrap();
    assert_eq!(second.peer, b.peer());
    let (v, s) = b.read_without_open_group(|d| (d.map_get("m", "k"), d.map_source("m", "k")));
    assert_eq!((v, s), (Some(Value::Int(1)), Some(first)));
    assert_eq!(b.map_source("m", "k"), Some(second));
    b.close_group();
    sync(&mut a, &mut b);
    assert_eq!(a.map_source("m", "k"), Some(second));
    assert!(b.undo().unwrap());
    sync(&mut a, &mut b);
    for d in [&a, &b] {
        assert_eq!(d.map_get("m", "k"), Some(Value::Int(1)));
        assert_eq!(d.map_source("m", "k"), Some(first));
    }
    // An entry nobody had written before is nobody's again.
    a.transact().map_set("m", "n", Value::Int(3)).unwrap();
    a.close_group();
    assert!(a.undo().unwrap());
    assert_eq!(a.map_get("m", "n"), None);
    assert_eq!(a.map_source("m", "n"), None);
}

/// Two undos that crossed can show a value whose writer had withdrawn it (README,
/// "Limits"): an undo of what came after shows what was shown (a random session, seed 47775).
#[test]
fn an_undo_shows_what_was_shown_also_after_undos_that_crossed() {
    for (p, q) in ORDERS {
        let mut a = start(p, "abc");
        let mut b = replica(&a, q);
        let set = |d: &mut Doc, v: i64| {
            d.transact().map_set("m", "k", Value::Int(v)).unwrap();
            d.close_group();
        };
        let get = |d: &Doc| d.map_get("m", "k");
        set(&mut a, 1);
        set(&mut b, 2);
        set(&mut b, 3);
        // B has A's choice, undoes its own last and shows A's; A has not seen that
        // and undoes its own.
        let v = b.version();
        b.import(&a.export_since(&v)).unwrap();
        assert!(b.undo().unwrap());
        assert!(a.undo().unwrap());
        sync(&mut a, &mut b);
        let shown = get(&a);
        assert_eq!(shown, get(&b));
        // Whatever that left, what A does now and undoes leaves it so.
        set(&mut a, 9);
        assert!(a.undo().unwrap());
        assert_eq!(get(&a), shown, "peers {p} and {q}");
        assert!(a.redo().unwrap());
        assert_eq!(get(&a), Some(Value::Int(9)));
        assert!(a.undo().unwrap());
        assert_eq!(get(&a), shown);
        sync(&mut a, &mut b);
        assert_eq!(get(&b), shown);
    }
}

// ----- the history is bounded ------------------------------------------------------------

fn bounded(peer: u64, steps: usize, bytes: usize) -> Doc {
    Doc::new(
        PeerId::new(peer).unwrap(),
        DocId::new(6),
        DocOptions {
            unit: Unit::Char,
            undo: iw_crdt::UndoLimits { steps, bytes },
            ..DocOptions::default()
        },
    )
}

/// At most `steps` steps are kept, the oldest going first; an undo past them does nothing,
/// and what the steps that went did stays. A redo puts its step back among those kept.
#[test]
fn the_oldest_steps_go_first_and_an_undo_past_them_does_nothing() {
    let mut d = bounded(1, 3, usize::MAX);
    for (i, w) in ["one ", "two ", "three ", "four ", "five "]
        .iter()
        .enumerate()
    {
        let at = d.len();
        d.transact().insert(at, w, InsertMarks::Exact(&[])).unwrap();
        d.close_group();
        assert_eq!(d.stats().undo_steps, (i + 1).min(3));
    }
    assert_eq!(d.stats().undo_dropped, 2);
    for _ in 0..3 {
        assert!(d.undo().unwrap());
    }
    assert_eq!(d.text(), "one two ");
    assert!(!d.can_undo());
    assert!(!d.undo().unwrap(), "past the bound an undo does nothing");
    assert_eq!(d.text(), "one two ");
    assert!(d.redo().unwrap());
    assert_eq!(d.text(), "one two three ");
    assert!(d.undo().unwrap());
    assert_eq!(d.text(), "one two ");
    d.check_invariants().unwrap();
}

/// About `bytes` bytes of steps are kept, the newest whatever it holds; with no step kept
/// (`steps` 0) an undo does nothing. The default keeps 1,000 steps.
#[test]
fn the_bytes_of_the_history_are_bounded_and_the_newest_step_is_kept() {
    let mut d = bounded(1, 1000, 2_000);
    d.transact()
        .insert(0, "abc", InsertMarks::Exact(&[]))
        .unwrap();
    d.clear_undo();
    let mut embeds = Vec::new();
    for _ in 0..40 {
        let at = d.len();
        embeds.push(
            d.transact()
                .insert_embed(at, &[("n", Value::Int(0))], InsertMarks::Exact(&[]))
                .unwrap(),
        );
    }
    d.clear_undo();
    // A step of forty register writes (several kilobytes): the newest, kept alone.
    {
        let mut t = d.transact();
        for e in &embeds {
            t.set_field(*e, "n", Value::Int(1)).unwrap();
        }
    }
    d.close_group();
    assert_eq!(d.stats().undo_steps, 1);
    assert!(d.stats().undo_bytes > 2_000, "{:?}", d.stats());
    let at = d.len();
    d.transact()
        .insert(at, "x", InsertMarks::Exact(&[]))
        .unwrap();
    d.close_group();
    assert_eq!(
        d.stats().undo_steps,
        1,
        "the large step went: {:?}",
        d.stats()
    );
    assert!(d.undo().unwrap());
    assert!(!d.undo().unwrap());
    assert_eq!(d.field(embeds[0], "n"), Some(Value::Int(1)));
    let mut none = bounded(2, 0, usize::MAX);
    none.transact()
        .insert(0, "abc", InsertMarks::Exact(&[]))
        .unwrap();
    none.close_group();
    assert!(!none.undo().unwrap());
    assert_eq!(none.text(), "abc");
    assert_eq!(DocOptions::default().undo.steps, 1000);
}

/// What a step of typing holds: a word typed and its group closed, ten thousand times,
/// about 56 bytes a step in the history (it was about 810 before the history was made
/// smaller), and never more than the bound.
#[test]
fn a_word_typed_is_a_small_step() {
    let mut d = bounded(1, 100_000, usize::MAX);
    for _ in 0..10_000 {
        let at = d.len();
        d.transact()
            .insert(at, "word ", InsertMarks::Exact(&[]))
            .unwrap();
        d.close_group();
    }
    let s = d.stats();
    assert_eq!(s.undo_steps, 10_000);
    let per = s.undo_bytes / s.undo_steps;
    println!(
        "{} bytes a step ({} steps, {} bytes)",
        per, s.undo_steps, s.undo_bytes
    );
    assert!(per <= 64, "{per} bytes a step");
    let mut kept = bounded(1, 1000, usize::MAX);
    for _ in 0..10_000 {
        let at = kept.len();
        kept.transact()
            .insert(at, "word ", InsertMarks::Exact(&[]))
            .unwrap();
        kept.close_group();
    }
    assert_eq!(kept.stats().undo_steps, 1000);
    assert_eq!(kept.stats().undo_dropped, 9000);
}

/// `undo_keeping`: the entries the caller keeps stay in force (not withdrawn, nothing put back),
/// everything else of the step is undone; the redo leaves them, an undo of the step redone
/// asks again.
#[test]
fn an_undo_keeps_what_the_caller_keeps() {
    let mut a = new_doc(1);
    {
        let mut t = a.transact();
        t.map_set("box", "there", Value::Bool(true)).unwrap();
        t.map_set("box", "label", Value::Str("mine".into()))
            .unwrap();
    }
    a.close_group();
    let keep = |_: &Doc, map: &str, key: &str| map == "box" && key == "there";
    assert!(a.undo_keeping(keep).unwrap());
    assert_eq!(a.map_get("box", "there"), Some(Value::Bool(true)));
    assert_eq!(a.map_get("box", "label"), None);
    let mut b = replica(&a, 2);
    assert_eq!(b.map_get("box", "there"), Some(Value::Bool(true)));
    assert!(a.redo().unwrap());
    assert_eq!(a.map_get("box", "label"), Some(Value::Str("mine".into())));
    // Undone again, keeping nothing: both go.
    assert!(a.undo().unwrap());
    assert_eq!(a.map_get("box", "there"), None);
    assert_eq!(a.map_get("box", "label"), None);
    b.import(&a.export_since(&b.version())).unwrap();
    assert_eq!(b.map_get("box", "there"), None);
    assert!(a.redo().unwrap());
    assert_eq!(a.map_get("box", "there"), Some(Value::Bool(true)));
    a.check_invariants().unwrap();
}

/// `map_choices`: who chose what of an entry, whether withdrawn, the same on every replica
/// whatever arrived first; an undo's own write is no choice.
#[test]
fn map_choices_say_who_chose_what() {
    let mut a = new_doc(2);
    let mut b = replica(&a, 1);
    a.transact()
        .map_set("box", "there", Value::Bool(true))
        .unwrap();
    a.close_group();
    b.transact()
        .map_set("box", "there", Value::Bool(false))
        .unwrap();
    b.close_group();
    assert!(a.undo().unwrap());
    let (ua, ub) = (a.export_since(&b.version()), b.export_since(&a.version()));
    a.import(&ub).unwrap();
    b.import(&ua).unwrap();
    let choices = a.map_choices("box", "there");
    assert_eq!(choices, b.map_choices("box", "there"));
    let got: Vec<(u64, Value, bool)> = choices
        .iter()
        .map(|c| (c.id.peer.get(), c.value.clone(), c.withdrawn))
        .collect();
    assert_eq!(
        got,
        [(1, Value::Bool(false), false), (2, Value::Bool(true), true)]
    );
    assert!(a.map_choices("box", "nothing").is_empty());
    // The depths of the histories.
    assert_eq!(
        (a.undo_steps(), a.redo_steps(), a.undo_dropped()),
        (0, 1, 0)
    );
    assert_eq!((b.undo_steps(), b.redo_steps()), (1, 0));
}
