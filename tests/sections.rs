//! Sections and moves (DESIGN.md, "Sections and moves"): named cases, each in both orders of
//! delivery where two replicas act at once, and a property test of convergence.
//!
//! A document here is paragraphs: a head (an embed inserted as a head) and the text after it.
//! `para(d)` reads it back as the list of paragraphs shown, each its text, in the order shown
//! (a section whose head is not visible continues the paragraph shown before it, as an editor
//! that keeps one marker per paragraph shows it).

use iw_crdt::{Destination, Doc, DocId, DocOptions, Id, InsertMarks, PeerId, Unit};

fn doc(peer: u64) -> Doc {
    Doc::new(
        PeerId::new(peer).unwrap(),
        DocId::new(7),
        DocOptions {
            unit: Unit::Char,
            ..DocOptions::default()
        },
    )
}

/// A document of paragraphs `texts`, made by peer 1; their heads.
fn paragraphs(texts: &[&str]) -> (Doc, Vec<Id>) {
    let mut d = doc(1);
    let mut heads = Vec::new();
    {
        let mut t = d.transact();
        for s in texts {
            let at = t.doc().len();
            heads.push(t.insert_head(at, &[], InsertMarks::Exact(&[])).unwrap());
            t.insert(at + 1, s, InsertMarks::Exact(&[])).unwrap();
        }
    }
    d.close_group();
    d.clear_undo();
    (d, heads)
}

/// A replica of `d` for peer `p`.
fn copy(d: &Doc, p: u64) -> Doc {
    Doc::from_snapshot(
        PeerId::new(p).unwrap(),
        DocOptions {
            unit: Unit::Char,
            ..DocOptions::default()
        },
        &d.snapshot(),
    )
    .unwrap()
}

/// The paragraphs shown: a visible head starts one; text before every visible head is the
/// paragraph "^" (shown only when not empty).
fn para(d: &Doc) -> Vec<String> {
    let mut out: Vec<String> = vec!["^".into()];
    for c in d.chunks() {
        match c {
            iw_crdt::Chunk::Text { text, .. } => out.last_mut().unwrap().push_str(text),
            iw_crdt::Chunk::Embed { .. } => out.push(String::new()),
        }
    }
    if out[0] == "^" {
        out.remove(0);
    } else {
        out[0] = out[0].trim_start_matches('^').to_string();
    }
    out
}

fn sync(a: &mut Doc, b: &mut Doc) {
    let ua = a.export_since(&b.version());
    let ub = b.export_since(&a.version());
    b.import(&ua).unwrap();
    a.import(&ub).unwrap();
    a.check_invariants().unwrap();
    b.check_invariants().unwrap();
    assert_eq!(a.text(), b.text(), "diverged");
    assert_eq!(a.digest(), b.digest(), "diverged");
}

fn mv(d: &mut Doc, heads: &[Id], to: Destination) {
    d.transact().move_sections(heads, to).unwrap();
    d.close_group();
    d.check_invariants().unwrap();
}

#[test]
fn a_move_shows_a_section_elsewhere_and_its_undo_takes_it_back() {
    let (mut a, h) = paragraphs(&["aa", "bb", "cc"]);
    mv(&mut a, &[h[2]], Destination::Before(h[0]));
    assert_eq!(para(&a), ["cc", "aa", "bb"]);
    mv(&mut a, &[h[0]], Destination::End);
    assert_eq!(para(&a), ["cc", "bb", "aa"]);
    assert!(a.undo().unwrap());
    a.check_invariants().unwrap();
    assert_eq!(para(&a), ["cc", "aa", "bb"]);
    assert!(a.undo().unwrap());
    a.check_invariants().unwrap();
    assert_eq!(para(&a), ["aa", "bb", "cc"]);
    assert!(a.redo().unwrap());
    a.check_invariants().unwrap();
    assert_eq!(para(&a), ["cc", "aa", "bb"]);
    let b = copy(&a, 2);
    assert_eq!(para(&b), ["cc", "aa", "bb"]);
    b.check_invariants().unwrap();
}

#[test]
fn two_moves_of_one_section_at_once_leave_it_at_one_place() {
    for order in [false, true] {
        let (a0, h) = paragraphs(&["aa", "bb", "cc", "dd"]);
        let (mut a, mut b) = if order {
            (copy(&a0, 2), copy(&a0, 3))
        } else {
            (copy(&a0, 3), copy(&a0, 2))
        };
        mv(&mut a, &[h[1]], Destination::End);
        mv(&mut b, &[h[1]], Destination::Before(h[0]));
        sync(&mut a, &mut b);
        let p = para(&a);
        assert_eq!(p.iter().filter(|x| *x == "bb").count(), 1, "{p:?}");
        assert_eq!(p.len(), 4, "{p:?}");
    }
}

#[test]
fn typing_into_a_section_while_it_moves_goes_with_it() {
    for order in [false, true] {
        let (a0, h) = paragraphs(&["aa", "bb", "cc"]);
        let (mut a, mut b) = if order {
            (copy(&a0, 2), copy(&a0, 3))
        } else {
            (copy(&a0, 3), copy(&a0, 2))
        };
        mv(&mut a, &[h[0]], Destination::End);
        // b types at the end of "aa" (position 3: head, a, a).
        b.transact()
            .insert(3, "X", InsertMarks::Exact(&[]))
            .unwrap();
        b.close_group();
        sync(&mut a, &mut b);
        assert_eq!(para(&a), ["bb", "cc", "aaX"]);
    }
}

// ----- named cases (DESIGN.md, "Sections and moves") -------------------------------------------

/// Two replicas of `base` for peers 2 and 3, in this order or the other (so that both orders of
/// stamps of what they do at once are run).
fn two(base: &Doc, swap: bool) -> (Doc, Doc) {
    if swap {
        (copy(base, 3), copy(base, 2))
    } else {
        (copy(base, 2), copy(base, 3))
    }
}

/// The place right after `offset` characters of the text of the section of `head`.
fn at(d: &Doc, head: Id, offset: usize) -> usize {
    d.position_of(head).unwrap().pos + 1 + offset
}

fn head_at(d: &mut Doc, pos: usize) -> Id {
    let h = d
        .transact()
        .insert_head(pos, &[], InsertMarks::Exact(&[]))
        .unwrap();
    d.close_group();
    h
}

fn sync3(ds: &mut [&mut Doc]) {
    for _ in 0..2 {
        for i in 0..ds.len() {
            for j in 0..ds.len() {
                if i != j {
                    let u = ds[j].export_since(&ds[i].version());
                    ds[i].import(&u).unwrap();
                }
            }
        }
    }
    for d in ds.iter() {
        d.check_invariants().unwrap();
        assert_eq!(d.text(), ds[0].text(), "diverged");
        assert_eq!(d.sections(), ds[0].sections(), "diverged");
    }
}

/// An undone split follows its first half back when the move of the first half is undone
/// (a key written at the undo, a fixed copy, would leave the second half glued to the paragraph
/// before the old place). The undo of the split and the undo of the move made one after the other and at
/// the same time, in both peer orders.
#[test]
fn an_undone_split_follows_its_first_half_back() {
    for swap in [false, true] {
        for at_once in [false, true] {
            let (base, h) = paragraphs(&["q", "hello world", "z"]);
            let (mut u, mut v) = two(&base, swap);
            let p = at(&u, h[1], 6);
            head_at(&mut u, p);
            sync(&mut u, &mut v);
            mv(&mut v, &[h[1]], Destination::End);
            sync(&mut u, &mut v);
            assert_eq!(para(&u), ["q", "world", "z", "hello "]);
            assert!(u.undo().unwrap());
            if !at_once {
                sync(&mut u, &mut v);
                assert_eq!(para(&u), ["q", "z", "hello world"]);
            }
            assert!(v.undo().unwrap());
            sync(&mut u, &mut v);
            assert_eq!(
                para(&u),
                ["q", "hello world", "z"],
                "swap {swap} at once {at_once}"
            );
        }
    }
}

/// A move of a section whose making is undone at the same time wins,
/// in both orders of stamps (nothing is written at the undo), and its own undo brings the
/// section back after the part it was cut from.
#[test]
fn a_move_of_an_undone_section_wins_in_both_orders() {
    for swap in [false, true] {
        let (base, h) = paragraphs(&["q", "r", "hello world", "z"]);
        let (mut u, mut v) = two(&base, swap);
        let mut w = copy(&base, 4);
        let p = at(&u, h[2], 6);
        let hh = head_at(&mut u, p);
        sync3(&mut [&mut u, &mut v, &mut w]);
        mv(&mut w, &[h[2]], Destination::End);
        sync3(&mut [&mut u, &mut v, &mut w]);
        // At once: V moves H before R, U undoes the split.
        mv(&mut v, &[hh], Destination::Before(h[1]));
        assert!(u.undo().unwrap());
        sync3(&mut [&mut u, &mut v, &mut w]);
        let order = u.sections();
        let ih = order.iter().position(|x| *x == hh).unwrap();
        let ir = order.iter().position(|x| *x == h[1]).unwrap();
        assert_eq!(ih + 1, ir, "swap {swap}: H right before R ({order:?})");
        assert_eq!(para(&u), ["qworld", "r", "z", "hello "], "swap {swap}");
        // V undoes its move: H follows the part it was cut from again.
        assert!(v.undo().unwrap());
        sync3(&mut [&mut u, &mut v, &mut w]);
        assert_eq!(para(&u), ["q", "r", "z", "hello world"], "swap {swap}");
    }
}

