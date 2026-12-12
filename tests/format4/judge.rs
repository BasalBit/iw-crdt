//! The judge's probe of R12's three format-4 designs (not part of the crate). Runs unchanged on
//! today's engine and on every design's prototype (public API only).
//!
//! - `race`: one writer W makes a random history; movers A, D (and E) each take a copy of W at a
//!   random point of it and move a paragraph as they see it (the bridge's walk), concurrently, with
//!   random clock pushes; then everything is delivered in a random order (reloads, batches). Checks:
//!   convergence, invariants, a reload; and counts **cut paragraphs**: a paragraph of W's last
//!   state (a visible head and the hidden sections shown after it that show something) whose
//!   sections end in two paragraphs. With `RJ_AFTER=1` the writers then undo and redo at random
//!   (crossing), each taken back at once half of the time, which must restore.
//! - `mutate`: updates of such sessions with random bytes changed, imported by two replicas in
//!   opposite orders: no panic, invariants, the same document, a reload the same.
//! - named cases: three movers, nested joins, a join and a move in one step, ties.
use iw_crdt::{Destination, Doc, DocId, DocOptions, Id, InsertMarks, PeerId, Unit};
use std::collections::HashMap;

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
fn take(b: &mut Doc, a: &Doc) {
    let u = a.export_since(&b.version());
    b.import(&u).unwrap();
    b.check_invariants().unwrap();
}
fn sync_all(rs: &mut [Doc]) {
    for _ in 0..2 {
        for i in 0..rs.len() {
            for j in 0..rs.len() {
                if i != j {
                    let u = rs[j].export_since(&rs[i].version());
                    rs[i].import(&u).unwrap();
                }
            }
        }
    }
}
fn push_clock(d: &mut Doc, n: usize) {
    step(d, |t| {
        t.insert(t.doc().len(), &"z".repeat(n), InsertMarks::Inherit)
            .unwrap()
    });
}
fn reload(d: &Doc) -> Doc {
    copy(d, d.peer().get())
}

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
fn start_of(p: &Paras, k: usize) -> usize {
    p[..k]
        .iter()
        .map(|(h, s)| usize::from(h.is_some()) + s.chars().count())
        .sum()
}

/// Section -> paragraph number (a visible head starts one), for the sections that are visible or
/// show something; and the sections that show something.
fn groups(d: &Doc) -> HashMap<Id, usize> {
    let mut out = HashMap::new();
    let mut g = 0usize;
    let all = d.sections();
    for (i, &s) in all.iter().enumerate() {
        let p = d.position_of(s).unwrap();
        let until = all
            .get(i + 1)
            .and_then(|&m| d.position_of(m))
            .map_or(d.len(), |x| x.pos);
        if p.visible {
            g += 1;
            out.insert(s, g);
        } else if until > p.pos {
            out.insert(s, g);
        }
    }
    out
}
/// Paragraphs of `before` whose sections (visible or showing something) end in two paragraphs of
/// `after`.
fn cuts(before: &Doc, after: &Doc) -> Vec<String> {
    let gb = groups(before);
    let ga = groups(after);
    let mut by: HashMap<usize, Vec<Id>> = HashMap::new();
    for (s, g) in &gb {
        by.entry(*g).or_default().push(*s);
    }
    let mut out = Vec::new();
    for (_, ss) in by {
        if ss.len() < 2 {
            continue;
        }
        let mut seen: Vec<Option<usize>> = ss.iter().map(|s| ga.get(s).copied()).collect();
        // A section that shows nothing at the end (e.g. its text went with another) is not judged.
        seen.retain(|x| x.is_some());
        seen.sort();
        seen.dedup();
        if seen.len() > 1 {
            out.push(format!(
                "{} sections in {} paragraphs",
                ss.len(),
                seen.len()
            ));
        }
    }
    out
}

/// One random step of a writer on what it sees (no model: a step that does not apply is skipped).
fn random_step(g: &mut Rng, d: &mut Doc, c: &mut u32) -> Option<String> {
    let m = shown(d);
    let n = m.len();
    if n == 0 {
        return None;
    }
    let k = g.below(n);
    let vis = |k: usize| k < n && m[k].0.is_some();
    let len = m[k].1.chars().count();
    match g.below(14) {
        0 | 1 => {
            if !vis(k) {
                return None;
            }
            *c += 1;
            let ch = char::from_u32(0x61 + (*c % 26)).unwrap();
            let at = start_of(&m, k) + 1 + g.below(len + 1);
            step(d, |t| {
                t.insert(at, &ch.to_string(), InsertMarks::Inherit).unwrap()
            });
            Some(format!("type {k}"))
        }
        2 | 3 | 4 => {
            if !vis(k) {
                return None;
            }
            let o = g.below(len + 1);
            let at = start_of(&m, k) + 1 + o;
            step(d, |t| {
                t.insert_head(at, &[], InsertMarks::Exact(&[])).unwrap();
            });
            Some(format!("split {k}@{o}"))
        }
        5 | 6 | 7 => {
            if k == 0 || !vis(k) {
                return None;
            }
            let at = start_of(&m, k);
            step(d, |t| t.delete(at..at + 1).unwrap());
            Some(format!("join {k}"))
        }
        8 | 9 => {
            if !vis(k) {
                return None;
            }
            let to = if g.below(4) == 0 {
                None
            } else {
                Some(g.below(n))
            };
            let dest = match to {
                Some(j) if !vis(j) || j == k || j == k + 1 => return None,
                Some(j) => Destination::Before(m[j].0.unwrap()),
                None if k + 1 == n => return None,
                None => Destination::End,
            };
            let hs = walk(d, m[k].0.unwrap(), dest);
            step(d, |t| t.move_sections(&hs, dest).unwrap());
            Some(format!("move {k}->{to:?} ({} named)", hs.len()))
        }
        10 | 11 => d.undo().unwrap().then(|| "undo".to_string()),
        12 => d.redo().unwrap().then(|| "redo".to_string()),
        _ => {
            // delete across a paragraph boundary
            if !vis(k) || !vis(k + 1) {
                return None;
            }
            let l2 = m[k + 1].1.chars().count();
            let a = start_of(&m, k) + 1 + g.below(len + 1);
            let b = start_of(&m, k + 1) + 1 + g.below(l2 + 1);
            step(d, |t| t.delete(a..b).unwrap());
            Some(format!("delete across {k}"))
        }
    }
}

