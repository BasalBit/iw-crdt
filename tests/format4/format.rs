//! Round 5 of design C (format 4): the named tests of the format the review found missing (S.5 (a)):
//! every refusal of tags 16 and 17 with the input refused whole, the three rules without effect,
//! version 1 to 3 input with either tag, version 3 input as v0.1.0 wrote it, and `Doc::follows`. Crafted bytes in the layout of
//! FORMAT.md version 4 (S.2). Only on a build with the design (it reads `Doc::follows`).
use iw_crdt::{Destination, Doc, DocId, DocOptions, Id, InsertMarks, PeerId, Unit};

fn opts() -> DocOptions {
    DocOptions {
        unit: Unit::Char,
        ..DocOptions::default()
    }
}
fn step(d: &mut Doc, f: impl FnOnce(&mut iw_crdt::Transaction<'_>)) {
    let mut t = d.transact();
    f(&mut t);
    drop(t);
    d.close_group();
}
fn copy(d: &Doc, p: u64) -> Doc {
    Doc::from_snapshot(PeerId::new(p).unwrap(), opts(), &d.snapshot()).unwrap()
}
fn texts(d: &Doc) -> Vec<String> {
    let mut out: Vec<String> = vec![String::new()];
    for c in d.chunks() {
        match c {
            iw_crdt::Chunk::Text { text, .. } => out.last_mut().unwrap().push_str(text),
            iw_crdt::Chunk::Embed { .. } => out.push(String::new()),
        }
    }
    if out[0].is_empty() {
        out.remove(0);
    }
    out
}
fn head_pos(d: &Doc, h: Id) -> usize {
    d.position_of(h).unwrap().pos
}

/// Operations of format 4 in bytes (FORMAT.md's layout: tag, peer index, counter, Lamport time, body).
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
        self.peers.iter().position(|x| *x == p).expect("listed") as u64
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
    fn op(&mut self, tag: u8, peer: u64, counter: u64, lamport: u64) {
        self.ops.push(tag);
        let i = self.peer(peer);
        self.vi(i);
        self.vi(counter);
        self.vi(lamport);
        self.n += 1;
    }
    /// A move (tag 13 when `linked` is `None`, else tag 16 with those places, causes and releases).
    #[allow(clippy::type_complexity)]
    fn mv(
        &mut self,
        peer: u64,
        counter: u64,
        lamport: u64,
        heads: &[Id],
        linked: Option<(&[(u64, Vec<Option<Id>>)], &[Option<Id>])>,
    ) {
        self.op(
            if linked.is_some() { 16 } else { 13 },
            peer,
            counter,
            lamport,
        );
        self.vi(heads.len() as u64);
        for h in heads {
            self.id(Some(*h));
        }
        self.vi(0); // prefix
        self.id(None); // gap
        self.id(None); // left
        self.id(None); // right
        if let Some((places, releases)) = linked {
            self.vi(places.len() as u64);
            for (place, causes) in places {
                self.vi(*place);
                self.vi(causes.len() as u64);
                for c in causes {
                    self.id(*c);
                }
            }
            self.vi(releases.len() as u64);
            for r in releases.iter() {
                self.id(*r);
            }
        }
    }
    /// A deletion of one range (tag 3 when `repeats` is `None`, else tag 17 naming them).
    fn del(
        &mut self,
        peer: u64,
        counter: u64,
        lamport: u64,
        from: Id,
        len: u64,
        repeats: Option<&[Option<Id>]>,
    ) {
        self.op(
            if repeats.is_some() { 17 } else { 3 },
            peer,
            counter,
            lamport,
        );
        self.vi(1);
        let i = self.peer(from.peer.get());
        self.vi(i);
        self.vi(from.counter);
        self.vi(len);
        if let Some(rs) = repeats {
            self.vi(rs.len() as u64);
            for r in rs {
                self.id(*r);
            }
        }
    }
    fn bytes(&self, version: u64) -> Vec<u8> {
        let mut out = b"RTCU".to_vec();
        let mut w = Craft::new(&[]);
        w.vi(version);
        out.extend(w.ops);
        out.extend(7u64.to_le_bytes());
        let mut w = Craft::new(&[]);
        w.vi(0);
        w.vi(0);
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

/// Peer 8's P "abc" (head at counter 0, text 1 to 3), J "def" (head 4, text 5 to 7), Q "qq" (head
/// 8, text 9 and 10), then J joined into P (the deletion of J's head at counter 11).
fn base() -> (Doc, Id, Id, Id, Id) {
    let mut d = Doc::new(PeerId::new(8).unwrap(), DocId::new(7), opts());
    let (p, j, q);
    {
        let mut t = d.transact();
        p = t.insert_head(0, &[], InsertMarks::Exact(&[])).unwrap();
        t.insert(1, "abc", InsertMarks::Exact(&[])).unwrap();
        j = t.insert_head(4, &[], InsertMarks::Exact(&[])).unwrap();
        t.insert(5, "def", InsertMarks::Exact(&[])).unwrap();
        q = t.insert_head(8, &[], InsertMarks::Exact(&[])).unwrap();
        t.insert(9, "qq", InsertMarks::Exact(&[])).unwrap();
    }
    d.close_group();
    let at = head_pos(&d, j);
    step(&mut d, |t| t.delete(at..at + 1).unwrap());
    d.clear_undo();
    let pe = PeerId::new(8).unwrap();
    assert_eq!((p, j, q), (Id::new(pe, 0), Id::new(pe, 4), Id::new(pe, 8)));
    (d, p, j, q, Id::new(pe, 11))
}

fn refused(d: &Doc, bytes: &[u8], want: &str) {
    let mut c = copy(d, 5);
    let before = c.snapshot();
    let e = c.import(bytes).unwrap_err();
    let s = format!("{e}");
    println!("{want}: {s}");
    assert!(s.contains(want), "{s}");
    assert_eq!(c.snapshot(), before, "a refused input changed the document");
}

/// S.2's eleven refusals of tags 16 and 17 and the two of version 1 to 3 (each tag in versions 1,
/// 2 and 3), each with a valid deletion of "a" before it in the same input: the input is refused
/// whole, with the sentence and the byte it names, and the document is unchanged.
#[test]
fn every_refusal_of_tags_16_and_17_refuses_the_input_whole() {
    let (d, p, j, q, _del) = base();
    let pe = PeerId::new(8).unwrap();
    let a = Id::new(pe, 1);
    type Places = Vec<(u64, Vec<Option<Id>>)>;
    let cases: Vec<(&str, Places, Vec<Option<Id>>, Vec<Id>)> = vec![
        (
            "a linked place that is no later head of the move",
            vec![(0, vec![Some(j)])],
            vec![],
            vec![p, j],
        ),
        (
            "a linked place that is no later head of the move",
            vec![(2, vec![Some(j)])],
            vec![],
            vec![p, j],
        ),
        (
            "linked places that do not ascend",
            vec![(2, vec![Some(q)]), (1, vec![Some(j)])],
            vec![],
            vec![p, j, q],
        ),
        (
            "linked places that do not ascend",
            vec![(1, vec![Some(j)]), (1, vec![Some(j)])],
            vec![],
            vec![p, j, q],
        ),
        (
            "a link without a cause",
            vec![(1, vec![])],
            vec![],
            vec![p, j],
        ),
        (
            "a cause that is none",
            vec![(1, vec![None])],
            vec![],
            vec![p, j],
        ),
        (
            "a cause named twice",
            vec![(1, vec![Some(j), Some(j)])],
            vec![],
            vec![p, j],
        ),
        (
            "a released choice that is none",
            vec![],
            vec![None],
            vec![p, j],
        ),
        (
            "a choice released twice",
            vec![],
            vec![Some(a), Some(a)],
            vec![p, j],
        ),
        (
            "a linked move that links and releases nothing",
            vec![],
            vec![],
            vec![p, j],
        ),
    ];
    for (want, places, rel, heads) in cases {
        let mut c = Craft::new(&[8, 9]);
        c.del(9, 0, 50, a, 1, None);
        c.mv(9, 1, 100, &heads, Some((&places, &rel)));
        refused(&d, &c.bytes(4), want);
    }
    for (want, reps) in [
        ("a deletion again that repeats nothing", vec![]),
        ("a repeated deletion that is none", vec![None]),
        (
            "a deletion repeated twice",
            vec![Some(Id::new(PeerId::new(9).unwrap(), 0)); 2],
        ),
    ] {
        let mut c = Craft::new(&[8, 9]);
        c.del(9, 0, 50, a, 1, None);
        c.del(9, 1, 51, Id::new(pe, 2), 1, Some(&reps));
        refused(&d, &c.bytes(4), want);
    }
    for v in 1..=3 {
        let mut c = Craft::new(&[8, 9]);
        c.del(9, 0, 50, a, 1, None);
        c.mv(9, 1, 100, &[p, j], Some((&[(1, vec![Some(j)])], &[])));
        println!("version {v}:");
        refused(&d, &c.bytes(v), "a linked move in format version 1 to 3");
        let mut c = Craft::new(&[8, 9]);
        c.del(9, 0, 50, a, 1, None);
        c.del(
            9,
            1,
            51,
            Id::new(pe, 2),
            1,
            Some(&[Some(Id::new(PeerId::new(9).unwrap(), 0))]),
        );
        refused(&d, &c.bytes(v), "a deletion again in format version 1 to 3");
    }
}

/// S.2's three rules without effect, each against the same input without what has no effect:
/// a cause that is neither the head nor a deletion hides nothing (the head follows nothing, the
/// document is the tag 13 move's); a repeated id that is no deletion of the same writer at a
/// smaller counter repeats nothing (the tag 17 is the tag 3); a released id that names no linked
/// choice releases nothing (the tag 16 is the tag 13). And the controls: with the join's deletion
/// as the cause the head follows P.
#[test]
fn what_has_no_effect_changes_nothing() {
    let (d, p, j, _q, del) = base();
    let pe = PeerId::new(8).unwrap();
    let a = Id::new(pe, 1);
    let with = |c: &Craft| {
        let mut x = copy(&d, 5);
        x.import(&c.bytes(4)).unwrap();
        x.check_invariants().unwrap();
        x
    };
    // The plain move, then the same with a cause that hides nothing, and the control.
    let mut c13 = Craft::new(&[8, 9]);
    c13.mv(9, 0, 100, &[p, j], None);
    let plain = with(&c13);
    for (what, cause, follows) in [
        ("a character", a, None),
        ("P's head", p, None),
        ("the join's deletion", del, Some(p)),
    ] {
        let mut c = Craft::new(&[8, 9]);
        c.mv(9, 0, 100, &[p, j], Some((&[(1, vec![Some(cause)])], &[])));
        let x = with(&c);
        println!(
            "cause {what}: {:?}, J follows {:?}",
            texts(&x),
            x.follows(j)
        );
        assert_eq!(x.follows(j), follows, "cause {what}");
        if follows.is_none() {
            assert_eq!(texts(&x), texts(&plain), "cause {what}");
        }
        assert_eq!(x.follows(p), None);
        assert_eq!(x.follows(a), None);
    }
    // A release of an id that is no linked choice.
    let mut c = Craft::new(&[8, 9]);
    c.mv(
        9,
        0,
        100,
        &[p, j],
        Some((&[], &[Some(a), Some(Id::new(pe, 11))])),
    );
    let x = with(&c);
    assert_eq!(texts(&x), texts(&plain));
    assert_eq!(x.follows(j), None);
    // A deletion again whose repeated id is no deletion of its writer at a smaller counter: a
    // character, another writer's deletion (the join), and its own deletion at a larger counter.
    let mut c3 = Craft::new(&[8, 9]);
    c3.del(9, 0, 50, Id::new(pe, 2), 1, None);
    let as3 = with(&c3);
    for rep in [a, del, Id::new(PeerId::new(9).unwrap(), 5)] {
        let mut c = Craft::new(&[8, 9]);
        c.del(9, 0, 50, Id::new(pe, 2), 1, Some(&[Some(rep)]));
        let x = with(&c);
        assert_eq!(texts(&x), texts(&as3));
    }
    println!(
        "no effect: plain {:?}, tag 3 {:?}",
        texts(&plain),
        texts(&as3)
    );
}

/// `Doc::follows`: the head whose key's positions the head's key takes while a link is in force,
/// else `None` (no link, a shown head, an element that is no head). A local move links J (A saw
/// the join): J follows P; the move undone, J follows nothing; redone, P again; the join undone by
/// its writer elsewhere (J shown), nothing; B's split of P made at the same time as the move (CONC),
/// the half B cut.
#[test]
fn follows_names_the_target_while_a_link_is_in_force() {
    let (d, p, j, q, _del) = base();
    let mut a = copy(&d, 2);
    step(&mut a, |t| {
        t.move_sections(&[p, j], Destination::End).unwrap()
    });
    assert_eq!(a.follows(j), Some(p));
    assert_eq!(a.follows(p), None);
    assert_eq!(a.follows(q), None);
    assert_eq!(a.follows(Id::new(PeerId::new(8).unwrap(), 1)), None);
    assert_eq!(a.follows(Id::new(PeerId::new(77).unwrap(), 1)), None);
    a.undo().unwrap();
    assert_eq!(a.follows(j), None);
    a.redo().unwrap();
    assert_eq!(a.follows(j), Some(p));
    // B splits P after "a" at the same time as A's move: J follows the half B cut.
    let mut b = copy(&d, 3);
    let v = b.version();
    let at = head_pos(&b, p) + 2;
    let mut half = None;
    step(&mut b, |t| {
        half = Some(t.insert_head(at, &[], InsertMarks::Exact(&[])).unwrap());
    });
    let mut a2 = copy(&a, 4);
    a2.import(&b.export_since(&v)).unwrap();
    println!(
        "CONC: {:?}, J follows {:?} (P {p:?}, the half {half:?})",
        texts(&a2),
        a2.follows(j)
    );
    assert_eq!(a2.follows(j), half);
    // The join undone by its writer (J's head shown again): J follows nothing.
    let mut w = Doc::new(PeerId::new(8).unwrap(), DocId::new(7), opts());
    let (wp, wj);
    {
        let mut t = w.transact();
        wp = t.insert_head(0, &[], InsertMarks::Exact(&[])).unwrap();
        t.insert(1, "abc", InsertMarks::Exact(&[])).unwrap();
        wj = t.insert_head(4, &[], InsertMarks::Exact(&[])).unwrap();
        t.insert(5, "def", InsertMarks::Exact(&[])).unwrap();
    }
    w.close_group();
    let at = head_pos(&w, wj);
    step(&mut w, |t| t.delete(at..at + 1).unwrap());
    let vj = w.version();
    let mut a4 = copy(&w, 2);
    step(&mut a4, |t| {
        t.move_sections(&[wp, wj], Destination::End).unwrap()
    });
    assert_eq!(a4.follows(wj), Some(wp));
    w.undo().unwrap();
    a4.import(&w.export_since(&vj)).unwrap();
    println!(
        "the join undone: {:?}, J follows {:?}",
        texts(&a4),
        a4.follows(wj)
    );
    assert_eq!(a4.follows(wj), None);
}

/// The placement rule of a head made after a follower's text (S.1): its operation carries the
/// positions of the key the section before it shows, which for a follower is the followed key (its
/// target's positions), so it is shown right after the follower and follows nothing itself. When
/// the link stops holding (the join undone by its writer), the follower goes back to its own key
/// and the new section keeps the positions its operation carries.
#[test]
fn a_head_made_after_a_followers_text_carries_the_followed_positions_and_follows_nothing() {
    let mut w = Doc::new(PeerId::new(8).unwrap(), DocId::new(7), opts());
    let (p, j);
    {
        let mut t = w.transact();
        let z = t.insert_head(0, &[], InsertMarks::Exact(&[])).unwrap();
        t.insert(1, "zz", InsertMarks::Exact(&[])).unwrap();
        p = t.insert_head(3, &[], InsertMarks::Exact(&[])).unwrap();
        t.insert(4, "abc", InsertMarks::Exact(&[])).unwrap();
        j = t.insert_head(7, &[], InsertMarks::Exact(&[])).unwrap();
        t.insert(8, "def", InsertMarks::Exact(&[])).unwrap();
        let q = t.insert_head(11, &[], InsertMarks::Exact(&[])).unwrap();
        t.insert(12, "qq", InsertMarks::Exact(&[])).unwrap();
        let _ = (z, q);
    }
    w.close_group();
    let at = head_pos(&w, j);
    step(&mut w, |t| t.delete(at..at + 1).unwrap());
    let v1 = w.version();
    let mut a = copy(&w, 2);
    step(&mut a, |t| {
        t.move_sections(&[p, j], Destination::End).unwrap()
    });
    assert_eq!(a.follows(j), Some(p));
    let saw = texts(&a);
    let at = texts(&a)
        .iter()
        .take_while(|s| !s.ends_with("def"))
        .map(|s| s.chars().count() + 1)
        .sum::<usize>()
        + texts(&a)
            .iter()
            .find(|s| s.ends_with("def"))
            .unwrap()
            .chars()
            .count();
    let mut x = None;
    step(&mut a, |t| {
        x = Some(t.insert_head(at + 1, &[], InsertMarks::Exact(&[])).unwrap());
        t.insert(at + 2, "X", InsertMarks::Exact(&[])).unwrap();
    });
    let x = x.unwrap();
    let got = texts(&a);
    println!(
        "saw {saw:?}; enter after f and X: {got:?}; X follows {:?}",
        a.follows(x)
    );
    let k = saw.iter().position(|s| s.ends_with("def")).unwrap();
    let mut want = saw.clone();
    want.insert(k + 1, "X".into());
    assert_eq!(got, want);
    assert_eq!(a.follows(x), None);
    let va = a.version();
    w.undo().unwrap();
    a.import(&w.export_since(&v1)).unwrap();
    w.import(&a.export_since(&v1)).unwrap();
    let _ = va;
    println!(
        "the join undone: {:?} (writer {:?}); J follows {:?}, X {:?}",
        texts(&a),
        texts(&w),
        a.follows(j),
        a.follows(x)
    );
    assert_eq!(texts(&a), texts(&w));
    assert_eq!(a.follows(j), None);
    assert_eq!(a.follows(x), None);
}

/// Version 3 input, as v0.1.0 wrote it (its test `r12rev7_v3.rs` printed these bytes): a snapshot of
/// peer 8's P "abc", J "def", Q "qq", R "rr"; W joins J into P (U1); A, who saw the join, moves P
/// with J to the end (U2, a tag 13: version 3 has no link); C, who had not seen the join, types "ss"
/// at the end of R and moves J alone before Q (U3, the later move); W undoes and redoes the join (U4,
/// the redo a tag 3); and v0.1.0's snapshot after all four (SX).
const V3_S0: &str = concat!(
    "5254435303070000000000000000000108080c0000010000000000000001000102010000000000036162630c00040501",
    "0300000000000001000506010400000000036465660c00080901070000000000000100090a0108000000000271710c00",
    "0b0c010a00000000000001000c0d010b00000000027272600f56ea"
);
const V3_U1: &str = concat!("525443550307000000000000000000020208010300000f01010401");
const V3_U2: &str = concat!("525443550307000000000000000000020308010d000010020200020400000000");
const V3_U3: &str = concat!(
    "525443550307000000000000000000020408020100000f020d000000000273730d0002110102040002080000"
);
const V3_U4: &str =
    concat!("5254435503070000000000000000000202080207000110010001010300021101010401");
const V3_SX: &str = concat!(
    "52544353030700000000000000000004080203040e0c0000010000000000000001000102010000000000036162630c00",
    "0405010300000000000001000506010400000000036465660c00080901070000000000000100090a0108000000000271",
    "710c000b0c010a00000000000001000c0d010b000000000272720301000f010004010d02001002010001040000000001",
    "03000f010d000000000273730d030211010104000108000007010110010001010301021101000401127e2d58"
);

fn unhex(s: &str) -> Vec<u8> {
    (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap())
        .collect()
}

/// S.7: "An input of version 1, 2 or 3 is read as written ... every rule below reads it as version
/// 3 did." The version 3 input above, read by this build in both orders, from its snapshot and as
/// v0.1.0's own snapshot, ends as v0.1.0 read it: the race of format 3, the paragraph at two places
/// (`def` before `qq`, `abc` at the end). This build writes version 4, and the same history made on
/// it (A's move a tag 16 that links J, the redo a tag 17) keeps the paragraph whole: the difference
/// is the input's, never the reader's.
#[test]
fn version_3_input_reads_as_version_3_did() {
    let want: Vec<String> = ["def", "qq", "rrss", "abc"]
        .iter()
        .map(|s| s.to_string())
        .collect();
    let s0 = unhex(V3_S0);
    let ups: Vec<Vec<u8>> = [V3_U1, V3_U2, V3_U3, V3_U4]
        .iter()
        .map(|h| unhex(h))
        .collect();
    for u in &ups {
        assert_eq!(u[4], 3, "version 3 bytes");
    }
    let load = |s: &[u8], p: u64| Doc::from_snapshot(PeerId::new(p).unwrap(), opts(), s).unwrap();
    let mut x = load(&s0, 5);
    for u in &ups {
        x.import(u).unwrap();
    }
    let mut y = load(&s0, 6);
    for u in ups.iter().rev() {
        y.import(u).unwrap();
    }
    let mut z = load(&s0, 7);
    let refs: Vec<&[u8]> = ups.iter().map(|u| u.as_slice()).collect();
    z.import_batch(&refs).unwrap();
    let sx = load(&unhex(V3_SX), 8);
    let r = copy(&x, 9);
    for (name, d) in [
        ("in order", &x),
        ("reversed", &y),
        ("in one", &z),
        ("v0.1.0's snapshot", &sx),
        ("reloaded", &r),
    ] {
        d.check_invariants().unwrap();
        assert_eq!(texts(d), want, "{name}");
    }
    // The same history on this build (version 4).
    let d = load(&s0, 8);
    let ids: Vec<Id> = {
        let mut hs = Vec::new();
        for c in d.chunks() {
            if let iw_crdt::Chunk::Embed { id, .. } = c {
                hs.push(id);
            }
        }
        hs
    };
    let (p, j, q) = (ids[0], ids[1], ids[2]);
    let s0 = d.snapshot();
    let v0 = d.version();
    let mut w = load(&s0, 2);
    let at = head_pos(&w, j);
    step(&mut w, |t| t.delete(at..at + 1).unwrap());
    let u1 = w.export_since(&v0);
    let v1 = w.version();
    let mut a = load(&s0, 3);
    a.import(&u1).unwrap();
    step(&mut a, |t| {
        t.move_sections(&[p, j], Destination::End).unwrap()
    });
    let u2 = a.export_since(&v1);
    let mut c = load(&s0, 4);
    let e = c.len();
    step(&mut c, |t| {
        t.insert(e, "ss", InsertMarks::Exact(&[])).unwrap()
    });
    step(&mut c, |t| {
        t.move_sections(&[j], Destination::Before(q)).unwrap()
    });
    let u3 = c.export_since(&v0);
    w.undo().unwrap();
    w.redo().unwrap();
    let u4 = w.export_since(&v1);
    let mut x4 = load(&s0, 5);
    for u in [&u1, &u2, &u3, &u4] {
        assert_eq!(u[4], 4, "this build writes version 4");
        x4.import(u).unwrap();
    }
    let mut y4 = load(&s0, 6);
    for u in [&u4, &u3, &u2, &u1] {
        y4.import(u).unwrap();
    }
    println!(
        "version 3 input: {:?}; the same history written by this build: {:?} / {:?}; J follows {:?}",
        texts(&x),
        texts(&x4),
        texts(&y4),
        x4.follows(j)
    );
    assert_eq!(texts(&x4), texts(&y4));
    assert_eq!(
        texts(&x4),
        vec!["qq".to_string(), "rrss".into(), "abcdef".into()]
    );
    assert_eq!(x4.follows(j), Some(p));
    assert_eq!(x.follows(j), None);
}