/// A behaviour chosen: a section moved between the halves of a split that is then
/// undone keeps the second half after it.
#[test]
fn a_section_moved_between_the_halves_keeps_the_second_half() {
    let (base, h) = paragraphs(&["hello world", "z"]);
    let (mut u, mut v) = two(&base, false);
    let p = at(&u, h[0], 6);
    let hh = head_at(&mut u, p);
    sync(&mut u, &mut v);
    mv(&mut v, &[h[1]], Destination::Before(hh));
    sync(&mut u, &mut v);
    assert_eq!(para(&u), ["hello ", "z", "world"]);
    assert!(u.undo().unwrap());
    sync(&mut u, &mut v);
    assert_eq!(para(&u), ["hello ", "zworld"]);
}

/// A redone split whose first half was moved since shows its second half where it
/// was made; the undone split had followed the first half.
#[test]
fn a_redone_split_shows_its_second_half_where_it_was_made() {
    let (base, h) = paragraphs(&["xn", "y"]);
    let (mut a, mut b) = two(&base, false);
    let p = at(&a, h[0], 1);
    head_at(&mut a, p);
    sync(&mut a, &mut b);
    mv(&mut b, &[h[0]], Destination::End);
    sync(&mut a, &mut b);
    assert_eq!(para(&a), ["n", "y", "x"]);
    assert!(a.undo().unwrap());
    sync(&mut a, &mut b);
    assert_eq!(para(&a), ["y", "xn"]);
    assert!(a.redo().unwrap());
    sync(&mut a, &mut b);
    assert_eq!(para(&a), ["n", "y", "x"]);
}

/// A section made right after another's head (after an empty or void section) cut no text from
/// it: when its making is undone while that section moves away, what others wrote in it stays at
/// its place (with the section shown before it there), not after the section that moved.
#[test]
fn an_undone_section_made_after_a_head_keeps_its_place() {
    for swap in [false, true] {
        let (base, h) = paragraphs(&["a", "", "y"]);
        let (mut u, mut w) = two(&base, swap);
        let mut v = copy(&base, 4);
        let p = u.position_of(h[1]).unwrap().pos + 1;
        let t = head_at(&mut u, p);
        sync3(&mut [&mut u, &mut w, &mut v]);
        let q = at(&v, t, 0);
        v.transact()
            .insert(q, "t", InsertMarks::Exact(&[]))
            .unwrap();
        v.close_group();
        sync3(&mut [&mut u, &mut w, &mut v]);
        // At once: W moves the empty section to the end, U undoes making T.
        mv(&mut w, &[h[1]], Destination::End);
        assert!(u.undo().unwrap());
        sync3(&mut [&mut u, &mut w, &mut v]);
        assert_eq!(para(&u), ["at", "y", ""], "swap {swap}");
    }
}

/// An undone split rejoins the section it was cut from (the one that holds the element its head
/// was inserted after), not the section before it in the list: an empty section somebody put
/// between the two halves and moved away does not take the second half with it.
#[test]
fn an_undone_split_rejoins_the_section_it_was_cut_from() {
    for swap in [false, true] {
        let (base, h) = paragraphs(&["q", "hello world", "z"]);
        let (mut u, mut v) = two(&base, swap);
        let p = at(&u, h[1], 6);
        let m = head_at(&mut u, p);
        sync(&mut u, &mut v);
        // V puts an empty section between the halves and moves it to the end.
        let q = v.position_of(m).unwrap().pos;
        let n = head_at(&mut v, q);
        mv(&mut v, &[n], Destination::End);
        sync(&mut u, &mut v);
        assert_eq!(para(&u), ["q", "hello ", "world", "z", ""], "swap {swap}");
        assert!(u.undo().unwrap());
        sync(&mut u, &mut v);
        assert_eq!(para(&u), ["q", "hello world", "z", ""], "swap {swap}");
    }
}

/// A head made right before the text of an undone section, where that text shows, takes it:
/// "abcd" is split before "cd" and the split undone; split again at the same place, the new
/// head is inserted right before the undone head (the element after "b" in the list) and its
/// writer saw "c" after it, so the undone section's text is the new section's: a move of the
/// first half leaves "cd" where it is (it went with "ab" when only the element after the head
/// in the list said whether the head cut text).
#[test]
fn a_head_made_before_an_undone_sections_text_takes_it() {
    for swap in [false, true] {
        let (base, h) = paragraphs(&["abcd", "z"]);
        let (mut a, mut b) = two(&base, swap);
        let p = at(&a, h[0], 2);
        head_at(&mut a, p);
        assert!(a.undo().unwrap());
        assert_eq!(para(&a), ["abcd", "z"]);
        let p = at(&a, h[0], 2);
        head_at(&mut a, p);
        assert_eq!(para(&a), ["ab", "cd", "z"]);
        mv(&mut a, &[h[0]], Destination::End);
        assert_eq!(para(&a), ["cd", "z", "ab"], "swap {swap}");
        sync(&mut a, &mut b);
        assert_eq!(para(&b), ["cd", "z", "ab"], "swap {swap}");
    }
}

/// An undone split's text rejoins the text right before it, though a later split cut that text
/// into two blocks: "abcd" is split before "cd" and the split undone; "xy" is typed after "b"
/// (before the undone head in the list) and the paragraph split between "x" and "y"; a move of
/// the first half ("abx") leaves "ycd" where it is (the undone section followed the first half,
/// the section that holds the element its head was inserted after, and "cd" went with "abx").
#[test]
fn an_undone_split_follows_a_later_cut_of_the_text_before_it() {
    for swap in [false, true] {
        let (base, h) = paragraphs(&["abcd", "z"]);
        let (mut a, mut b) = two(&base, swap);
        let p = at(&a, h[0], 2);
        head_at(&mut a, p);
        assert!(a.undo().unwrap());
        let p = at(&a, h[0], 2);
        a.transact()
            .insert(p, "xy", InsertMarks::Exact(&[]))
            .unwrap();
        a.close_group();
        assert_eq!(para(&a), ["abxycd", "z"]);
        let p = at(&a, h[0], 3);
        head_at(&mut a, p);
        assert_eq!(para(&a), ["abx", "ycd", "z"]);
        mv(&mut a, &[h[0]], Destination::End);
        assert_eq!(para(&a), ["ycd", "z", "abx"], "swap {swap}");
        sync(&mut a, &mut b);
        assert_eq!(para(&b), ["ycd", "z", "abx"], "swap {swap}");
    }
}

/// The same past a section made between the halves whose making is undone too, which keeps its
/// own key (it cut nothing): made while the first half was moved away, its key lies where the
/// first half was then; once every step is undone, the text is as it was.
#[test]
fn everything_undone_past_a_section_made_between_the_halves() {
    for swap in [false, true] {
        let (base, h) = paragraphs(&["q", "hello world", "z"]);
        let (mut u, mut v) = two(&base, swap);
        let mut w = copy(&base, 4);
        let p = at(&u, h[1], 6);
        head_at(&mut u, p);
        sync3(&mut [&mut u, &mut v, &mut w]);
        mv(&mut v, &[h[1]], Destination::End);
        sync3(&mut [&mut u, &mut v, &mut w]);
        assert_eq!(para(&w), ["q", "world", "z", "hello "], "swap {swap}");
        // W makes a section at the end of "hello ", shown at the end, between the halves in the list.
        let r = at(&w, h[1], 6);
        head_at(&mut w, r);
        sync3(&mut [&mut u, &mut v, &mut w]);
        assert_eq!(para(&w), ["q", "world", "z", "hello ", ""], "swap {swap}");
        assert!(v.undo().unwrap());
        sync3(&mut [&mut u, &mut v, &mut w]);
        assert!(w.undo().unwrap());
        sync3(&mut [&mut u, &mut v, &mut w]);
        assert!(u.undo().unwrap());
        sync3(&mut [&mut u, &mut v, &mut w]);
        assert_eq!(para(&u), ["q", "hello world", "z"], "swap {swap}");
    }
}

/// A behaviour chosen: a join into a moved section, then the move undone: the joined
/// section's text keeps its own section's place.
#[test]
fn a_join_into_a_moved_section_then_the_move_undone() {
    let (base, h) = paragraphs(&["d", "w", "x"]);
    let (mut a, mut b) = two(&base, false);
    mv(&mut a, &[h[2]], Destination::Before(h[1]));
    sync(&mut a, &mut b);
    assert_eq!(para(&a), ["d", "x", "w"]);
    let p = b.position_of(h[1]).unwrap().pos;
    b.transact().delete(p..p + 1).unwrap();
    b.close_group();
    sync(&mut a, &mut b);
    assert_eq!(para(&a), ["d", "xw"]);
    assert!(a.undo().unwrap());
    sync(&mut a, &mut b);
    assert_eq!(para(&a), ["dw", "x"]);
}

