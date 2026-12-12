//! The fourth revision of design C (format 4): the accepted cases held as named tests, each
//! asserting the outcome the third revision's review measured, and the walk forest's hostile
//! shapes (growth of import, load, memory and an enter). Public API only, so it builds on today
//! (v0.1.0) too; the holding tests fail there where format 4 changes an outcome. Test names are
//! in the crate's words; the labels in the printed lines are the design's.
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
fn split_at(d: &mut Doc, head: Id, off: usize) -> Id {
    let at = head_pos(d, head) + 1 + off;
    let mut id = None;
    step(d, |t| {
        id = Some(t.insert_head(at, &[], InsertMarks::Exact(&[])).unwrap())
    });
    id.unwrap()
}
/// Advances the clock without changing the text (typed into the first paragraph and deleted).
fn push_clock(d: &mut Doc, n: usize) {
    for _ in 0..n {
        step(d, |t| t.insert(1, "z", InsertMarks::Inherit).unwrap());
        step(d, |t| t.delete(1..2).unwrap());
    }
}
/// Advances the clock by typing at the end of the document (the text changes).
fn type_at_end(d: &mut Doc, s: &str) {
    step(d, |t| {
        t.insert(t.doc().len(), s, InsertMarks::Inherit).unwrap()
    });
}
fn reload_same(d: &Doc) -> bool {
    let b = copy(d, 77);
    b.check_invariants().unwrap();
    shown(&b) == shown(d)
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
fn v(xs: &[&str]) -> Vec<String> {
    xs.iter().map(|s| s.to_string()).collect()
}
/// Asserts every outcome and prints it; `bad` names the variants that differ.
fn hold(label: &str, got: &[String], want: &[String], bad: &mut Vec<String>) {
    let ok = got == want;
    println!(
        "{label}: {got:?}{}",
        if ok {
            ""
        } else {
            "  DIFFERS from the outcome held"
        }
    );
    if !ok {
        bad.push(format!("{label}: got {got:?}, held {want:?}"));
    }
}

// ----- The accepted cases, each holding its outcome -------------------------------------------

/// The race after an earlier reorder of the pair (the part's head before its paragraph's head in
/// the list, the part moved right below its paragraph): the paragraph and the part end at two
/// places in the 2 of 4 orders where the move without the join is the later, as today. The same
/// without the earlier reorder (the list in the order shown) ends at one place in 4 of 4.
#[test]
fn the_race_after_an_earlier_reorder_of_the_pair_ends_at_two_places_where_the_unknowing_move_is_later()
 {
    let mut bad = Vec::new();
    for far in [true, false] {
        for mirror in [false, true] {
            for (pa, pd, d_later) in [
                (1u64, 2u64, true),
                (2, 1, true),
                (1, 2, false),
                (2, 1, false),
            ] {
                let names: &[&str] = if far {
                    &["pp", "def", "abc", "qq", "rr"]
                } else {
                    &["pp", "abc", "def", "qq", "rr"]
                };
                let (d0, h) = paragraphs(5, names);
                let at = |s: &str| h[names.iter().position(|x| *x == s).unwrap()];
                let (p, x, n, q) = (at("pp"), at("abc"), at("def"), at("qq"));
                let mut m = copy(&d0, 6);
                if far {
                    step(&mut m, |t| {
                        t.move_sections(&[n], Destination::Before(q)).unwrap()
                    });
                }
                let mut b = copy(&m, 4);
                join_at(&mut b, n);
                let mut a = copy(&m, pa + 10);
                take(&mut a, &b);
                let mut d = copy(&m, pd + 10);
                if d_later {
                    push_clock(&mut d, 4);
                } else {
                    push_clock(&mut a, 4);
                }
                mv_walk(&mut a, x, Destination::Before(p));
                let moved = if mirror { n } else { x };
                step(&mut d, |t| {
                    t.move_sections(&[moved], Destination::End).unwrap()
                });
                sync_all(&mut [&mut a, &mut b, &mut d]);
                assert!(reload_same(&a));
                let want = match (far, mirror, d_later) {
                    (true, false, true) => v(&["def", "pp", "qq", "rr", "abc"]),
                    (true, true, true) => v(&["abc", "pp", "qq", "rrdef"]),
                    (false, false, true) => v(&["pp", "qq", "rr", "abcdef"]),
                    _ => v(&["abcdef", "pp", "qq", "rr"]),
                };
                let label = format!(
                    "FAR{}{} A{pa} D{pd} d-later {d_later}",
                    if far { "" } else { "(near)" },
                    if mirror { " mirror" } else { "" }
                );
                hold(&label, &texts(&a), &want, &mut bad);
            }
        }
    }
    // The same with the part made before its paragraph and moved right after it by the mover.
    for (pa, pd) in [(1u64, 3u64), (3, 1)] {
        for typed in [false, true] {
            let (d0, h) = paragraphs(5, &["def", "pp", "abc", "qq", "rr"]);
            let (n, x, r, p) = (h[0], h[2], h[4], h[1]);
            let mut a = copy(&d0, pa);
            let mut d = copy(&d0, pd);
            step(&mut a, |t| {
                t.move_sections(&[n], Destination::Before(h[3])).unwrap()
            });
            sync(&mut a, &mut d);
            join_at(&mut a, n);
            mv_walk(&mut a, x, Destination::Before(r));
            if typed {
                type_at_end(&mut d, "dddddddd");
            }
            step(&mut d, |t| {
                t.move_sections(&[x], Destination::Before(p)).unwrap()
            });
            sync(&mut a, &mut d);
            let want = if typed {
                v(&["abc", "pp", "qqdef", "rrdddddddd"])
            } else {
                v(&["pp", "qq", "abcdef", "rr"])
            };
            hold(
                &format!("FAR (the mover's reorder) A{pa} D{pd} d-later {typed}"),
                &texts(&a),
                &want,
                &mut bad,
            );
        }
    }
    assert!(bad.is_empty(), "{bad:?}");
}

/// The race on an undone split, the move without the split's undo the later: the split redone
/// ends the two parts at two places (today's). The race on a join: the join undone ends them at
/// two places (today's).
#[test]
fn the_split_redone_or_the_join_undone_after_the_race_ends_at_two_places() {
    let mut bad = Vec::new();
    for (pa, pb, pd) in [(1u64, 2u64, 3u64), (3, 2, 1)] {
        for typed in [false, true] {
            // The split redone.
            let (d0, h) = paragraphs(5, &["pp", "abcdef", "qq", "rr"]);
            let (x, r, p) = (h[1], h[3], h[0]);
            let mut a = copy(&d0, pa);
            let mut b = copy(&d0, pb);
            let mut d = copy(&d0, pd);
            split_at(&mut b, x, 3);
            sync(&mut a, &mut b);
            sync(&mut b, &mut d);
            assert!(b.undo().unwrap());
            sync(&mut a, &mut b);
            mv_walk(&mut a, x, Destination::Before(r));
            if typed {
                type_at_end(&mut d, "dddddddd");
            }
            step(&mut d, |t| {
                t.move_sections(&[x], Destination::Before(p)).unwrap()
            });
            sync(&mut a, &mut d);
            sync(&mut b, &mut a);
            assert!(b.redo().unwrap());
            sync(&mut a, &mut b);
            let want = if typed {
                v(&["abc", "pp", "qq", "def", "rrdddddddd"])
            } else {
                v(&["pp", "qq", "abc", "def", "rr"])
            };
            hold(
                &format!("REDO A{pa} B{pb} D{pd} d-later {typed}"),
                &texts(&a),
                &want,
                &mut bad,
            );
        }
    }
    for (pa, pd) in [(1u64, 3u64), (3, 1)] {
        for typed in [false, true] {
            // The join undone.
            let (d0, h) = paragraphs(5, &["pp", "abc", "def", "qq", "rr"]);
            let (x, n, r, p) = (h[1], h[2], h[4], h[0]);
            let mut a = copy(&d0, pa);
            let mut b = copy(&d0, 4);
            let mut d = copy(&d0, pd);
            join_at(&mut b, n);
            sync(&mut a, &mut b);
            mv_walk(&mut a, x, Destination::Before(r));
            if typed {
                type_at_end(&mut d, "dddddddd");
            }
            step(&mut d, |t| {
                t.move_sections(&[x], Destination::Before(p)).unwrap()
            });
            sync(&mut a, &mut d);
            sync(&mut b, &mut a);
            assert!(b.undo().unwrap());
            sync(&mut a, &mut b);
            sync(&mut a, &mut d);
            let want = if typed {
                v(&["abc", "pp", "qq", "def", "rrdddddddd"])
            } else {
                v(&["pp", "qq", "abc", "def", "rr"])
            };
            hold(
                &format!("R12-J A{pa} D{pd} d-later {typed}"),
                &texts(&a),
                &want,
                &mut bad,
            );
        }
    }
    assert!(bad.is_empty(), "{bad:?}");
}

/// The race on a join; the mover with the join undoes its move: its link goes with it, and the
/// part stands where its own place puts it (today's).
#[test]
fn a_mover_that_undoes_its_move_takes_its_link_with_it() {
    let mut bad = Vec::new();
    for (pa, pd) in [(1u64, 3u64), (3, 1)] {
        for typed in [false, true] {
            let (d0, h) = paragraphs(5, &["pp", "abc", "def", "qq", "rr"]);
            let (x, n, r, p) = (h[1], h[2], h[4], h[0]);
            let mut a = copy(&d0, pa);
            let mut d = copy(&d0, pd);
            join_at(&mut a, n);
            mv_walk(&mut a, x, Destination::Before(r));
            if typed {
                type_at_end(&mut d, "dddddddd");
            }
            step(&mut d, |t| {
                t.move_sections(&[x], Destination::Before(p)).unwrap()
            });
            sync(&mut a, &mut d);
            assert!(a.undo().unwrap());
            sync(&mut a, &mut d);
            let want = if typed {
                v(&["abc", "ppdef", "qq", "rrdddddddd"])
            } else {
                v(&["abc", "ppdef", "qq", "rr"])
            };
            hold(
                &format!("R12-U A{pa} D{pd} d-later {typed}"),
                &texts(&a),
                &want,
                &mut bad,
            );
        }
    }
    assert!(bad.is_empty(), "{bad:?}");
}

/// A redo (of a join) or an undo (of a split's redo) revives a link over a move of the part by a
/// writer who saw the join or the split undone and not the linking move: that move is lost in 4
/// of 4 orders (today keeps it in 2). The same with the mover having seen the linking move keeps
/// its move in 4 of 4.
#[test]
fn a_revived_link_beats_a_move_of_the_part_by_one_who_had_not_seen_it() {
    let mut bad = Vec::new();
    for seen in [false, true] {
        for (pa, pc, a_later) in [
            (1u64, 2u64, true),
            (2, 1, true),
            (1, 2, false),
            (2, 1, false),
        ] {
            let (d0, h) = paragraphs(5, &["pp", "abc", "def", "qq", "yy", "rr"]);
            let (x, n, r) = (h[1], h[2], h[5]);
            let mut b = copy(&d0, 4);
            join_at(&mut b, n);
            let mut a = copy(&d0, pa + 10);
            take(&mut a, &b);
            if a_later {
                push_clock(&mut a, 6);
            }
            mv_walk(&mut a, x, Destination::End);
            assert!(b.undo().unwrap());
            let mut c = copy(&b, pc + 10);
            if seen {
                take(&mut c, &a);
            }
            if !a_later {
                push_clock(&mut c, 6);
            }
            step(&mut c, |t| {
                t.move_sections(&[n], Destination::Before(r)).unwrap()
            });
            take(&mut b, &c);
            assert!(b.redo().unwrap());
            sync_all(&mut [&mut a, &mut b, &mut c]);
            assert!(reload_same(&a));
            let want = if seen {
                v(&["pp", "qq", "yydef", "rr", "abc"])
            } else {
                v(&["pp", "qq", "yy", "rr", "abcdef"])
            };
            hold(
                &format!(
                    "REDO-GLUED{} A{pa} C{pc} a-later {a_later}",
                    if seen { "-SEEN" } else { "" }
                ),
                &texts(&a),
                &want,
                &mut bad,
            );
        }
    }
    for (pa, pc, a_later) in [
        (1u64, 2u64, true),
        (2, 1, true),
        (1, 2, false),
        (2, 1, false),
    ] {
        let (d0, h) = paragraphs(5, &["pp", "abcdef", "qq", "yy", "rr"]);
        let (x, r) = (h[1], h[4]);
        let mut b = copy(&d0, 4);
        let at = head_pos(&b, x) + 4;
        let mut n = x;
        step(&mut b, |t| {
            n = t.insert_head(at, &[], InsertMarks::Exact(&[])).unwrap()
        });
        assert!(b.undo().unwrap());
        let mut a = copy(&b, pa + 10);
        if a_later {
            push_clock(&mut a, 6);
        }
        mv_walk(&mut a, x, Destination::End);
        assert!(b.redo().unwrap());
        let mut c = copy(&b, pc + 10);
        if !a_later {
            push_clock(&mut c, 6);
        }
        step(&mut c, |t| {
            t.move_sections(&[n], Destination::Before(r)).unwrap()
        });
        take(&mut b, &c);
        assert!(b.undo().unwrap());
        sync_all(&mut [&mut a, &mut b, &mut c]);
        assert!(reload_same(&a));
        hold(
            &format!("SPLIT-REVIVE A{pa} C{pc} a-later {a_later}"),
            &texts(&a),
            &v(&["pp", "qq", "yy", "rr", "abcdef"]),
            &mut bad,
        );
    }
    assert!(bad.is_empty(), "{bad:?}");
}

/// An undone split shown in another paragraph is pinned by a move of the paragraph it was cut
/// from; a writer who had not seen the pin moves it alone at the same time: the pin, the later,
/// beats that move in 2 of 4 orders.
#[test]
fn a_pin_beats_an_explicit_move_it_had_not_seen_when_it_is_the_later() {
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
            let mut a = copy(&b, 1);
            step(&mut a, |t| {
                t.move_sections(&[q], Destination::Before(n)).unwrap()
            });
            let mut e = copy(&a, pe);
            take(&mut b, &a);
            assert!(b.undo().unwrap());
            let mut w = copy(&b, pw);
            if w_later {
                push_clock(&mut w, 3);
            } else {
                push_clock(&mut e, 3);
            }
            step(&mut e, |t| {
                t.move_sections(&[n], Destination::Before(p)).unwrap()
            });
            step(&mut w, |t| t.move_sections(&[x], Destination::End).unwrap());
            sync_all(&mut [&mut b, &mut e, &mut w]);
            assert!(reload_same(&b));
            let want = if w_later {
                v(&["pp", "qqdef", "rr", "abc"])
            } else {
                v(&["def", "pp", "qq", "rr", "abc"])
            };
            hold(
                &format!("SPLITPIN E{pe} W{pw} w-later {w_later}"),
                &texts(&b),
                &want,
                &mut bad,
            );
        }
    }
    assert!(bad.is_empty(), "{bad:?}");
}

