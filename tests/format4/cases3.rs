//! The third revision of design C (format 4): its cases, with assertions (not part of the crate).
//! Public API only, so it builds on today (v0.1.0) and on both revisions; each case prints its
//! lines, then asserts what the third revision keeps.
use iw_crdt::{Destination, Doc, DocId, DocOptions, Id, InsertMarks, PeerId, Unit};

fn opts() -> DocOptions {
    DocOptions {
        unit: Unit::Char,
        ..DocOptions::default()
    }
}
fn doc(peer: u64) -> Doc {
    Doc::new(PeerId::new(peer).unwrap(), DocId::new(7), opts())
}
fn copy(d: &Doc, p: u64) -> Doc {
    Doc::from_snapshot(PeerId::new(p).unwrap(), opts(), &d.snapshot()).unwrap()
}
type Paras = Vec<(Option<Id>, String)>;
fn shown(d: &Doc) -> Paras {
    let mut out: Paras = vec![(None, String::new())];
    for c in d.chunks() {
        match c {
            iw_crdt::Chunk::Text { text, .. } => out.last_mut().unwrap().1.push_str(text),
            iw_crdt::Chunk::Embed { id, .. } => out.push((Some(id), String::new())),
        }
    }
    if out[0].1.is_empty() {
        out.remove(0);
    }
    out
}
fn texts(d: &Doc) -> Vec<String> {
    shown(d).into_iter().map(|x| x.1).collect()
}
fn paragraphs(peer: u64, texts: &[&str]) -> (Doc, Vec<Id>) {
    let mut d = doc(peer);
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
fn walk(d: &Doc, head: Id, to: Destination) -> Vec<Id> {
    let mut heads = vec![head];
    let mut cur = head;
    while let Some(n) = d.next_section(Some(cur)) {
        if Destination::Before(n) == to {
            break;
        }
        let p = d.position_of(n).unwrap();
        if p.visible {
            break;
        }
        let until = d
            .next_section(Some(n))
            .and_then(|m| d.position_of(m))
            .map_or(d.len(), |x| x.pos);
        if until > p.pos {
            heads.push(n);
        }
        cur = n;
    }
    heads
}
fn sync(a: &mut Doc, b: &mut Doc) {
    let ua = a.export_since(&b.version());
    let ub = b.export_since(&a.version());
    b.import(&ua).unwrap();
    a.import(&ub).unwrap();
    a.check_invariants().unwrap();
    b.check_invariants().unwrap();
    assert_eq!(shown(a), shown(b), "diverged");
}
fn take(b: &mut Doc, a: &Doc) {
    let u = a.export_since(&b.version());
    b.import(&u).unwrap();
    b.check_invariants().unwrap();
}
fn step(d: &mut Doc, f: impl FnOnce(&mut iw_crdt::Transaction<'_>)) {
    let mut t = d.transact();
    f(&mut t);
    drop(t);
    d.close_group();
}
fn head_pos(d: &Doc, h: Id) -> usize {
    d.position_of(h).unwrap().pos
}
fn join_at(d: &mut Doc, head: Id) {
    let at = head_pos(d, head);
    step(d, |t| t.delete(at..at + 1).unwrap());
}
fn mv_walk(d: &mut Doc, head: Id, to: Destination) -> Vec<Id> {
    let hs = walk(d, head, to);
    step(d, |t| t.move_sections(&hs, to).unwrap());
    hs
}
/// Advances the clock without changing the text (typed into the first paragraph and deleted).
fn push_clock(d: &mut Doc, n: usize) {
    for _ in 0..n {
        step(d, |t| t.insert(1, "z", InsertMarks::Inherit).unwrap());
        step(d, |t| t.delete(1..2).unwrap());
    }
}
fn reload_check(d: &Doc) -> &'static str {
    let b = copy(d, 77);
    b.check_invariants().unwrap();
    if shown(&b) == shown(d) {
        "reload same"
    } else {
        "RELOAD DIFFERS"
    }
}
/// Brings every replica to every other, in the order given and then back.
fn sync_all(rs: &mut [&mut Doc]) {
    let n = rs.len();
    for _ in 0..2 {
        for i in 0..n {
            for j in 0..n {
                if i != j {
                    let u = rs[i].export_since(&rs[j].version());
                    rs[j].import(&u).unwrap();
                    rs[j].check_invariants().unwrap();
                }
            }
        }
    }
    for i in 1..n {
        assert_eq!(shown(rs[0]), shown(rs[i]), "diverged");
    }
}
fn ms(t: std::time::Instant) -> f64 {
    t.elapsed().as_secs_f64() * 1000.0
}

/// The paragraph that holds `part`'s text.
fn holding<'a>(t: &'a [String], part: &str) -> &'a str {
    t.iter()
        .find(|p| p.contains(part))
        .map_or("", |p| p.as_str())
}