/// A mover's move of a paragraph as it sees it; `prefer` names sections it should take if it sees
/// one of them as a paragraph's head.
fn mover_move(g: &mut Rng, d: &mut Doc, prefer: &[Id]) -> Option<(Vec<Id>, String)> {
    let m = shown(d);
    let n = m.len();
    let vis: Vec<usize> = (0..n).filter(|&k| m[k].0.is_some()).collect();
    if vis.len() < 2 {
        return None;
    }
    let pref: Vec<usize> = vis
        .iter()
        .copied()
        .filter(|&k| prefer.contains(&m[k].0.unwrap()))
        .collect();
    let k = if !pref.is_empty() && g.below(5) != 0 {
        pref[g.below(pref.len())]
    } else {
        vis[g.below(vis.len())]
    };
    let x = m[k].0.unwrap();
    for _ in 0..6 {
        let dest = if g.below(4) == 0 {
            Destination::End
        } else {
            let j = vis[g.below(vis.len())];
            if j == k {
                continue;
            }
            Destination::Before(m[j].0.unwrap())
        };
        let hs = walk(d, x, dest);
        if let Destination::Before(t) = dest {
            if hs.contains(&t) {
                continue;
            }
        }
        let ok = {
            let mut t = d.transact();
            let ok = t.move_sections(&hs, dest).is_ok();
            if !ok {
                t.abort();
            }
            ok
        };
        if !ok {
            continue;
        }
        d.close_group();
        return Some((
            hs.clone(),
            format!("move para {k} ({} named) to {dest:?}", hs.len()),
        ));
    }
    None
}

#[derive(Default, Debug)]
struct Out {
    cut: Vec<String>,
    named_cut: bool,
    log: Vec<String>,
}

fn race_run(seed: u64) -> Result<Out, String> {
    let mut g = Rng(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1);
    let movers = if std::env::var("RJ_THREE").is_ok() {
        3
    } else if g.below(4) == 0 {
        3
    } else {
        2
    };
    let after = std::env::var("RJ_AFTER").is_ok();
    let (d0, _) = paragraphs(50, &["pp", "abc", "def", "gh", "ijk", "qq", "rr"]);
    let mut w = copy(&d0, 40 + (seed % 3));
    let mut snaps = vec![w.snapshot()];
    let mut log = Vec::new();
    let mut c = 0u32;
    let nsteps = 2 + g.below(9);
    let mut tries = 0;
    while snaps.len() <= nsteps && tries < 200 {
        tries += 1;
        if let Some(s) = random_step(&mut g, &mut w, &mut c) {
            log.push(format!("W {s}"));
            snaps.push(w.snapshot());
        }
    }
    let last = snaps.len() - 1;
    // Peers: movers 1..=3 in a random order of ids (ties of stamps go by peer id).
    let mut ids = vec![1u64, 2, 3];
    for i in (1..ids.len()).rev() {
        let j = g.below(i + 1);
        ids.swap(i, j);
    }
    let mut ms: Vec<Doc> = Vec::new();
    let mut named: Vec<Vec<Id>> = Vec::new();
    for mi in 0..movers {
        // The first mover mostly sees everything; the others a random point.
        let at = if mi == 0 && g.below(3) != 0 {
            last
        } else {
            g.below(last + 1)
        };
        let mut d = Doc::from_snapshot(PeerId::new(ids[mi]).unwrap(), opts(), &snaps[at]).unwrap();
        if g.below(2) == 0 {
            let n = g.below(10);
            push_clock(&mut d, n + 1);
            log.push(format!("M{mi} pushes its clock by {}", n + 1));
        }
        let prefer: Vec<Id> = named.iter().flatten().copied().collect();
        if let Some((hs, s)) = mover_move(&mut g, &mut d, &prefer) {
            log.push(format!(
                "M{mi} (peer {}, saw W's first {at} steps) {s}",
                ids[mi]
            ));
            named.push(hs);
        }
        if g.below(6) == 0 {
            d = reload(&d);
        }
        ms.push(d);
    }
    let w_last = copy(&w, 60);
    // Deliver in a random order: one-way takes, sometimes whole batches in reverse, reloads.
    let mut all: Vec<Doc> = vec![w];
    all.extend(ms);
    let nrep = all.len();
    for _ in 0..(3 + g.below(10)) {
        let i = g.below(nrep);
        let j = g.below(nrep);
        if i == j {
            continue;
        }
        match g.below(5) {
            0 => {
                let u = all[j].export_since(&all[i].version());
                all[i]
                    .import(&u)
                    .map_err(|e| format!("seed {seed}: import {e}"))?;
            }
            1 => {
                all[i] = reload(&all[i]);
            }
            _ => {
                let u = all[j].export_since(&all[i].version());
                all[i]
                    .import(&u)
                    .map_err(|e| format!("seed {seed}: import {e}"))?;
            }
        }
        all[i]
            .check_invariants()
            .map_err(|e| format!("seed {seed}: invariants {e}"))?;
    }
    sync_all(&mut all);
    for d in &all {
        d.check_invariants()
            .map_err(|e| format!("seed {seed}: invariants {e}"))?;
        if shown(d) != shown(&all[0]) {
            return Err(format!(
                "seed {seed}: DIVERGED\n  {:?}\n  {:?}\n  {log:?}",
                texts(&all[0]),
                texts(d)
            ));
        }
    }
    if shown(&copy(&all[0], 99)) != shown(&all[0]) {
        return Err(format!("seed {seed}: a reload shows another document"));
    }
    let mut out = Out::default();
    out.cut = cuts(&w_last, &all[0]);
    // Did a mover's named set (as it saw it: a paragraph) end in two paragraphs while W's last state
    // still holds those sections as one paragraph?
    let gw = groups(&w_last);
    let ga = groups(&all[0]);
    for hs in &named {
        let one_in_w: Vec<usize> = hs.iter().filter_map(|s| gw.get(s).copied()).collect();
        let same_w = one_in_w.windows(2).all(|x| x[0] == x[1]);
        let mut fin: Vec<usize> = hs.iter().filter_map(|s| ga.get(s).copied()).collect();
        fin.sort();
        fin.dedup();
        if same_w && one_in_w.len() > 1 && fin.len() > 1 {
            out.named_cut = true;
        }
    }
    log.push(format!("W last {:?}", texts(&w_last)));
    log.push(format!("final {:?}", texts(&all[0])));
    if after {
        // Crossing undos and redos by every writer, each taken back at once half of the time.
        for _ in 0..(2 + g.below(8)) {
            let i = g.below(nrep);
            let before = shown(&all[i]);
            let undo = g.below(3) != 0;
            let did = if undo {
                all[i].undo().unwrap()
            } else {
                all[i].redo().unwrap()
            };
            if !did {
                continue;
            }
            let between = texts(&all[i]);
            log.push(format!(
                "after: replica {i} {} -> {between:?}",
                if undo { "undo" } else { "redo" }
            ));
            all[i]
                .check_invariants()
                .map_err(|e| format!("seed {seed}: invariants {e}"))?;
            if g.below(2) == 0 {
                let back = if undo {
                    all[i].redo().unwrap()
                } else {
                    all[i].undo().unwrap()
                };
                log.push(format!(
                    "after: replica {i} takes it back at once -> {:?}",
                    texts(&all[i])
                ));
                if !back || shown(&all[i]) != before {
                    let s = |p: &Paras| p.iter().map(|x| x.1.clone()).collect::<Vec<_>>();
                    return Err(format!(
                        "seed {seed}: replica {i} {} then its inverse at once does not restore\n  saw  {:?}\n  back {:?}\n  {log:?}",
                        if undo { "undo" } else { "redo" },
                        s(&before),
                        s(&shown(&all[i]))
                    ) + &format!("\n  {}", log.join("\n  ")));
                }
            }
            if g.below(2) == 0 {
                let j = g.below(nrep);
                if j != i {
                    let u = all[i].export_since(&all[j].version());
                    all[j]
                        .import(&u)
                        .map_err(|e| format!("seed {seed}: import {e}"))?;
                    log.push(format!(
                        "after: replica {j} takes {i}'s -> {:?}",
                        texts(&all[j])
                    ));
                }
            } else {
                log.push(format!(
                    "after: replica {i} keeps it (taken back: {})",
                    shown(&all[i]) == before
                ));
            }
        }
        sync_all(&mut all);
        for d in &all {
            d.check_invariants()
                .map_err(|e| format!("seed {seed}: invariants {e}"))?;
            if shown(d) != shown(&all[0]) {
                return Err(format!("seed {seed}: DIVERGED after undos"));
            }
        }
        if shown(&copy(&all[0], 99)) != shown(&all[0]) {
            return Err(format!(
                "seed {seed}: a reload shows another document after undos"
            ));
        }
    }
    out.log = log;
    Ok(out)
}