/// A behaviour chosen: a join of the destination at the same time as a move into its gap: the
/// joined text shows after the moved section.
#[test]
fn a_join_of_the_destination_at_the_same_time() {
    for swap in [false, true] {
        let (base, h) = paragraphs(&["x", "y", "z"]);
        let (mut a, mut b) = two(&base, swap);
        mv(&mut a, &[h[2]], Destination::Before(h[1]));
        let p = b.position_of(h[1]).unwrap().pos;
        b.transact().delete(p..p + 1).unwrap();
        b.close_group();
        sync(&mut a, &mut b);
        assert_eq!(para(&a), ["x", "zy"], "swap {swap}");
    }
}

/// An undo of a split at the same time as a move of its first half:
/// the second half follows the first half to where its move put it.
#[test]
fn an_undo_of_a_split_while_its_first_half_moves() {
    for swap in [false, true] {
        let (base, h) = paragraphs(&["t", "xn"]);
        let (mut a, mut e) = two(&base, swap);
        let mut b = copy(&base, 4);
        let p = at(&a, h[1], 1);
        head_at(&mut a, p);
        sync3(&mut [&mut a, &mut e, &mut b]);
        mv(&mut b, &[h[1]], Destination::End);
        sync3(&mut [&mut a, &mut e, &mut b]);
        // At once: E moves X to the top, A undoes the split.
        mv(&mut e, &[h[1]], Destination::Before(h[0]));
        assert!(a.undo().unwrap());
        sync3(&mut [&mut a, &mut e, &mut b]);
        assert_eq!(para(&a), ["xn", "t"], "swap {swap}");
    }
}

/// A behaviour chosen: a split at the end of a section at the same time as typing there may take the
/// typing with it (the list's tie by ids decides), the same on both replicas.
#[test]
fn a_split_at_the_same_place_as_typing_may_take_it() {
    let mut taken = 0;
    for swap in [false, true] {
        let (base, h) = paragraphs(&["s", "t"]);
        let (mut u, mut v) = two(&base, swap);
        let p = at(&u, h[0], 1);
        u.transact()
            .insert(p, "x", InsertMarks::Exact(&[]))
            .unwrap();
        u.close_group();
        let n = head_at(&mut v, p);
        mv(&mut v, &[n], Destination::End);
        sync(&mut u, &mut v);
        let shown = para(&u);
        assert!(
            shown == ["sx", "t", ""] || shown == ["s", "t", "x"],
            "{shown:?}"
        );
        taken += (shown == ["s", "t", "x"]) as usize;
    }
    // (In one of the two orders of ids the typing goes with the new section.)
    assert_eq!(taken, 1);
}

/// A move whose only effect is on a section whose head is deleted is a step of its
/// own, not part of the step before it.
#[test]
fn a_move_of_a_headless_section_alone_is_a_step() {
    let (mut a, h) = paragraphs(&["a", "b", "c"]);
    let p = a.position_of(h[1]).unwrap().pos;
    a.transact().delete(p..p + 1).unwrap();
    a.close_group();
    assert_eq!(para(&a), ["ab", "c"]);
    let steps = a.undo_steps();
    mv(&mut a, &[h[1]], Destination::End);
    assert_eq!(para(&a), ["a", "cb"]);
    assert_eq!(a.undo_steps(), steps + 1, "the move is a step");
    assert!(a.undo().unwrap());
    assert_eq!(para(&a), ["ab", "c"]);
}

/// The depth grows one level a cycle of "move a section between two that were split
/// from one, then split it", and a writer is refused at the format's 64 components, while a
/// second replica given every step holds the same document (nothing depends on a setting).
#[test]
fn depth_grows_one_level_a_cycle() {
    let (base, h) = paragraphs(&["a", "b"]);
    let mut a = copy(&base, 2);
    let mut b = copy(&base, 3);
    // Two siblings: "b" split.
    let p = at(&a, h[1], 1);
    let mut s1 = h[1];
    let mut s2 = head_at(&mut a, p);
    let mut refused = None;
    for cycle in 0..70 {
        let f = head_at(&mut a, 0);
        a.transact()
            .insert(1, "f", InsertMarks::Exact(&[]))
            .unwrap();
        a.close_group();
        let r = a.transact().move_sections(&[f], Destination::Before(s2));
        a.close_group();
        if let Err(e) = r {
            assert_eq!(e, iw_crdt::Error::Limit(iw_crdt::LimitKind::KeyDepth));
            refused = Some(cycle);
            break;
        }
        // Split the moved section: its two halves are the next siblings.
        let p = at(&a, f, 1);
        let f2 = head_at(&mut a, p);
        s1 = f;
        s2 = f2;
        sync(&mut a, &mut b);
    }
    let _ = s1;
    assert_eq!(
        refused,
        Some(63),
        "63 moves made, the 64th refused (64 components)"
    );
    sync(&mut a, &mut b);
}

/// Two moves that name the same two sections win or lose them together (every choice
/// of a move has its stamp), in both orders of stamps.
#[test]
fn a_move_of_several_sections_wins_or_loses_together() {
    for swap in [false, true] {
        let (base, h) = paragraphs(&["a", "b", "c", "d"]);
        let (mut x, mut y) = two(&base, swap);
        mv(&mut x, &[h[1], h[2]], Destination::End);
        mv(&mut y, &[h[2], h[1]], Destination::Before(h[0]));
        sync(&mut x, &mut y);
        let shown = para(&x);
        assert!(
            shown == ["a", "d", "b", "c"] || shown == ["c", "b", "a", "d"],
            "swap {swap}: {shown:?}"
        );
    }
}

/// A plain embed is an element of the run of the head before it: it moves with it.
#[test]
fn a_plain_embed_is_in_the_run_of_the_head_before_it() {
    let (mut a, h) = paragraphs(&["a", "b"]);
    let p = at(&a, h[0], 1);
    a.transact()
        .insert_embed(p, &[], InsertMarks::Exact(&[]))
        .unwrap();
    a.transact()
        .insert(p + 1, "e", InsertMarks::Exact(&[]))
        .unwrap();
    a.close_group();
    assert_eq!(para(&a), ["a", "e", "b"]);
    mv(&mut a, &[h[0]], Destination::End);
    assert_eq!(para(&a), ["b", "a", "e"]);
}

/// A head made at the start takes the first section into its run and is shown
/// first; a move before the first head puts a section right after the first section.
#[test]
fn a_head_at_the_start_takes_the_first_section() {
    let mut a = doc(2);
    a.transact()
        .insert(0, "pre", InsertMarks::Exact(&[]))
        .unwrap();
    let x = a
        .transact()
        .insert_head(3, &[], InsertMarks::Exact(&[]))
        .unwrap();
    a.transact()
        .insert(4, "x", InsertMarks::Exact(&[]))
        .unwrap();
    a.close_group();
    assert_eq!(para(&a), ["pre", "x"]);
    let s = a
        .transact()
        .insert_head(0, &[], InsertMarks::Exact(&[]))
        .unwrap();
    a.close_group();
    assert_eq!(para(&a), ["pre", "x"]);
    assert_eq!(a.section_of(a.elem_at(1).unwrap()), Some(Some(s)));
    mv(&mut a, &[x], Destination::Before(s));
    assert_eq!(para(&a), ["x", "pre"]);
    let b = copy(&a, 3);
    assert_eq!(para(&b), ["x", "pre"]);
}

/// An undo of a move that someone else moved on does nothing; an undo of a move a concurrent
/// one overrode does nothing; crossing undos of two moves put back the place before both (as
/// crossing undos of a register put back its value before both); a redo after another moved
/// leaves their place.
#[test]
fn undos_of_moves_follow_the_rule_of_registers() {
    for swap in [false, true] {
        // Moved on by another.
        let (base, h) = paragraphs(&["a", "b", "c"]);
        let (mut x, mut y) = two(&base, swap);
        mv(&mut x, &[h[0]], Destination::End);
        sync(&mut x, &mut y);
        mv(&mut y, &[h[0]], Destination::Before(h[2]));
        sync(&mut x, &mut y);
        assert_eq!(para(&x), ["b", "a", "c"]);
        assert!(x.undo().unwrap());
        sync(&mut x, &mut y);
        assert_eq!(para(&x), ["b", "a", "c"], "moved on: nothing changes");
        // Crossing undos (each not having seen the other's).
        assert!(y.undo().unwrap());
        sync(&mut x, &mut y);
        assert_eq!(para(&x), ["a", "b", "c"]);
        // Overridden by a concurrent move, then both undo in turn.
        let (mut x, mut y) = two(&base, swap);
        mv(&mut x, &[h[0]], Destination::End);
        mv(&mut y, &[h[0]], Destination::Before(h[2]));
        sync(&mut x, &mut y);
        let won = para(&x);
        assert!(won == ["b", "c", "a"] || won == ["b", "a", "c"], "{won:?}");
        let (loser, winner) = if won == ["b", "c", "a"] {
            (&mut y, &mut x)
        } else {
            (&mut x, &mut y)
        };
        assert!(loser.undo().unwrap());
        let mut l2 = std::mem::replace(loser, doc(99));
        let mut w2 = std::mem::replace(winner, doc(98));
        sync(&mut l2, &mut w2);
        assert_eq!(para(&l2), won, "overridden: nothing changes");
        assert!(w2.undo().unwrap());
        sync(&mut l2, &mut w2);
        assert_eq!(para(&l2), ["a", "b", "c"]);
        // A redo after another moved since: their place stays.
        let (mut x, mut y) = two(&base, swap);
        mv(&mut x, &[h[0]], Destination::End);
        assert!(x.undo().unwrap());
        sync(&mut x, &mut y);
        mv(&mut y, &[h[0]], Destination::Before(h[2]));
        sync(&mut x, &mut y);
        assert!(x.redo().unwrap());
        sync(&mut x, &mut y);
        assert_eq!(
            para(&x),
            ["b", "a", "c"],
            "a redo leaves another's later move"
        );
    }
}

