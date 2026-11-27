//! Marks: every expand rule at both edges, in both orders of peers; what
//! undoes and redoes and deletes do to formatting others typed beside.

use iw_crdt::{
    Chunk, Doc, DocId, DocOptions, Expand, Id, InsertMarks, MarkRules, PeerId, Reach, Unit, Value,
};

fn rules() -> MarkRules {
    MarkRules::new(Expand::After)
        .with_key("link", Expand::None)
        .with_prefix("comment:", Expand::None)
        .with_key("before", Expand::Before)
        .with_key("both", Expand::Both)
}

fn new_doc(peer: u64) -> Doc {
    Doc::new(
        PeerId::new(peer).unwrap(),
        DocId::new(5),
        DocOptions {
            unit: Unit::Char,
            marks: rules(),
            ..DocOptions::default()
        },
    )
}

/// Two replicas of one document "text", peers in either order.
fn pair(order: (u64, u64), text: &str) -> (Doc, Doc) {
    let mut a = new_doc(order.0);
    a.transact()
        .insert(0, text, InsertMarks::Exact(&[]))
        .unwrap();
    a.clear_undo();
    let b = Doc::from_snapshot(
        PeerId::new(order.1).unwrap(),
        a.options().clone(),
        &a.snapshot(),
    )
    .unwrap();
    (a, b)
}

fn meet(a: &mut Doc, b: &mut Doc) {
    let va = a.version();
    let vb = b.version();
    let ua = a.export_since(&vb);
    let ub = b.export_since(&va);
    a.import(&ub).unwrap();
    b.import(&ua).unwrap();
    assert_eq!(a.version(), b.version());
    a.check_invariants().unwrap();
    b.check_invariants().unwrap();
    assert_eq!(marks_of(a), marks_of(b), "the replicas differ");
}

/// Each visible character with its marks.
fn marks_of(d: &Doc) -> Vec<(char, Vec<(String, Value)>)> {
    let mut out = Vec::new();
    for c in d.chunks() {
        match c {
            Chunk::Text { text, marks, .. } => {
                let m: Vec<(String, Value)> = marks
                    .iter()
                    .map(|(k, v)| (k.to_string(), v.clone()))
                    .collect();
                for ch in text.chars() {
                    out.push((ch, m.clone()));
                }
            }
            Chunk::Embed { .. } => out.push(('\u{FFFC}', Vec::new())),
        }
    }
    out
}

/// The characters that carry `key`.
fn marked(d: &Doc, key: &str) -> String {
    marks_of(d)
        .into_iter()
        .filter(|(_, m)| m.iter().any(|(k, _)| k == key))
        .map(|(c, _)| c)
        .collect()
}

const ORDERS: [(u64, u64); 2] = [(1, 2), (2, 1)];

#[test]
fn bold_grows_over_typing_at_its_end_never_at_its_start() {
    for o in ORDERS {
        let (mut a, mut b) = pair(o, "abc");
        a.transact().mark(0..3, "bold", Value::Bool(true)).unwrap();
        b.transact()
            .insert(3, "Z", InsertMarks::Exact(&[]))
            .unwrap();
        b.transact()
            .insert(0, "Y", InsertMarks::Exact(&[]))
            .unwrap();
        meet(&mut a, &mut b);
        assert_eq!(a.text(), "YabcZ");
        assert_eq!(marked(&a, "bold"), "abcZ", "{o:?}");
    }
}

#[test]
fn a_link_and_a_comment_never_take_a_collaborators_character_at_an_edge() {
    for o in ORDERS {
        for key in ["link", "comment:7"] {
            let (mut a, mut b) = pair(o, "abc");
            a.transact().mark(0..3, key, Value::from("u")).unwrap();
            b.transact()
                .insert(3, "Z", InsertMarks::Exact(&[]))
                .unwrap();
            b.transact()
                .insert(0, "Y", InsertMarks::Exact(&[]))
                .unwrap();
            b.transact()
                .insert(2, "I", InsertMarks::Exact(&[]))
                .unwrap();
            meet(&mut a, &mut b);
            assert_eq!(a.text(), "YaIbcZ");
            // Strictly inside takes it, the edges do not.
            assert_eq!(marked(&a, key), "aIbc", "{key} {o:?}");
        }
    }
}

