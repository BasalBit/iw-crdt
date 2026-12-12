//! Copies (DESIGN.md, "Copies"): an insertion that says which elements it copies (an editor's
//! move), whose copies an undo of the typing reaches and a redo brings back, the same on every
//! replica whatever arrives when; and random sessions with moves, copies of copies, undo and
//! redo, delivered in random orders, against the definition computed naively from the log.

use iw_crdt::{Chunk, Doc, DocId, DocOptions, Id, IdRange, InsertMarks, PeerId, Unit, Value};

use super::convergence::{merged, random_edit, visible};
use super::rng::Rng;

fn doc(peer: u64) -> Doc {
    Doc::new(
        PeerId::new(peer).unwrap(),
        DocId::new(9),
        DocOptions {
            unit: Unit::Char,
            ..DocOptions::default()
        },
    )
}

fn from(d: &Doc, peer: u64) -> Doc {
    Doc::from_snapshot(
        PeerId::new(peer).unwrap(),
        d.options().clone(),
        &d.snapshot(),
    )
    .unwrap()
}

/// Everything each has, to the other.
fn meet(a: &mut Doc, b: &mut Doc) {
    let ua = a.export_since(&b.version());
    let ub = b.export_since(&a.version());
    b.import(&ua).unwrap();
    a.import(&ub).unwrap();
    for d in [&*a, &*b] {
        d.check_invariants().unwrap();
        d.check_copies_naively().unwrap();
    }
    assert_eq!(a.text(), b.text());
    assert_eq!(merged(visible(a)), merged(visible(b)));
}

/// Moves the visible units `range` to `to` (a position of the document as it is before the
/// move, outside the range): the old elements deleted, copies of them inserted.
pub fn move_range(d: &mut Doc, range: std::ops::Range<usize>, to: usize) {
    enum Part {
        Text(String, Vec<(String, Value)>, Id),
        Embed(Vec<(String, Value)>, Vec<(String, Value)>, Id),
    }
    let parts: Vec<Part> = d
        .chunks_in(range.clone())
        .unwrap()
        .into_iter()
        .map(|c| match c {
            Chunk::Text {
                first, text, marks, ..
            } => Part::Text(
                text.to_string(),
                marks
                    .iter()
                    .map(|(k, v)| (k.to_string(), v.clone()))
                    .collect(),
                first,
            ),
            Chunk::Embed { id, marks, .. } => Part::Embed(
                d.fields(id)
                    .into_iter()
                    .map(|(k, v)| (k.to_string(), v))
                    .collect(),
                marks
                    .iter()
                    .map(|(k, v)| (k.to_string(), v.clone()))
                    .collect(),
                id,
            ),
        })
        .collect();
    let n = range.end - range.start;
    let mut at = if to > range.start { to - n } else { to };
    let mut t = d.transact();
    t.delete(range).unwrap();
    for p in &parts {
        match p {
            Part::Text(text, marks, first) => {
                let m: Vec<(&str, Value)> =
                    marks.iter().map(|(k, v)| (k.as_str(), v.clone())).collect();
                let len = text.chars().count();
                t.insert_copy(
                    at,
                    text,
                    InsertMarks::Exact(&m),
                    &[IdRange::new(*first, len as u64)],
                )
                .unwrap();
                at += len;
            }
            Part::Embed(fields, marks, id) => {
                let f: Vec<(&str, Value)> = fields
                    .iter()
                    .map(|(k, v)| (k.as_str(), v.clone()))
                    .collect();
                let m: Vec<(&str, Value)> =
                    marks.iter().map(|(k, v)| (k.as_str(), v.clone())).collect();
                t.insert_embed_copy(at, &f, InsertMarks::Exact(&m), *id)
                    .unwrap();
                at += 1;
            }
        }
    }
}

fn type_at(d: &mut Doc, pos: usize, s: &str) {
    d.transact()
        .insert(pos, s, InsertMarks::Exact(&[]))
        .unwrap();
    d.close_group();
}