/// A knowing move of a hidden part alone releases only the links its writer has seen: a link made
/// at the same time by a writer it had not seen stands, whatever the stamps, and the part stays
/// with its paragraph.
#[test]
fn a_move_of_a_hidden_part_alone_loses_to_a_concurrent_move_of_its_paragraph() {
    let mut bad = Vec::new();
    for (pw, p1, p0) in [(40u64, 1u64, 2u64), (40, 2, 1)] {
        let (d0, h) = paragraphs(5, &["pp", "abc", "def", "qq", "rr"]);
        let (x, n, q) = (h[1], h[2], h[3]);
        let mut w = copy(&d0, pw);
        join_at(&mut w, n);
        let mut m1 = copy(&w, p1);
        mv_walk(&mut w, x, Destination::End);
        type_at_end(&mut m1, "ddddd");
        mv_walk(&mut m1, x, Destination::Before(q));
        let mut m0 = copy(&w, p0);
        type_at_end(&mut m0, &"d".repeat(40));
        step(&mut m0, |t| {
            t.move_sections(&[n], Destination::Before(h[0])).unwrap()
        });
        sync(&mut w, &mut m1);
        sync(&mut w, &mut m0);
        sync(&mut m1, &mut w);
        let r = texts(&w);
        let ok = holding(&r, "def").starts_with("abcdef");
        println!(
            "RELEASE W{pw} M1 {p1} M0 {p0}: {r:?}{}",
            if ok { "" } else { "  DIFFERS" }
        );
        if !ok {
            bad.push(format!("W{pw} M1 {p1} M0 {p0}: {r:?}"));
        }
    }
    assert!(bad.is_empty(), "{bad:?}");
}

