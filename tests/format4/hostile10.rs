//! Review r12rev8 of design C's fifth revision: the walk forest's index by left, attacked.
//! Public API only, so it builds on today (v0.1.0) too.
//!
//! - HOSTILE-10: F followers whose walks start at one section X, each from another element of X
//!   (F groups, where the review's HOSTILE-8 had one), then E heads made one after another right
//!   before the first of those elements (each takes all of them), in one update and one by one.
//! - A random probe of heads made, undone, redone and taken back (a transaction aborted) in a
//!   section many followers start at from distinct elements, with three writers, partial syncs and
//!   reloads (with `R12REV_SELFCHECK=1` on the prototype, every settle is held against the rule).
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
fn load(p: u64, s: &[u8]) -> Doc {
    Doc::from_snapshot(PeerId::new(p).unwrap(), opts(), s).unwrap()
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

/// `f` paragraphs "q", then X: "x" and `f` a's, each typed by T (peer 1) as a step of its own. Part
/// `i` is a head made at the end by W_i (peer 1000 + i), who had seen the a's up to the `i`-th only:
/// its origins are T's next "a"'s, and T's id is the smaller, so every part's head stands after all
/// the a's (FugueMax). So part `i`'s `left` is the `i`-th "a", in X: `f` distinct elements of one
/// section. Every part is then joined (its head deleted, a step each).
fn distinct(f: usize) -> (Doc, Id, Vec<Id>, Vec<Id>) {
    let mut t = doc(1);
    let mut qs = Vec::new();
    let x;
    {
        let mut tx = t.transact();
        for _ in 0..f {
            let e = tx.doc().len();
            qs.push(tx.insert_head(e, &[], InsertMarks::Exact(&[])).unwrap());
            tx.insert(e + 1, "q", InsertMarks::Exact(&[])).unwrap();
        }
        let e = tx.doc().len();
        x = tx.insert_head(e, &[], InsertMarks::Exact(&[])).unwrap();
        tx.insert(e + 1, "x", InsertMarks::Exact(&[])).unwrap();
    }
    t.close_group();
    t.clear_undo();
    let base = t.snapshot();
    let v0 = t.version();
    let mut cums: Vec<Vec<u8>> = Vec::with_capacity(f);
    for _ in 0..f {
        let e = t.len();
        step(&mut t, |tx| {
            tx.insert(e, "a", InsertMarks::Exact(&[])).unwrap()
        });
        cums.push(t.export_since(&v0));
    }
    let all = t.export_since(&v0);
    let parts: Vec<(Vec<u8>, Id)> = par_map(f, |i| {
        let mut w = load(1000 + i as u64, &base);
        w.import(&cums[i]).unwrap();
        let v = w.version();
        let e = w.len();
        let mut h = None;
        step(&mut w, |tx| {
            h = Some(tx.insert_head(e, &[], InsertMarks::Exact(&[])).unwrap());
        });
        (w.export_since(&v), h.unwrap())
    });
    drop(cums);
    let mut r = load(2, &base);
    r.import(&all).unwrap();
    let refs: Vec<&[u8]> = parts.iter().map(|p| p.0.as_slice()).collect();
    r.import_batch(&refs).unwrap();
    let hs: Vec<Id> = parts.iter().map(|p| p.1).collect();
    let tx = texts(&r);
    let want_x = format!("x{}", "a".repeat(f));
    assert_eq!(tx[f], want_x, "X holds every a");
    assert!(
        tx[f + 1..].iter().all(|s| s.is_empty()) && tx.len() == 2 * f + 1,
        "every part after the a's"
    );
    for &h in &hs {
        let at = head_pos(&r, h);
        step(&mut r, |t| t.delete(at..at + 1).unwrap());
    }
    r.clear_undo();
    (r, x, hs, qs)
}

fn moves_of(
    snap: &[u8],
    n: usize,
    heads: impl Fn(usize) -> Vec<Id> + Sync,
    to: impl Fn(usize) -> Destination + Sync,
) -> Vec<Vec<u8>> {
    let base = load(999, snap);
    let v = base.version();
    par_map(n, |i| {
        let mut w = load(3000 + i as u64, snap);
        let hs = heads(i);
        step(&mut w, |t| t.move_sections(&hs, to(i)).unwrap());
        w.export_since(&v)
    })
}

/// The followers set up: `f` writers each move X with part `i` (linked on a build with links).
fn setup(f: usize) -> (Doc, Id, Vec<Id>, Vec<Id>, f64) {
    let t0 = std::time::Instant::now();
    let (d, x, hs, qs) = distinct(f);
    let snap = d.snapshot();
    let ups = moves_of(&snap, f, |i| vec![x, hs[i]], |i| Destination::Before(qs[i]));
    let mut r = load(998, &snap);
    let refs: Vec<&[u8]> = ups.iter().map(|u| u.as_slice()).collect();
    r.import_batch(&refs).unwrap();
    (r, x, hs, qs, ms(t0))
}

/// The writer's `e` heads made right before the first "a" (each takes every a, and with it every
/// follower's start), one step each.
fn type_heads(wr: &mut Doc, e: usize) -> (f64, Vec<Vec<u8>>, Vec<u8>) {
    let v = wr.version();
    let mut single = Vec::new();
    let mut typed = 0.0;
    for _ in 0..e {
        let at = char_at(wr, 'a');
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

/// HOSTILE-10.
#[test]
#[ignore]
fn cost_hostile_heads_made_before_many_distinct_starts() {
    for f in sizes("500,1000,2000,4000") {
        let (r, x, hs, _qs, set) = setup(f);
        // How many of the parts follow X, on a build that has links: their text is empty, so
        // the doc reads them as empty paragraphs wherever they are.
        let base = r.snapshot();
        let e: usize = std::env::var("HOSTILE_E")
            .ok()
            .and_then(|s| s.parse().ok())
            .unwrap_or(f);
        let mut wr = load(2, &base);
        let (typed, single, whole) = type_heads(&mut wr, e);
        let mut a = load(996, &base);
        let t0 = std::time::Instant::now();
        a.import(&whole).unwrap();
        let in_one = ms(t0);
        let one_by_one = if std::env::var("HOSTILE_SKIP_ONE").is_ok() {
            -1.0
        } else {
            let mut b = load(995, &base);
            let t0 = std::time::Instant::now();
            for u in &single {
                b.import(u).unwrap();
            }
            let o = ms(t0);
            assert_eq!(shown(&b), shown(&wr));
            o
        };
        assert_eq!(shown(&a), shown(&wr));
        let s = a.snapshot();
        let t0 = std::time::Instant::now();
        let l = load(994, &s);
        let ld = ms(t0);
        assert_eq!(shown(&l), shown(&wr));
        let xs = texts(&a)
            .iter()
            .filter(|t| t.starts_with('a') || t.as_str() == "x")
            .count();
        let _ = (x, hs);
        println!(
            "HOSTILE-10 F={f} E={e}: setup {set:.0} ms; the writer's heads, one step each, {typed:.1} ms; their update ({} B) imported in one {in_one:.1} ms, one by one {one_by_one:.1} ms; snapshot {} B, load {ld:.1} ms; {xs} paragraphs of X",
            whole.len(),
            s.len()
        );
    }
}

/// The same with E apart from F (the cost E x F, or E + F).
#[test]
#[ignore]
fn cost_hostile_heads_made_before_many_distinct_starts_split() {
    for f in sizes("1000,2000,4000") {
        let (r, _x, _hs, _qs, _) = setup(f);
        let base = r.snapshot();
        for e in [250usize, 500, 1000, 2000] {
            let mut wr = load(2, &base);
            let (_, _, whole) = type_heads(&mut wr, e);
            let mut best = f64::MAX;
            for _ in 0..3 {
                let mut a = load(996, &base);
                let t0 = std::time::Instant::now();
                a.import(&whole).unwrap();
                best = best.min(ms(t0));
            }
            println!("HOSTILE-10 split F={f} E={e}: imported in one {best:.1} ms");
        }
    }
}

/// The bound S.5 (c) states for `heads_made_in_the_section_many_walks_start_at`, here for
/// HOSTILE-10: imported in one update, x2.5 or less a doubling of F = E.
#[test]
#[ignore]
fn heads_made_before_many_distinct_starts_in_one_update_bound() {
    let mut prev: Option<f64> = None;
    for f in sizes("2000,4000") {
        let (r, ..) = setup(f);
        let base = r.snapshot();
        let mut wr = load(2, &base);
        let (_, _, whole) = type_heads(&mut wr, f);
        let mut best = f64::MAX;
        for _ in 0..3 {
            let mut a = load(996, &base);
            let t0 = std::time::Instant::now();
            a.import(&whole).unwrap();
            best = best.min(ms(t0));
        }
        match prev {
            None => println!("BOUND10 F=E={f}: in one {best:.1} ms"),
            Some(p) => println!(
                "BOUND10 F=E={f}: in one {best:.1} ms (x{:.2} a doubling)",
                best / p
            ),
        }
        prev = Some(best);
    }
}

// ----- a random probe ------------------------------------------------------------------------

struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
    fn below(&mut self, n: usize) -> usize {
        (self.next() % n.max(1) as u64) as usize
    }
}

/// The positions of the shown text that lie in X's text or in a paragraph cut from it (every
/// paragraph that holds an "a" or the "x"), and the first and last of them.
fn x_region(d: &Doc) -> Vec<usize> {
    let mut out = Vec::new();
    let mut pos = 0;
    for ch in d.chunks() {
        match ch {
            iw_crdt::Chunk::Text { text, .. } => {
                for c in text.chars() {
                    if c == 'a' || c == 'x' || c == 'n' {
                        out.push(pos);
                    }
                    pos += 1;
                }
            }
            iw_crdt::Chunk::Embed { .. } => pos += 1,
        }
    }
    out
}

/// Three writers over a small `distinct` document whose parts follow X from distinct elements:
/// heads made in X's text (one, or three in one step), typing, a backspace (at the start of a
/// paragraph cut from X it joins it back), undo and redo (each writer's own), a step that makes
/// heads and is aborted, a move of X's paragraph (alone or with the next), partial syncs and
/// reloads. At the end every writer has everything (one in a batch, the others one by one): the
/// same document, a reload of it the same, the invariants held.
#[test]
#[ignore]
fn random_heads_in_a_section_many_distinct_walks_start_at() {
    let from: u64 = std::env::var("PROBE_FROM")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(1);
    let n: u64 = std::env::var("PROBE_N")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(2000);
    let steps: usize = std::env::var("PROBE_STEPS")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(30);
    let mut failed = 0;
    let mut bases: Vec<(Vec<u8>, Id, Vec<Id>)> = Vec::new();
    for f in [2usize, 3, 5] {
        let (r, x, hs, qs, _) = setup(f);
        let _ = hs;
        bases.push((r.snapshot(), x, qs));
    }
    for seed in from..from + n {
        let mut g = Rng(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1);
        let (snap, x, qs) = &bases[g.below(bases.len())];
        let mut ws: Vec<Doc> = (0..3).map(|i| load(10 + i as u64, snap)).collect();
        let mut log: Vec<String> = Vec::new();
        let res = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            for s in 0..steps {
                let w = g.below(3);
                let k = g.below(100);
                let d = &mut ws[w];
                if k < 25 {
                    let reg = x_region(d);
                    if reg.is_empty() {
                        continue;
                    }
                    let at = reg[g.below(reg.len())] + g.below(2);
                    let many = g.below(3) == 0;
                    log.push(format!(
                        "{s}: w{w} head at {at}{}",
                        if many { " x3" } else { "" }
                    ));
                    step(d, |t| {
                        t.insert_head(at, &[], InsertMarks::Exact(&[])).unwrap();
                        if many {
                            t.insert_head(at, &[], InsertMarks::Exact(&[])).unwrap();
                            t.insert_head(at + 1, &[], InsertMarks::Exact(&[])).unwrap();
                        }
                    });
                } else if k < 32 {
                    let reg = x_region(d);
                    if reg.is_empty() {
                        continue;
                    }
                    let at = reg[g.below(reg.len())];
                    log.push(format!("{s}: w{w} aborted heads at {at}"));
                    let mut t = d.transact();
                    t.insert_head(at, &[], InsertMarks::Exact(&[])).unwrap();
                    t.insert_head(at, &[], InsertMarks::Exact(&[])).unwrap();
                    t.insert(at + 1, "n", InsertMarks::Exact(&[])).unwrap();
                    t.abort();
                } else if k < 42 {
                    let reg = x_region(d);
                    if reg.is_empty() {
                        continue;
                    }
                    let at = reg[g.below(reg.len())] + g.below(2);
                    log.push(format!("{s}: w{w} type n at {at}"));
                    step(d, |t| t.insert(at, "n", InsertMarks::Exact(&[])).unwrap());
                } else if k < 50 {
                    let reg = x_region(d);
                    let len = d.len();
                    if reg.is_empty() || len == 0 {
                        continue;
                    }
                    // A backspace at the start of a paragraph cut from X joins it back.
                    let at = reg[g.below(reg.len())];
                    if at == 0 {
                        continue;
                    }
                    log.push(format!("{s}: w{w} backspace at {at}"));
                    step(d, |t| {
                        let _ = t.delete(at - 1..at);
                    });
                } else if k < 60 {
                    log.push(format!("{s}: w{w} undo"));
                    let _ = d.undo();
                } else if k < 66 {
                    log.push(format!("{s}: w{w} redo"));
                    let _ = d.redo();
                } else if k < 72 {
                    // A move of X's paragraph (whatever head shows the "x"), alone or with the
                    // paragraph after it.
                    let to = Destination::Before(qs[g.below(qs.len())]);
                    let heads: Vec<Id> = {
                        let sh = shown(d);
                        let i = sh.iter().position(|p| p.1.contains('x'));
                        match i {
                            Some(i) => {
                                let mut v: Vec<Id> = sh[i].0.into_iter().collect();
                                if g.below(2) == 0
                                    && let Some(n) = sh.get(i + 1).and_then(|p| p.0)
                                {
                                    v.push(n);
                                }
                                v
                            }
                            None => vec![*x],
                        }
                    };
                    log.push(format!("{s}: w{w} move {heads:?}"));
                    step(d, |t| {
                        let _ = t.move_sections(&heads, to);
                    });
                } else if k < 92 {
                    let o = (w + 1 + g.below(2)) % 3;
                    log.push(format!("{s}: w{o} imports w{w}"));
                    let v = ws[o].version();
                    let u = ws[w].export_since(&v);
                    ws[o].import(&u).unwrap();
                } else {
                    log.push(format!("{s}: w{w} reloads"));
                    let sn = ws[w].snapshot();
                    let p = ws[w].peer().get();
                    let d2 = load(p, &sn);
                    ws[w] = d2;
                }
            }
            // Everything to everyone, in a batch for one and one by one for the others.
            let ups: Vec<Vec<u8>> = (0..3)
                .map(|i| ws[i].export_since(&iw_crdt::VersionVector::default()))
                .collect();
            for i in 0..3 {
                let refs: Vec<&[u8]> = (0..3)
                    .filter(|&j| j != i)
                    .map(|j| ups[j].as_slice())
                    .collect();
                if i == 0 {
                    ws[i].import_batch(&refs).unwrap();
                } else {
                    for r in refs {
                        ws[i].import(r).unwrap();
                    }
                }
            }
            let t0 = shown(&ws[0]);
            for i in 1..3 {
                assert_eq!(shown(&ws[i]), t0, "writer {i} differs");
            }
            let back = load(77, &ws[0].snapshot());
            assert_eq!(shown(&back), t0, "a reload differs");
            ws[0].check_invariants().unwrap();
        }));
        if let Err(e) = res {
            failed += 1;
            let msg = e
                .downcast_ref::<String>()
                .cloned()
                .or_else(|| e.downcast_ref::<&str>().map(|s| s.to_string()))
                .unwrap_or_default();
            if failed <= 5 {
                println!("FAIL seed {seed}: {msg}\n  {}", log.join("\n  "));
            }
        }
    }
    println!(
        "random heads with distinct starts: failed {failed} of {n} (from {from}, {steps} steps)"
    );
    assert_eq!(failed, 0);
}