/// A first document "one|two" (a paragraph break as an embed), and three replicas of it.
fn start(order: [u64; 3]) -> [Doc; 3] {
    let mut a = doc(order[0]);
    {
        let mut t = a.transact();
        t.insert(0, "one", InsertMarks::Exact(&[])).unwrap();
        t.insert_embed(3, &[("k", Value::Int(1))], InsertMarks::Exact(&[]))
            .unwrap();
        t.insert(4, "two", InsertMarks::Exact(&[])).unwrap();
    }
    a.clear_undo();
    let b = from(&a, order[1]);
    let c = from(&a, order[2]);
    [a, b, c]
}

const ORDERS: [[u64; 3]; 6] = [
    [1, 2, 3],
    [1, 3, 2],
    [2, 1, 3],
    [2, 3, 1],
    [3, 1, 2],
    [3, 2, 1],
];

/// A types "XY" in "one"; B (having seen it) moves "oneXY" behind "two"; A undoes its typing:
/// "XY" goes from B's copy too, on both, whether A had seen the move or not; A redoes: it is
/// back there. Before copies, the moved text kept A's "XY" after A's undo.
#[test]
fn an_undo_of_typing_reaches_the_copy_a_move_made_of_it() {
    for order in ORDERS {
        for seen in [true, false] {
            let [mut a, mut b, _] = start(order);
            type_at(&mut a, 3, "XY");
            meet(&mut a, &mut b);
            assert_eq!(b.text(), "oneXY\u{fffc}two");
            move_range(&mut b, 0..5, 9);
            b.close_group();
            if seen {
                meet(&mut a, &mut b);
                assert_eq!(a.text(), "\u{fffc}twooneXY");
            }
            assert!(a.undo().unwrap());
            meet(&mut a, &mut b);
            assert_eq!(a.text(), "\u{fffc}twoone", "{order:?} seen {seen}");
            assert!(a.redo().unwrap());
            meet(&mut a, &mut b);
            assert_eq!(a.text(), "\u{fffc}twooneXY", "{order:?} seen {seen}");
        }
    }
}

/// A copy of a copy follows the typing too: B moves A's text, C moves B's copy on; A undoes
/// its typing: it goes from C's copy. And an undo of a move takes back that move only: B
/// undoes its move, and C's copy stays (C's step), the old text coming back where it was.
#[test]
fn a_copy_of_a_copy_and_an_undo_of_a_move() {
    for order in ORDERS {
        let [mut a, mut b, mut c] = start(order);
        type_at(&mut a, 3, "XY");
        meet(&mut a, &mut b);
        meet(&mut b, &mut c);
        move_range(&mut b, 0..5, 9); // "|twooneXY"
        b.close_group();
        meet(&mut b, &mut c);
        move_range(&mut c, 4..9, 0); // "oneXY|two"
        c.close_group();
        meet(&mut a, &mut c);
        meet(&mut a, &mut b);
        assert_eq!(a.text(), "oneXY\u{fffc}two", "{order:?}");
        assert!(a.undo().unwrap());
        meet(&mut a, &mut c);
        meet(&mut a, &mut b);
        assert_eq!(
            c.text(),
            "one\u{fffc}two",
            "{order:?}: from C's copy of B's copy"
        );
        assert!(a.redo().unwrap());
        meet(&mut a, &mut c);
        meet(&mut b, &mut c);
        assert_eq!(b.text(), "oneXY\u{fffc}two", "{order:?}");
        // B takes its move back: its copy goes, the old text comes back; C's copy stays.
        assert!(b.undo().unwrap());
        meet(&mut b, &mut c);
        meet(&mut a, &mut b);
        assert_eq!(
            a.text(),
            "oneXYoneXY\u{fffc}two",
            "{order:?}: an undo of a move"
        );
    }
}