/// GLUED, the class of PIN2 (a part's text put on a paragraph nobody joined it into): after
/// B's join of "def" into "abc" is undone (everybody has all of it), C moves "def" right after
/// "yy", joins it into "yy" and moves the paragraph "yydef" to the top; at the same time W moves
/// "abc" alone. "def" must stay in "yydef" (C joined it there; W never touched it).
#[test]
fn a_part_joined_elsewhere_while_the_first_part_moves_keeps_its_text() {
    let mut bad = Vec::new();
    for (pc, pw, w_later) in [
        (2u64, 3u64, true),
        (3, 2, true),
        (2, 3, false),
        (3, 2, false),
    ] {
        let (d0, h) = paragraphs(5, &["pp", "abc", "def", "qq", "yy", "rr"]);
        let (p, x, n, q, y, r) = (h[0], h[1], h[2], h[3], h[4], h[5]);
        let mut b = copy(&d0, 4);
        join_at(&mut b, n);
        let mut a = copy(&d0, 1);
        take(&mut a, &b);
        mv_walk(&mut a, x, Destination::End);
        take(&mut b, &a);
        assert!(b.undo().unwrap());
        let mut c = copy(&b, pc);
        let mut w = copy(&b, pw);
        step(&mut c, |t| {
            t.move_sections(&[n], Destination::Before(r)).unwrap()
        });
        join_at(&mut c, n);
        step(&mut c, |t| {
            t.move_sections(&[y, n], Destination::Before(p)).unwrap()
        });
        let cs = texts(&c);
        if w_later {
            push_clock(&mut w, 4);
        } else {
            push_clock(&mut c, 4);
        }
        step(&mut w, |t| {
            t.move_sections(&[x], Destination::Before(q)).unwrap()
        });
        let ws = texts(&w);
        sync(&mut c, &mut w);
        let m = texts(&c);
        println!(
            "GLUED C{pc} W{pw} w-later {w_later}: C {cs:?}; W moved abc {ws:?}; merged {m:?} ({})",
            reload_check(&c)
        );
        if holding(&m, "def") != "yydef" {
            bad.push(format!(
                "C{pc} W{pw} w-later {w_later}: def in {:?}",
                holding(&m, "def")
            ));
        }
    }
    assert!(
        bad.is_empty(),
        "a part's text glued onto a paragraph nobody joined it into: {bad:?}"
    );
}