/// A writer who saw the join splits the paragraph at the same time as another moves it: where the
/// split's second half goes is decided by the stamps (the race's remaining cut paragraphs).
#[test]
fn a_split_made_at_the_same_time_as_the_move_of_a_joined_paragraph() {
    let mut bad = Vec::new();
    for (pa, pd) in [(1u64, 3u64), (3, 1)] {
        for typed in [false, true] {
            let (d0, h) = paragraphs(5, &["pp", "abc", "def", "qq", "rr"]);
            let (x, n, r) = (h[1], h[2], h[4]);
            let mut a = copy(&d0, pa);
            let mut c = copy(&d0, pd);
            join_at(&mut a, n);
            sync(&mut a, &mut c);
            mv_walk(&mut a, x, Destination::Before(r));
            if typed {
                type_at_end(&mut c, "cccccccc");
            }
            split_at(&mut c, x, 2);
            sync(&mut a, &mut c);
            let want = match (pa, typed) {
                (3, false) => v(&["pp", "c", "qq", "abdef", "rr"]),
                (_, false) => v(&["pp", "cdef", "qq", "ab", "rr"]),
                (_, true) => v(&["pp", "cdef", "qq", "ab", "rrcccccccc"]),
            };
            hold(
                &format!("CONC A{pa} C{pd} c-later {typed}"),
                &texts(&a),
                &want,
                &mut bad,
            );
        }
    }
    assert!(bad.is_empty(), "{bad:?}");
}