/// What an undo brings back inside a moved section comes back in it, between its
/// neighbours, also when the section was moved twice.
#[test]
fn an_undone_deletion_comes_back_in_the_moved_section() {
    for swap in [false, true] {
        let (base, h) = paragraphs(&["abc", "z"]);
        let (mut x, mut y) = two(&base, swap);
        let p = at(&x, h[0], 1);
        x.transact().delete(p..p + 1).unwrap();
        x.close_group();
        sync(&mut x, &mut y);
        mv(&mut y, &[h[0]], Destination::End);
        sync(&mut x, &mut y);
        mv(&mut x, &[h[1]], Destination::End);
        sync(&mut x, &mut y);
        assert_eq!(para(&x), ["ac", "z"]);
        // x's undo of its own move, then of its deletion.
        assert!(x.undo().unwrap());
        assert!(x.undo().unwrap());
        sync(&mut x, &mut y);
        assert_eq!(para(&x), ["z", "abc"], "swap {swap}");
    }
}

/// A style made on text at the same time as its section moves stays on that text, and its
/// undo and redo reach it there.
#[test]
fn a_style_at_the_same_time_as_a_move_stays_on_the_text() {
    for swap in [false, true] {
        let (base, h) = paragraphs(&["xy", "z"]);
        let (mut a, mut b) = two(&base, swap);
        mv(&mut a, &[h[0]], Destination::End);
        let p = at(&b, h[0], 0);
        b.transact()
            .mark(p..p + 1, "bold", iw_crdt::Value::Bool(true))
            .unwrap();
        b.close_group();
        sync(&mut a, &mut b);
        let bold = |d: &Doc| {
            let p = at(d, h[0], 0);
            d.marks_at(p).unwrap().get("bold").cloned()
        };
        assert_eq!(para(&a), ["z", "xy"]);
        assert_eq!(bold(&a), Some(iw_crdt::Value::Bool(true)), "swap {swap}");
        assert!(b.undo().unwrap());
        sync(&mut a, &mut b);
        assert_eq!(bold(&a), None);
        assert!(b.redo().unwrap());
        sync(&mut a, &mut b);
        assert_eq!(bold(&a), Some(iw_crdt::Value::Bool(true)));
    }
}

/// A section moved while its maker undoes making it goes, but for others' words, which stay
/// where it was moved to.
#[test]
fn a_section_moved_while_its_maker_undoes_making_it() {
    for swap in [false, true] {
        let (base, h) = paragraphs(&["p", "q"]);
        let (mut a, mut c) = two(&base, swap);
        let mut d = copy(&base, 4);
        let n = {
            let mut t = a.transact();
            let pos = t.doc().position_of(h[0]).unwrap().pos + 2;
            let n = t.insert_head(pos, &[], InsertMarks::Exact(&[])).unwrap();
            t.insert(pos + 1, "aa", InsertMarks::Exact(&[])).unwrap();
            n
        };
        a.close_group();
        sync3(&mut [&mut a, &mut c, &mut d]);
        let p = at(&c, n, 2);
        c.transact()
            .insert(p, "c", InsertMarks::Exact(&[]))
            .unwrap();
        c.close_group();
        mv(&mut d, &[n], Destination::End);
        assert!(a.undo().unwrap());
        sync3(&mut [&mut a, &mut c, &mut d]);
        assert_eq!(para(&a), ["p", "qc"], "swap {swap}");
        assert_eq!(a.position_of(n).map(|x| x.visible), Some(false));
    }
}

/// `Change::Move` for a local move, its undo and an import: what an editor follows.
#[test]
fn changes_follow_a_move_an_undo_and_an_import() {
    use iw_crdt::Change;
    let (base, h) = paragraphs(&["ab", "cd"]);
    let (mut a, mut b) = two(&base, false);
    a.take_changes();
    b.take_changes();
    mv(&mut a, &[h[0]], Destination::End);
    let moves = |d: &mut Doc| -> Vec<Change> {
        d.take_changes()
            .into_iter()
            .flat_map(|s| s.changes)
            .filter(|c| matches!(c, Change::Move { .. }))
            .collect()
    };
    let head = h[0];
    assert_eq!(
        moves(&mut a),
        [Change::Move {
            from: 0,
            len: 3,
            to: 3,
            head
        }]
    );
    sync(&mut a, &mut b);
    assert_eq!(
        moves(&mut b),
        [Change::Move {
            from: 0,
            len: 3,
            to: 3,
            head
        }]
    );
    assert!(a.undo().unwrap());
    assert_eq!(
        moves(&mut a),
        [Change::Move {
            from: 3,
            len: 3,
            to: 0,
            head
        }]
    );
}

/// A cursor at the end of a moved section goes with it; one on the next section's head stays
/// with that one.
#[test]
fn a_cursor_at_the_end_of_a_moved_section_goes_with_it() {
    use iw_crdt::Assoc;
    let (mut a, h) = paragraphs(&["ab", "cd", "ef"]);
    let end = a.cursor(3, Assoc::Before).unwrap();
    let next = a.cursor(3, Assoc::After).unwrap();
    mv(&mut a, &[h[0]], Destination::End);
    assert_eq!(para(&a), ["cd", "ef", "ab"]);
    assert_eq!(a.resolve(&end), Some(9));
    assert_eq!(a.resolve(&next), Some(0));
}

// ----- crafted operations (FORMAT.md, version 3: what no writer makes has no effect) ----------

/// Writes updates of format 3 by hand: one peer table, operations of their own.
struct Craft {
    peers: Vec<u64>,
    ops: Vec<u8>,
    n: u64,
}

impl Craft {
    fn new(peers: &[u64]) -> Craft {
        Craft {
            peers: peers.to_vec(),
            ops: Vec::new(),
            n: 0,
        }
    }
    fn vi(&mut self, mut v: u64) {
        loop {
            let b = (v & 0x7f) as u8;
            v >>= 7;
            if v == 0 {
                self.ops.push(b);
                return;
            }
            self.ops.push(b | 0x80);
        }
    }
    fn peer(&self, p: u64) -> u64 {
        self.peers
            .iter()
            .position(|x| *x == p)
            .expect("in the table") as u64
    }
    fn id(&mut self, id: Option<Id>) {
        match id {
            None => self.vi(0),
            Some(id) => {
                let i = self.peer(id.peer.get());
                self.vi(i + 1);
                self.vi(id.counter);
            }
        }
    }
    fn head_op(&mut self, peer: u64, counter: u64, lamport: u64, left: Option<Id>, prefix: &[Id]) {
        self.ops.push(12);
        let i = self.peer(peer);
        self.vi(i);
        self.vi(counter);
        self.vi(lamport);
        self.id(left);
        self.id(None);
        self.id(None);
        self.vi(0); // vv
        self.vi(0); // marks
        self.vi(0); // fields
        self.vi(prefix.len() as u64);
        for p in prefix {
            self.id(Some(*p));
        }
        self.n += 1;
    }
    #[allow(clippy::too_many_arguments)]
    fn move_op(
        &mut self,
        peer: u64,
        counter: u64,
        lamport: u64,
        heads: &[Id],
        prefix: &[Id],
        gap: Option<Id>,
        left: Option<Id>,
        right: Option<Id>,
    ) {
        self.ops.push(13);
        let i = self.peer(peer);
        self.vi(i);
        self.vi(counter);
        self.vi(lamport);
        self.vi(heads.len() as u64);
        for h in heads {
            self.id(Some(*h));
        }
        self.vi(prefix.len() as u64);
        for p in prefix {
            self.id(Some(*p));
        }
        self.id(gap);
        self.id(left);
        self.id(right);
        self.n += 1;
    }
    fn key_back(&mut self, peer: u64, counter: u64, lamport: u64, head: Id, of: Option<Id>) {
        self.ops.push(14);
        let i = self.peer(peer);
        self.vi(i);
        self.vi(counter);
        self.vi(lamport);
        self.id(Some(head));
        self.id(of);
        self.n += 1;
    }
    fn delete_op(&mut self, peer: u64, counter: u64, lamport: u64, target: Id) {
        self.ops.push(3);
        let i = self.peer(peer);
        self.vi(i);
        self.vi(counter);
        self.vi(lamport);
        self.vi(1);
        let t = self.peer(target.peer.get());
        self.vi(t);
        self.vi(target.counter);
        self.vi(1);
        self.n += 1;
    }
    fn bytes(&self) -> Vec<u8> {
        let mut out = b"RTCU".to_vec();
        let mut w = Craft::new(&[]);
        w.vi(3);
        out.extend(w.ops);
        out.extend(7u64.to_le_bytes());
        let mut w = Craft::new(&[]);
        w.vi(0); // flags
        w.vi(0); // strings
        w.vi(self.peers.len() as u64);
        for p in &self.peers {
            w.vi(*p);
        }
        w.vi(self.n);
        out.extend(w.ops);
        out.extend(&self.ops);
        out
    }
}