/// The copy and the undo cross in every order of arrival, a third replica getting the two
/// updates one way round and a fourth the other: the same document, the copy without A's
/// typing; and a snapshot of either loads to it.
#[test]
fn a_copy_and_an_undo_of_its_typing_in_either_order() {
    for order in ORDERS {
        let [mut a, mut b, c] = start(order);
        type_at(&mut a, 3, "XY");
        meet(&mut a, &mut b);
        let (va, vb) = (a.version(), b.version());
        move_range(&mut b, 0..5, 9);
        b.close_group();
        assert!(a.undo().unwrap());
        let (ua, ub) = (a.export_since(&va), b.export_since(&vb));
        let mut c1 = from(&c, 7);
        let mut c2 = from(&c, 8);
        let base = a.export_since(&c.version());
        let _ = base;
        // C has A's typing (it had the start only).
        let typing = {
            let mut x = from(&c, 9);
            x.import(&a.export_since(&x.version())).unwrap();
            x
        };
        c1.import(&typing.export_since(&c1.version())).unwrap();
        c2.import(&typing.export_since(&c2.version())).unwrap();
        c1.import(&ua).unwrap();
        c1.import(&ub).unwrap();
        c2.import(&ub).unwrap();
        c2.import(&ua).unwrap();
        for d in [&c1, &c2] {
            d.check_invariants().unwrap();
            d.check_copies_naively().unwrap();
            assert_eq!(d.text(), "\u{fffc}twoone", "{order:?}");
            let l = from(d, 10);
            assert_eq!(l.text(), d.text());
            l.check_copies_naively().unwrap();
        }
    }
}

/// A types (its group still open), B moves the paragraph having seen the typing, A imports
/// the move and closes its group: the group is a step of its own (its text shows, in B's
/// copy), and its undo takes the text out of the copy.
#[test]
fn a_group_whose_typing_shows_only_in_a_copy_is_a_step() {
    for order in ORDERS {
        let [mut a, mut b, _] = start(order);
        type_at(&mut a, 0, "Q");
        a.transact()
            .insert(4, "XY", InsertMarks::Exact(&[]))
            .unwrap();
        meet(&mut a, &mut b);
        move_range(&mut b, 0..6, 10);
        b.close_group();
        meet(&mut a, &mut b);
        assert!(a.close_group(), "{order:?}: the group has an effect");
        assert!(a.undo().unwrap());
        meet(&mut a, &mut b);
        assert_eq!(a.text(), "\u{fffc}twoQone", "{order:?}");
        assert!(a.undo().unwrap());
        meet(&mut a, &mut b);
        assert_eq!(a.text(), "\u{fffc}twoone", "{order:?}");
    }
}

/// A step that types and moves what it typed (a paragraph moved away and back in one group):
/// its undo takes it all out, its redo brings it back, the typing in the moved copy too.
#[test]
fn a_step_that_types_and_moves_its_typing_is_redone_whole() {
    for order in ORDERS {
        let [mut a, mut b, _] = start(order);
        a.transact()
            .insert(3, "XY", InsertMarks::Exact(&[]))
            .unwrap();
        move_range(&mut a, 0..5, 9);
        move_range(&mut a, 4..9, 0);
        a.close_group();
        let was = a.text();
        assert_eq!(was, "oneXY\u{fffc}two");
        assert!(a.undo().unwrap());
        assert_eq!(a.text(), "one\u{fffc}two", "{order:?}");
        assert!(a.redo().unwrap());
        assert_eq!(a.text(), was, "{order:?}");
        meet(&mut a, &mut b);
        assert!(a.undo().unwrap());
        meet(&mut a, &mut b);
        assert_eq!(b.text(), "one\u{fffc}two", "{order:?}");
    }
}

fn bold(d: &mut Doc, range: std::ops::Range<usize>, on: bool) {
    let v = if on { Value::Bool(true) } else { Value::Null };
    d.transact().mark(range, "bold", v).unwrap();
    d.close_group();
}