/// HOSTILE-10 as one step of the writer's: `e` paragraphs pasted right before the first "a" (each
/// head made after the "p" before it takes every a, and with it every follower's start), and the
/// step's update imported.
#[test]
#[ignore]
fn cost_hostile_one_step_of_many_heads_before_many_distinct_starts() {
    for f in sizes("1000,2000,4000") {
        let (r, ..) = setup(f);
        let base = r.snapshot();
        let mut wr = load(2, &base);
        let v = wr.version();
        let at = char_at(&wr, 'a');
        let t0 = std::time::Instant::now();
        step(&mut wr, |t| {
            for k in 0..f {
                t.insert(at + 2 * k, "p", InsertMarks::Exact(&[])).unwrap();
                t.insert_head(at + 2 * k + 1, &[], InsertMarks::Exact(&[]))
                    .unwrap();
            }
        });
        let typed = ms(t0);
        let up = wr.export_since(&v);
        let mut best = f64::MAX;
        for _ in 0..3 {
            let mut a = load(996, &base);
            let t0 = std::time::Instant::now();
            a.import(&up).unwrap();
            best = best.min(ms(t0));
            assert_eq!(shown(&a), shown(&wr));
        }
        println!(
            "HOSTILE-10P F=E={f}: the writer's one step of {f} paragraphs {typed:.1} ms; its update ({} B) imported {best:.1} ms",
            up.len()
        );
    }
}