#[test]
fn the_other_rules() {
    for o in ORDERS {
        let (mut a, mut b) = pair(o, "abc");
        a.transact()
            .mark(0..3, "before", Value::from(1i64))
            .unwrap();
        a.transact().mark(0..3, "both", Value::from(1i64)).unwrap();
        b.transact()
            .insert(3, "Z", InsertMarks::Exact(&[]))
            .unwrap();
        b.transact()
            .insert(0, "Y", InsertMarks::Exact(&[]))
            .unwrap();
        meet(&mut a, &mut b);
        assert_eq!(marked(&a, "before"), "Yabc");
        assert_eq!(marked(&a, "both"), "YabcZ");
    }
}

#[test]
fn typing_after_seeing_a_mark_carries_what_the_writer_chose() {
    for o in ORDERS {
        let (mut a, mut b) = pair(o, "abc");
        a.transact().mark(0..3, "bold", Value::Bool(true)).unwrap();
        meet(&mut a, &mut b);
        // Continues bold: an editor gives it; inside a link too.
        b.transact().insert(3, "Z", InsertMarks::Inherit).unwrap();
        b.transact()
            .insert(3, "P", InsertMarks::Exact(&[]))
            .unwrap();
        meet(&mut a, &mut b);
        assert_eq!(a.text(), "abcPZ");
        assert_eq!(marked(&a, "bold"), "abcZ", "{o:?}");
    }
}

#[test]
fn two_colours_the_later_stamp_on_every_replica() {
    for o in ORDERS {
        let (mut a, mut b) = pair(o, "abc");
        a.transact()
            .mark(0..3, "color", Value::from("red"))
            .unwrap();
        b.transact()
            .mark(0..3, "color", Value::from("blue"))
            .unwrap();
        meet(&mut a, &mut b);
        let m = marks_of(&a);
        assert!(
            m.iter().all(|(_, m)| m.len() == 1 && m[0].1 == m[0].1),
            "{m:?}"
        );
        // The larger stamp: equal Lamport times, so the larger peer.
        let want = if o.0 > o.1 { "red" } else { "blue" };
        assert_eq!(m[0].1[0].1, Value::from(want), "{o:?}");
    }
}

#[test]
fn a_deletion_beside_formatting_takes_none_of_it() {
    for o in ORDERS {
        let (mut a, mut b) = pair(o, "abcdef");
        a.transact().mark(2..4, "bold", Value::Bool(true)).unwrap();
        b.transact().delete(2..4).unwrap();
        b.transact()
            .insert(2, "X", InsertMarks::Exact(&[]))
            .unwrap();
        meet(&mut a, &mut b);
        assert_eq!(a.text(), "abXef");
        // The deleted text's formatting does not reach the new text.
        assert_eq!(marked(&a, "bold"), "", "{o:?}");
        // And formatting typed beside a deletion stays on its own text.
        let (mut c, mut d) = pair(o, "abcdef");
        c.transact()
            .insert(2, "Q", InsertMarks::Exact(&[("bold", Value::Bool(true))]))
            .unwrap();
        d.transact().delete(2..4).unwrap();
        meet(&mut c, &mut d);
        assert_eq!(c.text(), "abQef");
        assert_eq!(marked(&c, "bold"), "Q");
    }
}

/// Typing that agreed with a mark it saw is not changed by
/// that mark's undo or redo.
#[test]
fn a_writers_choice_stands_whatever_another_undoes_or_redoes() {
    for o in ORDERS {
        // A: an undo of an unbold does not re-bold text typed plain after it.
        let (mut a, mut b) = pair(o, "abc");
        a.transact().mark(0..3, "bold", Value::Bool(true)).unwrap();
        a.close_group();
        a.transact().mark(0..3, "bold", Value::Null).unwrap();
        meet(&mut a, &mut b);
        b.transact()
            .insert(3, "Y", InsertMarks::Exact(&[]))
            .unwrap();
        meet(&mut a, &mut b);
        a.undo().unwrap();
        meet(&mut a, &mut b);
        assert_eq!(a.text(), "abcY");
        assert_eq!(marked(&a, "bold"), "abc", "A, {o:?}");
        // B: a redo of a bold does not bold text typed while it was undone.
        let (mut a, mut b) = pair(o, "abc");
        a.transact().mark(0..3, "bold", Value::Bool(true)).unwrap();
        a.close_group();
        a.undo().unwrap();
        meet(&mut a, &mut b);
        b.transact()
            .insert(3, "Y", InsertMarks::Exact(&[]))
            .unwrap();
        meet(&mut a, &mut b);
        a.redo().unwrap();
        meet(&mut a, &mut b);
        assert_eq!(marked(&a, "bold"), "abc", "B, {o:?}");
        // C: B continues A's bold; A undoes it; B's typing keeps its bold.
        let (mut a, mut b) = pair(o, "abc");
        a.transact().mark(0..3, "bold", Value::Bool(true)).unwrap();
        a.close_group();
        meet(&mut a, &mut b);
        b.transact().insert(3, "Y", InsertMarks::Inherit).unwrap();
        meet(&mut a, &mut b);
        a.undo().unwrap();
        meet(&mut a, &mut b);
        assert_eq!(marked(&a, "bold"), "Y", "C, {o:?}");
    }
}