#[test]
#[ignore]
fn race() {
    let n: u64 = std::env::var("RJ_N")
        .ok()
        .and_then(|x| x.parse().ok())
        .unwrap_or(10_000);
    let from: u64 = std::env::var("RJ_FROM")
        .ok()
        .and_then(|x| x.parse().ok())
        .unwrap_or(1);
    let list = std::env::var("RJ_LIST").is_ok();
    let (mut bad, mut cut, mut ncut) = (Vec::new(), 0, 0);
    for seed in from..from + n {
        let r = std::panic::catch_unwind(|| race_run(seed)).unwrap_or_else(|e| {
            let m = e
                .downcast_ref::<String>()
                .cloned()
                .or_else(|| e.downcast_ref::<&str>().map(|s| s.to_string()))
                .unwrap_or_default();
            Err(format!("seed {seed}: PANIC {m}"))
        });
        match r {
            Ok(o) => {
                if !o.cut.is_empty() {
                    cut += 1;
                    if list {
                        println!("CUT {seed} {:?}", o.cut);
                    }
                    if std::env::var("RJ_VERBOSE").is_ok() {
                        println!("   {}", o.log.join("\n   "));
                    }
                }
                if o.named_cut {
                    ncut += 1;
                    if list {
                        println!("NAMEDCUT {seed}");
                    }
                }
            }
            Err(e) => {
                println!("BAD {}", e.lines().next().unwrap_or(""));
                if bad.len() < 5 {
                    bad.push(e);
                }
            }
        }
    }
    eprintln!(
        "race: {n} sessions from {from}: {} bad, {cut} with a cut paragraph, {ncut} with a mover's paragraph cut",
        bad.len()
    );
    println!(
        "race: {n} sessions from {from}: {} bad, {cut} with a cut paragraph, {ncut} with a mover's paragraph cut",
        bad.len()
    );
    assert!(bad.is_empty(), "{}", bad.join("\n\n"));
}

// ----- crafted bytes: updates of race sessions with random bytes changed ----------------------

fn session_updates(seed: u64) -> (Vec<u8>, Vec<Vec<u8>>) {
    let mut g = Rng(seed.wrapping_mul(0xD1B5_4A32_D192_ED03) | 1);
    let (d0, _) = paragraphs(50, &["pp", "abc", "def", "gh", "qq"]);
    let base = d0.snapshot();
    let mut w = copy(&d0, 40);
    let mut c = 0;
    let mut ups = Vec::new();
    for _ in 0..(3 + g.below(10)) {
        let v = w.version();
        if random_step(&mut g, &mut w, &mut c).is_some() {
            ups.push(w.export_since(&v));
        }
    }
    let mut a = copy(&w, 1);
    let v = a.version();
    if mover_move(&mut g, &mut a, &[]).is_some() {
        ups.push(a.export_since(&v));
    }
    let v = a.version();
    if a.undo().unwrap() {
        ups.push(a.export_since(&v));
        let v = a.version();
        if a.redo().unwrap() {
            ups.push(a.export_since(&v));
        }
    }
    (base, ups)
}