/// Writers taking turns: a release of a link undone after a later knowing move of the part (which
/// releases the link again) revives nothing: the part stays where that move put it, as without
/// the release and its undo. And a pin undone after another's knowing move of the part.
#[test]
fn an_undone_release_revives_no_link_over_a_later_knowing_move() {
    let mut bad = Vec::new();
    for with_release in [true, false] {
        let (d0, h) = paragraphs(5, &["pp", "abc", "def", "qq", "yy", "rr"]);
        let (p, x, n, r) = (h[0], h[1], h[2], h[5]);
        let mut b = copy(&d0, 4);
        join_at(&mut b, n);
        let mut a = copy(&d0, 1);
        take(&mut a, &b);
        mv_walk(&mut a, x, Destination::End);
        take(&mut b, &a);
        assert!(b.undo().unwrap());
        let mut k = copy(&b, 3);
        let mut w = copy(&b, 2);
        if with_release {
            step(&mut w, |t| {
                t.move_sections(&[n], Destination::Before(p)).unwrap()
            });
            take(&mut k, &w);
        }
        step(&mut k, |t| {
            t.move_sections(&[n], Destination::Before(r)).unwrap()
        });
        if with_release {
            take(&mut w, &k);
            assert!(w.undo().unwrap());
            take(&mut b, &w);
        } else {
            take(&mut b, &k);
        }
        assert!(b.redo().unwrap());
        sync_all(&mut [&mut a, &mut b, &mut w, &mut k]);
        assert!(reload_same(&b));
        let label = if with_release {
            "RELEASE-CROSS"
        } else {
            "RELEASE-CROSS control"
        };
        hold(
            label,
            &texts(&b),
            &v(&["pp", "qq", "yydef", "rr", "abc"]),
            &mut bad,
        );
    }
    // A pin undone after another's knowing move of the part.
    let (d0, h) = paragraphs(5, &["pp", "abc", "def", "qq", "rr"]);
    let (p, x, n, q) = (h[0], h[1], h[2], h[3]);
    let mut a = copy(&d0, 1);
    let mut b = copy(&d0, 2);
    let mut c = copy(&d0, 3);
    join_at(&mut a, n);
    mv_walk(&mut a, x, Destination::End);
    take(&mut b, &a);
    step(&mut b, |t| {
        t.move_sections(&[x], Destination::Before(p)).unwrap()
    });
    take(&mut c, &b);
    step(&mut c, |t| {
        t.move_sections(&[n], Destination::Before(q)).unwrap()
    });
    take(&mut b, &c);
    assert!(b.undo().unwrap());
    sync(&mut b, &mut c);
    sync(&mut a, &mut c);
    hold(
        "RELEASE-LAST pin undone",
        &texts(&b),
        &v(&["ppdef", "qq", "rr", "abc"]),
        &mut bad,
    );
    assert!(bad.is_empty(), "{bad:?}");
}