/// The id of a set of marks changes when an undo changes
/// what it reads as.
#[test]
fn mark_set_ids_follow_the_content() {
    let (mut a, _) = pair((1, 2), "abc");
    let plain = a.marks_at(0).unwrap().set();
    a.transact().mark(0..3, "bold", Value::Bool(true)).unwrap();
    a.close_group();
    let bold = a.marks_at(0).unwrap().set();
    assert_ne!(plain, bold);
    a.undo().unwrap();
    // The same marks need not have the same id; other marks never do.
    assert!(a.marks_at(0).unwrap().is_empty());
    assert_ne!(a.marks_at(0).unwrap().set(), bold);
    a.redo().unwrap();
    assert!(!a.marks_at(0).unwrap().is_empty());
    assert_ne!(a.marks_at(0).unwrap().set(), plain);
    a.check_invariants().unwrap();
}

/// No mark grows over an embed inserted at its edge, nor over the text after it:
/// a block somebody adds after a paragraph that is bold all over is not bold.
#[test]
fn no_mark_grows_over_an_embed() {
    for o in ORDERS {
        for reach in [Reach::Inside, Reach::Seen] {
            let (mut a, mut b) = pair_with(rules().with_reach(reach), o, "abc");
            for key in ["bold", "both", "before", "link"] {
                a.transact().mark(0..3, key, Value::Bool(true)).unwrap();
            }
            // After the range (with text typed at its end before it, which grows),
            // and before it.
            b.transact()
                .insert(3, "Z", InsertMarks::Exact(&[]))
                .unwrap();
            b.transact()
                .insert_embed(4, &[], InsertMarks::Exact(&[]))
                .unwrap();
            b.transact()
                .insert(5, "new", InsertMarks::Exact(&[]))
                .unwrap();
            b.transact()
                .insert_embed(0, &[], InsertMarks::Exact(&[]))
                .unwrap();
            b.transact()
                .insert(0, "old", InsertMarks::Exact(&[]))
                .unwrap();
            meet(&mut a, &mut b);
            assert_eq!(a.text(), "old\u{FFFC}abcZ\u{FFFC}new");
            assert_eq!(marked(&a, "bold"), "abcZ", "{o:?} {reach:?}");
            assert_eq!(marked(&a, "both"), "abcZ", "{o:?} {reach:?}");
            assert_eq!(marked(&a, "before"), "abc", "{o:?} {reach:?}");
            assert_eq!(marked(&a, "link"), "abc", "{o:?} {reach:?}");
            assert!(a.marks_at(3).unwrap().is_empty());
            assert!(a.marks_at(8).unwrap().is_empty());
        }
    }
}

/// Strictly inside a range an embed takes the mark, and one in the range when the
/// mark was set carries it, as a character does.
#[test]
fn an_embed_is_covered_as_a_character_is() {
    for o in ORDERS {
        // Inserted strictly inside a concurrent range, with text after it.
        let (mut a, mut b) = pair(o, "abcdef");
        a.transact().mark(0..6, "bold", Value::Bool(true)).unwrap();
        b.transact()
            .insert_embed(3, &[], InsertMarks::Exact(&[]))
            .unwrap();
        b.transact()
            .insert(4, "X", InsertMarks::Exact(&[]))
            .unwrap();
        meet(&mut a, &mut b);
        assert_eq!(a.text(), "abc\u{FFFC}Xdef");
        assert_eq!(marked(&a, "bold"), "abcXdef", "{o:?}");
        assert!(!a.marks_at(3).unwrap().is_empty());
        // In the range when the mark was set: text typed after it at the range's
        // end grows a bold, and does not grow a link.
        let (mut a, mut b) = pair(o, "abc");
        a.transact()
            .insert_embed(3, &[], InsertMarks::Exact(&[]))
            .unwrap();
        meet(&mut a, &mut b);
        a.transact().mark(0..4, "bold", Value::Bool(true)).unwrap();
        a.transact().mark(0..4, "link", Value::Bool(true)).unwrap();
        b.transact()
            .insert(4, "X", InsertMarks::Exact(&[]))
            .unwrap();
        meet(&mut a, &mut b);
        assert_eq!(a.text(), "abc\u{FFFC}X");
        assert_eq!(marked(&a, "bold"), "abcX");
        assert_eq!(marked(&a, "link"), "abc");
    }
}