fn mutate_run(seed: u64) -> Result<(usize, usize), String> {
    let mut g = Rng(seed.wrapping_mul(0xA24B_AED4_963E_E407) | 1);
    let (base, ups) = session_updates(seed);
    if ups.is_empty() {
        return Ok((0, 0));
    }
    let k = g.below(ups.len());
    let mut bad = ups[k].clone();
    for _ in 0..(1 + g.below(4)) {
        if bad.len() <= 6 {
            break;
        }
        // Keep the header (magic, version) mostly: change bytes after it.
        let at = 5 + g.below(bad.len() - 5);
        match g.below(6) {
            0 => {
                bad.insert(at, g.next() as u8);
            }
            1 => {
                bad.remove(at);
            }
            2 => bad[at] = bad[at].wrapping_add(1),
            3 => bad[at] = bad[at].wrapping_sub(1),
            _ => bad[at] = g.next() as u8,
        }
    }
    let mut x = Doc::from_snapshot(PeerId::new(90).unwrap(), opts(), &base).unwrap();
    let mut y = Doc::from_snapshot(PeerId::new(91).unwrap(), opts(), &base).unwrap();
    let mut accepted = 0;
    // x: in order with the bad one in its place; y: the bad one first, then the rest in reverse.
    for (i, u) in ups.iter().enumerate() {
        let u = if i == k { &bad } else { u };
        if x.import(u).is_ok() && i == k {
            accepted += 1;
        }
        x.check_invariants()
            .map_err(|e| format!("seed {seed}: invariants x {e}"))?;
    }
    let _ = y.import(&bad);
    y.check_invariants()
        .map_err(|e| format!("seed {seed}: invariants y {e}"))?;
    for (i, u) in ups.iter().enumerate().rev() {
        if i != k {
            let _ = y.import(u);
        }
        y.check_invariants()
            .map_err(|e| format!("seed {seed}: invariants y {e}"))?;
    }
    // Both now hold the same set (as far as each accepted it; a pending op may differ by order of
    // acceptance only if the bad update was refused by one and not the other, which cannot be).
    let ax = x.import(&bad).is_ok();
    let ay = y.import(&bad).is_ok();
    for u in &ups {
        let _ = x.import(u);
        let _ = y.import(u);
    }
    let _ = (ax, ay);
    x.check_invariants()
        .map_err(|e| format!("seed {seed}: invariants x {e}"))?;
    y.check_invariants()
        .map_err(|e| format!("seed {seed}: invariants y {e}"))?;
    if x.version() == y.version() && x.digest() == y.digest() && shown(&x) != shown(&y) {
        return Err(format!(
            "seed {seed}: DIVERGED with a crafted update ({} bytes)",
            bad.len()
        ));
    }
    let rx = Doc::from_snapshot(PeerId::new(90).unwrap(), opts(), &x.snapshot())
        .map_err(|e| format!("seed {seed}: reload {e}"))?;
    if shown(&rx) != shown(&x) {
        return Err(format!(
            "seed {seed}: a reload shows another document (crafted)"
        ));
    }
    if x.version() == y.version() && x.digest() != y.digest() {
        // Two operations of one id (the crafted one and the honest one), each kept by one replica:
        // guarantee 1 says digest tells them apart. Count it.
        return Ok((1, accepted + 1000));
    }
    Ok((1, accepted))
}

#[test]
#[ignore]
fn mutate() {
    let n: u64 = std::env::var("RJ_N")
        .ok()
        .and_then(|x| x.parse().ok())
        .unwrap_or(10_000);
    let from: u64 = std::env::var("RJ_FROM")
        .ok()
        .and_then(|x| x.parse().ok())
        .unwrap_or(1);
    let mut bad = Vec::new();
    let (mut runs, mut acc) = (0, 0);
    for seed in from..from + n {
        let r = std::panic::catch_unwind(|| mutate_run(seed)).unwrap_or_else(|e| {
            let m = e
                .downcast_ref::<String>()
                .cloned()
                .or_else(|| e.downcast_ref::<&str>().map(|s| s.to_string()))
                .unwrap_or_default();
            Err(format!("seed {seed}: PANIC {m}"))
        });
        match r {
            Ok((r, a)) => {
                runs += r;
                acc += a;
            }
            Err(e) => {
                println!("BAD {e}");
                if bad.len() < 5 {
                    bad.push(e);
                }
            }
        }
    }
    println!(
        "mutate: {runs} sessions, {acc} crafted updates accepted, {} bad",
        bad.len()
    );
    assert!(bad.is_empty(), "{}", bad.join("\n"));
}

// ----- named cases -------------------------------------------------------------------------------

fn show(tag: &str, d: &Doc) {
    println!(
        "{tag}: {:?} ({})",
        texts(d),
        if shown(&copy(d, 77)) == shown(d) {
            "reload same"
        } else {
            "RELOAD DIFFERS"
        }
    );
}

/// Three movers: B joins N into X; A (with the join) moves the paragraph to the end; D and E (without
/// it) move X alone and N alone to two other places. Every stamp order and peer order.
#[test]
fn three_movers_of_one_joined_paragraph() {
    for perm in 0..6u64 {
        for pushes in [(0usize, 0usize, 0usize), (0, 5, 9), (9, 0, 5), (5, 9, 0)] {
            let ids = [
                [1u64, 2, 3],
                [1, 3, 2],
                [2, 1, 3],
                [2, 3, 1],
                [3, 1, 2],
                [3, 2, 1],
            ][perm as usize];
            let (d0, h) = paragraphs(5, &["pp", "abc", "def", "qq", "rr", "ss"]);
            let (p, x, n, q, r) = (h[0], h[1], h[2], h[3], h[4]);
            let mut b = copy(&d0, 4);
            join_at(&mut b, n);
            let mut a = copy(&b, ids[0]);
            let mut d = copy(&d0, ids[1]);
            let mut e = copy(&d0, ids[2]);
            if pushes.0 > 0 {
                push_clock(&mut a, pushes.0);
            }
            if pushes.1 > 0 {
                push_clock(&mut d, pushes.1);
            }
            if pushes.2 > 0 {
                push_clock(&mut e, pushes.2);
            }
            let hs = walk(&a, x, Destination::End);
            step(&mut a, |t| t.move_sections(&hs, Destination::End).unwrap());
            step(&mut d, |t| {
                t.move_sections(&[x], Destination::Before(p)).unwrap()
            });
            step(&mut e, |t| {
                t.move_sections(&[n], Destination::Before(r)).unwrap()
            });
            let _ = q;
            let wb = copy(&b, 66);
            let mut all = vec![a, b, d, e];
            sync_all(&mut all);
            let one = cuts(&wb, &all[0]).is_empty();
            println!(
                "3M ids {ids:?} pushes {pushes:?}: {:?} {}",
                texts(&all[0]),
                if one { "one place" } else { "TWO PLACES" }
            );
            assert!(
                one,
                "3M ids {ids:?} pushes {pushes:?}: {:?} at two places",
                texts(&all[0])
            );
        }
    }
}