// ----- The walk forest: hostile shapes -----------------------------------------------------------

fn sizes(default: &str) -> Vec<usize> {
    std::env::var("HOSTILE_SIZES")
        .unwrap_or_else(|_| default.into())
        .split(',')
        .map(|s| s.trim().parse().unwrap())
        .collect()
}

/// A paragraph "x" with `f` parts, each cut from the part before (its `left`, an "a", in that part;
/// each part's text "ba" after the cut), all joined back, the last first; and a paragraph "zz".
/// Returns the document, "x"'s head and the parts' heads, in the order cut, and "zz"'s head.
fn chain(f: usize, peer: u64) -> (Doc, Id, Vec<Id>, Id) {
    let mut d = doc(peer);
    let x;
    let mut hs = Vec::new();
    {
        let mut t = d.transact();
        x = t.insert_head(0, &[], InsertMarks::Exact(&[])).unwrap();
        t.insert(
            1,
            &format!("x{}", "ab".repeat(f + 1)),
            InsertMarks::Exact(&[]),
        )
        .unwrap();
        for i in 0..f {
            hs.push(
                t.insert_head(3 + 3 * i, &[], InsertMarks::Exact(&[]))
                    .unwrap(),
            );
        }
    }
    let z;
    {
        let e = d.len();
        let mut t = d.transact();
        z = t.insert_head(e, &[], InsertMarks::Exact(&[])).unwrap();
        t.insert(e + 1, "zz", InsertMarks::Exact(&[])).unwrap();
    }
    d.close_group();
    for &h in hs.iter().rev() {
        let at = head_pos(&d, h);
        step(&mut d, |t| t.delete(at..at + 1).unwrap());
    }
    d.clear_undo();
    (d, x, hs, z)
}

/// The moves of `writers` writers, each from the snapshot, each one move of `heads(i)`.
fn moves_of(
    snap: &[u8],
    n: usize,
    heads: impl Fn(usize) -> Vec<Id>,
    to: impl Fn(usize) -> Destination,
) -> Vec<Vec<u8>> {
    let base = Doc::from_snapshot(PeerId::new(999).unwrap(), opts(), snap).unwrap();
    let v = base.version();
    (0..n)
        .map(|i| {
            let mut w =
                Doc::from_snapshot(PeerId::new(1000 + i as u64).unwrap(), opts(), snap).unwrap();
            let hs = heads(i);
            step(&mut w, |t| t.move_sections(&hs, to(i)).unwrap());
            w.export_since(&v)
        })
        .collect()
}

fn import_all(snap: &[u8], ups: &[Vec<u8>], one_by_one: bool) -> (Doc, f64) {
    let mut r = Doc::from_snapshot(PeerId::new(998).unwrap(), opts(), snap).unwrap();
    let t0 = std::time::Instant::now();
    if one_by_one {
        for u in ups {
            r.import(u).unwrap();
        }
    } else {
        let refs: Vec<&[u8]> = ups.iter().map(|u| u.as_slice()).collect();
        r.import_batch(&refs).unwrap();
    }
    (r, ms(t0))
}

fn load(d: &Doc) -> (usize, f64) {
    let s = d.snapshot();
    let t0 = std::time::Instant::now();
    let r = Doc::from_snapshot(PeerId::new(997).unwrap(), opts(), &s).unwrap();
    let t = ms(t0);
    assert_eq!(shown(&r), shown(d));
    (s.len(), t)
}

/// The place right before the second part's "a" (peer 1's element 4: the chain's text is peer 1's
/// counters 1 on, "x" then "ab" pairs), wherever it is shown.
fn before_second_a(d: &Doc) -> usize {
    d.position_of(Id::new(PeerId::new(1).unwrap(), 4))
        .unwrap()
        .pos
}

/// An enter typed in the chain's paragraph between the first part's "b" and the second part's
/// "a" (the head made there takes the second part's `left`: every walk under it is made anew);
/// `k` of them, each right after the one before. The time of each, the median and the worst.
fn enters_at_the_root(d: &mut Doc, _x: Id, k: usize) -> (f64, f64) {
    let mut ts = Vec::new();
    for _ in 0..k {
        let at = before_second_a(d);
        let t0 = std::time::Instant::now();
        step(d, |t| {
            t.insert_head(at, &[], InsertMarks::Exact(&[])).unwrap();
        });
        ts.push(ms(t0));
    }
    ts.sort_by(|a, b| a.partial_cmp(b).unwrap());
    (ts[ts.len() / 2], *ts.last().unwrap())
}