/// HOSTILE-10S: the same followers, then the writer splits X's a's one by one from the left (an
/// enter right before the second a of the last paragraph, `e` times): head `k` takes every a from
/// the `k`-th on, with their followers' starts, so `F - k` groups (in all about F x E - E^2 / 2).
#[test]
#[ignore]
fn cost_hostile_heads_made_from_the_left_through_many_distinct_starts() {
    for f in sizes("1000,2000,4000") {
        let (r, ..) = setup(f);
        let base = r.snapshot();
        let e: usize = std::env::var("HOSTILE_E")
            .ok()
            .and_then(|s| s.parse().ok())
            .unwrap_or(f - 1);
        let mut wr = load(2, &base);
        let v = wr.version();
        let mut single = Vec::new();
        let mut typed = 0.0;
        // The first split right before the first a, then right after the first a of the last
        // paragraph made each time.
        let mut at = char_at(&wr, 'a');
        for _ in 0..e {
            let since = wr.version();
            let t0 = std::time::Instant::now();
            step(&mut wr, |t| {
                t.insert_head(at, &[], InsertMarks::Exact(&[])).unwrap();
            });
            typed += ms(t0);
            single.push(wr.export_since(&since));
            at += 2;
        }
        let whole = wr.export_since(&v);
        let mut best = f64::MAX;
        for _ in 0..2 {
            let mut a = load(996, &base);
            let t0 = std::time::Instant::now();
            a.import(&whole).unwrap();
            best = best.min(ms(t0));
            assert_eq!(shown(&a), shown(&wr));
        }
        let one = if std::env::var("HOSTILE_SKIP_ONE").is_ok() {
            -1.0
        } else {
            let mut b = load(995, &base);
            let t0 = std::time::Instant::now();
            for u in &single {
                b.import(u).unwrap();
            }
            ms(t0)
        };
        let n = texts(&wr).iter().filter(|t| t.as_str() == "a").count();
        println!(
            "HOSTILE-10S F={f} E={e}: the writer's steps {typed:.1} ms; their update ({} B) imported in one {best:.1} ms, one by one {one:.1} ms; {n} paragraphs \"a\"",
            whole.len()
        );
    }
}