/// Nested joins with partial knowledge: B joins N2 into N1, then N1 into X. A has both and moves the
/// paragraph; D has the first join only and moves "N1 N2" (its paragraph) alone; E has nothing and
/// moves N2 alone.
#[test]
fn nested_joins_with_partial_knowledge() {
    for (pa, pd, pe, push) in [
        (1u64, 2u64, 3u64, 0usize),
        (3, 2, 1, 0),
        (1, 2, 3, 6),
        (2, 3, 1, 6),
    ] {
        let (d0, h) = paragraphs(5, &["pp", "abc", "def", "ghi", "qq", "rr"]);
        let (p, x, n1, n2, q, r) = (h[0], h[1], h[2], h[3], h[4], h[5]);
        let mut b = copy(&d0, 4);
        join_at(&mut b, n2);
        let mid = b.snapshot();
        join_at(&mut b, n1);
        let mut a = copy(&b, pa);
        let mut d = Doc::from_snapshot(PeerId::new(pd).unwrap(), opts(), &mid).unwrap();
        let mut e = copy(&d0, pe);
        if push > 0 {
            push_clock(&mut d, push);
            push_clock(&mut e, push + 3);
        }
        let hs = walk(&a, x, Destination::Before(r));
        step(&mut a, |t| {
            t.move_sections(&hs, Destination::Before(r)).unwrap()
        });
        let hd = walk(&d, n1, Destination::Before(p));
        step(&mut d, |t| {
            t.move_sections(&hd, Destination::Before(p)).unwrap()
        });
        step(&mut e, |t| {
            t.move_sections(&[n2], Destination::Before(q)).unwrap()
        });
        let wb = copy(&b, 66);
        let mut all = vec![a, b, d, e];
        sync_all(&mut all);
        let one = cuts(&wb, &all[0]).is_empty();
        println!(
            "NJ A{pa} D{pd} E{pe} push {push}: A named {}, D named {}; {:?} {}",
            hs.len(),
            hd.len(),
            texts(&all[0]),
            if one { "one place" } else { "TWO PLACES" }
        );
        assert!(
            one,
            "NJ A{pa} D{pd} E{pe} push {push}: {:?} at two places",
            texts(&all[0])
        );
    }
}

/// A join and the move of the paragraph in one step (one transaction), against D's move of X alone
/// and, separately, of N alone; and the same as two steps delivered in one batch.
#[test]
fn a_join_and_a_move_in_one_step() {
    for one_txn in [true, false] {
        for part in [0usize, 1] {
            for (pa, pd, push) in [(1u64, 3u64, 0usize), (3, 1, 0), (1, 3, 8), (3, 1, 8)] {
                let (d0, h) = paragraphs(5, &["pp", "abc", "def", "qq", "rr"]);
                let (p, x, n, r) = (h[0], h[1], h[2], h[4]);
                let mut a = copy(&d0, pa);
                let mut d = copy(&d0, pd);
                let v0 = a.version();
                if one_txn {
                    let at = head_pos(&a, n);
                    let mut t = a.transact();
                    t.delete(at..at + 1).unwrap();
                    t.move_sections(&[x, n], Destination::Before(r)).unwrap();
                    drop(t);
                    a.close_group();
                } else {
                    join_at(&mut a, n);
                    let hs = walk(&a, x, Destination::Before(r));
                    step(&mut a, |t| {
                        t.move_sections(&hs, Destination::Before(r)).unwrap()
                    });
                }
                let mine = texts(&a);
                if push > 0 {
                    push_clock(&mut d, push);
                }
                let target = if part == 0 { x } else { n };
                step(&mut d, |t| {
                    t.move_sections(&[target], Destination::Before(p)).unwrap()
                });
                // D takes A's two steps as one batch.
                let u = a.export_since(&v0);
                d.import(&u).unwrap();
                d.check_invariants().unwrap();
                take(&mut a, &d);
                assert_eq!(shown(&a), shown(&d), "diverged");
                let mut wref = copy(&d0, 66);
                join_at(&mut wref, n);
                let one = cuts(&wref, &a).is_empty();
                println!(
                    "JM one_txn {one_txn} D moves {} A{pa} D{pd} push {push}: A saw {mine:?}; {:?} {}",
                    if part == 0 { "X" } else { "N" },
                    texts(&a),
                    if one { "one place" } else { "TWO PLACES" }
                );
                show("   reload", &a);
                assert!(
                    one,
                    "JM one_txn {one_txn} A{pa} D{pd} push {push}: {:?} at two places",
                    texts(&a)
                );
                assert_eq!(shown(&copy(&a, 77)), shown(&a));
            }
        }
    }
}

