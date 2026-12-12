//! Probe of the revision of design C for format 4 (not part of the crate): causes, a deletion again,
//! releases by the releasing move's stamp. Prints; the design file quotes the lines.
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

/// The race (A moves the joined paragraph, D moves its first part alone), then the joiner undoes
/// the join and redoes it: the redo's deletion repeats the join (tag 17), so the link holds again.
#[test]
fn a_join_undone_and_redone_after_the_race() {
    for (pa, pd, typed) in [(1u64, 3u64, false), (3, 1, true), (1, 3, true)] {
        let (d0, h) = paragraphs(5, &["pp", "abc", "def", "qq", "rr"]);
        let (p, x, n) = (h[0], h[1], h[2]);
        let mut a = copy(&d0, pa);
        let mut b = copy(&d0, 4);
        let mut d = copy(&d0, pd);
        join_at(&mut b, n);
        take(&mut a, &b);
        mv_walk(&mut a, x, Destination::End);
        if typed {
            push_clock(&mut d, 30);
        }
        step(&mut d, |t| {
            t.move_sections(&[x], Destination::Before(p)).unwrap()
        });
        sync(&mut a, &mut d);
        sync(&mut b, &mut a);
        let race = texts(&b);
        assert!(b.undo().unwrap());
        let undone = texts(&b);
        assert!(b.redo().unwrap());
        let redone = texts(&b);
        sync(&mut a, &mut b);
        sync(&mut d, &mut a);
        println!(
            "AGAIN A{pa} D{pd} D-later {typed}: race {race:?}; join undone {undone:?}; redone {redone:?}; synced {:?} ({})",
            texts(&d),
            reload_check(&d)
        );
    }
}

/// A knowing move of a joined part alone (which cannot link it) takes out of force every link of
/// that part older than itself, also one made at the same time by a writer it had not seen.
#[test]
fn a_knowing_move_releases_older_links_it_had_not_seen() {
    for (pw, p1, p0) in [(40u64, 1u64, 2u64), (40, 2, 1)] {
        let (d0, h) = paragraphs(5, &["pp", "abc", "def", "qq", "rr"]);
        let (x, n, q) = (h[1], h[2], h[3]);
        let mut w = copy(&d0, pw);
        join_at(&mut w, n);
        let mut m1 = copy(&w, p1);
        mv_walk(&mut w, x, Destination::End);
        // M1 saw the join, not W's move: it moves the paragraph too (a link of its own).
        push_clock(&mut m1, 5);
        let m1_named = mv_walk(&mut m1, x, Destination::Before(q));
        // M0 saw W's move and not M1's: it moves the joined part alone, later than both.
        let mut m0 = copy(&w, p0);
        push_clock(&mut m0, 40);
        step(&mut m0, |t| {
            t.move_sections(&[n], Destination::Before(h[0])).unwrap()
        });
        let m0_made = texts(&m0);
        sync(&mut w, &mut m1);
        sync(&mut w, &mut m0);
        sync(&mut m1, &mut w);
        println!(
            "RELEASE W{pw} M1 {p1} M0 {p0}: M1 named {}, M0 made {m0_made:?}; synced {:?} ({})",
            m1_named.len(),
            texts(&w),
            reload_check(&w)
        );
    }
}

/// The bytes of format 4: a linked move with its cause, a redo's deletion again; both refused in
/// an input that says version 3.
#[test]
fn bytes_of_format_4_with_causes() {
    let (mut a, h) = paragraphs(5, &["pp", "abc", "def"]);
    let (x, n) = (h[1], h[2]);
    join_at(&mut a, n);
    let v = a.version();
    mv_walk(&mut a, x, Destination::Before(h[0]));
    let u = a.export_since(&v);
    println!(
        "FMT4 linked move with its cause ({} bytes): {}",
        u.len(),
        hex(&u)
    );
    let mut v3 = u.clone();
    v3[4] = 3;
    println!(
        "FMT4 the linked move as version 3: {:?}",
        doc(9).import(&v3).err()
    );
    // The join undone and redone: the redo deletes again, naming the join (tag 17).
    let (mut b, hb) = paragraphs(6, &["pp", "abc", "def"]);
    join_at(&mut b, hb[2]);
    assert!(b.undo().unwrap());
    let v = b.version();
    assert!(b.redo().unwrap());
    let u = b.export_since(&v);
    println!("FMT4 a redo of a join ({} bytes): {}", u.len(), hex(&u));
    let mut v3 = u.clone();
    v3[4] = 3;
    println!("FMT4 the redo as version 3: {:?}", doc(9).import(&v3).err());
    // A redo of a deletion of text only is tag 3, as in version 3.
    let (mut c, _) = paragraphs(7, &["pp", "abc"]);
    let at = c.len() - 1;
    step(&mut c, |t| t.delete(at..at + 1).unwrap());
    assert!(c.undo().unwrap());
    let v = c.version();
    assert!(c.redo().unwrap());
    let u = c.export_since(&v);
    println!(
        "FMT4 a redo of a deletion of text ({} bytes): {}",
        u.len(),
        hex(&u)
    );
}