/// What is strictly inside a range takes the mark, under every rule, whatever
/// stands beside it: a line break, a deleted character, one an undo brings
/// back.
#[test]
fn what_is_strictly_inside_takes_the_mark() {
    for o in ORDERS {
        for key in ["bold", "link", "comment:1", "before", "both"] {
            let (mut a, mut b) = pair(o, "ab\ncdef");
            // "c" is deleted by A, who marks "b", the line break, "d" and "e".
            a.transact().delete(3..4).unwrap();
            a.close_group();
            b.transact()
                .insert(3, "L", InsertMarks::Exact(&[]))
                .unwrap();
            b.transact()
                .insert(5, "C", InsertMarks::Exact(&[]))
                .unwrap();
            a.transact().mark(1..5, key, Value::Bool(true)).unwrap();
            a.close_group();
            meet(&mut a, &mut b);
            assert_eq!(a.text(), "ab\nLCdef", "{o:?}");
            assert_eq!(marked(&a, key), "b\nLCde", "{key} {o:?}");
            // A takes the mark and the deletion back, B sets the mark in its
            // stead before it knows of either: "c" comes back inside it.
            let (mut a, mut b) = pair(o, "abcdef");
            a.transact().delete(2..3).unwrap();
            a.close_group();
            meet(&mut a, &mut b);
            b.transact().mark(1..4, key, Value::Bool(true)).unwrap();
            a.undo().unwrap();
            meet(&mut a, &mut b);
            assert_eq!(a.text(), "abcdef");
            assert_eq!(marked(&a, key), "bcde", "{key} {o:?}");
        }
    }
}

/// A link's edge is where its last visible character is: what is typed after
/// it does not take it because a deleted character of the range stands beyond.
#[test]
fn a_deleted_character_at_the_edge_is_no_inside() {
    for o in ORDERS {
        let (mut a, mut b) = pair(o, "abcd");
        a.transact().mark(0..3, "link", Value::Bool(true)).unwrap();
        // B deletes "c" and types after "b", not having seen the link.
        b.transact().delete(2..3).unwrap();
        b.transact()
            .insert(2, "X", InsertMarks::Exact(&[]))
            .unwrap();
        meet(&mut a, &mut b);
        assert_eq!(a.text(), "abXd");
        assert_eq!(marked(&a, "link"), "ab", "{o:?}");
    }
}

fn pair_with(rules: MarkRules, (p, q): (u64, u64), text: &str) -> (Doc, Doc) {
    let o = DocOptions {
        unit: Unit::Char,
        marks: rules,
        ..DocOptions::default()
    };
    let mut a = Doc::new(PeerId::new(p).unwrap(), DocId::new(5), o.clone());
    a.transact()
        .insert(0, text, InsertMarks::Exact(&[]))
        .unwrap();
    a.clear_undo();
    let b = Doc::from_snapshot(PeerId::new(q).unwrap(), o, &a.snapshot()).unwrap();
    (a, b)
}