/// A writer who has seen the join undone (N a paragraph of its own) moves N alone, concurrently with
/// A's move of the joined paragraph: the later move should decide where N is, as today.
#[test]
fn a_move_by_one_who_saw_the_join_undone() {
    for (pa, pf, push) in [(1u64, 3u64, 0usize), (3, 1, 0), (1, 3, 8), (3, 1, 8)] {
        let (d0, h) = paragraphs(5, &["pp", "abc", "def", "qq", "rr"]);
        let (p, x, n, r) = (h[0], h[1], h[2], h[4]);
        let mut b = copy(&d0, 4);
        join_at(&mut b, n);
        let mut a = copy(&b, pa);
        assert!(b.undo().unwrap());
        let mut f = copy(&b, pf);
        let hs = walk(&a, x, Destination::Before(r));
        step(&mut a, |t| {
            t.move_sections(&hs, Destination::Before(r)).unwrap()
        });
        if push > 0 {
            push_clock(&mut f, push);
        }
        let saw = texts(&f);
        step(&mut f, |t| {
            t.move_sections(&[n], Destination::Before(p)).unwrap()
        });
        let want_f = texts(&f);
        let mut all = vec![a, b, f];
        sync_all(&mut all);
        println!(
            "SU A{pa} F{pf} push {push}: F saw {saw:?}, made {want_f:?}; result {:?}",
            texts(&all[0])
        );
        show("   reload", &all[0]);
        assert!(
            texts(&all[0]).iter().any(|t| t == "def"),
            "def stays a paragraph of its own"
        );
        assert_eq!(shown(&copy(&all[0], 77)), shown(&all[0]));
    }
}

/// C's RR, and its turns variant: B joins N into X; A moves the paragraph; B undoes the join; C moves
/// rr before N and joins N into it; D's move of X alone (concurrent with A's) arrives last; and the
/// same with D having seen everything up to A's move (sequential), then E having seen all.
#[test]
fn a_part_rejoined_elsewhere_then_an_unknowing_move() {
    for (pa, pd, push) in [(1u64, 3u64, 0usize), (3, 1, 0), (1, 3, 8), (3, 1, 8)] {
        let (d0, h) = paragraphs(5, &["pp", "abc", "def", "qq", "rr"]);
        let (p, x, n, r) = (h[0], h[1], h[2], h[4]);
        let mut b = copy(&d0, 4);
        let mut d = copy(&d0, pd);
        join_at(&mut b, n);
        let mut a = copy(&b, pa);
        let hs = walk(&a, x, Destination::End);
        step(&mut a, |t| t.move_sections(&hs, Destination::End).unwrap());
        take(&mut b, &a);
        assert!(b.undo().unwrap());
        let mut c = copy(&b, 6);
        step(&mut c, |t| {
            t.move_sections(&[r], Destination::Before(n)).unwrap()
        });
        join_at(&mut c, n);
        let c_saw = texts(&c);
        if push > 0 {
            push_clock(&mut d, push);
        }
        step(&mut d, |t| {
            t.move_sections(&[x], Destination::Before(p)).unwrap()
        });
        let mut all = vec![a, b, c, d];
        sync_all(&mut all);
        println!(
            "RR A{pa} D{pd} push {push}: C made {c_saw:?}; result {:?}",
            texts(&all[0])
        );
        // (A clock pushed by typing "z" at the end of the last paragraph.)
        let mut got: Vec<String> = texts(&all[0]).iter().map(|t| t.replace('z', "")).collect();
        got.sort();
        assert_eq!(got, ["abc", "pp", "qq", "rrdef"]);
    }
}

/// Ties: two movers with the same Lamport time (no push), every peer order, both race shapes and
/// both hiding kinds, with a reload of every replica before the sync.
#[test]
fn ties_and_reloads() {
    for undone in [false, true] {
        for part in [0usize, 1] {
            for (pa, pd) in [(1u64, 2u64), (2, 1), (7, 3), (3, 7)] {
                let (d0, h) = paragraphs(5, &["pp", "abcdef", "qq", "rr"]);
                let (p, x, r) = (h[0], h[1], h[3]);
                let mut b = copy(&d0, 4);
                let at = head_pos(&b, x) + 1 + 3;
                let n = {
                    let mut t = b.transact();
                    let n = t.insert_head(at, &[], InsertMarks::Exact(&[])).unwrap();
                    drop(t);
                    n
                };
                b.close_group();
                let mut d = copy(&b, pd);
                if undone {
                    assert!(b.undo().unwrap());
                } else {
                    join_at(&mut b, n);
                }
                let mut a = copy(&b, pa);
                let hs = walk(&a, x, Destination::Before(r));
                step(&mut a, |t| {
                    t.move_sections(&hs, Destination::Before(r)).unwrap()
                });
                let target = if part == 0 { x } else { n };
                // A true tie: D's move gets A's Lamport time (A saw one more operation of B's).
                push_clock(&mut d, 1);
                step(&mut d, |t| {
                    t.move_sections(&[target], Destination::Before(p)).unwrap()
                });
                a = reload(&a);
                d = reload(&d);
                let wb = copy(&b, 66);
                let mut all = vec![a, b, d];
                sync_all(&mut all);
                let one = cuts(&wb, &all[0]).is_empty();
                println!(
                    "TIE undone {undone} D moves {} A{pa} D{pd}: {:?} {}",
                    if part == 0 { "X" } else { "N" },
                    texts(&all[0]),
                    if one { "one place" } else { "TWO PLACES" }
                );
                assert!(
                    one,
                    "TIE undone {undone} part {part} A{pa} D{pd}: {:?} at two places",
                    texts(&all[0])
                );
            }
        }
    }
}

// ----- crafted tails of the new tag 16 (designs A and C): the honest linked or glued move of a
// joined paragraph, its new fields replaced by random ones; imported in two orders with the rest.

fn varint(out: &mut Vec<u8>, mut v: u64) {
    loop {
        let b = (v & 0x7f) as u8;
        v >>= 7;
        if v == 0 {
            out.push(b);
            break;
        }
        out.push(b | 0x80);
    }
}

