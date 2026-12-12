#![allow(clippy::ptr_arg)]
//! Costs on a book of paragraphs, for format 4 against today (a probe, not a test of the crate).
use iw_crdt::{Destination, Doc, DocId, DocOptions, Id, InsertMarks, PeerId, Unit};

fn opts() -> DocOptions {
    DocOptions {
        unit: Unit::Char,
        ..DocOptions::default()
    }
}
fn book(n: usize) -> (Doc, Vec<Id>) {
    let mut d = Doc::new(PeerId::new(1).unwrap(), DocId::new(7), opts());
    let mut heads = Vec::new();
    {
        let mut t = d.transact();
        for i in 0..n {
            let at = t.doc().len();
            heads.push(t.insert_head(at, &[], InsertMarks::Exact(&[])).unwrap());
            t.insert(
                at + 1,
                &format!("paragraph {i} of a long text"),
                InsertMarks::Exact(&[]),
            )
            .unwrap();
        }
    }
    d.close_group();
    d.clear_undo();
    (d, heads)
}
fn pos(d: &Doc, h: Id) -> usize {
    d.position_of(h).unwrap().pos
}
fn p(v: &mut Vec<std::time::Duration>, q: usize) -> std::time::Duration {
    v.sort();
    v[v.len() * q / 100]
}

#[test]
#[ignore]
fn costs_on_the_book() {
    let n: usize = std::env::var("BOOK")
        .ok()
        .and_then(|x| x.parse().ok())
        .unwrap_or(10_000);
    let (mut a, h) = book(n);
    let (mut moves, mut typed, mut back, mut joins, mut splits, mut undos) =
        (vec![], vec![], vec![], vec![], vec![], vec![]);
    let mut bytes = 0;
    for i in 0..200 {
        let x = h[(i * 37 + 100) % n];
        let to = h[(i * 53 + 7) % n];
        if x == to {
            continue;
        }
        let v = a.version();
        let t0 = std::time::Instant::now();
        {
            let mut t = a.transact();
            t.move_sections(&[x], Destination::Before(to)).unwrap();
        }
        a.close_group();
        moves.push(t0.elapsed());
        bytes = a.export_since(&v).len();
        let _ = a.take_changes();
        let t0 = std::time::Instant::now();
        assert!(a.undo().unwrap());
        undos.push(t0.elapsed());
    }
    for i in 0..400 {
        let at = pos(&a, h[(i * 37) % n]) + 3;
        let t0 = std::time::Instant::now();
        {
            let mut t = a.transact();
            t.insert(at, "z", InsertMarks::Inherit).unwrap();
        }
        a.close_group();
        typed.push(t0.elapsed());
        let t0 = std::time::Instant::now();
        {
            let mut t = a.transact();
            t.delete(at..at + 1).unwrap();
        }
        a.close_group();
        back.push(t0.elapsed());
    }
    for i in 0..200 {
        let k = 1 + (i * 41) % (n - 2);
        let at = pos(&a, h[k]);
        let t0 = std::time::Instant::now();
        {
            let mut t = a.transact();
            t.delete(at..at + 1).unwrap();
        }
        a.close_group();
        joins.push(t0.elapsed());
        assert!(a.undo().unwrap());
        let at = pos(&a, h[k]) + 4;
        let t0 = std::time::Instant::now();
        {
            let mut t = a.transact();
            t.insert_head(at, &[], InsertMarks::Exact(&[])).unwrap();
        }
        a.close_group();
        splits.push(t0.elapsed());
        assert!(a.undo().unwrap());
    }
    let _ = a.take_changes();
    let snap = a.snapshot();
    let t0 = std::time::Instant::now();
    let b = Doc::from_snapshot(PeerId::new(2).unwrap(), opts(), &snap).unwrap();
    let load = t0.elapsed();
    drop(b);
    eprintln!(
        "book {n}: move p50 {:?} p90 {:?}, its update {bytes} bytes, its undo p50 {:?}; typed p50 {:?} p90 {:?}; backspace p50 {:?} p90 {:?}; join p50 {:?} p90 {:?}; split p50 {:?} p90 {:?}; load {:?} ({} bytes)",
        p(&mut moves, 50),
        p(&mut moves, 90),
        p(&mut undos, 50),
        p(&mut typed, 50),
        p(&mut typed, 90),
        p(&mut back, 50),
        p(&mut back, 90),
        p(&mut joins, 50),
        p(&mut joins, 90),
        p(&mut splits, 50),
        p(&mut splits, 90),
        load,
        snap.len()
    );
}

/// A moved paragraph with many parts joined into it: a move of it, an unknowing move of a part.
#[test]
#[ignore]
fn costs_of_a_big_unit() {
    let n: usize = std::env::var("BOOK")
        .ok()
        .and_then(|x| x.parse().ok())
        .unwrap_or(10_000);
    let k: usize = std::env::var("PARTS")
        .ok()
        .and_then(|x| x.parse().ok())
        .unwrap_or(1_000);
    let (mut a, h) = book(n);
    // Join k paragraphs into paragraph 10.
    let t0 = std::time::Instant::now();
    for i in 0..k {
        let at = pos(&a, h[11 + i]);
        {
            let mut t = a.transact();
            t.delete(at..at + 1).unwrap();
        }
        a.close_group();
    }
    let join_all = t0.elapsed();
    let mut names = vec![h[10]];
    names.extend(h[11..11 + k].iter().copied());
    let t0 = std::time::Instant::now();
    {
        let mut t = a.transact();
        t.move_sections(&names, Destination::End).unwrap();
    }
    a.close_group();
    let mv = t0.elapsed();
    let mut b = Doc::from_snapshot(PeerId::new(2).unwrap(), opts(), &a.snapshot()).unwrap();
    // b moves one part alone (as one who had not seen the joins would), a imports it.
    {
        let mut t = b.transact();
        t.move_sections(&[h[11 + k / 2]], Destination::Before(h[5]))
            .unwrap();
    }
    b.close_group();
    let u = b.export_since(&a.version());
    let t0 = std::time::Instant::now();
    a.import(&u).unwrap();
    let imp = t0.elapsed();
    let at = pos(&a, h[10]) + 3;
    let t0 = std::time::Instant::now();
    {
        let mut t = a.transact();
        t.insert(at, "z", InsertMarks::Inherit).unwrap();
    }
    a.close_group();
    let key = t0.elapsed();
    let snap = a.snapshot();
    let t0 = std::time::Instant::now();
    let c = Doc::from_snapshot(PeerId::new(3).unwrap(), opts(), &snap).unwrap();
    let load = t0.elapsed();
    c.check_invariants().unwrap();
    eprintln!(
        "book {n}, a paragraph of {k} parts: {k} joins {join_all:?}; its move {mv:?}; an import of a part's move {imp:?}; a keystroke {key:?}; load {load:?} ({} bytes)",
        snap.len()
    );
}