/// GLUED, the explicit twin: W, who saw the join undone, moves "def" alone (before "rr") while C
/// moves "def" right after "yy", joins it into "yy" and moves "yydef" to the top. C's link (cause:
/// C's join) is one W never saw: W's release does not take it, and "def" stays in "yydef" while
/// C's join stands. ("yy" is before "def" in the list here; with "yy" after it, the link has no
/// effect, FAR, and every build puts "def" where the later register write puts it: printed.)
#[test]
fn a_part_joined_elsewhere_while_another_moves_it_alone_keeps_its_text() {
    let mut bad = Vec::new();
    for far in [false, true] {
        for (pc, pw, w_later) in [
            (2u64, 3u64, true),
            (3, 2, true),
            (2, 3, false),
            (3, 2, false),
        ] {
            let names: &[&str] = if far {
                &["pp", "abc", "def", "qq", "yy", "rr"]
            } else {
                &["pp", "yy", "abc", "def", "qq", "rr"]
            };
            let (d0, h) = paragraphs(5, names);
            let at = |s: &str| h[names.iter().position(|x| *x == s).unwrap()];
            let (p, x, n, y, r) = (at("pp"), at("abc"), at("def"), at("yy"), at("rr"));
            let mut b = copy(&d0, 4);
            join_at(&mut b, n);
            let mut a = copy(&d0, 1);
            take(&mut a, &b);
            mv_walk(&mut a, x, Destination::End);
            take(&mut b, &a);
            assert!(b.undo().unwrap());
            let mut c = copy(&b, pc);
            let mut w = copy(&b, pw);
            if w_later {
                push_clock(&mut w, 4);
            } else {
                push_clock(&mut c, 4);
            }
            let after_y = c.next_section(Some(y)).unwrap();
            step(&mut c, |t| {
                t.move_sections(&[n], Destination::Before(after_y)).unwrap()
            });
            join_at(&mut c, n);
            step(&mut c, |t| {
                t.move_sections(&[y, n], Destination::Before(p)).unwrap()
            });
            let cs = texts(&c);
            step(&mut w, |t| {
                t.move_sections(&[n], Destination::Before(r)).unwrap()
            });
            let ws = texts(&w);
            sync(&mut c, &mut w);
            let m = texts(&c);
            println!(
                "GLUED-ALONE{} C{pc} W{pw} w-later {w_later}: C {cs:?}; W moved def {ws:?}; merged {m:?} ({})",
                if far { "-FAR" } else { "" },
                reload_check(&c)
            );
            if !far && holding(&m, "def") != "yydef" {
                bad.push(format!(
                    "C{pc} W{pw} w-later {w_later}: def in {:?}",
                    holding(&m, "def")
                ));
            }
            // C undoes its move and its join: "def" is shown again, where W put it.
            assert!(c.undo().unwrap());
            assert!(c.undo().unwrap());
            sync(&mut c, &mut w);
            println!(
                "GLUED-ALONE{} C{pc} W{pw} w-later {w_later}: C's move and join undone {:?}",
                if far { "-FAR" } else { "" },
                texts(&c)
            );
        }
    }
    assert!(
        bad.is_empty(),
        "a part's text glued onto a paragraph nobody joined it into: {bad:?}"
    );
}

/// PIN with an assertion: after the join undone, E moves "def" to the top while W moves "abc"
/// before "qq". Both moves stand, in every order (today's result).
#[test]
fn a_move_of_each_part_at_once_after_the_join_undone_keeps_both() {
    let mut bad = Vec::new();
    for (pe, pw) in [(2u64, 3u64), (3, 2)] {
        for w_later in [true, false] {
            let (d0, h) = paragraphs(5, &["pp", "abc", "def", "qq", "rr"]);
            let (p, x, n, q) = (h[0], h[1], h[2], h[3]);
            let mut b = copy(&d0, 4);
            join_at(&mut b, n);
            let mut a = copy(&d0, 1);
            take(&mut a, &b);
            mv_walk(&mut a, x, Destination::End);
            take(&mut b, &a);
            assert!(b.undo().unwrap());
            let mut e = copy(&b, pe);
            let mut w = copy(&b, pw);
            if w_later {
                push_clock(&mut w, 3);
            } else {
                push_clock(&mut e, 3);
            }
            step(&mut e, |t| {
                t.move_sections(&[n], Destination::Before(p)).unwrap()
            });
            step(&mut w, |t| {
                t.move_sections(&[x], Destination::Before(q)).unwrap()
            });
            sync(&mut e, &mut w);
            let m = texts(&e);
            println!(
                "PIN E{pe} W{pw} w-later {w_later}: merged {m:?} ({})",
                reload_check(&e)
            );
            if m != ["def", "pp", "abc", "qq", "rr"] {
                bad.push(format!("E{pe} W{pw} w-later {w_later}: {m:?}"));
            }
        }
    }
    assert!(
        bad.is_empty(),
        "an explicit move lost to another's move of the first part: {bad:?}"
    );
}