/// HOSTILE-10R: the same followers, then the writer splits X's a's one by one from the right (an enter
/// right before the last a still in X, `e` times): each head takes one a and one follower's start, so
/// a fix that reads the side before the head must not pay for X's text each time.
#[test]
#[ignore]
fn cost_hostile_heads_made_from_the_right_through_many_distinct_starts() {
    for f in sizes("1000,2000,4000") {
        let (r, ..) = setup(f);
        let base = r.snapshot();
        let e: usize = std::env::var("HOSTILE_E")
            .ok()
            .and_then(|s| s.parse().ok())
            .unwrap_or(f - 1);
        let mut wr = load(2, &base);
        let v = wr.version();
        let start = char_at(&wr, 'a');
        let mut typed = 0.0;
        for k in (f - e..f).rev() {
            let t0 = std::time::Instant::now();
            step(&mut wr, |t| {
                t.insert_head(start + k, &[], InsertMarks::Exact(&[]))
                    .unwrap();
            });
            typed += ms(t0);
        }
        let whole = wr.export_since(&v);
        let mut best = f64::MAX;
        for _ in 0..2 {
            let mut a = load(996, &base);
            let t0 = std::time::Instant::now();
            a.import(&whole).unwrap();
            best = best.min(ms(t0));
            assert_eq!(shown(&a), shown(&wr));
        }
        let n = texts(&wr).iter().filter(|t| t.as_str() == "a").count();
        println!(
            "HOSTILE-10R F={f} E={e}: the writer's steps {typed:.1} ms; their update ({} B) imported in one {best:.1} ms; {n} paragraphs \"a\"",
            whole.len()
        );
    }
}