#[test]
#[ignore]
fn crafted_tails() {
    let design = std::env::var("RJ_DESIGN").unwrap_or_default();
    let n: u64 = std::env::var("RJ_N")
        .ok()
        .and_then(|x| x.parse().ok())
        .unwrap_or(5_000);
    let (mut bad, mut accepted, mut refused) = (Vec::new(), 0, 0);
    for seed in 1..=n {
        let mut g = Rng(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1);
        let (d0, h) = paragraphs(5, &["pp", "abc", "def", "ghi", "qq", "rr"]);
        let (p, x, n1, n2, r) = (h[0], h[1], h[2], h[3], h[5]);
        let mut b = copy(&d0, 4);
        join_at(&mut b, n1);
        if g.below(2) == 0 {
            join_at(&mut b, n2);
        }
        let mut a = copy(&b, 1);
        let v = a.version();
        let hs = walk(&a, x, Destination::Before(r));
        step(&mut a, |t| {
            t.move_sections(&hs, Destination::Before(r)).unwrap()
        });
        let honest = a.export_since(&v);
        // The tail written for the honest move: C `n | places | r`, A `flags | (g | causes)*`.
        let k = hs.len();
        let tail_len = match design.as_str() {
            "c" => 1 + (k - 1) + 1,
            "a" => {
                // flags 0, then for each later head g=1 and one cause ref (index+1, counter): 3 bytes
                // when the counter is small.
                1 + (k - 1) * 3
            }
            _ => return,
        };
        if honest.len() <= tail_len + 10 {
            continue;
        }
        let mut crafted = honest[..honest.len() - tail_len].to_vec();
        // Random new fields, refs among the peers of the update (index 0..3) and small counters.
        let rref = |g: &mut Rng, out: &mut Vec<u8>| {
            if g.below(8) == 0 {
                out.push(0);
            } else {
                varint(out, 1 + g.below(3) as u64);
                varint(out, g.below(40) as u64);
            }
        };
        match design.as_str() {
            "c" => {
                let np = g.below(k + 1);
                varint(&mut crafted, np as u64);
                for i in 0..np {
                    varint(
                        &mut crafted,
                        if g.below(5) == 0 {
                            g.below(k + 2) as u64
                        } else {
                            (i + 1) as u64
                        },
                    );
                }
                let nr = g.below(4);
                varint(&mut crafted, nr as u64);
                for _ in 0..nr {
                    rref(&mut g, &mut crafted);
                }
            }
            _ => {
                varint(
                    &mut crafted,
                    if g.below(6) == 0 {
                        g.below(3) as u64
                    } else {
                        0
                    },
                );
                for _ in 1..k {
                    let gc = g.below(4);
                    varint(&mut crafted, gc as u64);
                    for _ in 0..gc {
                        rref(&mut g, &mut crafted);
                    }
                }
            }
        }
        // D's concurrent move of X alone, and B's undo of the join, as other updates.
        let mut d = copy(&d0, 3);
        push_clock(&mut d, g.below(6));
        step(&mut d, |t| {
            t.move_sections(&[x], Destination::Before(p)).unwrap()
        });
        let ud = d.export_since(&d0.version());
        let vb = b.version();
        let _ = b.undo();
        let ub_all = b.export_since(&d0.version());
        let ub_undo = b.export_since(&vb);
        let _ = ub_undo;
        let r = std::panic::catch_unwind(|| {
            let mut x1 = copy(&d0, 90);
            let mut y1 = copy(&d0, 91);
            let ok1 =
                x1.import(&ub_all).is_ok() & x1.import(&crafted).is_ok() & x1.import(&ud).is_ok();
            x1.check_invariants()
                .map_err(|e| format!("invariants x {e}"))?;
            let _ = y1.import(&ud);
            let _ = y1.import(&crafted);
            let _ = y1.import(&ub_all);
            y1.check_invariants()
                .map_err(|e| format!("invariants y {e}"))?;
            if x1.version() == y1.version()
                && x1.digest() == y1.digest()
                && shown(&x1) != shown(&y1)
            {
                return Err(format!("DIVERGED {:?} {:?}", texts(&x1), texts(&y1)));
            }
            let rx = copy(&x1, 90);
            if shown(&rx) != shown(&x1) {
                return Err("reload differs".to_string());
            }
            // Writers go on: a move of X alone and an undo on the crafted replica.
            let pos = shown(&x1);
            let vis: Vec<Id> = pos.iter().filter_map(|x| x.0).collect();
            if vis.len() > 2 {
                let mut t = x1.transact();
                let _ = t.move_sections(&[vis[0]], Destination::End);
                drop(t);
                x1.close_group();
                x1.check_invariants()
                    .map_err(|e| format!("invariants after a move {e}"))?;
                let _ = x1.undo();
                x1.check_invariants()
                    .map_err(|e| format!("invariants after an undo {e}"))?;
            }
            Ok(ok1)
        });
        match r {
            Ok(Ok(true)) => accepted += 1,
            Ok(Ok(false)) => refused += 1,
            Ok(Err(e)) => {
                println!("BAD seed {seed}: {e}");
                if bad.len() < 5 {
                    bad.push(e);
                }
            }
            Err(_) => {
                println!("BAD seed {seed}: PANIC");
                bad.push(format!("seed {seed}: PANIC"));
            }
        }
    }
    println!(
        "crafted tails ({design}): {accepted} accepted, {refused} refused, {} bad",
        bad.len()
    );
    assert!(bad.is_empty(), "{}", bad.join("\n"));
}

// ----- version 3 input read by a format-4 build: written by today's engine (RJ_WRITE=<dir>), read
// by every build (RJ_READ=<dir>), one line per session; the lines must be equal to today's.

fn v3_session(seed: u64) -> (Vec<Vec<u8>>, Vec<u8>) {
    let mut g = Rng(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 3);
    let (d0, _) = paragraphs(50, &["pp", "abc", "def", "gh", "ijk", "qq", "rr"]);
    let mut w = copy(&d0, 40);
    let mut snaps = vec![w.snapshot()];
    let mut c = 0u32;
    for _ in 0..(4 + g.below(10)) {
        if random_step(&mut g, &mut w, &mut c).is_some() {
            snaps.push(w.snapshot());
        }
    }
    let mut all = vec![w];
    for mi in 0..3u64 {
        let at = g.below(snaps.len());
        let mut d = Doc::from_snapshot(PeerId::new(mi + 1).unwrap(), opts(), &snaps[at]).unwrap();
        for _ in 0..(1 + g.below(4)) {
            if g.below(3) == 0 {
                let _ = random_step(&mut g, &mut d, &mut c);
            } else {
                let _ = mover_move(&mut g, &mut d, &[]);
            }
        }
        all.push(d);
    }
    let ups: Vec<Vec<u8>> = all.iter().map(|d| d.export_since(&d0.version())).collect();
    sync_all(&mut all);
    for _ in 0..3 {
        let i = g.below(all.len());
        let _ = if g.below(2) == 0 {
            all[i].undo()
        } else {
            all[i].redo()
        };
    }
    sync_all(&mut all);
    let mut ups2 = ups;
    ups2.push(all[0].export_since(&d0.version()));
    (ups2, all[0].snapshot())
}