/// PINSPLIT with an assertion: the same after B's split redone (A moved the paragraph while the
/// split was undone).
#[test]
fn a_move_of_each_part_at_once_after_the_split_redone_keeps_both() {
    let mut bad = Vec::new();
    for (pe, pw) in [(2u64, 3u64), (3, 2)] {
        for w_later in [true, false] {
            let (d0, h) = paragraphs(5, &["pp", "abcdef", "qq", "rr"]);
            let (p, x, q) = (h[0], h[1], h[2]);
            let mut b = copy(&d0, 4);
            let at = head_pos(&b, x) + 4;
            let mut n = x;
            step(&mut b, |t| {
                n = t.insert_head(at, &[], InsertMarks::Exact(&[])).unwrap()
            });
            assert!(b.undo().unwrap());
            let mut a = copy(&b, 1);
            mv_walk(&mut a, x, Destination::End);
            take(&mut b, &a);
            assert!(b.redo().unwrap());
            let mut e = copy(&b, pe);
            let mut w = copy(&b, pw);
            if w_later {
                push_clock(&mut w, 3);
            } else {
                push_clock(&mut e, 3);
            }
            step(&mut e, |t| {
                t.move_sections(&[n], Destination::Before(p)).unwrap()
            });
            step(&mut w, |t| {
                t.move_sections(&[x], Destination::Before(q)).unwrap()
            });
            sync(&mut e, &mut w);
            let m = texts(&e);
            println!(
                "PINSPLIT E{pe} W{pw} w-later {w_later}: merged {m:?} ({})",
                reload_check(&e)
            );
            if m != ["def", "pp", "abc", "qq", "rr"] {
                bad.push(format!("E{pe} W{pw} w-later {w_later}: {m:?}"));
            }
        }
    }
    assert!(
        bad.is_empty(),
        "an explicit move lost to another's move of the first part: {bad:?}"
    );
}

/// REDO-DRAG: B's split undone, A moves the paragraph (the part linked, its cause the part's own
/// head), B redoes; W, who sees "abc" and "def" as two paragraphs, moves "abc" alone. "def"
/// stays where it is shown (at the end). With the clause "shown where the link's move put it"
/// (the prototype's `R12REV_SHOWNSPLIT=1`) and no pin, "def" goes with "abc".
#[test]
fn a_move_of_the_first_part_after_the_split_redone_leaves_the_second() {
    let mut bad = Vec::new();
    for pw in [2u64, 6] {
        let (d0, h) = paragraphs(5, &["pp", "abcdef", "qq", "rr"]);
        let (p, x) = (h[0], h[1]);
        let mut b = copy(&d0, 4);
        let at = head_pos(&b, x) + 4;
        let mut n = x;
        step(&mut b, |t| {
            n = t.insert_head(at, &[], InsertMarks::Exact(&[])).unwrap()
        });
        assert!(b.undo().unwrap());
        let mut a = copy(&b, 1);
        mv_walk(&mut a, x, Destination::End);
        take(&mut b, &a);
        assert!(b.redo().unwrap());
        let before = texts(&b);
        let mut w = copy(&b, pw);
        step(&mut w, |t| {
            t.move_sections(&[x], Destination::Before(p)).unwrap()
        });
        sync(&mut b, &mut w);
        let m = texts(&w);
        println!(
            "REDO-DRAG W{pw}: before {before:?}; W moved abc to the top: {m:?} ({})",
            reload_check(&w)
        );
        if m != ["abc", "pp", "qq", "rr", "def"] {
            bad.push(format!("W{pw}: {m:?}"));
        }
    }
    assert!(
        bad.is_empty(),
        "a part dragged by a move of the paragraph before it: {bad:?}"
    );
}

/// U2 with an assertion: B splits "abc|def" and joins it back; A moves the paragraph; D, who has
/// seen nothing, moves it to the top, later; B undoes its join, then its split: the paragraph is
/// whole again.
#[test]
fn the_race_then_the_join_and_the_split_undone_make_it_whole() {
    let mut bad = Vec::new();
    for (pa, pd, d_later) in [
        (1u64, 3u64, true),
        (3, 1, true),
        (1, 3, false),
        (3, 1, false),
    ] {
        let (d0, h) = paragraphs(5, &["pp", "abcdef", "qq", "rr"]);
        let (p, x) = (h[0], h[1]);
        let mut b = copy(&d0, 4);
        let at = head_pos(&b, x) + 4;
        let mut n = x;
        step(&mut b, |t| {
            n = t.insert_head(at, &[], InsertMarks::Exact(&[])).unwrap()
        });
        join_at(&mut b, n);
        let mut a = copy(&d0, pa);
        take(&mut a, &b);
        mv_walk(&mut a, x, Destination::End);
        let mut d = copy(&d0, pd);
        if d_later {
            push_clock(&mut d, 6);
        }
        step(&mut d, |t| {
            t.move_sections(&[x], Destination::Before(p)).unwrap()
        });
        sync_all(&mut [&mut a, &mut b, &mut d]);
        let race = texts(&b);
        assert!(b.undo().unwrap());
        let j = texts(&b);
        assert!(b.undo().unwrap());
        sync_all(&mut [&mut a, &mut b, &mut d]);
        let m = texts(&a);
        println!(
            "U2 A{pa} D{pd} d-later {d_later}: race {race:?}; join undone {j:?}; both undone {m:?} ({})",
            reload_check(&a)
        );
        if holding(&m, "abc") != "abcdef" {
            bad.push(format!("A{pa} D{pd} d-later {d_later}: {m:?}"));
        }
    }
    assert!(
        bad.is_empty(),
        "the split undone does not make the paragraph whole: {bad:?}"
    );
}