/// HOSTILE 1, many links on one chain: `f` writers each move the paragraph's first section with
/// the chain's last part (`f` links on one head, each walk passing `f` parts); then `f` writers
/// each with a part of its own (the walk of the review's WALK) on top. Import in one batch, one by
/// one, a load, enters at the root of the chain.
#[test]
#[ignore]
fn cost_hostile_many_links_on_one_chain() {
    for f in sizes("500,1000,2000") {
        let (d, x, hs, _) = chain(f, 1);
        let snap = d.snapshot();
        let last = *hs.last().unwrap();
        let ups = moves_of(&snap, f, |_| vec![x, last], |_| Destination::End);
        let bytes: usize = ups.iter().map(|u| u.len()).sum();
        let (mut r, batch) = import_all(&snap, &ups, false);
        let (_, one) = import_all(&snap, &ups, true);
        let (sb, l) = load(&r);
        let (med, worst) = enters_at_the_root(&mut r, x, 20);
        r.check_invariants().unwrap();
        println!(
            "HOSTILE-1 F={f}: {f} links on one head, {bytes} B; batch {batch:.1} ms, one by one {one:.1} ms; snapshot {sb} B, load {l:.1} ms; an enter at the root p50 {med:.3} ms, worst {worst:.3} ms; {} paragraphs",
            texts(&r).len()
        );
    }
}

/// HOSTILE 2, a chain under each of many joined parts: `p` paragraphs, each a chain of `c` parts
/// joined back, then each paragraph joined into the first; one writer per part moves the first
/// paragraph with that part (`p * c` links, `p` walks of up to `c` parts each). HOSTILE_SIZES is
/// `p * c` (square).
#[test]
#[ignore]
fn cost_hostile_a_chain_under_each_of_many_joined_parts() {
    for f in sizes("400,900,1600") {
        let side = (f as f64).sqrt() as usize;
        // Build p chains, one after the other.
        let mut d = doc(1);
        let mut firsts = Vec::new();
        let mut parts: Vec<Id> = Vec::new();
        for _ in 0..side {
            let e = d.len();
            let mut cut = Vec::new();
            {
                let mut t = d.transact();
                firsts.push(t.insert_head(e, &[], InsertMarks::Exact(&[])).unwrap());
                t.insert(
                    e + 1,
                    &format!("x{}", "ab".repeat(side + 1)),
                    InsertMarks::Exact(&[]),
                )
                .unwrap();
                for i in 0..side {
                    cut.push(
                        t.insert_head(e + 3 + 3 * i, &[], InsertMarks::Exact(&[]))
                            .unwrap(),
                    );
                }
            }
            d.close_group();
            for &h in cut.iter().rev() {
                let at = head_pos(&d, h);
                step(&mut d, |t| t.delete(at..at + 1).unwrap());
            }
            parts.extend(cut);
        }
        for &h in firsts.iter().skip(1).rev() {
            join_at(&mut d, h);
        }
        {
            let e = d.len();
            let mut t = d.transact();
            t.insert_head(e, &[], InsertMarks::Exact(&[])).unwrap();
            t.insert(e + 1, "zz", InsertMarks::Exact(&[])).unwrap();
        }
        d.close_group();
        d.clear_undo();
        let x = firsts[0];
        let snap = d.snapshot();
        let n = parts.len();
        let ups = moves_of(&snap, n, |i| vec![x, parts[i]], |_| Destination::End);
        let bytes: usize = ups.iter().map(|u| u.len()).sum();
        let (mut r, batch) = import_all(&snap, &ups, false);
        let (_, one) = import_all(&snap, &ups, true);
        let (sb, l) = load(&r);
        let (med, worst) = enters_at_the_root(&mut r, x, 20);
        r.check_invariants().unwrap();
        println!(
            "HOSTILE-2 F={n} ({side} chains of {side}): {bytes} B; batch {batch:.1} ms, one by one {one:.1} ms; snapshot {sb} B, load {l:.1} ms; an enter in the first chain p50 {med:.3} ms, worst {worst:.3} ms"
        );
    }
}

/// HOSTILE 3, links released and relinked in turn: one writer moves the paragraph with the chain's
/// last part (a link), then the part alone (a release), `k` times each, on a chain of 1,000 parts.
/// The writer's moves, its update's bytes, another's import of it in one and one by one, a load.
#[test]
#[ignore]
fn cost_hostile_links_released_and_relinked_in_turn() {
    for k in sizes("500,1000,2000") {
        let (d, x, hs, z) = chain(1000, 1);
        let last = *hs.last().unwrap();
        let mut w = copy(&d, 2);
        let v = w.version();
        let mut ups = Vec::new();
        let t0 = std::time::Instant::now();
        let mut since = v.clone();
        for i in 0..k {
            let to = if i % 2 == 0 {
                Destination::End
            } else {
                Destination::Before(z)
            };
            step(&mut w, |t| t.move_sections(&[x, last], to).unwrap());
            step(&mut w, |t| {
                t.move_sections(&[last], Destination::End).unwrap()
            });
            ups.push(w.export_since(&since));
            since = w.version();
        }
        let make = ms(t0);
        let bytes: usize = ups.iter().map(|u| u.len()).sum();
        let all = w.export_since(&v);
        let snap = d.snapshot();
        let (_, batch) = import_all(&snap, &[all.clone()], false);
        let (r, one) = import_all(&snap, &ups, true);
        let (sb, l) = load(&r);
        assert_eq!(shown(&r), shown(&w));
        r.check_invariants().unwrap();
        println!(
            "HOSTILE-3 K={k}: {k} links and {k} releases of one head (chain of 1000): made in {make:.1} ms, {bytes} B ({} B in one update); imported whole {batch:.1} ms, one by one {one:.1} ms; snapshot {sb} B, load {l:.1} ms",
            all.len()
        );
    }
}