/// `with_stop`: a mark set over the character covers it, and nothing grows or
/// reaches through it; what is typed on either side of it by itself does.
#[test]
fn a_stop_character_stops_a_mark() {
    for o in ORDERS {
        let (mut a, mut b) = pair_with(rules().with_stop('\n'), o, "abc\ndef");
        a.transact().mark(0..4, "bold", Value::Bool(true)).unwrap();
        b.transact()
            .insert(4, "X", InsertMarks::Exact(&[]))
            .unwrap();
        meet(&mut a, &mut b);
        assert_eq!(a.text(), "abc\nXdef");
        assert_eq!(marked(&a, "bold"), "abc\n", "{o:?}");
        // A run that holds one is covered up to it, itself included, whether the
        // run or the mark arrives first, and toggled so by an undo.
        for mark_first in [true, false] {
            let (mut a, mut b) = pair_with(rules().with_stop('\n'), o, "abcdef");
            a.transact().mark(1..5, "bold", Value::Bool(true)).unwrap();
            a.close_group();
            b.transact()
                .insert(3, "X\nY", InsertMarks::Exact(&[]))
                .unwrap();
            let (ua, ub) = (a.export_since(&b.version()), b.export_since(&a.version()));
            let mut c = Doc::from_snapshot(PeerId::new(9).unwrap(), a.options().clone(), &{
                let (x, _) = pair_with(rules().with_stop('\n'), o, "abcdef");
                x.snapshot()
            })
            .unwrap();
            for u in if mark_first { [&ua, &ub] } else { [&ub, &ua] } {
                c.import(u).unwrap();
            }
            meet(&mut a, &mut b);
            for d in [&a, &b, &c] {
                assert_eq!(d.text(), "abcX\nYdef");
                assert_eq!(marked(d, "bold"), "bcX\nde", "{o:?} {mark_first}");
                d.check_marks_naively().unwrap();
            }
            a.undo().unwrap();
            meet(&mut a, &mut b);
            assert_eq!(marked(&b, "bold"), "");
            a.redo().unwrap();
            meet(&mut a, &mut b);
            assert_eq!(marked(&b, "bold"), "bcX\nde");
        }
    }
}

/// `Reach::Seen`: only through what the mark's writer saw.
#[test]
fn a_mark_that_reaches_only_what_was_seen() {
    for o in ORDERS {
        for key in ["bold", "link"] {
            let seen = || rules().with_reach(Reach::Seen);
            // Beside a deleted character of the range: not.
            let (mut a, mut b) = pair_with(seen(), o, "xabcy");
            b.transact()
                .insert(3, "Z", InsertMarks::Exact(&[]))
                .unwrap();
            a.transact().delete(2..3).unwrap();
            a.transact().mark(1..3, key, Value::Bool(true)).unwrap();
            meet(&mut a, &mut b);
            assert_eq!(a.text(), "xaZcy");
            assert_eq!(marked(&a, key), "ac", "{o:?}");
            // Into an embed inserted concurrently, and through it: not.
            let (mut a, mut b) = pair_with(seen(), o, "abcdef");
            a.transact().mark(0..6, key, Value::Bool(true)).unwrap();
            b.transact()
                .insert_embed(3, &[], InsertMarks::Exact(&[]))
                .unwrap();
            b.transact()
                .insert(4, "X", InsertMarks::Exact(&[]))
                .unwrap();
            b.transact()
                .insert(2, "I", InsertMarks::Exact(&[]))
                .unwrap();
            meet(&mut a, &mut b);
            assert_eq!(a.text(), "abIc\u{FFFC}Xdef");
            assert_eq!(marked(&a, key), "abIcdef", "{o:?}");
            assert!(a.marks_at(4).unwrap().is_empty());
            // Through an embed of the range: not.
            let (mut a, mut b) = pair_with(seen(), o, "abcd");
            a.transact()
                .insert_embed(2, &[], InsertMarks::Exact(&[]))
                .unwrap();
            meet(&mut a, &mut b);
            a.transact().mark(0..5, key, Value::Bool(true)).unwrap();
            b.transact()
                .insert(3, "X", InsertMarks::Exact(&[]))
                .unwrap();
            meet(&mut a, &mut b);
            assert_eq!(a.text(), "ab\u{FFFC}Xcd");
            assert_eq!(marked(&a, key), "abcd", "{o:?}");
        }
    }
}

/// Marks and runs of typing share marks without writing more operations than
/// there are changes of them.
#[test]
fn typing_that_goes_on_is_one_record() {
    let mut a = new_doc(1);
    for c in "hello world".chars() {
        let pos = a.len();
        a.transact()
            .insert(
                pos,
                &c.to_string(),
                InsertMarks::Exact(&[("bold", Value::Bool(true))]),
            )
            .unwrap();
    }
    assert_eq!(a.stats().records, 1);
    assert_eq!(a.stats().mark_ops, 0);
    assert_eq!(marked(&a, "bold"), "hello world");
    let id: Id = a.elem_at(3).unwrap();
    assert_eq!(id.counter, 3);
}