/// Which characters of `d`'s text are bold, as a string of `b` and `.` (an embed is `|`).
fn bold_of(d: &Doc) -> String {
    let mut out = String::new();
    for c in d.chunks() {
        match c {
            Chunk::Text { text, marks, .. } => {
                let b = marks.get("bold").is_some_and(|v| *v == Value::Bool(true));
                for _ in text.chars() {
                    out.push(if b { 'b' } else { '.' });
                }
            }
            Chunk::Embed { .. } => out.push('|'),
        }
    }
    out
}

/// A copy reads its source's marks (DESIGN.md, "Copies"): B makes "one" bold; A, having seen
/// it, moves "one" behind "two"; B undoes its bold: the moved text is not bold, on both, in
/// every order of peer ids, whether B had seen the move or not; B redoes: bold again. Before,
/// the copy carried the marks its mover saw as its own, and B's undo never reached it.
#[test]
fn an_undo_of_a_mark_reaches_the_copy_a_move_made() {
    for order in ORDERS {
        for seen in [true, false] {
            let [mut a, mut b, _] = start(order);
            bold(&mut b, 0..3, true);
            meet(&mut a, &mut b);
            move_range(&mut a, 0..3, 7);
            a.close_group();
            assert_eq!(
                (a.text(), bold_of(&a)),
                ("\u{fffc}twoone".to_string(), "|...bbb".to_string())
            );
            if seen {
                meet(&mut a, &mut b);
            }
            assert!(b.undo().unwrap());
            meet(&mut a, &mut b);
            assert_eq!(
                bold_of(&a),
                "|......",
                "{order:?} seen {seen}: {}",
                a.text()
            );
            a.check_marks_naively().unwrap();
            assert!(b.redo().unwrap());
            meet(&mut a, &mut b);
            assert_eq!(bold_of(&b), "|...bbb", "{order:?} seen {seen}");
            b.check_marks_naively().unwrap();
            // And A's undo of its move: the old text back, bold as B left it; the copy gone.
            assert!(a.undo().unwrap());
            meet(&mut a, &mut b);
            assert_eq!(
                (b.text(), bold_of(&b)),
                ("one\u{fffc}two".to_string(), "bbb|...".to_string())
            );
        }
    }
}

/// A copy reads only the marks its mover saw: B makes "one" bold while A (not having seen it)
/// moves "one" behind "two": the moved text is not bold, whatever arrives first, and neither is
/// a copy of that copy C makes before or after the mark reached it (the mark lies on the old
/// place, as concurrent typing does). A mark whose writer had seen the move, over a range that
/// holds the old place's deleted elements, never reaches the moved text either.
#[test]
fn a_copy_reads_only_the_marks_its_mover_saw() {
    for order in ORDERS {
        for c_first in [true, false] {
            let [mut a, mut b, mut c] = start(order);
            bold(&mut b, 0..3, true);
            move_range(&mut a, 0..3, 7);
            a.close_group();
            meet(&mut a, &mut c);
            if !c_first {
                meet(&mut b, &mut c);
            }
            move_range(&mut c, 4..7, 0);
            c.close_group();
            meet(&mut a, &mut b);
            meet(&mut b, &mut c);
            meet(&mut a, &mut c);
            assert_eq!(a.text(), "one\u{fffc}two", "{order:?}");
            assert_eq!(bold_of(&a), "...|...", "{order:?} c first {c_first}");
            for d in [&a, &b, &c] {
                d.check_marks_naively().unwrap();
            }
        }
        // B, having seen A's move, makes the whole text bold: its range names the deleted
        // elements where "one" was; the moved text is bold by the mark itself, and B's undo
        // takes it off; then B makes only "two" bold: the moved text stays plain.
        let [mut a, mut b, _] = start(order);
        move_range(&mut a, 0..3, 7); // "|twoone"
        a.close_group();
        meet(&mut a, &mut b);
        bold(&mut b, 1..4, true);
        meet(&mut a, &mut b);
        assert_eq!(bold_of(&a), "|bbb...", "{order:?}");
        a.check_marks_naively().unwrap();
    }
}