/// G with an assertion: one who saw the join undone (not A's move of the joined paragraph) moves
/// "abc" alone, later: "def" is not dragged.
#[test]
fn a_move_of_the_first_part_by_one_who_saw_the_join_undone_leaves_the_second() {
    let mut bad = Vec::new();
    for (pa, pg, g_later) in [
        (1u64, 3u64, true),
        (3, 1, true),
        (1, 3, false),
        (3, 1, false),
    ] {
        let (d0, h) = paragraphs(5, &["pp", "abc", "def", "qq", "rr"]);
        let (p, x, n) = (h[0], h[1], h[2]);
        let mut b = copy(&d0, 4);
        join_at(&mut b, n);
        let mut a = copy(&d0, pa);
        take(&mut a, &b);
        mv_walk(&mut a, x, Destination::End);
        assert!(b.undo().unwrap());
        let mut g = copy(&b, pg);
        if g_later {
            push_clock(&mut g, 6);
        }
        step(&mut g, |t| {
            t.move_sections(&[x], Destination::Before(p)).unwrap()
        });
        sync_all(&mut [&mut a, &mut b, &mut g]);
        let m = texts(&a);
        println!(
            "G A{pa} G{pg} g-later {g_later}: merged {m:?} ({})",
            reload_check(&a)
        );
        if m.first().map(String::as_str) == Some("abc")
            && m.get(1).map(String::as_str) == Some("def")
        {
            bad.push(format!("A{pa} G{pg} g-later {g_later}: {m:?}"));
        }
    }
    assert!(
        bad.is_empty(),
        "a part dragged by a move of the paragraph before it: {bad:?}"
    );
}

/// JOINPIN, printed: W joins "def" into "abc" while E moves "def" to the top (after the join
/// undone, everybody has it). Today the move wins in both orders.
#[test]
fn a_join_and_a_move_of_the_part_at_once() {
    for (pe, pw) in [(2u64, 3u64), (3, 2)] {
        for w_later in [true, false] {
            let (d0, h) = paragraphs(5, &["pp", "abc", "def", "qq", "rr"]);
            let (p, x, n) = (h[0], h[1], h[2]);
            let mut b = copy(&d0, 4);
            join_at(&mut b, n);
            let mut a = copy(&d0, 1);
            take(&mut a, &b);
            mv_walk(&mut a, x, Destination::End);
            take(&mut b, &a);
            assert!(b.undo().unwrap());
            let mut e = copy(&b, pe);
            let mut w = copy(&b, pw);
            if w_later {
                push_clock(&mut w, 3);
            } else {
                push_clock(&mut e, 3);
            }
            step(&mut e, |t| {
                t.move_sections(&[n], Destination::Before(p)).unwrap()
            });
            join_at(&mut w, n);
            sync(&mut e, &mut w);
            println!(
                "JOINPIN E{pe} W{pw} w-later {w_later}: merged {:?} ({})",
                texts(&e),
                reload_check(&e)
            );
        }
    }
}

