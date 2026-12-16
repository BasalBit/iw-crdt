//! WALK (R12-C S.5 (c)): F writers each move a paragraph with one of F chained parts; its import
//! in one batch, one by one and a load, its memory (`WALK_WRITE` / `WALK_READ`, under
//! `/usr/bin/time -l`), and an enter in that paragraph. Ignored, with the long tests; without
//! their variables (`WALK_SIZES`, `WALK_WRITE`, `WALK_READ`) each says in one line that it did
//! nothing, and passes.
#![allow(
    dead_code,
    unused_assignments,
    clippy::manual_str_repeat,
    clippy::manual_repeat_n
)]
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

/// The sizes a cost probe measures, from `WALK_SIZES` (`F,...`); `None`, said in one line, when
/// it is not set or not a list of sizes: the probe then does nothing (the monthly run of the
/// ignored tests passes through it).
fn sizes(probe: &str) -> Option<Vec<usize>> {
    let Ok(v) = std::env::var("WALK_SIZES") else {
        println!("walk: {probe} did nothing: set WALK_SIZES=F,... (250,500,1000 was its run)");
        return None;
    };
    match v.split(',').map(|s| s.trim().parse()).collect() {
        Ok(sizes) => Some(sizes),
        Err(_) => {
            println!("walk: {probe} did nothing: WALK_SIZES={v} is not a list of sizes");
            None
        }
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

/// FAR: the race of the design's main case after one earlier move. "def" was made before "abc"
/// (its head is before "abc"'s in the list); M moved "def" right below "abc", everybody has that.
/// B joins "def" into "abc"; A, with the join, moves the paragraph "abcdef" to the top; at the same
/// time D, without the join, moves "abc" alone (H4) or "def" alone (the mirror) to the end. The
/// design: "the paragraph ends at one place, in every order of stamps and of delivery, while the
/// join stands". The same without M's move (NEAR, the list in the order shown) is the control.
#[test]
#[ignore]
fn cost_followers_walking_a_chain_of_cuts() {
    let Some(sizes) = sizes("cost_followers_walking_a_chain_of_cuts") else {
        return;
    };
    for f in sizes {
        let mut d = doc(1);
        let mut x = None;
        let mut hs: Vec<Id> = Vec::new();
        {
            let mut t = d.transact();
            x = Some(t.insert_head(0, &[], InsertMarks::Exact(&[])).unwrap());
            let s: String = std::iter::repeat('h').take(f + 1).collect();
            t.insert(1, &format!("x{s}"), InsertMarks::Exact(&[]))
                .unwrap();
            for i in 0..f {
                let at = 2 + 2 * i;
                hs.push(t.insert_head(at, &[], InsertMarks::Exact(&[])).unwrap());
            }
        }
        {
            let e = d.len();
            let mut t = d.transact();
            t.insert_head(e, &[], InsertMarks::Exact(&[])).unwrap();
            t.insert(e + 1, "zz", InsertMarks::Exact(&[])).unwrap();
        }
        d.close_group();
        let x = x.unwrap();
        // Joined back, one deletion each, the last first.
        for &h in hs.iter().rev() {
            let at = head_pos(&d, h);
            step(&mut d, |t| t.delete(at..at + 1).unwrap());
        }
        d.clear_undo();
        assert_eq!(texts(&d).len(), 2);
        let snap = d.snapshot();
        let v = d.version();
        let t0 = std::time::Instant::now();
        let mut ups: Vec<Vec<u8>> = Vec::new();
        for (i, &h) in hs.iter().enumerate() {
            let mut w =
                Doc::from_snapshot(PeerId::new(1000 + i as u64).unwrap(), opts(), &snap).unwrap();
            step(&mut w, |t| {
                t.move_sections(&[x, h], Destination::End).unwrap()
            });
            ups.push(w.export_since(&v));
        }
        let make = ms(t0);
        let bytes: usize = ups.iter().map(|u| u.len()).sum();
        let mut r = Doc::from_snapshot(PeerId::new(999).unwrap(), opts(), &snap).unwrap();
        let refs: Vec<&[u8]> = ups.iter().map(|u| u.as_slice()).collect();
        let t1 = std::time::Instant::now();
        r.import_batch(&refs).unwrap();
        let import = ms(t1);
        let t2 = std::time::Instant::now();
        let at = head_pos(&r, x) + 2;
        step(&mut r, |t| {
            t.insert_head(at, &[], InsertMarks::Exact(&[])).unwrap();
        });
        let enter = ms(t2);
        let t3 = std::time::Instant::now();
        step(&mut r, |t| {
            t.insert(at + 1, "e", InsertMarks::Inherit).unwrap()
        });
        let key = ms(t3);
        let t5 = std::time::Instant::now();
        step(&mut r, |t| t.delete(at..at + 1).unwrap());
        let back = ms(t5);
        // An enter in another paragraph (the last one, "zz", none of the moves named).
        let end = r.len();
        let t6 = std::time::Instant::now();
        step(&mut r, |t| {
            t.insert_head(end - 1, &[], InsertMarks::Exact(&[]))
                .unwrap();
        });
        let other = ms(t6);
        println!(
            "WALK F={f}: a backspace joining the enter back {back:.2} ms; an enter in another paragraph {other:.2} ms"
        );
        let s2 = r.snapshot();
        let t4 = std::time::Instant::now();
        let r2 = Doc::from_snapshot(PeerId::new(998).unwrap(), opts(), &s2).unwrap();
        let load = ms(t4);
        println!(
            "WALK F={f}: {} paragraphs shown; the {f} moves made in {make:.0} ms, {bytes} B; imported in one batch {import:.1} ms; an enter in the paragraph {enter:.2} ms; a key {key:.3} ms; snapshot {} B, load {load:.1} ms",
            texts(&r2).len(),
            s2.len()
        );
    }
}

/// WALK, honest: one writer, the same chain (F enters, F backspaces, the last first), then one move
/// of the paragraph as the editor makes it (`walk`: its first section and every hidden part).
/// Measured: the move, the move imported by another replica, an enter in the paragraph there,
/// a second enter, and a load. `WALK_SIZES=F,...`.
#[test]
#[ignore]
fn cost_one_move_of_a_paragraph_with_a_chain_of_joined_cuts() {
    let Some(sizes) = sizes("cost_one_move_of_a_paragraph_with_a_chain_of_joined_cuts") else {
        return;
    };
    for f in sizes {
        let mut d = doc(1);
        let mut hs: Vec<Id> = Vec::new();
        let x;
        {
            let mut t = d.transact();
            x = t.insert_head(0, &[], InsertMarks::Exact(&[])).unwrap();
            let s: String = std::iter::repeat('h').take(f + 1).collect();
            t.insert(1, &format!("x{s}"), InsertMarks::Exact(&[]))
                .unwrap();
            for i in 0..f {
                hs.push(
                    t.insert_head(2 + 2 * i, &[], InsertMarks::Exact(&[]))
                        .unwrap(),
                );
            }
        }
        {
            let e = d.len();
            let mut t = d.transact();
            t.insert_head(e, &[], InsertMarks::Exact(&[])).unwrap();
            t.insert(e + 1, "zz", InsertMarks::Exact(&[])).unwrap();
        }
        d.close_group();
        for &h in hs.iter().rev() {
            let at = head_pos(&d, h);
            step(&mut d, |t| t.delete(at..at + 1).unwrap());
        }
        let mut r = copy(&d, 2);
        let v = r.version();
        let t0 = std::time::Instant::now();
        let named = mv_walk(&mut d, x, Destination::End);
        let mv = ms(t0);
        let u = d.export_since(&v);
        let t1 = std::time::Instant::now();
        r.import(&u).unwrap();
        let import = ms(t1);
        let at = head_pos(&r, x) + 2;
        let t2 = std::time::Instant::now();
        step(&mut r, |t| {
            t.insert_head(at, &[], InsertMarks::Exact(&[])).unwrap();
        });
        let enter = ms(t2);
        let t3 = std::time::Instant::now();
        step(&mut r, |t| {
            t.insert_head(at + 2, &[], InsertMarks::Exact(&[])).unwrap();
        });
        let enter2 = ms(t3);
        let s2 = r.snapshot();
        let t4 = std::time::Instant::now();
        let r2 = Doc::from_snapshot(PeerId::new(998).unwrap(), opts(), &s2).unwrap();
        let load = ms(t4);
        println!(
            "WALK-HONEST F={f}: the move names {} heads, made in {mv:.1} ms, {} B; imported {import:.1} ms; an enter in the paragraph {enter:.2} ms, a second {enter2:.2} ms; load {load:.1} ms ({} paragraphs)",
            named.len(),
            u.len(),
            texts(&r2).len()
        );
    }
}

/// WALK's memory: `WALK_WRITE=<dir>` makes the F moves of `cost_followers_walking_a_chain_of_cuts`
/// (F from `WALK_SIZES`, the first) and writes the base snapshot and the updates; `WALK_READ=<dir>`
/// loads the base and imports the updates in one batch (run under `/usr/bin/time -l` for the peak),
/// then (`WALK_LOAD=1`) drops it and loads its snapshot instead.
#[test]
#[ignore]
fn memory_followers_walking_a_chain_of_cuts() {
    if std::env::var_os("WALK_WRITE").is_none() && std::env::var_os("WALK_READ").is_none() {
        println!(
            "walk: memory_followers_walking_a_chain_of_cuts did nothing: set WALK_WRITE=<dir> to \
             write the updates, then WALK_READ=<dir> (with WALK_SIZES=F, else 1000)"
        );
        return;
    }
    let f: usize = match std::env::var("WALK_SIZES") {
        Ok(v) => match v.split(',').next().map(|x| x.trim().parse()) {
            Some(Ok(f)) => f,
            _ => {
                println!(
                    "walk: memory_followers_walking_a_chain_of_cuts did nothing: WALK_SIZES={v} is no size"
                );
                return;
            }
        },
        Err(_) => 1000,
    };
    if let Ok(dir) = std::env::var("WALK_WRITE") {
        std::fs::create_dir_all(&dir).unwrap();
        let mut d = doc(1);
        let mut hs: Vec<Id> = Vec::new();
        let x;
        {
            let mut t = d.transact();
            x = t.insert_head(0, &[], InsertMarks::Exact(&[])).unwrap();
            let s: String = std::iter::repeat('h').take(f + 1).collect();
            t.insert(1, &format!("x{s}"), InsertMarks::Exact(&[]))
                .unwrap();
            for i in 0..f {
                hs.push(
                    t.insert_head(2 + 2 * i, &[], InsertMarks::Exact(&[]))
                        .unwrap(),
                );
            }
        }
        d.close_group();
        for &h in hs.iter().rev() {
            let at = head_pos(&d, h);
            step(&mut d, |t| t.delete(at..at + 1).unwrap());
        }
        d.clear_undo();
        let snap = d.snapshot();
        let v = d.version();
        std::fs::write(format!("{dir}/base.snap"), &snap).unwrap();
        let mut total = 0;
        for (i, &h) in hs.iter().enumerate() {
            let mut w =
                Doc::from_snapshot(PeerId::new(1000 + i as u64).unwrap(), opts(), &snap).unwrap();
            step(&mut w, |t| {
                t.move_sections(&[x, h], Destination::End).unwrap()
            });
            let u = w.export_since(&v);
            total += u.len();
            std::fs::write(format!("{dir}/u{i}"), &u).unwrap();
        }
        let mut r = Doc::from_snapshot(PeerId::new(999).unwrap(), opts(), &snap).unwrap();
        let ups: Vec<Vec<u8>> = (0..f)
            .map(|i| std::fs::read(format!("{dir}/u{i}")).unwrap())
            .collect();
        let refs: Vec<&[u8]> = ups.iter().map(|u| u.as_slice()).collect();
        r.import_batch(&refs).unwrap();
        std::fs::write(format!("{dir}/all.snap"), r.snapshot()).unwrap();
        println!(
            "WALK-MEM wrote F={f}: base {} B, updates {total} B",
            snap.len()
        );
        return;
    }
    let Ok(dir) = std::env::var("WALK_READ") else {
        println!(
            "walk: memory_followers_walking_a_chain_of_cuts did nothing: WALK_WRITE or WALK_READ is no text"
        );
        return;
    };
    if std::env::var_os("WALK_LOAD").is_some() {
        let s = std::fs::read(format!("{dir}/all.snap")).unwrap();
        let t0 = std::time::Instant::now();
        let r = Doc::from_snapshot(PeerId::new(997).unwrap(), opts(), &s).unwrap();
        println!(
            "WALK-MEM load F={f}: snapshot {} B, {:.1} ms, {} paragraphs",
            s.len(),
            ms(t0),
            texts(&r).len()
        );
        return;
    }
    let base = std::fs::read(format!("{dir}/base.snap")).unwrap();
    let mut ups = Vec::new();
    let mut i = 0;
    while let Ok(u) = std::fs::read(format!("{dir}/u{i}")) {
        ups.push(u);
        i += 1;
    }
    let total: usize = ups.iter().map(|u| u.len()).sum();
    let mut r = Doc::from_snapshot(PeerId::new(999).unwrap(), opts(), &base).unwrap();
    if std::env::var_os("WALK_ONEBYONE").is_some() {
        // Each update imported by itself, as a sync that brings them one at a time.
        let t0 = std::time::Instant::now();
        let mut last = 0.0;
        for u in &ups {
            let t = std::time::Instant::now();
            r.import(u).unwrap();
            last = ms(t);
        }
        println!(
            "WALK-MEM one by one F={f}: {} updates, {total} B, {:.1} ms in all, the last {last:.2} ms, {} paragraphs",
            ups.len(),
            ms(t0),
            texts(&r).len()
        );
        return;
    }
    let refs: Vec<&[u8]> = ups.iter().map(|u| u.as_slice()).collect();
    let t0 = std::time::Instant::now();
    r.import_batch(&refs).unwrap();
    println!(
        "WALK-MEM import F={f}: {} updates, {total} B, {:.1} ms, {} paragraphs",
        ups.len(),
        ms(t0),
        texts(&r).len()
    );
}