/// HOSTILE 4, imports interleaved with local typing: the WALK shape's `f` moves (each writer the
/// paragraph's first section with one part), imported one at a time, an enter typed at the root of
/// the chain after each (each takes the second part's `left` from the head made before it). The
/// whole, and the enters alone.
#[test]
#[ignore]
fn cost_hostile_imports_interleaved_with_enters() {
    for f in sizes("500,1000,2000") {
        let (d, x, hs, _) = chain(f, 1);
        let snap = d.snapshot();
        let ups = moves_of(&snap, f, |i| vec![x, hs[i]], |_| Destination::End);
        let mut r = Doc::from_snapshot(PeerId::new(998).unwrap(), opts(), &snap).unwrap();
        let mut imports = 0.0;
        let mut enters = 0.0;
        let mut worst: f64 = 0.0;
        let t0 = std::time::Instant::now();
        for (i, u) in ups.iter().enumerate() {
            let t = std::time::Instant::now();
            r.import(u).unwrap();
            imports += ms(t);
            let _ = i;
            let at = before_second_a(&r);
            let t = std::time::Instant::now();
            step(&mut r, |t| {
                t.insert_head(at, &[], InsertMarks::Exact(&[])).unwrap();
            });
            let e = ms(t);
            enters += e;
            worst = worst.max(e);
        }
        let all = ms(t0);
        let (sb, l) = load(&r);
        if f <= 500 {
            r.check_invariants().unwrap();
        }
        println!(
            "HOSTILE-4 F={f}: {f} imports and {f} enters in {all:.1} ms: imports {imports:.1} ms, enters {enters:.1} ms (worst {worst:.3}); snapshot {sb} B, load {l:.1} ms"
        );
    }
}

/// HOSTILE 5, reloads in the middle: the WALK shape's moves, half imported, the replica saved and
/// loaded, the other half imported, then loaded again.
#[test]
#[ignore]
fn cost_hostile_reloads_in_the_middle() {
    for f in sizes("1000,2000,4000") {
        let (d, x, hs, _) = chain(f, 1);
        let snap = d.snapshot();
        let ups = moves_of(&snap, f, |i| vec![x, hs[i]], |_| Destination::End);
        let (r, first) = import_all(&snap, &ups[..f / 2], false);
        let (s1, l1) = load(&r);
        let mut r = Doc::from_snapshot(PeerId::new(996).unwrap(), opts(), &r.snapshot()).unwrap();
        let refs: Vec<&[u8]> = ups[f / 2..].iter().map(|u| u.as_slice()).collect();
        let t0 = std::time::Instant::now();
        r.import_batch(&refs).unwrap();
        let second = ms(t0);
        let (s2, l2) = load(&r);
        println!(
            "HOSTILE-5 F={f}: half imported {first:.1} ms, saved ({s1} B) and loaded {l1:.1} ms, the rest imported {second:.1} ms, loaded ({s2} B) {l2:.1} ms"
        );
    }
}

/// The WALK shape's enter at the root of the chain after all `f` moves are in (each follower's walk
/// passes under it): the enter's time against today's, `k` of them.
#[test]
#[ignore]
fn cost_hostile_enters_at_the_root_after_the_moves() {
    for f in sizes("1000,2000,4000") {
        let (d, x, hs, _) = chain(f, 1);
        let snap = d.snapshot();
        let ups = moves_of(&snap, f, |i| vec![x, hs[i]], |_| Destination::End);
        let (mut r, batch) = import_all(&snap, &ups, false);
        let (med, worst) = enters_at_the_root(&mut r, x, 50);
        let end = r.len();
        let t0 = std::time::Instant::now();
        step(&mut r, |t| {
            t.insert_head(end - 1, &[], InsertMarks::Exact(&[]))
                .unwrap();
        });
        let other = ms(t0);
        let (sb, l) = load(&r);
        println!(
            "HOSTILE-6 F={f}: batch {batch:.1} ms; 50 enters at the root of the chain p50 {med:.3} ms, worst {worst:.3} ms; an enter in another paragraph {other:.3} ms; snapshot {sb} B, load {l:.1} ms"
        );
    }
}