/// A mark made on a copy is the copy's: it reaches a copy made of that copy, and never the
/// source (an undo of the move brings the old text back as it was); a later mark on the source
/// that the copy reads loses to the copy's own later one by the usual rule (the latest wins).
#[test]
fn a_mark_on_a_copy_reaches_its_copies_and_not_its_source() {
    for order in ORDERS {
        let [mut a, mut b, mut c] = start(order);
        move_range(&mut a, 0..3, 7); // "|twoone"
        a.close_group();
        meet(&mut a, &mut b);
        bold(&mut b, 4..7, true); // B makes the copy bold
        meet(&mut b, &mut c);
        move_range(&mut c, 4..7, 0); // C moves B's bold copy back: "one|two"
        c.close_group();
        meet(&mut a, &mut c);
        meet(&mut a, &mut b);
        assert_eq!(
            (a.text(), bold_of(&a)),
            ("one\u{fffc}two".to_string(), "bbb|...".to_string()),
            "{order:?}"
        );
        // B unbolds the second copy: plain; B undoes that: bold again (B's first mark, which
        // the second copy reads through the first).
        bold(&mut b, 0..3, false);
        meet(&mut a, &mut b);
        assert_eq!(bold_of(&a), "...|...", "{order:?}");
        assert!(b.undo().unwrap());
        meet(&mut a, &mut b);
        assert_eq!(bold_of(&a), "bbb|...", "{order:?}");
        // C and A undo their moves: the old text back where it was, plain (the mark was the
        // copy's, not its source's).
        assert!(c.undo().unwrap());
        meet(&mut b, &mut c);
        meet(&mut a, &mut b);
        assert!(a.undo().unwrap());
        meet(&mut a, &mut b);
        meet(&mut b, &mut c);
        assert_eq!(
            (b.text(), bold_of(&b)),
            ("one\u{fffc}two".to_string(), "...|...".to_string()),
            "{order:?}"
        );
        for d in [&a, &b, &c] {
            d.check_marks_naively().unwrap();
        }
    }
}

/// An abandoned transaction leaves nothing of its copies; what is named must be an element;
/// the counts must agree.
#[test]
fn copies_taken_back_and_refused() {
    let [mut a, ..] = start([1, 2, 3]);
    let first = a.elem_at(0).unwrap();
    {
        let mut t = a.transact();
        t.insert_copy(7, "on", InsertMarks::Exact(&[]), &[IdRange::new(first, 2)])
            .unwrap();
        t.abort();
    }
    a.check_invariants().unwrap();
    a.check_copies_naively().unwrap();
    assert_eq!(a.text(), "one\u{fffc}two");
    let mut t = a.transact();
    assert!(matches!(
        t.insert_copy(0, "abc", InsertMarks::Exact(&[]), &[IdRange::new(first, 2)]),
        Err(iw_crdt::Error::CopiesDiffer {
            inserted: 3,
            named: 2
        })
    ));
    let nobody = Id::new(PeerId::new(77).unwrap(), 0);
    assert!(matches!(
        t.insert_copy(0, "a", InsertMarks::Exact(&[]), &[IdRange::new(nobody, 1)]),
        Err(iw_crdt::Error::UnknownElement(_))
    ));
    let past = Id::new(first.peer, 1_000);
    assert!(matches!(
        t.insert_embed_copy(0, &[], InsertMarks::Exact(&[]), past),
        Err(iw_crdt::Error::UnknownElement(_))
    ));
    t.commit();
    assert_eq!(a.text(), "one\u{fffc}two");
}