/// Every update a build writes, relabelled version 3: refused whole (it holds a new tag), or read
/// exactly as the same bytes labelled 4.
#[test]
#[ignore]
fn version_4_bytes_relabelled_3() {
    let n: u64 = std::env::var("RJ_N")
        .ok()
        .and_then(|x| x.parse().ok())
        .unwrap_or(3_000);
    let (mut refused, mut same, mut bad) = (0, 0, 0);
    for seed in 1..=n {
        let (ups, _) = v3_session(seed);
        let (d0, _) = paragraphs(50, &["pp", "abc", "def", "gh", "ijk", "qq", "rr"]);
        for u in &ups {
            if u.len() < 5 || u[4] != 4 {
                continue;
            }
            let mut u3 = u.clone();
            u3[4] = 3;
            let mut x = copy(&d0, 81);
            let mut y = copy(&d0, 82);
            let rx = x.import(u);
            match y.import(&u3) {
                Err(_) => refused += 1,
                Ok(_) => {
                    if rx.is_ok() && shown(&x) == shown(&y) {
                        same += 1
                    } else {
                        bad += 1;
                        println!("BAD seed {seed}");
                    }
                }
            }
        }
    }
    println!("relabelled: {refused} refused, {same} read alike, {bad} bad");
    assert_eq!(bad, 0);
}

/// From S1.1 session 480,307,932 (shrunk to 8 events on design C): B joins N into X; A, with the
/// join, moves the paragraph before Z (and, in one variant, adds a paragraph before Z); B undoes the
/// join (A has not seen it); E, with everything, moves N (shown, a paragraph of its own) before Z.
/// E's move must show N where E put it, and E's undo must take it back.
#[test]
fn a_move_of_a_shown_follower_by_one_who_has_everything() {
    for (pa, pb, pe, add) in [
        (1u64, 2u64, 3u64, true),
        (3, 2, 1, true),
        (1, 2, 3, false),
        (2, 3, 1, false),
    ] {
        let (d0, h) = paragraphs(5, &["pp", "abc", "def", "qq", "zz", "rr"]);
        let (x, n, z) = (h[1], h[2], h[4]);
        let mut b = copy(&d0, pb);
        join_at(&mut b, n);
        let mut a = copy(&b, pa);
        assert!(b.undo().unwrap());
        let hs = walk(&a, x, Destination::Before(z));
        step(&mut a, |t| {
            t.move_sections(&hs, Destination::Before(z)).unwrap()
        });
        if add {
            let at = head_pos(&a, z);
            step(&mut a, |t| {
                t.insert_head(at, &[], InsertMarks::Exact(&[])).unwrap();
                t.insert(at + 1, "new", InsertMarks::Exact(&[])).unwrap();
            });
        }
        let mut e = copy(&d0, pe);
        take(&mut e, &b);
        take(&mut e, &a);
        let saw = texts(&e);
        let v = e.version();
        step(&mut e, |t| {
            t.move_sections(&[n], Destination::Before(z)).unwrap()
        });
        let wrote = e.export_since(&v).len();
        let moved = texts(&e);
        let undone = e.undo().unwrap();
        let back = texts(&e);
        println!(
            "SF A{pa} B{pb} E{pe} add {add}: E saw {saw:?}; moved {moved:?} ({wrote} bytes); undo {undone} -> {back:?} {}",
            if back == saw {
                "restored"
            } else {
                "NOT RESTORED"
            }
        );
        assert_eq!(back, saw, "the undo restores");
    }
}

/// The same, with the group left open and read without it, as the bridge decides whether a group
/// of moves is a step: the position of N with the group and without it.
#[test]
fn a_move_of_a_shown_follower_read_without_its_group() {
    for (pa, pb, pe, add, part) in [
        (1u64, 2u64, 3u64, true, 0usize),
        (3, 2, 1, true, 0),
        (1, 2, 3, false, 0),
        (1, 2, 3, true, 1),
        (3, 2, 1, true, 1),
    ] {
        let (d0, h) = paragraphs(5, &["pp", "abc", "def", "qq", "zz", "rr"]);
        let (x, n, z) = (h[1], h[2], h[4]);
        let mut b = copy(&d0, pb);
        join_at(&mut b, n);
        let mut a = copy(&b, pa);
        assert!(b.undo().unwrap());
        let hs = walk(&a, x, Destination::Before(z));
        step(&mut a, |t| {
            t.move_sections(&hs, Destination::Before(z)).unwrap()
        });
        if add {
            let at = head_pos(&a, z);
            step(&mut a, |t| {
                t.insert_head(at, &[], InsertMarks::Exact(&[])).unwrap();
                t.insert(at + 1, "new", InsertMarks::Exact(&[])).unwrap();
            });
        }
        let mut e = copy(&d0, pe);
        take(&mut e, &b);
        take(&mut e, &a);
        let saw = texts(&e);
        // part 0: N before Z; part 1: N to the end.
        let dest = if part == 0 {
            Destination::Before(z)
        } else {
            Destination::End
        };
        {
            let mut t = e.transact();
            t.move_sections(&[n], dest).unwrap();
        }
        let now = e.position_of(n);
        let moved = texts(&e);
        let off = e.read_without_open_group(|d| (d.position_of(n), texts(d)));
        e.close_group();
        println!(
            "RW A{pa} B{pb} E{pe} add {add} part {part}: saw {saw:?}; with the group {moved:?} N at {:?}; without {:?} N at {:?} {}",
            now.map(|p| p.pos),
            off.1,
            off.0.map(|p| p.pos),
            if off.1 == saw {
                "(without = before: right)"
            } else {
                "WITHOUT IS NOT WHAT WAS SHOWN BEFORE"
            }
        );
        assert_eq!(
            off.1, saw,
            "read without the open group: what was shown before it"
        );
    }
}