/// SPLITPIN, printed: the pin that stays (a move of a section pins an undone split derived from
/// it and shown in another paragraph) against a concurrent explicit move of that split by one
/// who had not seen it undone. B splits "abc|def", A moves "qq" right before "def", B undoes the
/// split ("def" shown after "qq": "qqdef"). E (without the undo) moves "def" to the top; W (with
/// everything) moves "abc" to the end, which pins "def" where it is shown.
#[test]
fn a_pin_of_an_undone_split_and_an_explicit_move_of_it() {
    for (pe, pw) in [(2u64, 3u64), (3, 2)] {
        for w_later in [true, false] {
            let (d0, h) = paragraphs(5, &["pp", "abcdef", "qq", "rr"]);
            let (p, x, q) = (h[0], h[1], h[2]);
            let mut b = copy(&d0, 4);
            let at = head_pos(&b, x) + 4;
            let mut n = x;
            step(&mut b, |t| {
                n = t.insert_head(at, &[], InsertMarks::Exact(&[])).unwrap()
            });
            let mut a = copy(&b, 1);
            step(&mut a, |t| {
                t.move_sections(&[q], Destination::Before(n)).unwrap()
            });
            let mut e = copy(&a, pe);
            take(&mut b, &a);
            assert!(b.undo().unwrap());
            let shown = texts(&b);
            let mut w = copy(&b, pw);
            if w_later {
                push_clock(&mut w, 3);
            } else {
                push_clock(&mut e, 3);
            }
            let es = texts(&e);
            step(&mut e, |t| {
                t.move_sections(&[n], Destination::Before(p)).unwrap()
            });
            step(&mut w, |t| t.move_sections(&[x], Destination::End).unwrap());
            let ws = texts(&w);
            sync_all(&mut [&mut b, &mut e, &mut w]);
            println!(
                "SPLITPIN E{pe} W{pw} w-later {w_later}: shown {shown:?}; E saw {es:?}; W moved abc {ws:?}; merged {:?} ({}); B redoes: {:?}",
                texts(&b),
                reload_check(&b),
                {
                    assert!(b.redo().unwrap());
                    sync_all(&mut [&mut b, &mut e, &mut w]);
                    texts(&b)
                }
            );
        }
    }
}

/// TAKEN: a move takes the sections it names and no more. B joins "def" into "abc"; A moves the
/// paragraph "abcdef" to the end (its two sections named: "def" linked to "abc"); C, with all of
/// it, moves the section of "abc" alone to the top, naming not "def". The section C did not name
/// is not taken: C's move releases its link, and it stands where its own place puts it, as on
/// today (A's move put it at the end): ["abc", "pp", "qq", "rrdef"]. (A reader that shows such a
/// section as a block of its own, a block whose paragraph was removed, moves nothing it did not
/// ask for; with the section taken, as before this rule, the block followed "abc".)
#[test]
fn a_move_takes_only_the_sections_it_names() {
    let mut bad = Vec::new();
    for (pa, pc) in [(2u64, 3u64), (3, 2)] {
        let (d0, h) = paragraphs(5, &["pp", "abc", "def", "qq", "rr"]);
        let (p, x, n) = (h[0], h[1], h[2]);
        let mut b = copy(&d0, 4);
        join_at(&mut b, n);
        let mut a = copy(&b, pa);
        let named = mv_walk(&mut a, x, Destination::End);
        assert_eq!(named, vec![x, n]);
        let as_ = texts(&a);
        let mut c = copy(&a, pc);
        step(&mut c, |t| {
            t.move_sections(&[x], Destination::Before(p)).unwrap()
        });
        let cs = texts(&c);
        sync_all(&mut [&mut a, &mut b, &mut c]);
        let m = texts(&c);
        println!(
            "TAKEN A{pa} C{pc}: A {as_:?}; C moved abc alone {cs:?}; merged {m:?} ({})",
            reload_check(&c)
        );
        if m != ["abc", "pp", "qq", "rrdef"] {
            bad.push(format!("A{pa} C{pc}: {m:?}"));
        }
    }
    assert!(
        bad.is_empty(),
        "a section the move did not name was taken: {bad:?}"
    );
}