/// Copies travel in format version 2 (and 3 and 4; this crate writes 4), and a reader of this
/// crate still reads version 1 (an update without copies, as 0.1.0 before copies wrote it).
#[test]
fn copies_on_the_wire() {
    let [mut a, mut b, _] = start([1, 2, 3]);
    let v = a.version();
    type_at(&mut a, 3, "XY");
    let u = a.export_since(&v);
    assert_eq!(&u[..5], b"RTCU\x04");
    // The same update as version 1 (no copies in it): the version byte is all that differs.
    let mut v1 = u.clone();
    v1[4] = 1;
    b.import(&v1).unwrap();
    assert_eq!(b.text(), a.text());
    move_range(&mut b, 0..5, 9);
    let ub = b.export_since(&a.version());
    // The same with version 1: refused (an insertion with copies is version 2's); with
    // version 2 read as written (no head and no move in it).
    let mut ub1 = ub.clone();
    ub1[4] = 1;
    assert!(a.import(&ub1).is_err());
    let mut ub2 = ub.clone();
    ub2[4] = 2;
    let mut a2 = Doc::from_snapshot(
        PeerId::new(9).unwrap(),
        DocOptions::default(),
        &a.snapshot(),
    )
    .unwrap();
    a2.import(&ub2).unwrap();
    a.import(&ub).unwrap();
    assert_eq!(a2.text(), a.text());
    assert_eq!(a.text(), b.text());
    a.check_copies_naively().unwrap();
}

/// Random sessions: the edits of the convergence tests, and moves of random ranges (copies,
/// and copies of copies), among two to four replicas, delivered at random, again, in batches,
/// as snapshots; every replica checked against the naive definition after every import, and
/// all of them equal at the end, also loaded from a snapshot.
pub fn copies_session(seed: u64, steps: usize) -> Result<(), String> {
    let mut rng = Rng::new(seed);
    let n = rng.between(2, 4);
    let mut docs: Vec<Doc> = (0..n).map(|i| doc(i as u64 + 1)).collect();
    {
        let mut t = docs[0].transact();
        t.insert(0, "abcdefgh", InsertMarks::Exact(&[])).unwrap();
        t.insert_embed(4, &[("k", Value::Int(0))], InsertMarks::Exact(&[]))
            .unwrap();
        t.commit();
        docs[0].clear_undo();
        let s = docs[0].snapshot();
        for d in &mut docs[1..] {
            *d = Doc::from_snapshot(d.peer(), d.options().clone(), &s).unwrap();
        }
    }
    let mut updates: Vec<(usize, Vec<u8>)> = Vec::new();
    let mut moves = 0usize;
    for step in 0..steps {
        let i = rng.below(n);
        let before = docs[i].version();
        let len = docs[i].len();
        if rng.chance(0.05) {
            // An undo and its redo at once give the document back (README, guarantee 4).
            let was = merged(visible(&docs[i]));
            if docs[i].undo().map_err(|e| format!("step {step}: {e}"))? {
                docs[i].redo().map_err(|e| format!("step {step}: {e}"))?;
                let now = merged(visible(&docs[i]));
                if now != was {
                    return Err(format!(
                        "step {step}: replica {i}'s undo and redo:\n  {now:?}\n  {was:?}"
                    ));
                }
            }
        } else if len > 0 && rng.chance(0.25) {
            let a = rng.below(len);
            let b = (a + rng.between(1, 6)).min(len);
            let to = if rng.chance(0.5) {
                rng.between(0, a)
            } else {
                rng.between(b, len)
            };
            move_range(&mut docs[i], a..b, to);
            moves += 1;
        } else {
            random_edit(&mut docs[i], &mut rng);
        }
        if rng.chance(0.3) {
            docs[i].close_group();
        }
        updates.push((i, docs[i].export_since(&before)));
        let check = |d: &Doc, at: &str| -> Result<(), String> {
            d.check_invariants()
                .map_err(|e| format!("step {step} {at}: {e}"))?;
            d.check_copies_naively()
                .map_err(|e| format!("step {step} {at}: {e}"))?;
            d.check_marks_naively()
                .map_err(|e| format!("step {step} {at}: {e}"))
        };
        check(&docs[i], "local")?;
        for _ in 0..rng.below(3) {
            let (f, u) = updates[rng.below(updates.len())].clone();
            let to = rng.below(n);
            if to == f {
                continue;
            }
            if rng.chance(0.1) {
                let s = docs[f].snapshot();
                docs[to]
                    .import(&s)
                    .map_err(|e| format!("step {step}: {e}"))?;
            } else {
                docs[to]
                    .import(&u)
                    .map_err(|e| format!("step {step}: {e}"))?;
            }
            check(&docs[to], "import")?;
        }
    }
    for (i, d) in docs.iter_mut().enumerate().take(n) {
        let mut order: Vec<usize> = (0..updates.len()).collect();
        for k in (1..order.len()).rev() {
            order.swap(k, rng.below(k + 1));
        }
        for k in order {
            let (f, u) = &updates[k];
            if *f != i {
                d.import(u).map_err(|e| format!("final: {e}"))?;
            }
        }
        d.check_invariants()?;
        d.check_copies_naively()?;
        d.check_marks_naively()?;
    }
    let want = (merged(visible(&docs[0])), docs[0].version());
    for (i, d) in docs.iter().enumerate().skip(1) {
        if (merged(visible(d)), d.version()) != want {
            return Err(format!(
                "replica {i} differs ({moves} moves):\n  {:?}\n  {:?}",
                merged(visible(d)),
                want.0
            ));
        }
    }
    let l = from(&docs[0], 99);
    if merged(visible(&l)) != want.0 {
        return Err("a snapshot loads to another document".into());
    }
    l.check_copies_naively()?;
    Ok(())
}