/// HOSTILE-10U: the writer's E heads of HOSTILE-10 (each before the first a), then all of them undone,
/// then all redone, one step each; each phase's update imported in one, the time to undo and redo.
#[test]
#[ignore]
fn cost_hostile_heads_made_undone_and_redone_before_many_distinct_starts() {
    for f in sizes("100,200,400") {
        let e: usize = std::env::var("HOSTILE_E")
            .ok()
            .and_then(|s| s.parse().ok())
            .unwrap_or(f)
            // The undo history keeps 1,000 steps by default (`DocOptions::undo`): no more can be undone.
            .min(1000);
        let (r, ..) = setup(f);
        let base = r.snapshot();
        let mut wr = load(2, &base);
        wr.clear_undo();
        let v0 = wr.version();
        for _ in 0..e {
            let at = char_at(&wr, 'a');
            step(&mut wr, |t| {
                t.insert_head(at, &[], InsertMarks::Exact(&[])).unwrap();
            });
        }
        let made = wr.export_since(&v0);
        let after_made = wr.snapshot();
        let v1 = wr.version();
        let t0 = std::time::Instant::now();
        for _ in 0..e {
            assert!(wr.undo().unwrap());
        }
        let undo_ms = ms(t0);
        println!("HOSTILE-10U F={f} E={e}: the writer's {e} undos {undo_ms:.1} ms");
        let undone = wr.export_since(&v1);
        let v2 = wr.version();
        let t0 = std::time::Instant::now();
        for _ in 0..e {
            assert!(wr.redo().unwrap());
        }
        let redo_ms = ms(t0);
        let redone = wr.export_since(&v2);
        // Each phase imported in one by a replica that has the one before.
        let mut a = load(996, &after_made);
        let t0 = std::time::Instant::now();
        a.import(&undone).unwrap();
        let iu = ms(t0);
        let t0 = std::time::Instant::now();
        a.import(&redone).unwrap();
        let ir = ms(t0);
        assert_eq!(shown(&a), shown(&wr));
        // All three in one, from the base.
        let mut b = load(995, &base);
        let t0 = std::time::Instant::now();
        b.import_batch(&[made.as_slice(), undone.as_slice(), redone.as_slice()])
            .unwrap();
        let ib = ms(t0);
        assert_eq!(shown(&b), shown(&wr));
        println!(
            "HOSTILE-10U F={f} E={e}: the writer's {e} undos {undo_ms:.1} ms, redos {redo_ms:.1} ms; the undos ({} B) imported in one {iu:.1} ms, the redos ({} B) {ir:.1} ms; made, undone and redone in one batch {ib:.1} ms",
            undone.len(),
            redone.len()
        );
    }
}

