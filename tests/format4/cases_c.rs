//! Probe of design C for format 4 (not part of the crate). Built in the prototype's export and,
//! where it says so, in an export of v0.1.0 ("today"). Prints; the design file quotes the lines.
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
fn push_clock(d: &mut Doc, n: usize) {
    step(d, |t| {
        t.insert(t.doc().len(), &"d".repeat(n), InsertMarks::Inherit)
            .unwrap()
    });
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
fn hex(b: &[u8]) -> String {
    b.iter()
        .map(|x| format!("{x:02x}"))
        .collect::<Vec<_>>()
        .join(" ")
}

/// The bytes of a linked move: one writer joins N into X and moves the paragraph.
#[test]
fn format4_bytes_of_a_linked_move() {
    let (mut a, h) = paragraphs(5, &["pp", "abc", "def"]);
    let (x, n) = (h[1], h[2]);
    join_at(&mut a, n);
    let v = a.version();
    mv_walk(&mut a, x, Destination::Before(h[0]));
    let u = a.export_since(&v);
    println!("FMT linked move update ({} bytes): {}", u.len(), hex(&u));
    // A move of X alone now pins N (a move of N alone with its release) and moves X.
    let v = a.version();
    step(&mut a, |t| t.move_sections(&[x], Destination::End).unwrap());
    let u2 = a.export_since(&v);
    println!(
        "FMT pin then move ({} bytes): {}; shown {:?}",
        u2.len(),
        hex(&u2),
        texts(&a)
    );
    // A plain move writes tag 13 (as version 3 did) inside a version 4 update.
    let (mut b, hb) = paragraphs(6, &["pp", "abc", "def"]);
    let v = b.version();
    step(&mut b, |t| {
        t.move_sections(&[hb[2]], Destination::Before(hb[0]))
            .unwrap()
    });
    let u3 = b.export_since(&v);
    println!("FMT plain move ({} bytes): {}", u3.len(), hex(&u3));
    // Version 3 holding tag 16 is refused; a malformed tag 16 is refused.
    let mut v3 = u.clone();
    v3[4] = 3;
    println!(
        "FMT the linked move as version 3: {:?}",
        doc(9).import(&v3).err()
    );
    let tag_at = u.iter().position(|&b| b == 16).unwrap();
    println!("FMT tag 16 at byte {tag_at}");
}

/// The mirror with three parts (two joins): the unknowing writer moves the second or the third.
#[test]
fn chains_mirror() {
    for which in [2usize, 3] {
        for (pa, pd, typed) in [(1u64, 3u64, false), (3, 1, true)] {
            let (d0, h) = paragraphs(5, &["pp", "abc", "def", "ghi", "qq", "rr"]);
            let (p, x, r) = (h[0], h[1], h[5]);
            let mut a = copy(&d0, pa);
            let mut b = copy(&d0, 4);
            let mut d = copy(&d0, pd);
            join_at(&mut b, h[2]);
            join_at(&mut b, h[3]);
            take(&mut a, &b);
            let named = mv_walk(&mut a, x, Destination::Before(r));
            if typed {
                push_clock(&mut d, 8);
            }
            let m = h[which];
            step(&mut d, |t| {
                t.move_sections(&[m], Destination::Before(p)).unwrap()
            });
            sync(&mut a, &mut d);
            sync(&mut a, &mut b);
            println!(
                "CHAIN part {which} A{pa} D{pd} D-later {typed}: A named {}; {:?} ({})",
                named.len(),
                texts(&a),
                reload_check(&a)
            );
        }
    }
}

/// A part rejoined elsewhere after the move, then an unknowing move of the first part arrives
/// (the residual of following without a hiding condition).
#[test]
fn rejoined_elsewhere_then_an_unknowing_move() {
    for (pa, pd, typed) in [(1u64, 3u64, false), (3, 1, true)] {
        let (d0, h) = paragraphs(5, &["pp", "abc", "def", "qq", "rr"]);
        let (p, x, n, r) = (h[0], h[1], h[2], h[4]);
        let mut a = copy(&d0, pa);
        let mut b = copy(&d0, 4);
        let mut c = copy(&d0, 6);
        let mut d = copy(&d0, pd);
        join_at(&mut b, n);
        take(&mut a, &b);
        mv_walk(&mut a, x, Destination::End);
        take(&mut b, &a);
        assert!(b.undo().unwrap());
        take(&mut c, &b);
        step(&mut c, |t| {
            t.move_sections(&[r], Destination::Before(n)).unwrap()
        });
        join_at(&mut c, n);
        let before = texts(&c);
        if typed {
            push_clock(&mut d, 30);
        }
        step(&mut d, |t| {
            t.move_sections(&[x], Destination::Before(p)).unwrap()
        });
        sync(&mut c, &mut d);
        sync(&mut a, &mut c);
        sync(&mut b, &mut c);
        println!(
            "RR A{pa} D{pd} D-later {typed}: C saw {before:?}; after {:?} ({})",
            texts(&c),
            reload_check(&c)
        );
    }
}

/// A knowing writer moves the second part alone (a release); an unknowing concurrent move of the
/// first part does not take it back.
#[test]
fn a_knowing_move_of_the_second_part_releases() {
    for (pa, pd, typed) in [(1u64, 3u64, false), (3, 1, true)] {
        let (d0, h) = paragraphs(5, &["pp", "abc", "def", "qq", "rr"]);
        let (p, x, n, q) = (h[0], h[1], h[2], h[3]);
        let mut a = copy(&d0, pa);
        let mut d = copy(&d0, pd);
        join_at(&mut a, n);
        mv_walk(&mut a, x, Destination::End);
        step(&mut a, |t| {
            t.move_sections(&[n], Destination::Before(q)).unwrap()
        });
        let seen = texts(&a);
        if typed {
            push_clock(&mut d, 30);
        }
        step(&mut d, |t| {
            t.move_sections(&[x], Destination::Before(p)).unwrap()
        });
        sync(&mut a, &mut d);
        println!(
            "REL A{pa} D{pd} D-later {typed}: A saw {seen:?}; after {:?} ({})",
            texts(&a),
            reload_check(&a)
        );
        assert!(a.undo().unwrap());
        println!("REL   A undoes its move of N: {:?}", texts(&a));
    }
}

// ----- the claim: no rule of the bridge alone (format 3) makes the race whole ----------------
//
// Run on today's engine (the export of v0.1.0). A bridge decides only what a move names and
// what it writes. Rule (a): name the visible section alone (a hidden part goes with its derived
// key when it is an undone split, else stays). Rule (b): the bridge's naming as built, and a
// repair at import: every replica that sees a hidden section showing text that was shown right
// after a section before an import and is apart from it after the import moves it back right
// after it (a local move, in the undo history, as every local edit is). Judged on the two cases
// of the race (and the mirror), on A.5 (split undone, the whole moved, split redone), and on
// what an undo right after the race does for the writer who did nothing since.

fn after_of(d: &Doc) -> Vec<(Id, Id)> {
    // (hidden section that shows text, the section shown right before it)
    let mut out = Vec::new();
    let all = d.sections();
    for w in all.windows(2) {
        let p = d.position_of(w[1]).unwrap();
        let until = d
            .next_section(Some(w[1]))
            .and_then(|m| d.position_of(m))
            .map_or(d.len(), |x| x.pos);
        if !p.visible && until > p.pos + 1 {
            out.push((w[1], w[0]));
        }
    }
    out
}

fn import_with_repair(d: &mut Doc, u: &[u8]) -> usize {
    let before = after_of(d);
    d.import(u).unwrap();
    let mut wrote = 0;
    for (n, p) in before {
        let all = d.sections();
        let i = all.iter().position(|x| *x == n);
        let j = all.iter().position(|x| *x == p);
        if let (Some(i), Some(j)) = (i, j)
            && i != j + 1
            && !d.position_of(n).unwrap().visible
        {
            let to = match all.get(j + 1) {
                Some(x) => Destination::Before(*x),
                None => Destination::End,
            };
            step(d, |t| t.move_sections(&[n], to).unwrap());
            wrote += 1;
        }
    }
    wrote
}

#[test]
fn bridge_only_rules() {
    for rule in ['a', 'b'] {
        for join in [true, false] {
            for mirror in [false, true] {
                for (pa, pd, typed) in [(1u64, 3u64, false), (3, 1, true)] {
                    let (d0, h) = if join {
                        paragraphs(5, &["pp", "abc", "def", "qq", "rr"])
                    } else {
                        paragraphs(5, &["pp", "abcdef", "qq", "rr"])
                    };
                    let (p, x) = (h[0], h[1]);
                    let r = *h.last().unwrap();
                    let mut b = copy(&d0, 4);
                    let n = if join {
                        h[2]
                    } else {
                        let at = head_pos(&b, x) + 1 + 3;
                        let n = {
                            let mut t = b.transact();
                            let n = t.insert_head(at, &[], InsertMarks::Exact(&[])).unwrap();
                            drop(t);
                            n
                        };
                        b.close_group();
                        n
                    };
                    let mut a = copy(&b, pa);
                    let mut d = copy(&b, pd);
                    if join {
                        join_at(&mut b, n);
                    } else {
                        assert!(b.undo().unwrap());
                    }
                    take(&mut a, &b);
                    let hs = if rule == 'a' {
                        vec![x]
                    } else {
                        walk(&a, x, Destination::Before(r))
                    };
                    step(&mut a, |t| {
                        t.move_sections(&hs, Destination::Before(r)).unwrap()
                    });
                    let a_saw = texts(&a);
                    if typed {
                        push_clock(&mut d, 8);
                    }
                    let dm = if mirror { n } else { x };
                    step(&mut d, |t| {
                        t.move_sections(&[dm], Destination::Before(p)).unwrap()
                    });
                    // Delivery: each imports the others' updates, repairing (rule b) as it goes.
                    let mut wrote = 0;
                    for _ in 0..2 {
                        let ua = a.export_since(&d.version());
                        let ud = d.export_since(&a.version());
                        if rule == 'b' {
                            wrote += import_with_repair(&mut d, &ua);
                            wrote += import_with_repair(&mut a, &ud);
                        } else {
                            d.import(&ua).unwrap();
                            a.import(&ud).unwrap();
                        }
                    }
                    sync(&mut a, &mut d);
                    sync(&mut a, &mut b);
                    let after = texts(&a);
                    // A, who did nothing since its move, undoes: its move should be what goes.
                    let mut a2 = copy(&a, 50);
                    let _ = &mut a2;
                    let undo = a.undo().unwrap();
                    println!(
                        "BRIDGE rule {rule} {} {} A{pa} D{pd} D-later {typed}: A saw {a_saw:?}; after {after:?}; repairs written {wrote}; A's undo ({undo}) shows {:?}",
                        if join { "join" } else { "undone split" },
                        if mirror { "mirror" } else { "first part" },
                        texts(&a)
                    );
                }
            }
        }
    }
    // A.5 with rule (a): B splits and undoes; A moves X alone (the bridge names X alone); B redoes.
    let (d0, h) = paragraphs(5, &["pp", "abcdef", "qq", "rr"]);
    let x = h[1];
    let mut b = copy(&d0, 4);
    let at = head_pos(&b, x) + 1 + 3;
    step(&mut b, |t| {
        t.insert_head(at, &[], InsertMarks::Exact(&[])).unwrap();
    });
    let mut a = copy(&b, 1);
    assert!(b.undo().unwrap());
    take(&mut a, &b);
    step(&mut a, |t| {
        t.move_sections(&[x], Destination::Before(h[0])).unwrap()
    });
    take(&mut b, &a);
    assert!(b.redo().unwrap());
    println!(
        "BRIDGE rule a, A.5: the redone half {:?} (want abc, def, pp, ...)",
        texts(&b)
    );
}

/// In turn: A joins N into X and moves the paragraph (N linked to X); B moves X alone (N pinned
/// where it is); C moves N elsewhere; B undoes its move: N stays where C put it. And: A undoes its
/// linking move, B moves N alone, A redoes: N stays where B put it.
#[test]
fn releases_last() {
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
    let before = texts(&c);
    take(&mut b, &c);
    assert!(b.undo().unwrap());
    sync(&mut b, &mut c);
    sync(&mut a, &mut c);
    println!(
        "RELEASE-LAST pin undone after another's move: C saw {before:?}; after B's undo {:?}",
        texts(&b)
    );
    // The redo of a linking move after another's release.
    let (d0, h) = paragraphs(5, &["pp", "abc", "def", "qq", "rr"]);
    let (x, n, q) = (h[1], h[2], h[3]);
    let mut a = copy(&d0, 1);
    let mut b = copy(&d0, 2);
    join_at(&mut a, n);
    mv_walk(&mut a, x, Destination::End);
    assert!(a.undo().unwrap());
    take(&mut b, &a);
    step(&mut b, |t| {
        t.move_sections(&[n], Destination::Before(q)).unwrap()
    });
    let before = texts(&b);
    take(&mut a, &b);
    assert!(a.redo().unwrap());
    sync(&mut a, &mut b);
    println!(
        "RELEASE-LAST redo after another's move of N: B saw {before:?}; after A's redo {:?}",
        texts(&a)
    );
}

fn ms(t: std::time::Instant) -> f64 {
    t.elapsed().as_secs_f64() * 1000.0
}

/// Many links on one head (one writer moves a paragraph with a joined part `k` times: each move
/// links again), then a move of the first part alone (a pin with one release): the cost of a
/// move, its update, a load.
#[test]
#[ignore]
fn cost_many_links_on_one_head() {
    for k in [100usize, 1000, 4000] {
        let (mut a, h) = paragraphs(5, &["pp", "abc", "def", "qq", "rr"]);
        let (p, x, n, r) = (h[0], h[1], h[2], h[4]);
        join_at(&mut a, n);
        for i in 0..k {
            let to = if i % 2 == 0 {
                Destination::Before(r)
            } else {
                Destination::Before(p)
            };
            mv_walk(&mut a, x, to);
        }
        let v = a.version();
        let t0 = std::time::Instant::now();
        step(&mut a, |t| t.move_sections(&[x], Destination::End).unwrap());
        let mv = ms(t0);
        let u = a.export_since(&v);
        let snap = a.snapshot();
        let t0 = std::time::Instant::now();
        let b = copy(&a, 9);
        let load = ms(t0);
        assert_eq!(shown(&b), shown(&a));
        println!(
            "COST many links: {k} linking moves of one paragraph, then X alone: the move {mv:.3} ms, its update {} bytes; snapshot {} bytes, load {load:.1} ms; {:?}",
            u.len(),
            snap.len(),
            texts(&a)
        );
    }
}

/// A follower whose target walk is long: a paragraph with a joined part moved, then its text cut
/// `n` times, each cut right after the start of the part cut last (a chain of `n` cuts that ends
/// at the part holding the follower's `left`).
#[test]
#[ignore]
fn cost_a_long_chain_of_cuts() {
    for n in [100usize, 1000, 3000] {
        let x_text = "a".repeat(n + 2);
        let (mut a, h) = paragraphs(5, &["pp", &x_text, "def", "qq"]);
        let (x, nn) = (h[1], h[2]);
        join_at(&mut a, nn);
        mv_walk(&mut a, x, Destination::End);
        let mut last = x;
        let t0 = std::time::Instant::now();
        for _ in 0..n {
            let at = head_pos(&a, last) + 2;
            let mut made = None;
            step(&mut a, |t| {
                made = Some(t.insert_head(at, &[], InsertMarks::Exact(&[])).unwrap());
            });
            last = made.unwrap();
        }
        let cuts = ms(t0);
        let t0 = std::time::Instant::now();
        let b = copy(&a, 9);
        let load = ms(t0);
        assert_eq!(shown(&b), shown(&a));
        let t0 = std::time::Instant::now();
        let at = head_pos(&a, last) + 2;
        step(&mut a, |t| t.insert(at, "z", InsertMarks::Inherit).unwrap());
        let key = ms(t0);
        println!(
            "COST chain: {n} cuts in a moved paragraph with a joined part: the cuts {cuts:.1} ms, load {load:.1} ms, a keystroke {key:.3} ms"
        );
    }
}

/// The plain moves of the book (nothing hidden): the engine's move with its update, and its size.
#[test]
#[ignore]
fn cost_a_plain_move_on_the_book() {
    let n = 10_000;
    let texts_: Vec<String> = (0..n)
        .map(|i| format!("paragraph {i} of the book, some words in it"))
        .collect();
    let refs: Vec<&str> = texts_.iter().map(|s| s.as_str()).collect();
    let (mut a, h) = paragraphs(5, &refs);
    let mut t = Vec::new();
    let mut sizes = Vec::new();
    let mut s = 12345u64;
    for _ in 0..400 {
        s ^= s << 13;
        s ^= s >> 7;
        s ^= s << 17;
        let k = (s % n as u64) as usize;
        let j = ((s >> 20) % n as u64) as usize;
        if j == k || j == k + 1 {
            continue;
        }
        let v = a.version();
        let t0 = std::time::Instant::now();
        step(&mut a, |tx| {
            tx.move_sections(&[h[k]], Destination::Before(h[j]))
                .unwrap()
        });
        let u = a.export_since(&v);
        t.push(t0.elapsed().as_secs_f64() * 1000.0);
        sizes.push(u.len());
    }
    t.sort_by(|a, b| a.partial_cmp(b).unwrap());
    sizes.sort();
    println!(
        "COST book: a plain move of one paragraph with its update, p50 {:.4} ms p90 {:.4} ms; update p50 {} bytes",
        t[t.len() / 2],
        t[t.len() * 9 / 10],
        sizes[sizes.len() / 2]
    );
}

/// Today's class for the same shape: an undone split at the end of a paragraph (its key derived
/// from the section it was cut from), then the paragraph's text cut `n` times as above.
#[test]
#[ignore]
fn cost_a_long_chain_of_cuts_before_an_undone_split() {
    for n in [100usize, 1000, 3000] {
        let x_text = "a".repeat(n + 2) + "def";
        let (mut a, h) = paragraphs(5, &["pp", &x_text, "qq"]);
        let x = h[1];
        // A move first, so that the document has positions (keys are kept).
        step(&mut a, |t| t.move_sections(&[x], Destination::End).unwrap());
        let at = head_pos(&a, x) + 1 + n + 2;
        step(&mut a, |t| {
            t.insert_head(at, &[], InsertMarks::Exact(&[])).unwrap();
        });
        assert!(a.undo().unwrap());
        a.clear_undo();
        let mut last = x;
        let t0 = std::time::Instant::now();
        for _ in 0..n {
            let at = head_pos(&a, last) + 2;
            let mut made = None;
            step(&mut a, |t| {
                made = Some(t.insert_head(at, &[], InsertMarks::Exact(&[])).unwrap());
            });
            last = made.unwrap();
        }
        let cuts = ms(t0);
        let t0 = std::time::Instant::now();
        let b = copy(&a, 9);
        let load = ms(t0);
        assert_eq!(shown(&b), shown(&a));
        println!(
            "COST chain before an undone split: {n} cuts: the cuts {cuts:.1} ms, load {load:.1} ms"
        );
    }
}