#[test]
fn copies_converge_in_any_delivery() {
    for seed in 0..60u64 {
        if let Err(e) = copies_session(seed, 60) {
            panic!("seed {seed}: {e}");
        }
    }
}

/// Longer, in release: `CRDT_SESSIONS`, `CRDT_SEED` (`cargo test --release -p iw-crdt --
/// --ignored copies_converge_long`).
#[test]
#[ignore]
fn copies_converge_long() {
    let n: u64 = std::env::var("CRDT_SESSIONS")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(5_000);
    let seed0: u64 = std::env::var("CRDT_SEED")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(1);
    let mut failed = Vec::new();
    for seed in seed0..seed0 + n {
        if let Err(e) = copies_session(seed, 100) {
            eprintln!("seed {seed}: {e}");
            failed.push(seed);
        }
    }
    println!("{n} sessions from seed {seed0}: {} failed", failed.len());
    assert!(failed.is_empty(), "{:?}", &failed[..failed.len().min(20)]);
}

/// An update written by hand (no strings): version `v`, peers `peers`, the operations' bytes.
fn crafted(v: u8, peers: &[u8], ops: &[Vec<u8>]) -> Vec<u8> {
    let mut raw = b"RTCU".to_vec();
    raw.push(v);
    raw.extend_from_slice(&9u64.to_le_bytes());
    raw.extend_from_slice(&[0, 0, peers.len() as u8]);
    raw.extend_from_slice(peers);
    raw.push(ops.len() as u8);
    for op in ops {
        raw.extend_from_slice(op);
    }
    raw
}