fn pid(p: u64, c: u64) -> Id {
    Id::new(PeerId::new(p).unwrap(), c)
}

/// A `Head` whose prefix holds 64 positions is a plain embed (the text typed after it
/// stays, shown with the section before it), one of 63 is a head, on every replica alike; a
/// `Head` whose prefix names what is no position is a plain embed too.
#[test]
fn depth_is_the_formats_not_a_replicas() {
    let texts: Vec<String> = (0..64).map(|i| format!("p{i}")).collect();
    let refs: Vec<&str> = texts.iter().map(|s| s.as_str()).collect();
    let (base, h) = paragraphs(&refs);
    let mut a = copy(&base, 2);
    // One move of the 64 sections to the end: 64 positions of the end's gap, counters 0..64 of
    // peer 2.
    mv(&mut a, &h, Destination::End);
    let positions: Vec<Id> = (0..64).map(|c| pid(2, c)).collect();
    let mut b = copy(&a, 3);
    let last = *h.last().unwrap();
    let mut c = Craft::new(&[1, 2, 9]);
    // Peer 9: a head with 64 positions, one with 63, one that names a character as a position.
    c.head_op(9, 0, 500, Some(last), &positions);
    c.head_op(9, 1, 501, Some(pid(9, 0)), &positions[..63]);
    let char_of_p0 = Id::new(h[0].peer, h[0].counter + 1);
    c.head_op(9, 2, 502, Some(pid(9, 1)), &[char_of_p0]);
    let u = c.bytes();
    a.import(&u).unwrap();
    b.import(&u).unwrap();
    for d in [&a, &b] {
        d.check_invariants().unwrap();
        assert_eq!(
            d.is_head(pid(9, 0)),
            Some(false),
            "64 positions: a plain embed"
        );
        assert_eq!(d.is_head(pid(9, 1)), Some(true), "63 positions: a head");
        assert_eq!(
            d.is_head(pid(9, 2)),
            Some(false),
            "a character is no position"
        );
    }
    assert_eq!(a.text(), b.text());
    assert_eq!(a.digest(), b.digest());
}

/// A `KeyBack` whose `of` names the position a move made for another of its heads
/// does not stand; one that names the head's own choice does.
#[test]
fn a_back_of_another_counter_of_a_move_does_not_stand() {
    let (base, h) = paragraphs(&["a", "b", "c", "d"]);
    let mut x = copy(&base, 2);
    // Peer 2 moves a and b to the end: choices 0@2 (a) and 1@2 (b).
    mv(&mut x, &[h[0], h[1]], Destination::End);
    let mut y = copy(&x, 3);
    // Peer 3 moves a to the start.
    mv(&mut y, &[h[0]], Destination::Before(h[2]));
    let u = y.export_since(&x.version());
    x.import(&u).unwrap();
    assert_eq!(para(&x), ["a", "c", "d", "b"]);
    // A crafted back of a's register naming b's choice, with the largest stamp: it does not
    // stand, and a stays where peer 3 put it.
    let mut c = Craft::new(&[1, 2, 3, 9]);
    c.key_back(9, 0, 900, h[0], Some(pid(2, 1)));
    x.import(&c.bytes()).unwrap();
    x.check_invariants().unwrap();
    assert_eq!(para(&x), ["a", "c", "d", "b"]);
    // One naming a's own choice stands: a back at peer 2's place.
    let mut c = Craft::new(&[1, 2, 3, 9]);
    c.key_back(9, 1, 901, h[0], Some(pid(2, 0)));
    x.import(&c.bytes()).unwrap();
    x.check_invariants().unwrap();
    assert_eq!(para(&x), ["c", "d", "a", "b"]);
}

/// A `Move` is one operation of several counters: an input that holds an operation
/// overlapping its counters is refused whole, and so is one that does after it was integrated.
#[test]
fn a_move_cut_or_overlapped_is_refused() {
    let (base, h) = paragraphs(&["a", "b", "c"]);
    let mut x = copy(&base, 2);
    let mut c = Craft::new(&[1, 9]);
    c.move_op(9, 0, 100, &[h[0], h[1]], &[], None, None, None);
    let moved = c.bytes();
    // Overlapping in one input: counter 1 of peer 9 is the move's.
    c.delete_op(9, 1, 101, Id::new(h[2].peer, h[2].counter + 1));
    let before = x.text();
    assert!(
        x.import(&c.bytes()).is_err(),
        "an input with a part of a move is refused"
    );
    assert_eq!(x.text(), before);
    x.import(&moved).unwrap();
    assert_eq!(para(&x), ["c", "a", "b"]);
    let mut c = Craft::new(&[1, 9]);
    c.delete_op(9, 1, 101, Id::new(h[2].peer, h[2].counter + 1));
    assert!(
        matches!(x.import(&c.bytes()), Err(iw_crdt::Error::Conflict(_))),
        "an operation inside a move integrated is refused"
    );
    x.check_invariants().unwrap();
}

/// FORMAT.md, version 3, "Without effect": a `Move` whose gap is no head, whose origins are no
/// positions of its gap, whose prefix names a head, or that names a head that is no head, makes
/// no position and moves nothing, the same on every replica; an honest move after them works.
#[test]
fn moves_without_effect_are_the_same_everywhere() {
    let (base, h) = paragraphs(&["a", "b", "c"]);
    let mut x = copy(&base, 2);
    let mut y = copy(&base, 3);
    let ch = Id::new(h[0].peer, h[0].counter + 1);
    let mut c = Craft::new(&[1, 9]);
    c.move_op(9, 0, 100, &[h[0]], &[], Some(ch), None, None);
    c.move_op(9, 1, 101, &[h[0]], &[], None, Some(ch), None);
    c.move_op(9, 2, 102, &[h[0]], &[h[1]], None, None, None);
    c.move_op(9, 3, 103, &[ch], &[], None, None, None);
    let u = c.bytes();
    x.import(&u).unwrap();
    y.import(&u).unwrap();
    for d in [&x, &y] {
        d.check_invariants().unwrap();
        assert_eq!(para(d), ["a", "b", "c"]);
    }
    mv(&mut x, &[h[0]], Destination::End);
    let u = x.export_since(&y.version());
    y.import(&u).unwrap();
    assert_eq!(para(&y), ["b", "c", "a"]);
    y.check_invariants().unwrap();
}

/// A back whose `of` arrives after it stands from then on: three replicas, the
/// undo's back delivered before the move it names.
#[test]
fn a_back_whose_of_comes_later_stands_then() {
    let (base, h) = paragraphs(&["a", "b", "c"]);
    let mut p = copy(&base, 2);
    let mut q = copy(&base, 3);
    let mut r = copy(&base, 4);
    // P moves a to the end; Q, having it, moves a before c; Q undoes: its back names P's choice.
    let v0 = q.version();
    mv(&mut p, &[h[0]], Destination::End);
    let from_p = p.export_since(&v0);
    q.import(&from_p).unwrap();
    let vq = q.version();
    mv(&mut q, &[h[0]], Destination::Before(h[2]));
    assert!(q.undo().unwrap());
    q.check_invariants().unwrap();
    assert_eq!(para(&q), ["b", "c", "a"]);
    let from_q = q.export_since(&vq);
    // R gets Q's operations first: the back names a choice R does not have.
    r.import(&from_q).unwrap();
    r.check_invariants().unwrap();
    r.import(&from_p).unwrap();
    r.check_invariants().unwrap();
    assert_eq!(para(&r), ["b", "c", "a"]);
    assert_eq!(r.digest(), q.digest());
}

/// Two heads made at one place at the same time, the second ordered after the first in the
/// list, where the first's text holds the `left` of an undone split: that text is the second's
/// now, and the undone head is noted there (it was noted under the section that holds the second
/// head's `left`, which is not the one the second head cut: `check_invariants` refused it).
#[test]
fn a_head_made_beside_another_at_one_place_cuts_the_text_it_lands_before() {
    for swap in [false, true] {
        let (base, h) = paragraphs(&["xyz"]);
        let (mut a, mut b) = two(&base, swap);
        // A: a head right after P's head (it takes "xyz"), then a split after "x", undone.
        let m = head_at(&mut a, 1);
        let p = at(&a, m, 1);
        head_at(&mut a, p);
        assert!(a.undo().unwrap());
        a.check_invariants().unwrap();
        // B, at the same time: a head at the same place.
        let n = head_at(&mut b, 1);
        sync(&mut a, &mut b);
        assert_eq!(para(&a), para(&b), "swap {swap}");
        let _ = (h, n);
    }
}