// ----- growth held by the work counter (decisions 1 and 2 of 2026-12-12) -----------------------

/// The work `Stats::section_work` counts for importing `ups` into a replica loaded from `base`:
/// in one update (`whole`), and one update at a time (each import's own, in order).
fn work_of_imports(base: &[u8], whole: &[u8], single: &[Vec<u8>]) -> (u64, Vec<u64>) {
    let mut a = load(996, base);
    let w0 = a.stats().section_work;
    a.import(whole).unwrap();
    let in_one = a.stats().section_work - w0;
    let mut b = load(995, base);
    let mut each = Vec::with_capacity(single.len());
    for u in single {
        let w = b.stats().section_work;
        b.import(u).unwrap();
        each.push(b.stats().section_work - w);
    }
    assert_eq!(shown(&a), shown(&b));
    (in_one, each)
}

/// HOSTILE-10 (the review r12rev8's shape): `f` followers whose walks start at one section from
/// `f` distinct elements, then `f` heads made right before the first of them, each taking all `f`
/// groups. Imported in one update, its work is linear in `f` (before the review's fix, E x F); the
/// same heads imported one update a head cost `f` each (each changes every follower's target: the
/// accepted one-at-a-time class, R12-C S.8 item 9), so their total is quadratic and no worse.
/// The writer's own heads, one step each or as one paste (9 s at 2,000 in release), are of the same
/// accepted class. Held by a count of the work, not a time, so the bound is the same on every
/// machine: the growth a doubling, and at the largest size the work measured when 0.2.0 was built
/// with a margin of a quarter (so a change that makes it worse by a constant is seen too).
#[test]
fn heads_made_before_many_distinct_starts_work_linear_in_one_update_quadratic_one_at_a_time() {
    let mut prev: Option<[u64; 5]> = None;
    for f in [100usize, 200, 400] {
        let (r, ..) = setup(f);
        let base = r.snapshot();
        let mut wr = load(2, &base);
        let w0 = wr.stats().section_work;
        let (_, single, whole) = type_heads(&mut wr, f);
        let steps = wr.stats().section_work - w0;
        // The same heads as one paste (one step; a transaction settles after each operation).
        let mut pw = load(3, &base);
        let at = char_at(&pw, 'a');
        let w0 = pw.stats().section_work;
        step(&mut pw, |t| {
            for k in 0..f {
                t.insert(at + 2 * k, "p", InsertMarks::Exact(&[])).unwrap();
                t.insert_head(at + 2 * k + 1, &[], InsertMarks::Exact(&[]))
                    .unwrap();
            }
        });
        let paste = pw.stats().section_work - w0;
        let (in_one, each) = work_of_imports(&base, &whole, &single);
        let total: u64 = each.iter().sum();
        let last = *each.last().unwrap();
        println!(
            "HOSTILE-10 work F=E={f}: in one {in_one}, one by one {total} (the last {last}); the writer's steps {steps}, a paste {paste}"
        );
        let now = [in_one, total, last, steps, paste];
        if let Some(p) = prev {
            let g = |i: usize| now[i] as f64 / p[i].max(1) as f64;
            assert!(
                g(0) <= 2.5,
                "in one update x{:.2} a doubling (linear: about 2)",
                g(0)
            );
            assert!(
                g(2) <= 2.5,
                "the last import alone x{:.2} a doubling (linear)",
                g(2)
            );
            for (i, what) in [
                (1, "one by one in all"),
                (3, "the writer's steps"),
                (4, "a paste"),
            ] {
                assert!(
                    g(i) <= 4.6,
                    "{what} x{:.2} a doubling (quadratic: about 4)",
                    g(i)
                );
            }
        }
        if f == 400 {
            // Measured for 0.2.0: 2,805, 881,004, 2,402, 881,004 and 882,604.
            for (i, m) in [2_805u64, 881_004, 2_402, 881_004, 882_604]
                .into_iter()
                .enumerate()
            {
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