/// Cost of a crafted web of deletions again: K deletions again, each naming R roots (deletions
/// of its writer), over one link whose cause is one of them: import and load.
#[test]
fn cost_deletions_again_naming_many_roots() {
    let sizes: Vec<(usize, usize)> = match std::env::var("AGAIN_SIZES") {
        Ok(s) => s
            .split(',')
            .map(|p| {
                let mut it = p.split('x');
                (
                    it.next().unwrap().parse().unwrap(),
                    it.next().unwrap().parse().unwrap(),
                )
            })
            .collect(),
        Err(_) => vec![(1000, 1000), (2000, 2000), (4000, 4000)],
    };
    for (k, r) in sizes {
        // B joins N and redoes it over and over: R undo/redo pairs (the honest chain), then K more
        // undo/redo pairs of it after A's linking move.
        let (d0, h) = paragraphs(5, &["pp", "abc", "def", "qq", "rr"]);
        let (x, n) = (h[1], h[2]);
        let mut b = copy(&d0, 4);
        join_at(&mut b, n);
        for _ in 0..r {
            assert!(b.undo().unwrap());
            assert!(b.redo().unwrap());
        }
        let mut a = copy(&b, 1);
        mv_walk(&mut a, x, Destination::End);
        take(&mut b, &a);
        let t0 = std::time::Instant::now();
        for _ in 0..k {
            assert!(b.undo().unwrap());
            assert!(b.redo().unwrap());
        }
        let dance = ms(t0);
        let u = b.export_since(&a.version());
        let t0 = std::time::Instant::now();
        a.import(&u).unwrap();
        let imp = ms(t0);
        let snap = a.snapshot();
        let t0 = std::time::Instant::now();
        let c = Doc::from_snapshot(PeerId::new(9).unwrap(), opts(), &snap).unwrap();
        let load = ms(t0);
        println!(
            "AGAIN {r} pairs before the link, {k} after: the {k} pairs {dance:.0} ms; their update {} bytes imported {imp:.1} ms; load {load:.1} ms ({} bytes); shown {:?}",
            u.len(),
            snap.len(),
            texts(&c)
        );
    }
}

fn put_varint(out: &mut Vec<u8>, mut v: u64) {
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

/// A crafted update of one tag 16 whose list of released choices (or of a link's causes) holds
/// `m` distinct ids, and one tag 17 that repeats `m` distinct ids: the time to read each, at
/// sizes that double (`CRAFT_SIZES`). A list read with a check against every id read before it
/// grows four times a doubling.
#[test]
fn cost_crafted_long_lists() {
    let sizes: Vec<u64> = std::env::var("CRAFT_SIZES")
        .unwrap_or_else(|_| "20000,40000,80000".into())
        .split(',')
        .filter_map(|x| x.parse().ok())
        .collect();
    for m in sizes {
        for what in ["releases", "causes", "repeats"] {
            let mut u = b"RTCU".to_vec();
            u.push(4);
            u.extend([7, 0, 0, 0, 0, 0, 0, 0]);
            u.push(0); // flags
            u.push(0); // strings
            u.extend([1, 5]); // one peer, 5
            u.push(1); // one operation
            match what {
                "repeats" => {
                    u.push(17);
                    u.extend([0, 0, 1]); // peer index 0, counter 0, Lamport 1
                    u.extend([1, 0, 9, 1]); // one range: (0, 9), one element
                    put_varint(&mut u, m);
                    for i in 0..m {
                        u.push(1);
                        put_varint(&mut u, 1_000 + i);
                    }
                }
                _ => {
                    u.push(16);
                    u.extend([0, 0, 1]); // peer index 0, counter 0, Lamport 1
                    u.extend([2, 1, 3, 1, 7]); // two heads (0, 3), (0, 7)
                    u.push(0); // no prefix
                    u.extend([1, 0, 0, 0]); // gap (0, 0), left none, right none
                    if what == "causes" {
                        u.extend([1, 1]); // one linked place, place 1
                        put_varint(&mut u, m);
                        for i in 0..m {
                            u.push(1);
                            put_varint(&mut u, 1_000 + i);
                        }
                        u.push(0); // no release
                    } else {
                        u.push(0); // no link
                        put_varint(&mut u, m);
                        for i in 0..m {
                            u.push(1);
                            put_varint(&mut u, 1_000 + i);
                        }
                    }
                }
            }
            let mut d = doc(9);
            let t0 = std::time::Instant::now();
            let r = d.import(&u);
            println!(
                "CRAFT {what} {m}: {} bytes, read in {:.1} ms, {}",
                u.len(),
                t0.elapsed().as_secs_f64() * 1e3,
                match r {
                    Ok(_) => "accepted".to_string(),
                    Err(e) => format!("refused: {e}"),
                }
            );
        }
    }
}