// ----- an insertion right after any element (DESIGN.md, "Writing after an element") ----------

/// A document `["Intro", "z"]` whose first head and text replica A deleted while replica B typed
/// "XY" at the start of its text: the deleted head's section shows "XY". Both replicas, the
/// deleted head, the head of "z".
fn a_deleted_head_with_words(swap: bool) -> (Doc, Doc, Id, Id) {
    let (base, h) = paragraphs(&["Intro", "z"]);
    let (mut a, mut b) = two(&base, swap);
    a.transact().delete(0..6).unwrap();
    a.close_group();
    b.transact()
        .insert(1, "XY", InsertMarks::Exact(&[]))
        .unwrap();
    b.close_group();
    sync(&mut a, &mut b);
    assert_eq!(para(&a), ["XY", "z"]);
    (a, b, h[0], h[1])
}

/// Text written right after a deleted head is in its section, at its start, before what was
/// there: it is shown with the section and moves with it, in both orders of stamps, moved
/// before or after the writing, through an export, an import and a snapshot.
#[test]
fn an_insertion_after_a_deleted_head_goes_into_its_run() {
    for swap in [false, true] {
        for move_first in [false, true] {
            let (mut a, mut b, h, z) = a_deleted_head_with_words(swap);
            if move_first {
                mv(&mut b, &[h], Destination::End);
            }
            a.transact()
                .insert_after(Some(h), "q", InsertMarks::Exact(&[]))
                .unwrap();
            a.close_group();
            let q = a.elem_at(0).unwrap();
            assert_eq!(
                a.section_of(q),
                Some(Some(h)),
                "in the deleted head's section"
            );
            assert_eq!(para(&a), ["qXY", "z"]);
            if !move_first {
                mv(&mut b, &[h], Destination::End);
            }
            sync(&mut a, &mut b);
            // (A section whose head is not visible continues the paragraph shown before it.)
            assert_eq!(para(&a), ["zqXY"], "swap {swap} move first {move_first}");
            assert_eq!(a.next_section(Some(z)), Some(h), "moved with its section");
            let c = copy(&a, 9);
            c.check_invariants().unwrap();
            assert_eq!(para(&c), ["zqXY"]);
            assert_eq!(c.section_of(q), Some(Some(h)));
            // Its undo takes it out; the section stays where it was moved.
            assert!(a.undo().unwrap());
            sync(&mut a, &mut b);
            assert_eq!(para(&b), ["zXY"]);
        }
    }
}

/// An insertion right after a deleted character is shown where that character was.
#[test]
fn an_insertion_after_a_deleted_element_is_shown_where_its_place_is() {
    let (mut d, _) = paragraphs(&["abc"]);
    let b = d.elem_at(2).unwrap();
    d.transact().delete(2..3).unwrap();
    d.close_group();
    d.transact()
        .insert_after(Some(b), "X", InsertMarks::Exact(&[]))
        .unwrap();
    d.close_group();
    assert_eq!(para(&d), ["aXc"]);
    let x = d.elem_at(2).unwrap();
    let p = d.position_of(x).unwrap();
    assert!(p.visible && p.inserted && p.pos == 2);
    // And after a visible element it is the plain insertion at the place after it.
    let mut e = copy(&d, 2);
    e.transact()
        .insert_after(Some(x), "Y", InsertMarks::Exact(&[]))
        .unwrap();
    e.close_group();
    let mut f = copy(&d, 2);
    f.transact()
        .insert(3, "Y", InsertMarks::Exact(&[]))
        .unwrap();
    f.close_group();
    assert_eq!(para(&e), ["aXYc"]);
    assert_eq!(e.digest(), f.digest(), "the same operation");
}

/// A head made right after a deleted head takes the deleted head's whole run: the words typed
/// into it are the new section's, shown where the deleted head's section is.
#[test]
fn a_head_inserted_after_a_deleted_head_takes_its_run() {
    for swap in [false, true] {
        let (mut a, mut b, h, _) = a_deleted_head_with_words(swap);
        let n = a
            .transact()
            .insert_head_after(Some(h), &[], InsertMarks::Exact(&[]))
            .unwrap();
        a.close_group();
        assert!(a.is_head(n).unwrap());
        let x = a.elem_at(1).unwrap();
        assert_eq!(a.section_of(x), Some(Some(n)));
        assert_eq!(para(&a), ["XY", "z"]);
        assert_eq!(
            a.next_section(Some(h)),
            Some(n),
            "right after the deleted head's"
        );
        sync(&mut a, &mut b);
        assert_eq!(para(&b), ["XY", "z"], "swap {swap}");
        // Undone, its key is derived from the deleted head's section: the words follow it.
        assert!(a.undo().unwrap());
        assert_eq!(a.derived_from(n).unwrap(), Some(Some(h)));
        mv(&mut a, &[h], Destination::End);
        sync(&mut a, &mut b);
        assert_eq!(para(&b), ["zXY"], "swap {swap}");
        assert_eq!(
            b.sections().last(),
            Some(&n),
            "after the deleted head's section"
        );
        // An embed made after an element is no head.
        let e = a
            .transact()
            .insert_embed_after(Some(h), &[], InsertMarks::Exact(&[]))
            .unwrap();
        a.close_group();
        assert_eq!(a.is_head(e), Some(false));
        a.check_invariants().unwrap();
    }
}

/// Text written right after the head of a section whose making was undone (a split, its key
/// derived from the section it was cut from) is in that section and follows it.
#[test]
fn an_insertion_after_an_undone_element_follows_its_section() {
    for swap in [false, true] {
        let (base, h) = paragraphs(&["hello world", "z"]);
        let (mut u, mut v) = two(&base, swap);
        let p = at(&u, h[0], 6);
        let n = head_at(&mut u, p);
        sync(&mut u, &mut v);
        assert!(u.undo().unwrap());
        sync(&mut u, &mut v);
        assert_eq!(para(&v), ["hello world", "z"]);
        let np = v.position_of(n).unwrap();
        assert!(!np.inserted && !np.visible, "its making undone");
        v.transact()
            .insert_after(Some(n), "Q", InsertMarks::Exact(&[]))
            .unwrap();
        v.close_group();
        assert_eq!(para(&v), ["hello Qworld", "z"]);
        let q = v.elem_at(7).unwrap();
        assert_eq!(v.section_of(q), Some(Some(n)));
        mv(&mut u, &[h[0]], Destination::End);
        sync(&mut u, &mut v);
        assert_eq!(para(&u), ["z", "hello Qworld"], "swap {swap}");
    }
}

/// An id that is no element here is refused, with or without text; nothing is written.
#[test]
fn inserting_after_an_unknown_element_is_refused() {
    let (mut d, _) = paragraphs(&["ab"]);
    let before = d.digest();
    let nobody = Id::new(PeerId::new(77).unwrap(), 5);
    for text in ["", "x"] {
        let r = d
            .transact()
            .insert_after(Some(nobody), text, InsertMarks::Exact(&[]));
        assert_eq!(r, Err(iw_crdt::Error::UnknownElement(nobody)));
    }
    let r = d
        .transact()
        .insert_head_after(Some(nobody), &[], InsertMarks::Exact(&[]));
    assert_eq!(r, Err(iw_crdt::Error::UnknownElement(nobody)));
    d.close_group();
    assert_eq!(d.digest(), before);
    assert_eq!(d.undo_steps(), 0);
}

/// `None` is the start of the list: the same operation as an insertion at position 0.
#[test]
fn inserting_after_none_is_the_start_of_the_list() {
    let (base, _) = paragraphs(&["ab", "cd"]);
    let mut a = copy(&base, 2);
    let mut b = copy(&base, 2);
    a.transact()
        .insert_after(None, "q", InsertMarks::Exact(&[]))
        .unwrap();
    b.transact()
        .insert(0, "q", InsertMarks::Exact(&[]))
        .unwrap();
    assert_eq!(a.digest(), b.digest());
    assert_eq!(para(&a), ["q", "ab", "cd"]);
}

