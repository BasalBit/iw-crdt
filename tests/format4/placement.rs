//! Round 5 of design C (format 4): the hostile shapes of the walk forest's indexes after the fix
//! (a head made reads only what it takes, and moves at once the groups of followers whose `left`
//! it takes), today's own counterparts with undone splits, and the one-writer placement of a head
//! made after a follower's text in a concurrent history. Public API only, so it builds on today
//! (v0.1.0) too.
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
fn step(d: &mut Doc, f: impl FnOnce(&mut iw_crdt::Transaction<'_>)) {
    let mut t = d.transact();
    f(&mut t);
    drop(t);
    d.close_group();
}
fn head_pos(d: &Doc, h: Id) -> usize {
    d.position_of(h).unwrap().pos
}
fn ms(t: std::time::Instant) -> f64 {
    t.elapsed().as_secs_f64() * 1000.0
}
/// `f(0..n)` on at most six threads (`HOSTILE_THREADS`), in order: the setups only (each writer
/// loads the snapshot, which is most of a run at 8,000), never what is measured.
fn par_map<T: Send>(n: usize, f: impl Fn(usize) -> T + Sync) -> Vec<T> {
    let k: usize = std::env::var("HOSTILE_THREADS")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(6)
        .clamp(1, 6);
    let mut out: Vec<Option<T>> = (0..n).map(|_| None).collect();
    std::thread::scope(|sc| {
        let f = &f;
        let hs: Vec<_> = (0..k)
            .map(|t| sc.spawn(move || (t..n).step_by(k).map(|i| (i, f(i))).collect::<Vec<_>>()))
            .collect();
        for h in hs {
            for (i, x) in h.join().unwrap() {
                out[i] = Some(x);
            }
        }
    });
    out.into_iter().map(|x| x.unwrap()).collect()
}
fn sizes(default: &str) -> Vec<usize> {
    std::env::var("HOSTILE_SIZES")
        .unwrap_or_else(|_| default.into())
        .split(',')
        .map(|s| s.trim().parse().unwrap())
        .collect()
}
fn wheres() -> Vec<String> {
    std::env::var("HOSTILE_WHERE")
        .unwrap_or_else(|_| "start,end,middle".into())
        .split(',')
        .map(|s| s.trim().to_string())
        .collect()
}

/// The offset in the shown text of the (only) character `c`.
fn char_at(d: &Doc, c: char) -> usize {
    let mut pos = 0;
    for ch in d.chunks() {
        match ch {
            iw_crdt::Chunk::Text { text, .. } => {
                for x in text.chars() {
                    if x == c {
                        return pos;
                    }
                    pos += 1;
                }
            }
            iw_crdt::Chunk::Embed { .. } => pos += 1,
        }
    }
    panic!("no {c}")
}

/// Where a head is made in X: `start`, right after X's head (the review's HOSTILE-8: the first
/// takes X's text and the parts' `left`, every other takes nothing); `end`, right after X's "a" (a
/// sibling of the parts' heads: each takes nothing); `middle`, right before X's "a" (each takes the
/// "a", and with it the group of every follower: the most a head made can take).
fn at_of(d: &Doc, x: Id, w: &str) -> usize {
    match w {
        "start" => head_pos(d, x) + 1,
        "end" => char_at(d, 'a') + 1,
        "middle" => char_at(d, 'a'),
        _ => panic!("where {w}"),
    }
}

/// A paragraph X ("xa", then `f` parts "c", each a head made right after the "a", so every part's
/// `left` is X's "a"), every part joined back; then `f` paragraphs "q" to move to (the review's
/// `fan`).
fn fan(f: usize, peer: u64) -> (Doc, Id, Vec<Id>, Vec<Id>) {
    let mut d = doc(peer);
    let x;
    let mut hs = Vec::new();
    let mut qs = Vec::new();
    {
        let mut t = d.transact();
        x = t.insert_head(0, &[], InsertMarks::Exact(&[])).unwrap();
        t.insert(1, "xa", InsertMarks::Exact(&[])).unwrap();
        for _ in 0..f {
            hs.push(t.insert_head(3, &[], InsertMarks::Exact(&[])).unwrap());
            t.insert(4, "c", InsertMarks::Exact(&[])).unwrap();
        }
        for _ in 0..f {
            let e = t.doc().len();
            qs.push(t.insert_head(e, &[], InsertMarks::Exact(&[])).unwrap());
            t.insert(e + 1, "q", InsertMarks::Exact(&[])).unwrap();
        }
    }
    d.close_group();
    for &h in &hs {
        let at = head_pos(&d, h);
        step(&mut d, |t| t.delete(at..at + 1).unwrap());
    }
    d.clear_undo();
    (d, x, hs, qs)
}

/// `n` writers, each from the snapshot, each one move of `heads(i)` to `to(i)`.
fn moves_of(
    snap: &[u8],
    n: usize,
    heads: impl Fn(usize) -> Vec<Id> + Sync,
    to: impl Fn(usize) -> Destination + Sync,
) -> Vec<Vec<u8>> {
    let base = Doc::from_snapshot(PeerId::new(999).unwrap(), opts(), snap).unwrap();
    let v = base.version();
    par_map(n, |i| {
        let mut w =
            Doc::from_snapshot(PeerId::new(1000 + i as u64).unwrap(), opts(), snap).unwrap();
        let hs = heads(i);
        step(&mut w, |t| t.move_sections(&hs, to(i)).unwrap());
        w.export_since(&v)
    })
}

/// The writer's `e` heads made at `w`, one step each: the time of the steps alone (finding the
/// place and exporting each step's update are left out), the update of each, and the whole.
fn type_heads(wr: &mut Doc, x: Id, w: &str, e: usize) -> (f64, Vec<Vec<u8>>, Vec<u8>) {
    let v = wr.version();
    let mut single = Vec::new();
    let mut typed = 0.0;
    for _ in 0..e {
        let at = at_of(wr, x, w);
        let since = wr.version();
        let t0 = std::time::Instant::now();
        step(wr, |t| {
            t.insert_head(at, &[], InsertMarks::Exact(&[])).unwrap();
        });
        typed += ms(t0);
        single.push(wr.export_since(&since));
    }
    (typed, single, wr.export_since(&v))
}

/// The review's HOSTILE-8 at three places: `f` followers whose walks start at X, then one writer's
/// `e` heads made in X (`HOSTILE_WHERE`), their update imported in one and one update each.
/// `HOSTILE_E` sets `e` (else `f`).
#[test]
#[ignore]
fn cost_hostile_heads_made_in_x_at_three_places() {
    for f in sizes("1000,2000,4000,8000") {
        let (d, x, hs, qs) = fan(f, 1);
        let snap = d.snapshot();
        let ups = moves_of(&snap, f, |i| vec![x, hs[i]], |i| Destination::Before(qs[i]));
        let mut r = Doc::from_snapshot(PeerId::new(998).unwrap(), opts(), &snap).unwrap();
        let refs: Vec<&[u8]> = ups.iter().map(|u| u.as_slice()).collect();
        let t0 = std::time::Instant::now();
        r.import_batch(&refs).unwrap();
        let moves = ms(t0);
        let base = r.snapshot();
        for w in wheres() {
            let mut wr = copy(&r, 2);
            let e: usize = std::env::var("HOSTILE_E")
                .ok()
                .and_then(|s| s.parse().ok())
                .unwrap_or(f);
            let (typed, single, whole) = type_heads(&mut wr, x, &w, e);
            let mut a = Doc::from_snapshot(PeerId::new(996).unwrap(), opts(), &base).unwrap();
            let t0 = std::time::Instant::now();
            a.import(&whole).unwrap();
            let in_one = ms(t0);
            let mut b = Doc::from_snapshot(PeerId::new(995).unwrap(), opts(), &base).unwrap();
            let t0 = std::time::Instant::now();
            for u in &single {
                b.import(u).unwrap();
            }
            let one_by_one = ms(t0);
            assert_eq!(shown(&a), shown(&wr));
            assert_eq!(shown(&b), shown(&wr));
            if f <= 1000 {
                a.check_invariants().unwrap();
            }
            let s = a.snapshot();
            let t0 = std::time::Instant::now();
            let l = Doc::from_snapshot(PeerId::new(994).unwrap(), opts(), &s).unwrap();
            let load = ms(t0);
            assert_eq!(shown(&l), shown(&wr));
            println!(
                "HOSTILE-8 {w} F={f} E={e}: moves imported {moves:.1} ms; the writer's heads, one step each, {typed:.1} ms; their update ({} B) imported in one {in_one:.1} ms, one by one {one_by_one:.1} ms; snapshot {} B, load {load:.1} ms",
                whole.len(),
                s.len()
            );
        }
    }
}

/// HOSTILE-9 at three places: the same followers, then `f` writers each make one head in X at the
/// same time (`HOSTILE_WHERE`; `start` and `end` take nothing a follower's walk reads but the first's,
/// `middle` each takes the "a"), all imported in one batch and one by one.
#[test]
#[ignore]
fn cost_hostile_concurrent_heads_in_x_at_three_places() {
    for f in sizes("1000,2000,4000,8000") {
        let (d, x, hs, qs) = fan(f, 1);
        let snap = d.snapshot();
        let ups = moves_of(&snap, f, |i| vec![x, hs[i]], |i| Destination::Before(qs[i]));
        let mut r = Doc::from_snapshot(PeerId::new(998).unwrap(), opts(), &snap).unwrap();
        let refs: Vec<&[u8]> = ups.iter().map(|u| u.as_slice()).collect();
        r.import_batch(&refs).unwrap();
        let base = r.snapshot();
        let v = r.version();
        for w in wheres() {
            let heads: Vec<Vec<u8>> = par_map(f, |i| {
                let mut wr =
                    Doc::from_snapshot(PeerId::new(5000 + i as u64).unwrap(), opts(), &base)
                        .unwrap();
                let at = at_of(&wr, x, &w);
                step(&mut wr, |t| {
                    t.insert_head(at, &[], InsertMarks::Exact(&[])).unwrap();
                });
                wr.export_since(&v)
            });
            let mut a = Doc::from_snapshot(PeerId::new(996).unwrap(), opts(), &base).unwrap();
            let refs: Vec<&[u8]> = heads.iter().map(|u| u.as_slice()).collect();
            let t0 = std::time::Instant::now();
            a.import_batch(&refs).unwrap();
            let batch = ms(t0);
            let mut b = Doc::from_snapshot(PeerId::new(995).unwrap(), opts(), &base).unwrap();
            let t0 = std::time::Instant::now();
            for u in &heads {
                b.import(u).unwrap();
            }
            let one = ms(t0);
            assert_eq!(shown(&a), shown(&b));
            if f <= 1000 {
                a.check_invariants().unwrap();
            }
            println!(
                "HOSTILE-9 {w} F=E={f}: {f} concurrent heads in X: batch {batch:.1} ms, one by one {one:.1} ms; {} paragraphs",
                texts(&a).len()
            );
        }
    }
}

/// HOSTILE-8U at three places, today's own counterpart: `f` undone splits whose `left` is X's "a",
/// then one writer's `f` heads made in X (`HOSTILE_WHERE`), their update imported in one.
#[test]
#[ignore]
fn cost_hostile_heads_made_in_x_of_many_undone_splits_at_three_places() {
    for w in wheres() {
        for f in sizes("1000,2000,4000,8000") {
            let mut d = doc(1);
            let x;
            {
                let mut t = d.transact();
                x = t.insert_head(0, &[], InsertMarks::Exact(&[])).unwrap();
                t.insert(1, &format!("xa{}", "c".repeat(8)), InsertMarks::Exact(&[]))
                    .unwrap();
                let e = t.doc().len();
                t.insert_head(e, &[], InsertMarks::Exact(&[])).unwrap();
                t.insert(e + 1, "q", InsertMarks::Exact(&[])).unwrap();
            }
            d.close_group();
            d.clear_undo();
            let snap = d.snapshot();
            let v = d.version();
            let ups: Vec<Vec<u8>> = par_map(f, |i| {
                let mut wr =
                    Doc::from_snapshot(PeerId::new(1000 + i as u64).unwrap(), opts(), &snap)
                        .unwrap();
                let at = head_pos(&wr, x) + 3;
                step(&mut wr, |t| {
                    t.insert_head(at, &[], InsertMarks::Exact(&[])).unwrap();
                });
                wr.undo().unwrap();
                wr.export_since(&v)
            });
            let mut r = Doc::from_snapshot(PeerId::new(998).unwrap(), opts(), &snap).unwrap();
            let refs: Vec<&[u8]> = ups.iter().map(|u| u.as_slice()).collect();
            let t0 = std::time::Instant::now();
            r.import_batch(&refs).unwrap();
            let splits = ms(t0);
            let base = r.snapshot();
            let mut wr = copy(&r, 2);
            let (typed, single, whole) = type_heads(&mut wr, x, &w, f);
            let mut a = Doc::from_snapshot(PeerId::new(996).unwrap(), opts(), &base).unwrap();
            let t0 = std::time::Instant::now();
            a.import(&whole).unwrap();
            let in_one = ms(t0);
            let mut b = Doc::from_snapshot(PeerId::new(995).unwrap(), opts(), &base).unwrap();
            let t0 = std::time::Instant::now();
            for u in &single {
                b.import(u).unwrap();
            }
            let one_by_one = ms(t0);
            assert_eq!(shown(&a), shown(&wr));
            assert_eq!(shown(&b), shown(&wr));
            println!(
                "HOSTILE-8U {w} F=E={f}: {f} undone splits imported {splits:.1} ms; the writer's {f} heads, one step each, {typed:.1} ms; their update ({} B) imported in one {in_one:.1} ms, one by one {one_by_one:.1} ms; {} paragraphs",
                whole.len(),
                texts(&a).len()
            );
        }
    }
}

/// The named test of round 5 (S.5 (c)): `F` heads made in the section `F` followers' walks start
/// at (from 4,000 to 8,000, each size measured three times, the least taken). Imported in one
/// update, at each of the three places, a doubling costs at most 2.5 times as much (the fourth
/// revision 4.4 times at the start: E x F). One update per head, the same at the start and the end;
/// in the middle every head takes the start of every follower, whose target is then the new head,
/// so each costs what it takes, `F`: E x F, at most 5 times a doubling, never worse.
#[test]
#[ignore]
fn heads_made_in_the_section_many_walks_start_at() {
    let setup = |f: usize| -> (Doc, Id) {
        let (d, x, hs, qs) = fan(f, 1);
        let snap = d.snapshot();
        let ups = moves_of(&snap, f, |i| vec![x, hs[i]], |i| Destination::Before(qs[i]));
        let mut r = Doc::from_snapshot(PeerId::new(998).unwrap(), opts(), &snap).unwrap();
        let refs: Vec<&[u8]> = ups.iter().map(|u| u.as_slice()).collect();
        r.import_batch(&refs).unwrap();
        (r, x)
    };
    let place = |r: &Doc, x: Id, w: &str, f: usize| -> (f64, f64) {
        let base = r.snapshot();
        let mut wr = copy(r, 2);
        let (_, single, whole) = type_heads(&mut wr, x, w, f);
        let mut best = (f64::MAX, f64::MAX);
        for _ in 0..3 {
            let mut a = Doc::from_snapshot(PeerId::new(996).unwrap(), opts(), &base).unwrap();
            let t0 = std::time::Instant::now();
            a.import(&whole).unwrap();
            best.0 = best.0.min(ms(t0));
            let mut b = Doc::from_snapshot(PeerId::new(995).unwrap(), opts(), &base).unwrap();
            let t0 = std::time::Instant::now();
            for u in &single {
                b.import(u).unwrap();
            }
            best.1 = best.1.min(ms(t0));
        }
        best
    };
    let (mut worst, mut worst_middle): (f64, f64) = (0.0, 0.0);
    let (r1, x1) = setup(4000);
    let (r2, x2) = setup(8000);
    for w in ["start", "end", "middle"] {
        let (a1, b1) = place(&r1, x1, w, 4000);
        let (a2, b2) = place(&r2, x2, w, 8000);
        let (ra, rb) = (a2 / a1, b2 / b1);
        worst = worst.max(ra);
        if w == "middle" {
            worst_middle = worst_middle.max(rb);
        } else {
            worst = worst.max(rb);
        }
        println!(
            "BOUND {w}: in one {a1:.1} -> {a2:.1} ms (x{ra:.2}), one by one {b1:.1} -> {b2:.1} ms (x{rb:.2})"
        );
    }
    println!(
        "BOUND worst x{worst:.2} (in one everywhere, one by one at the start and the end); one by one in the middle x{worst_middle:.2}"
    );
    if std::env::var("HOSTILE_ASSERT").is_ok() {
        assert!(worst <= 2.5, "a doubling costs x{worst:.2}");
        assert!(
            worst_middle <= 5.0,
            "one by one in the middle a doubling costs x{worst_middle:.2}"
        );
    }
}

/// A head made after a follower's text, one writer in a concurrent history: P "abc", J "def"
/// joined into P, Q "qq", R "rr". A moves P (J linked to it); B, who saw the join and not the move,
/// splits P after "a" at the same time (CONC: J's text goes with the half B cut, "bc"). A sees both,
/// and makes a paragraph right after the follower's text, at the end of "def": with "X" typed in
/// it, empty, and with "X" while B types at the end of "def" at the same time. A's step adds its
/// paragraph right after the one that shows "def" and
/// changes no other paragraph; B and a reload read what A does; the head's section follows nothing
/// (`follows` is `None` for it on a build that has it, tested in the engine's own tests).
#[test]
fn a_head_made_after_a_followers_text_comes_right_after_it() {
    let mut bad = 0;
    for variant in [
        "enter and X",
        "empty paragraph",
        "B types at the end of def meanwhile",
    ] {
        let mut d = doc(1);
        let (p, j);
        {
            let mut t = d.transact();
            p = t.insert_head(0, &[], InsertMarks::Exact(&[])).unwrap();
            t.insert(1, "abc", InsertMarks::Exact(&[])).unwrap();
            j = t.insert_head(4, &[], InsertMarks::Exact(&[])).unwrap();
            t.insert(5, "def", InsertMarks::Exact(&[])).unwrap();
            let q = t.insert_head(8, &[], InsertMarks::Exact(&[])).unwrap();
            t.insert(9, "qq", InsertMarks::Exact(&[])).unwrap();
            let r = t.insert_head(11, &[], InsertMarks::Exact(&[])).unwrap();
            t.insert(12, "rr", InsertMarks::Exact(&[])).unwrap();
            let _ = (q, r);
        }
        d.close_group();
        let at = head_pos(&d, j);
        step(&mut d, |t| t.delete(at..at + 1).unwrap());
        d.clear_undo();
        let v0 = d.version();
        let mut a = copy(&d, 2);
        let mut b = copy(&d, 3);
        step(&mut a, |t| {
            t.move_sections(&[p, j], Destination::End).unwrap()
        });
        let at = head_pos(&b, p) + 2;
        step(&mut b, |t| {
            t.insert_head(at, &[], InsertMarks::Exact(&[])).unwrap();
        });
        let vb = b.version();
        a.import(&b.export_since(&v0)).unwrap();
        let saw = texts(&a);
        let va = a.version();
        let at = char_at(&a, 'f') + 1;
        step(&mut a, |t| {
            t.insert_head(at, &[], InsertMarks::Exact(&[])).unwrap();
            if variant != "empty paragraph" {
                t.insert(at + 1, "X", InsertMarks::Exact(&[])).unwrap();
            }
        });
        let got = texts(&a);
        let mut want = saw.clone();
        let k = want.iter().position(|s| s.ends_with("def")).unwrap();
        want.insert(
            k + 1,
            if variant == "empty paragraph" {
                String::new()
            } else {
                "X".into()
            },
        );
        if variant.starts_with("B types") {
            let at = char_at(&b, 'f') + 1;
            step(&mut b, |t| {
                t.insert(at, "Y", InsertMarks::Exact(&[])).unwrap()
            });
        }
        let from_a = a.export_since(&va);
        b.import(&a.export_since(&vb)).unwrap();
        a.import(&b.export_since(&a.version())).unwrap();
        let _ = from_a;
        let back = texts(&copy(&a, 9));
        let ok = got == want && texts(&b) == texts(&a) && back == texts(&a);
        if !ok {
            bad += 1;
        }
        println!(
            "{variant}: saw {saw:?}; got {got:?}; want {want:?}; after B's {:?}; reload {back:?}{}",
            texts(&a),
            if ok { "" } else { "  <-- WRONG" }
        );
    }
    assert_eq!(bad, 0);
}