/// HOSTILE 7, releases taken in turn by two writers: writer A moves the paragraph with the chain's
/// last part (a link), then writer B or C, in turn, moves the part alone (a release); each writer
/// has everything before it. A release names the linked choices its writer has and that no release
/// of its own that is on takes: here the one A's last move made, so the bytes are linear in K. A
/// release that named every linked choice again (`R12REV_RERELEASEALL`) would name all of A's earlier
/// ones too, and the bytes would grow with the square of K. The bytes of the releases, their import
/// in one and one by one, a load.
#[test]
#[ignore]
fn cost_hostile_releases_taken_in_turn_by_two_writers() {
    for k in sizes("250,500,1000,2000") {
        let (d, x, hs, z) = chain(200, 1);
        let last = *hs.last().unwrap();
        let mut ws = [copy(&d, 2), copy(&d, 3), copy(&d, 4)];
        let v = ws[0].version();
        let mut ups = Vec::new();
        let mut rel_bytes = 0usize;
        let t0 = std::time::Instant::now();
        for i in 0..k {
            for (who, heads, to) in [
                (
                    0usize,
                    vec![x, last],
                    if i % 2 == 0 {
                        Destination::End
                    } else {
                        Destination::Before(z)
                    },
                ),
                (1 + i % 2, vec![last], Destination::End),
            ] {
                let since = ws[who].version();
                {
                    let mut t = ws[who].transact();
                    t.move_sections(&heads, to).unwrap();
                }
                ws[who].close_group();
                let u = ws[who].export_since(&since);
                if who != 0 {
                    rel_bytes += u.len();
                }
                for o in 0..3 {
                    if o != who {
                        ws[o].import(&u).unwrap();
                    }
                }
                ups.push(u);
            }
        }
        let make = ms(t0);
        let bytes: usize = ups.iter().map(|u| u.len()).sum();
        let snap = d.snapshot();
        let all: Vec<u8> = {
            let mut r = Doc::from_snapshot(PeerId::new(996).unwrap(), opts(), &snap).unwrap();
            for u in &ups {
                r.import(u).unwrap();
            }
            r.export_since(&v)
        };
        let (_, batch) = import_all(&snap, &[all.clone()], false);
        let (r, one) = import_all(&snap, &ups, true);
        r.check_invariants().unwrap();
        assert_eq!(shown(&r), shown(&ws[0]));
        let (sb, l) = load(&r);
        println!(
            "HOSTILE-7 K={k}: {k} links by one writer, {k} releases by two in turn (chain of 200): made in {make:.1} ms, {bytes} B, the releases {rel_bytes} B; imported whole {batch:.1} ms, one by one {one:.1} ms; snapshot {sb} B, load {l:.1} ms"
        );
    }
}

/// WALK imported one update at a time (R12-C S.8 item 9, accepted for 0.2.0 by the owner's
/// decision of 2026-12-12: 40 s in all at 8,000 waiting followers in release): each import re-keys
/// the followers of the moved paragraph, linear each, quadratic in all. Held by a count of the
/// work (`Stats::section_work`), so it cannot get worse unnoticed: the last import x2.5 or less a
/// doubling of F, the total x4.6 or less, and at the largest size the work measured for 0.2.0 with
/// a margin of a quarter. The same moves in one batch stay linear.
#[test]
fn followers_walking_a_chain_of_cuts_one_by_one_cost_no_worse_than_quadratic_work() {
    let mut prev: Option<[u64; 3]> = None;
    for f in [100usize, 200, 400] {
        let (d, x, hs, _) = chain(f, 1);
        let snap = d.snapshot();
        let ups = moves_of(&snap, f, |i| vec![x, hs[i]], |_| Destination::End);
        let mut b = Doc::from_snapshot(PeerId::new(998).unwrap(), opts(), &snap).unwrap();
        let mut each = Vec::with_capacity(f);
        for u in &ups {
            let w = b.stats().section_work;
            b.import(u).unwrap();
            each.push(b.stats().section_work - w);
        }
        let mut a = Doc::from_snapshot(PeerId::new(997).unwrap(), opts(), &snap).unwrap();
        let w = a.stats().section_work;
        let refs: Vec<&[u8]> = ups.iter().map(|u| u.as_slice()).collect();
        a.import_batch(&refs).unwrap();
        let batch = a.stats().section_work - w;
        assert_eq!(shown(&a), shown(&b));
        let now = [each.iter().sum::<u64>(), *each.last().unwrap(), batch];
        println!(
            "WALK work F={f}: one by one {} (the last {}), in one batch {}",
            now[0], now[1], now[2]
        );
        if let Some(p) = prev {
            let g = |i: usize| now[i] as f64 / p[i].max(1) as f64;
            assert!(
                g(0) <= 4.6,
                "one by one in all x{:.2} a doubling (quadratic: about 4)",
                g(0)
            );
            assert!(
                g(1) <= 2.5,
                "the last import x{:.2} a doubling (linear)",
                g(1)
            );
            assert!(g(2) <= 2.5, "in one batch x{:.2} a doubling (linear)", g(2));
        }
        if f == 400 {
            // Measured for 0.2.0: 228,938, 803 and 803.
            for (i, m) in [228_938u64, 803, 803].into_iter().enumerate() {
                assert!(
                    now[i] * 4 <= m * 5,
                    "work {} past {m} and a quarter",
                    now[i]
                );
            }
        }
        prev = Some(now);
    }
}