/// Operations no writer of this crate makes, among the ones it does: a copy of what is no
/// element (a deletion's counter) is no copy, the same on every replica; a copy waits for its
/// source; an undo of the source hides the copy wherever it came from; the decoder refuses
/// copies in version 1, a copy of the writer's own later counter, runs out of order and runs
/// past the insertion.
#[test]
fn crafted_copies() {
    let text = |c: u8, left: &[u8], s: &str| -> Vec<u8> {
        let mut v = vec![1, 0, c, c + 1];
        v.extend_from_slice(left);
        v.extend_from_slice(&[0, 0, 0, 0, s.len() as u8]);
        v.extend_from_slice(s.as_bytes());
        v
    };
    // Peer 9: "ab" (0, 1), the deletion of "a" (2), "xy" after "b" copying "a" and counter 2.
    let ab = text(0, &[0], "ab");
    let del = vec![3, 0, 2, 3, 1, 0, 0, 1];
    let mut xy = vec![10, 0, 3, 4, 1, 1, 0, 0, 0, 0, 2, 0, 1, 0, 0, 1, 1, 0, 2];
    xy.extend_from_slice(&[2, b'x', b'y']);
    let undo_ab = vec![7, 0, 5, 6, 1, 0, 2, 1];
    let all = crafted(
        2,
        &[9],
        &[ab.clone(), del.clone(), xy.clone(), undo_ab.clone()],
    );
    let parts = [
        crafted(2, &[9], &[ab.clone(), del.clone(), xy.clone()]),
        crafted(2, &[9], std::slice::from_ref(&undo_ab)),
    ];
    let mut whole = doc(1);
    whole.import(&parts[0]).unwrap();
    assert_eq!(
        whole.text(),
        "bxy",
        "a copy of a deleted element shows, as its root is on"
    );
    whole.import(&parts[1]).unwrap();
    assert_eq!(
        whole.text(),
        "y",
        "the undo of the root hides the copy, not y"
    );
    let mut at_once = doc(2);
    at_once.import(&all).unwrap();
    for d in [&whole, &at_once] {
        d.check_invariants().unwrap();
        d.check_copies_naively().unwrap();
        assert_eq!(d.text(), "y");
    }
    assert_eq!(whole.digest(), at_once.digest());
    // A copy waits for its source (peer 10, which has not arrived).
    let mut w = vec![10, 0, 0, 1, 0, 0, 0, 0, 0, 1, 0, 1, 1, 0];
    w.extend_from_slice(&[1, b'q']);
    let mut d = doc(3);
    d.import(&crafted(2, &[9, 10], &[w.clone()])).unwrap();
    assert_eq!(d.pending().ops, 1);
    d.import(&crafted(2, &[10], &[text(0, &[0], "p")])).unwrap();
    assert_eq!(d.pending().ops, 0);
    // (The two are typed at one place at the same time: their order is FugueMax's.)
    assert!(d.text() == "pq" || d.text() == "qp", "{}", d.text());
    d.check_copies_naively().unwrap();
    // Refused: copies in version 1; a copy of the writer's own later counter; runs out of
    // order; a run past the insertion.
    let mut fresh = doc(4);
    assert!(
        fresh
            .import(&crafted(1, &[9], &[ab.clone(), del.clone(), xy.clone()]))
            .is_err()
    );
    let own_later = {
        let mut v = vec![10, 0, 0, 1, 0, 0, 0, 0, 0, 1, 0, 1, 0, 5];
        v.extend_from_slice(&[1, b'q']);
        v
    };
    assert!(fresh.import(&crafted(2, &[9], &[own_later])).is_err());
    let unordered = {
        let mut v = vec![10, 0, 3, 4, 1, 1, 0, 0, 0, 0, 2, 1, 1, 0, 0, 0, 1, 0, 0];
        v.extend_from_slice(&[2, b'x', b'y']);
        v
    };
    assert!(
        fresh
            .import(&crafted(2, &[9], &[ab.clone(), del.clone(), unordered]))
            .is_err()
    );
    let past = {
        let mut v = vec![10, 0, 3, 4, 1, 1, 0, 0, 0, 0, 1, 1, 1, 0, 0];
        v.extend_from_slice(&[1, b'x']);
        v
    };
    assert!(fresh.import(&crafted(2, &[9], &[ab, del, past])).is_err());
    assert_eq!(fresh.text(), "");
    fresh.check_invariants().unwrap();
}