/// `section_end` is the last element of a section's run in the list, whatever its state, the head
/// itself for an empty run; a writer that inserts a head after it makes a section that takes
/// nothing of the run; no head, no answer.
#[test]
fn section_end_is_the_last_element_of_the_run() {
    let (mut d, h) = paragraphs(&["abc", "z"]);
    let c = d.elem_at(3).unwrap();
    assert_eq!(d.section_end(h[0]).unwrap(), c);
    d.transact().delete(0..4).unwrap();
    d.close_group();
    assert_eq!(d.section_end(h[0]).unwrap(), c, "deleted elements count");
    let e = d.section_end(h[1]).unwrap();
    assert_eq!(e, d.elem_at(1).unwrap());
    let a = Id::new(c.peer, c.counter - 2);
    assert_eq!(d.section_end(a), Err(iw_crdt::Error::NotAHead(a)));
    let nobody = Id::new(PeerId::new(77).unwrap(), 5);
    assert_eq!(
        d.section_end(nobody),
        Err(iw_crdt::Error::UnknownElement(nobody))
    );
    // A head after the end of the deleted run: the run stays the deleted head's.
    let n = d
        .transact()
        .insert_head_after(Some(c), &[], InsertMarks::Exact(&[]))
        .unwrap();
    d.close_group();
    assert_eq!(d.section_of(c), Some(Some(h[0])));
    assert_eq!(d.section_end(n).unwrap(), n, "an empty run");
    assert!(d.undo().unwrap());
    assert!(d.undo().unwrap());
    assert_eq!(para(&d), ["abc", "z"]);
    assert_eq!(d.derived_from(n).unwrap(), None, "it cut nothing");
}

/// `derived_from` answers the section an undone split shows with, and nothing for a head that
/// shows its own key or a move's.
#[test]
fn derived_from_answers_the_section_an_undone_split_rejoins() {
    let (mut d, h) = paragraphs(&["hello world", "z"]);
    assert_eq!(d.derived_from(h[0]).unwrap(), None);
    let p = at(&d, h[0], 6);
    let n = head_at(&mut d, p);
    assert_eq!(d.derived_from(n).unwrap(), None, "made: its own key");
    assert!(d.undo().unwrap());
    assert_eq!(d.derived_from(n).unwrap(), Some(Some(h[0])));
    mv(&mut d, &[n], Destination::End);
    assert_eq!(d.derived_from(n).unwrap(), None, "a move of it stands");
    assert!(d.undo().unwrap());
    assert_eq!(d.derived_from(n).unwrap(), Some(Some(h[0])));
    let x = d.elem_at(1).unwrap();
    assert_eq!(d.derived_from(x), Err(iw_crdt::Error::NotAHead(x)));
}

/// A field written on an embed that is not visible is read and told who chose it, and the
/// embeds with a field of a name are listed; a group whose only write is such a field has no
/// effect of its own (a field of an object that is not there is part of no state).
#[test]
fn a_field_of_a_deleted_head_is_read_listed_and_no_effect_of_its_own() {
    use iw_crdt::Value;
    let (base, h) = paragraphs(&["ab", "cd"]);
    let mut a = copy(&base, 2);
    let mut b = copy(&base, 3);
    a.transact().delete(0..3).unwrap();
    a.close_group();
    let steps = a.undo_steps();
    a.transact()
        .set_field(h[0], "keep", Value::Bool(true))
        .unwrap();
    a.close_group();
    assert_eq!(a.undo_steps(), steps, "joined to the step before");
    assert_eq!(a.field(h[0], "keep"), Some(Value::Bool(true)));
    let me = a.peer();
    assert!(a.field_source(h[0], "keep").is_some_and(|s| s.peer == me));
    assert_eq!(a.field_source(h[1], "keep"), None);
    assert_eq!(a.embeds_with_field("keep"), vec![h[0]]);
    assert!(a.embeds_with_field("other").is_empty());
    sync(&mut a, &mut b);
    assert_eq!(b.field(h[0], "keep"), Some(Value::Bool(true)));
    assert_eq!(b.embeds_with_field("keep"), vec![h[0]]);
    b.transact().set_field(h[0], "keep", Value::Null).unwrap();
    b.close_group();
    sync(&mut a, &mut b);
    assert_eq!(a.field(h[0], "keep"), Some(Value::Null));
    assert_eq!(
        a.embeds_with_field("keep"),
        vec![h[0]],
        "written, whatever it shows"
    );
}

/// `plain_embeds` counts the embeds that are no heads, whatever their state: deleted, their
/// insertion undone, read from a snapshot, arrived by an import; a transaction taken back takes
/// its own back; heads never count.
#[test]
fn plain_embeds_are_counted_in_every_state() {
    let (base, _) = paragraphs(&["ab", "cd"]);
    assert_eq!(base.plain_embeds(), 0, "heads only");
    let mut a = copy(&base, 2);
    let mut b = copy(&base, 3);
    a.transact()
        .insert_embed(1, &[], InsertMarks::Exact(&[]))
        .unwrap();
    a.close_group();
    assert_eq!(a.plain_embeds(), 1);
    {
        let mut t = a.transact();
        t.insert_embed(0, &[], InsertMarks::Exact(&[])).unwrap();
        t.abort();
    }
    assert_eq!(
        a.plain_embeds(),
        1,
        "a transaction taken back takes its embed back"
    );
    a.transact().delete(1..2).unwrap();
    a.close_group();
    assert_eq!(a.plain_embeds(), 1, "deleted");
    assert!(a.undo().unwrap());
    assert!(a.undo().unwrap());
    let shown_plain = a
        .chunks()
        .filter_map(|c| match c {
            iw_crdt::Chunk::Embed { id, .. } => Some(id),
            iw_crdt::Chunk::Text { .. } => None,
        })
        .any(|id| a.is_head(id) == Some(false));
    assert!(!shown_plain, "none shown");
    assert_eq!(a.plain_embeds(), 1, "its insertion undone");
    sync(&mut a, &mut b);
    assert_eq!(b.plain_embeds(), 1, "imported, not shown");
    assert_eq!(copy(&b, 4).plain_embeds(), 1, "read from a snapshot");
    let p = b.len();
    b.transact()
        .insert_head(p, &[], InsertMarks::Exact(&[]))
        .unwrap();
    b.close_group();
    sync(&mut a, &mut b);
    assert_eq!(
        (a.plain_embeds(), b.plain_embeds()),
        (1, 1),
        "a head is no plain embed"
    );
}

// ----- the property test: convergence with sections and moves --------------------------------

/// SplitMix64.
struct Rng(u64);

impl Rng {
    fn new(seed: u64) -> Rng {
        Rng(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ 0xD1B5_4A32_D192_ED03)
    }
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
    fn between(&mut self, a: usize, b: usize) -> usize {
        a + self.below(b - a + 1)
    }
    fn chance(&mut self, p: f64) -> bool {
        (self.next() >> 11) as f64 / (1u64 << 53) as f64 <= p
    }
}

/// One random local action on `d` (closing its group or not), and what it was.
fn act(d: &mut Doc, rng: &mut Rng) -> String {
    use iw_crdt::Value;
    let len = d.len();
    let what = match rng.below(22) {
        0..=5 => {
            let pos = rng.between(0, len);
            let s: String = (0..rng.between(1, 3))
                .map(|_| (b'a' + rng.below(26) as u8) as char)
                .collect();
            let bold = [("bold", Value::Bool(true))];
            let marks: &[(&str, Value)] = if rng.chance(0.3) { &bold } else { &[] };
            d.transact()
                .insert(pos, &s, InsertMarks::Exact(marks))
                .unwrap();
            format!("insert {s:?} at {pos}")
        }
        6 | 7 => {
            let pos = rng.between(0, len);
            d.transact()
                .insert_head(
                    pos,
                    &[("k", Value::Int(rng.below(9) as i64))],
                    InsertMarks::Exact(&[]),
                )
                .unwrap();
            format!("head at {pos}")
        }
        8 | 9 => {
            let a = rng.between(0, len);
            let b = (a + rng.between(1, 5)).min(len);
            d.transact().delete(a..b).unwrap();
            format!("delete {a}..{b}")
        }
        10 => {
            let a = rng.between(0, len);
            let b = (a + rng.between(1, 6)).min(len);
            let v = if rng.chance(0.3) {
                Value::Null
            } else {
                Value::Bool(true)
            };
            d.transact().mark(a..b, "bold", v.clone()).unwrap();
            format!("bold {v:?} {a}..{b}")
        }
        11..=14 => {
            let all = d.sections();
            if all.is_empty() {
                return "no move".into();
            }
            let k = rng.between(1, 3.min(all.len()));
            let mut heads: Vec<Id> = Vec::new();
            for _ in 0..k {
                let h = all[rng.below(all.len())];
                if !heads.contains(&h) {
                    heads.push(h);
                }
            }
            let rest: Vec<Id> = all.iter().copied().filter(|h| !heads.contains(h)).collect();
            let to = if rest.is_empty() || rng.chance(0.2) {
                Destination::End
            } else {
                Destination::Before(rest[rng.below(rest.len())])
            };
            if rng.chance(0.05) {
                // A transaction that moves and is taken back.
                let mut t = d.transact();
                t.move_sections(&heads, to).unwrap();
                let at = t.doc().len();
                t.insert(at, "z", InsertMarks::Exact(&[])).unwrap();
                t.abort();
                format!("aborted move {heads:?} to {to:?}")
            } else {
                d.transact().move_sections(&heads, to).unwrap();
                format!("move {heads:?} to {to:?}")
            }
        }
        15 | 16 => format!("undo {}", d.undo().unwrap()),
        17 => format!("redo {}", d.redo().unwrap()),
        20 | 21 => {
            // Right after an element of the list, visible or not: a head (whatever its state),
            // the last element of a section's run, a visible element, or the start.
            let all = d.sections();
            let after = match rng.below(4) {
                0 if !all.is_empty() => Some(all[rng.below(all.len())]),
                1 if !all.is_empty() => d.section_end(all[rng.below(all.len())]).ok(),
                2 if len > 0 => d.elem_at(rng.below(len)).ok(),
                _ => None,
            };
            if rng.chance(0.3) {
                d.transact()
                    .insert_head_after(after, &[], InsertMarks::Exact(&[]))
                    .unwrap();
                format!("head after {after:?}")
            } else {
                d.transact()
                    .insert_after(after, "w", InsertMarks::Exact(&[]))
                    .unwrap();
                format!("insert \"w\" after {after:?}")
            }
        }
        _ => {
            if let Some(&h) = d.sections().get(rng.below(d.sections().len().max(1))) {
                let _ = d
                    .transact()
                    .set_field(h, "k", Value::Int(rng.below(9) as i64));
            }
            "field".into()
        }
    };
    if rng.chance(0.7) {
        d.close_group();
        format!("{what} | close")
    } else {
        what
    }
}

/// The changes `d` reported, applied to `mirror` (the visible characters, an embed as U+FFFC):
/// `Err` when they do not give its text.
fn follow(mirror: &mut Vec<char>, d: &mut Doc) -> Result<(), String> {
    use iw_crdt::{Change, Content};
    for set in d.take_changes() {
        for c in set.changes {
            match c {
                Change::Reset => *mirror = d.text().chars().collect(),
                Change::Insert { at, content, .. } => {
                    let chars: Vec<char> = match content {
                        Content::Text { text, .. } => text.chars().collect(),
                        Content::Embed { .. } => vec!['\u{FFFC}'],
                    };
                    if at > mirror.len() {
                        return Err(format!("an insertion at {at} past {}", mirror.len()));
                    }
                    mirror.splice(at..at, chars);
                }
                Change::Delete { at, len, .. } => {
                    if at + len > mirror.len() {
                        return Err(format!("a deletion {at}+{len} past {}", mirror.len()));
                    }
                    mirror.drain(at..at + len);
                }
                Change::Move { from, len, to, .. } => {
                    if from + len > mirror.len() {
                        return Err(format!("a move {from}+{len} past {}", mirror.len()));
                    }
                    let moved: Vec<char> = mirror.drain(from..from + len).collect();
                    if to > mirror.len() {
                        return Err(format!("a move to {to} past {}", mirror.len()));
                    }
                    mirror.splice(to..to, moved);
                }
                Change::Format { .. } | Change::Field { .. } | Change::Map { .. } => {}
            }
        }
    }
    let now: Vec<char> = d.text().chars().collect();
    if *mirror != now {
        return Err(format!(
            "the changes give {:?}, the text is {:?}",
            mirror.iter().collect::<String>(),
            now.iter().collect::<String>()
        ));
    }
    Ok(())
}

/// A session of `steps` actions among two to four replicas, updates delivered in random orders
/// and in parts, replicas reloaded from snapshots: every replica checked after every step, all
/// equal at the end (text, marks, fields, the order of the sections, the digest), also one
/// loaded from a snapshot. `Err` names the seed.
fn session(seed: u64, steps: usize) -> Result<(), String> {
    let mut rng = Rng::new(seed);
    let n = rng.between(2, 4);
    let (base, _) = paragraphs(&["ab", "cd", "ef", "gh"]);
    let mut docs: Vec<Doc> = (0..n).map(|i| copy(&base, i as u64 + 2)).collect();
    let mut mirrors: Vec<Vec<char>> = docs.iter().map(|d| d.text().chars().collect()).collect();
    for d in docs.iter_mut() {
        d.take_changes();
    }
    // What each replica sent, by the version before it.
    let mut sent: Vec<Vec<Vec<u8>>> = vec![Vec::new(); n];
    let mut last: Vec<iw_crdt::VersionVector> = docs.iter().map(|d| d.version()).collect();
    let mut log: Vec<String> = Vec::new();
    let verbose = std::env::var("CRDT_TRACE").is_ok();
    let fail = |what: String, log: &[String]| {
        if verbose {
            format!("seed {seed}: {what}\n{}", log.join("\n"))
        } else {
            format!("seed {seed}: {what}")
        }
    };
    for step in 0..steps {
        let i = rng.below(n);
        match rng.below(10) {
            0..=5 => {
                let a = act(&mut docs[i], &mut rng);
                log.push(format!("#{step} r{i}: {a} -> {:?}", para(&docs[i])));
                let u = docs[i].export_since(&last[i]);
                last[i] = docs[i].version();
                sent[i].push(u);
            }
            6..=8 => {
                let j = rng.below(n);
                if j != i && !sent[j].is_empty() {
                    let k = rng.below(sent[j].len());
                    let u = sent[j][k].clone();
                    docs[i]
                        .import(&u)
                        .map_err(|e| fail(format!("step {step}: {e}"), &log))?;
                    log.push(format!(
                        "#{step} r{i} imports r{j}'s update {k} -> {:?}",
                        para(&docs[i])
                    ));
                }
            }
            _ => {
                if rng.chance(0.3) {
                    let s = docs[i].snapshot();
                    let peer = docs[i].peer();
                    docs[i] = Doc::from_snapshot(peer, docs[i].options().clone(), &s)
                        .map_err(|e| fail(format!("step {step}: reload: {e}"), &log))?;
                    docs[i].take_changes();
                    mirrors[i] = docs[i].text().chars().collect();
                    log.push(format!("#{step} r{i} reloaded -> {:?}", para(&docs[i])));
                } else {
                    let j = rng.below(n);
                    let u = docs[j].export_since(&docs[i].version());
                    docs[i]
                        .import(&u)
                        .map_err(|e| fail(format!("step {step}: {e}"), &log))?;
                    log.push(format!(
                        "#{step} r{i} syncs from r{j} -> {:?}",
                        para(&docs[i])
                    ));
                }
            }
        }
        docs[i]
            .check_invariants()
            .map_err(|e| fail(format!("step {step}, replica {i}: {e}"), &log))?;
        follow(&mut mirrors[i], &mut docs[i])
            .map_err(|e| fail(format!("step {step}, replica {i}: {e}"), &log))?;
    }
    for _ in 0..2 {
        for i in 0..n {
            for j in 0..n {
                if i != j {
                    let u = docs[j].export_since(&docs[i].version());
                    docs[i]
                        .import(&u)
                        .map_err(|e| fail(format!("the end: {e}"), &log))?;
                }
            }
        }
    }
    let shown = |d: &Doc| (d.text(), d.digest(), d.sections(), para(d));
    let first = shown(&docs[0]);
    for (i, d) in docs.iter().enumerate() {
        d.check_invariants()
            .map_err(|e| fail(format!("the end, replica {i}: {e}"), &log))?;
        d.check_marks_naively()
            .map_err(|e| fail(format!("the end, replica {i}: {e}"), &log))?;
        if shown(d) != first {
            return Err(fail(
                format!("replica {i} differs: {:?} against {:?}", para(d), first.3),
                &log,
            ));
        }
    }
    let loaded = copy(&docs[0], 99);
    loaded
        .check_invariants()
        .map_err(|e| fail(format!("loaded: {e}"), &log))?;
    if shown(&loaded) != first {
        return Err(fail(
            format!(
                "a replica loaded from a snapshot differs: {:?}",
                para(&loaded)
            ),
            &log,
        ));
    }
    Ok(())
}

/// One session by its seed, traced (`CRDT_TRACE=1 CRDT_SEED=4 cargo test --test sections one_session`).
#[test]
#[ignore = "a replay"]
fn one_session() {
    let seed: u64 = std::env::var("CRDT_SEED")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(0);
    let steps: usize = std::env::var("CRDT_STEPS")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(60);
    if let Err(e) = session(seed, steps) {
        panic!("{e}");
    }
}

#[test]
fn sections_converge() {
    let mut bad = Vec::new();
    for seed in 0..300 {
        if let Err(e) = session(seed, 60) {
            bad.push(e);
        }
    }
    assert!(
        bad.is_empty(),
        "{} of 300 failed:\n{}",
        bad.len(),
        bad[..bad.len().min(5)].join("\n")
    );
}

/// The same, long (`CRDT_SESSIONS`, `CRDT_SEED`, `CRDT_STEPS`).
#[test]
#[ignore = "long: run in release"]
fn sections_converge_long() {
    let n: u64 = std::env::var("CRDT_SESSIONS")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(20_000);
    let seed: u64 = std::env::var("CRDT_SEED")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(1);
    let steps: usize = std::env::var("CRDT_STEPS")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(120);
    let mut bad = Vec::new();
    for s in seed..seed + n {
        if let Err(e) = session(s, steps) {
            println!("{e}");
            bad.push(s);
        }
    }
    println!(
        "{} sessions from seed {seed}, {steps} steps: {} failed",
        n,
        bad.len()
    );
    assert!(bad.is_empty(), "{bad:?}");
}
