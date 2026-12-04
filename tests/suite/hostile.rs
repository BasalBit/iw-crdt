//! Input nobody of this crate made: bytes put together by hand, mutated
//! updates, and well-formed operations no writer makes. Nothing panics,
//! nothing is integrated half, and what is refused changes nothing.

use iw_crdt::{
    Doc, DocId, DocOptions, Error, Id, InsertMarks, LimitKind, PeerId, Unit, Value, VersionVector,
};

use super::rng::Rng;

fn new_doc(peer: u64) -> Doc {
    Doc::new(
        PeerId::new(peer).unwrap(),
        DocId::new(5),
        DocOptions {
            unit: Unit::Char,
            ..DocOptions::default()
        },
    )
}

/// A writer of raw bytes in the format of FORMAT.md.
struct Raw {
    strings: Vec<String>,
    peers: Vec<u64>,
    ops: u64,
    body: Vec<u8>,
}

impl Raw {
    fn new() -> Raw {
        Raw {
            strings: Vec::new(),
            peers: Vec::new(),
            ops: 0,
            body: Vec::new(),
        }
    }
    fn vi(v: u64, out: &mut Vec<u8>) {
        let mut v = v;
        while v >= 0x80 {
            out.push(v as u8 | 0x80);
            v >>= 7;
        }
        out.push(v as u8);
    }
    fn peer(&mut self, p: u64) -> u64 {
        if let Some(i) = self.peers.iter().position(|x| *x == p) {
            return i as u64;
        }
        self.peers.push(p);
        self.peers.len() as u64 - 1
    }
    fn head(&mut self, tag: u8, peer: u64, counter: u64, lamport: u64) {
        let p = self.peer(peer);
        self.body.push(tag);
        Self::vi(p, &mut self.body);
        Self::vi(counter, &mut self.body);
        Self::vi(lamport, &mut self.body);
    }
    fn id(&mut self, id: Option<(u64, u64)>) {
        match id {
            None => Self::vi(0, &mut self.body),
            Some((p, c)) => {
                let p = self.peer(p) + 1;
                Self::vi(p, &mut self.body);
                Self::vi(c, &mut self.body);
            }
        }
    }
    /// A text insertion.
    fn text(
        &mut self,
        at: (u64, u64),
        lamport: u64,
        left: Option<(u64, u64)>,
        right: Option<(u64, u64)>,
        text: &str,
    ) {
        self.ops += 1;
        self.head(1, at.0, at.1, lamport);
        self.id(left);
        self.id(right);
        self.id(right);
        Self::vi(0, &mut self.body); // vv
        Self::vi(0, &mut self.body); // marks
        Self::vi(text.len() as u64, &mut self.body);
        self.body.extend_from_slice(text.as_bytes());
    }
    fn delete(&mut self, at: (u64, u64), lamport: u64, ranges: &[((u64, u64), u64)]) {
        self.ops += 1;
        self.head(3, at.0, at.1, lamport);
        Self::vi(ranges.len() as u64, &mut self.body);
        for ((p, c), len) in ranges {
            let p = self.peer(*p);
            Self::vi(p, &mut self.body);
            Self::vi(*c, &mut self.body);
            Self::vi(*len, &mut self.body);
        }
    }
    fn mark(&mut self, at: (u64, u64), lamport: u64, key: &str, range: ((u64, u64), u64)) {
        self.ops += 1;
        self.head(4, at.0, at.1, lamport);
        let k = self.strings.len() as u64;
        self.strings.push(key.to_string());
        Self::vi(k, &mut self.body);
        self.body.push(2); // true
        self.body.push(2); // After
        Self::vi(0, &mut self.body); // vv
        Self::vi(1, &mut self.body);
        let p = self.peer(range.0.0);
        Self::vi(p, &mut self.body);
        Self::vi(range.0.1, &mut self.body);
        Self::vi(range.1, &mut self.body);
    }
    fn raw(&self) -> Vec<u8> {
        let mut out = b"RTCU".to_vec();
        Self::vi(1, &mut out);
        out.extend_from_slice(&5u64.to_le_bytes());
        Self::vi(0, &mut out);
        Self::vi(self.strings.len() as u64, &mut out);
        for s in &self.strings {
            Self::vi(s.len() as u64, &mut out);
            out.extend_from_slice(s.as_bytes());
        }
        Self::vi(self.peers.len() as u64, &mut out);
        for p in &self.peers {
            Self::vi(*p, &mut out);
        }
        Self::vi(self.ops, &mut out);
        out.extend_from_slice(&self.body);
        out
    }
}

#[test]
fn a_hand_written_update_is_read() {
    let mut r = Raw::new();
    r.text((1, 0), 1, None, None, "ab");
    r.text((2, 0), 2, Some((1, 1)), None, "c");
    r.delete((1, 2), 3, &[((1, 0), 1)]);
    let mut d = new_doc(9);
    d.import(&r.raw()).unwrap();
    assert_eq!(d.text(), "bc");
    assert_eq!(d.pending().ops, 0);
    d.check_invariants().unwrap();
}

/// An operation with origins no writer of this crate makes
/// (its left origin is where the list starts although its right origin was
/// typed after something else) must not fork replicas: it is inert on every
/// one, whatever the order it arrives in.
#[test]
fn crafted_origins_do_not_fork() {
    // [A, B]: B (peer 2) was typed after A (peer 1), origins (A, end).
    let mut base = Raw::new();
    base.text((1, 0), 1, None, None, "A");
    base.text((2, 0), 2, Some((1, 0)), None, "B");
    let base = base.raw();
    // y (peer 3), typed after A without having seen B: origins (A, end).
    let mut y = Raw::new();
    y.text((3, 0), 2, Some((1, 0)), None, "y");
    let y = y.raw();
    // x (crafted, peer 4): origins (start, B), as if A did not exist.
    let mut x = Raw::new();
    x.text((4, 0), 2, None, Some((2, 0)), "x");
    let x = x.raw();
    let orders: [[&[u8]; 2]; 2] = [[&x, &y], [&y, &x]];
    let mut seen: Vec<String> = Vec::new();
    for order in orders {
        let mut d = new_doc(9);
        d.import(&base).unwrap();
        for u in order {
            d.import(u).unwrap();
            d.check_invariants().unwrap();
        }
        seen.push(d.text());
    }
    assert_eq!(seen[0], seen[1], "crafted origins forked replicas");
    assert!(!seen[0].contains('x'), "inert");
}

/// Random well-formed operations with random (existing) origins, in two
/// random orders: the replicas agree or the operations were refused.
#[test]
fn random_crafted_origins_converge() {
    let mut rng = Rng::new(3);
    for round in 0..300u64 {
        let mut ops: Vec<Vec<u8>> = Vec::new();
        let mut made: Vec<(u64, u64)> = Vec::new();
        // Honest texts of three peers, then crafted ones of a fourth.
        for k in 0..6u64 {
            let peer = 1 + k % 3;
            let left = if made.is_empty() || rng.chance(0.3) {
                None
            } else {
                Some(made[rng.below(made.len())])
            };
            let mut r = Raw::new();
            let counter = made.iter().filter(|m| m.0 == peer).count() as u64;
            r.text((peer, counter), 1 + k, left, None, "h");
            made.push((peer, counter));
            ops.push(r.raw());
        }
        // Crafted ops with any origins among `made` (and none).
        for k in 0..4u64 {
            let l = if rng.chance(0.3) {
                None
            } else {
                Some(made[rng.below(made.len())])
            };
            let r0 = if rng.chance(0.3) {
                None
            } else {
                Some(made[rng.below(made.len())])
            };
            let mut r = Raw::new();
            r.text((9, k), 50 + k, l, r0, "c");
            ops.push(r.raw());
        }
        // Deliver in two random orders. Peers' own orders are kept by pending.
        let mut results = Vec::new();
        for seed in 0..2u64 {
            let mut d = new_doc(99);
            let mut order: Vec<usize> = (0..ops.len()).collect();
            let mut rr = Rng::new(round * 7 + seed);
            for k in (1..order.len()).rev() {
                order.swap(k, rr.below(k + 1));
            }
            for i in order {
                d.import(&ops[i]).unwrap();
                d.check_invariants().unwrap();
            }
            results.push((d.text(), d.pending().ops));
        }
        assert_eq!(results[0], results[1], "round {round}");
    }
}

/// A mark operation's direct set with a range over half the document, then
/// text typed by others after a huge number of deletions of one character:
/// the count per character is wider than sixteen bits.
#[test]
fn sixty_six_thousand_deletions_of_one_character() {
    let mut a = new_doc(1);
    a.transact().insert(0, "x", InsertMarks::Inherit).unwrap();
    let mut deletes = Raw::new();
    let n = 66_000u64;
    for i in 0..n {
        deletes.delete((2, i), 2 + i, &[((1, 0), 1)]);
    }
    let mut d = new_doc(3);
    d.import(&a.export_since(&VersionVector::new())).unwrap();
    d.import(&deletes.raw()).unwrap();
    assert_eq!(d.text(), "");
    d.check_invariants().unwrap();
}

/// Lamport times near the cap: what is read is integrated or refused whole,
/// and an honest replica that had one goes on writing.
#[test]
fn a_lamport_time_at_the_cap_does_not_stop_anyone() {
    let cap = (1u64 << 53) - 1;
    let mut r = Raw::new();
    r.text((1, 0), cap - 1, None, None, "a");
    let mut d = new_doc(9);
    d.import(&r.raw()).unwrap();
    d.transact().insert(1, "bcd", InsertMarks::Inherit).unwrap();
    d.transact().delete(0..1).unwrap();
    d.transact().insert(0, "zz", InsertMarks::Inherit).unwrap();
    let u = d.export_since(&VersionVector::new());
    let mut e = new_doc(8);
    e.import(&r.raw()).unwrap();
    e.import(&u).unwrap();
    assert_eq!(e.text(), d.text());
    // One past the cap is refused whole.
    let mut over = Raw::new();
    over.text((1, 1), cap, Some((1, 0)), None, "bb");
    assert!(d.import(&over.raw()).is_err());
}

/// Mark operations over the whole text: the pieces share one set per
/// operation, whatever the number of pieces (README, "Limits").
#[test]
fn marks_over_everything_share_their_sets() {
    let mut a = new_doc(1);
    let mut rng = Rng::new(9);
    for _ in 0..100 {
        let at = rng.between(0, a.len());
        a.transact().insert(at, "ab", InsertMarks::Inherit).unwrap();
        a.close_group();
        if a.len() > 4 {
            let p = rng.below(a.len() - 1);
            a.transact()
                .insert_embed(p, &[], InsertMarks::Exact(&[]))
                .unwrap();
        }
    }
    let pieces = a.stats().pieces as u64;
    let top = a.version().get(PeerId::new(1).unwrap());
    let mut d = new_doc(3);
    d.import(&a.export_since(&VersionVector::new())).unwrap();
    let mut r = Raw::new();
    for k in 0..200u64 {
        r.mark((2, k), 1000 + k, "bold", ((1, 0), top));
    }
    d.import(&r.raw()).unwrap();
    assert!(pieces > 100);
    let s = d.stats();
    assert!(s.overlay_nodes as u64 <= 1_000, "{s:?}");
    d.check_invariants().unwrap();
}

/// Counts and lengths that ask for terabytes are refused before anything is
/// allocated for them, and what is left of the
/// input is never read past its end.
#[test]
fn counts_and_lengths_past_the_input_are_refused() {
    let mut r = Raw::new();
    r.text((1, 0), 1, None, None, "ab");
    let good = r.raw();
    // The op count said to be a hundred million.
    let mut bytes = b"RTCU".to_vec();
    Raw::vi(1, &mut bytes);
    bytes.extend_from_slice(&5u64.to_le_bytes());
    Raw::vi(0, &mut bytes);
    Raw::vi(1, &mut bytes);
    bytes.push(200);
    bytes.extend_from_slice(&[0xff; 8]);
    let mut d = new_doc(9);
    assert!(d.import(&bytes).is_err());
    assert!(d.import(&bytes[..bytes.len() - 1]).is_err());
    for cut in 0..good.len() {
        let _ = d.import(&good[..cut]);
    }
    assert_eq!(d.len(), 0);
    d.check_invariants().unwrap();
    d.import(&good).unwrap();
    // Limits.
    let opts = DocOptions {
        limits: iw_crdt::Limits {
            max_string_bytes: 4,
            ..Default::default()
        },
        ..DocOptions::default()
    };
    let mut small = Doc::new(PeerId::new(7).unwrap(), DocId::new(5), opts);
    let mut long = Raw::new();
    long.text((1, 0), 1, None, None, "abcdef");
    assert_eq!(
        small.import(&long.raw()).unwrap_err(),
        Error::Limit(LimitKind::StringBytes)
    );
    assert_eq!(
        small
            .transact()
            .insert(0, "abcdefgh", InsertMarks::Exact(&[]))
            .unwrap_err(),
        Error::Limit(LimitKind::StringBytes)
    );
}

/// Operations waiting are bounded and never part of an export.
#[test]
fn what_waits_is_bounded_and_not_exported() {
    let opts = DocOptions {
        limits: iw_crdt::Limits {
            max_pending_ops: 3,
            ..Default::default()
        },
        ..DocOptions::default()
    };
    let mut d = Doc::new(PeerId::new(9).unwrap(), DocId::new(5), opts);
    let mut r = Raw::new();
    for k in 0..3u64 {
        // Each waits for a counter nobody has.
        r.text((10 + k, 5), 10, Some((1, 100)), None, "w");
    }
    d.import(&r.raw()).unwrap();
    assert_eq!(d.pending().ops, 3);
    let mut more = Raw::new();
    more.text((20, 9), 10, Some((1, 100)), None, "w");
    assert!(matches!(
        d.import(&more.raw()),
        Err(Error::Limit(LimitKind::PendingOps))
    ));
    assert_eq!(d.pending().ops, 3);
    let e = d.export_since(&VersionVector::new());
    let mut f = new_doc(7);
    f.import(&e).unwrap();
    assert_eq!(f.pending().ops, 0);
    assert_eq!(f.len(), 0);
    d.check_invariants().unwrap();
}

fn limited(max_pending_ops: usize, peer: u64, snapshot: &[u8]) -> Doc {
    let opts = DocOptions {
        limits: iw_crdt::Limits {
            max_pending_ops,
            ..Default::default()
        },
        ..DocOptions::default()
    };
    Doc::from_snapshot(PeerId::new(peer).unwrap(), opts, snapshot).unwrap()
}

fn typed(d: &mut Doc, at: usize, s: &str) {
    d.transact().insert(at, s, InsertMarks::Exact(&[])).unwrap();
    d.close_group();
}

/// An operation an import drops (one that differs from what was integrated of its id meanwhile:
/// here an operation of a forked writer that waited and was woken by the same input) leaves the
/// operations of the input that need its counters waiting, as if it had never come: they are
/// counted in `Imported::pending`, and kept only within the limits and never under
/// `RejectIfPending` (otherwise an update that holds them brings them again). They waited
/// outside the limits and uncounted: a replica that allowed two waiting operations held ten, its
/// import saying that none waited, and a server's import that refuses anything that would wait
/// left ten waiting.
#[test]
fn what_a_dropped_operation_leaves_waiting_is_counted_and_bounded() {
    // Peer 10 writes "hello", then goes on from it twice (two writers with one id): "www" after
    // peer 2's "Q", and "XXXXXXXXXX" after "he". Peer 11 types ten characters after the Xs, each
    // an operation of its own, each needing the last X (10@14).
    let mut base = new_doc(10);
    typed(&mut base, 0, "hello");
    let (s0, v0) = (base.snapshot(), base.version());
    let mut q = limited(100, 2, &s0);
    typed(&mut q, 5, "Q");
    let uq = q.export_since(&v0);
    let mut w = limited(100, 10, &s0);
    w.import(&uq).unwrap();
    let vw = w.version();
    typed(&mut w, 6, "www");
    let uw = w.export_since(&vw); // 10@5..8, after 2@0: it waits where "Q" has not come
    let mut x = limited(100, 10, &s0);
    typed(&mut x, 2, "XXXXXXXXXX");
    let ux = x.export_since(&v0); // 10@5..15
    let mut y = limited(100, 11, &s0);
    y.import(&ux).unwrap();
    let vy = y.version();
    for _ in 0..10 {
        typed(&mut y, 12, "y");
    }
    let uy = y.export_since(&vy);
    assert_eq!(
        iw_crdt::update_info(&uy, &Default::default())
            .unwrap()
            .operations,
        10
    );
    // One update of "Q", the Xs and the ys, in that order, as a replica that took them so
    // exports it.
    let mut all = limited(100, 30, &s0);
    for u in [&uq, &ux, &uy] {
        all.import(u).unwrap();
    }
    let one = all.export_since(&v0);

    let victim = |max: usize, peer: u64| {
        let mut d = limited(max, peer, &s0);
        assert_eq!(d.import(&uw).unwrap().pending, 1);
        d
    };
    // Within the limits: the ys wait, as they do where the X never came, and are counted.
    for (i, how) in ["batch", "batch, the ys first", "one update"]
        .into_iter()
        .enumerate()
    {
        let mut d = victim(100, 20 + i as u64);
        let imported = match i {
            0 => d.import_batch(&[&uq, &ux, &uy]),
            1 => d.import_batch(&[&uy, &uq, &ux]),
            _ => d.import(&one),
        }
        .unwrap();
        d.check_invariants().unwrap();
        assert_eq!((imported.pending, d.pending().ops), (10, 10), "{how}");
        let mut without = victim(100, 20 + i as u64);
        without.import_batch(&[&uq, &uy]).unwrap();
        assert_eq!(
            (d.text(), d.digest(), d.version(), d.pending()),
            (
                without.text(),
                without.digest(),
                without.version(),
                without.pending()
            ),
            "{how}"
        );
        assert_eq!(d.text(), "helloQwww");
    }
    // Two may wait: the ys are not kept, and nothing of the input waits.
    for (i, how) in ["batch", "batch, the ys first", "one update"]
        .into_iter()
        .enumerate()
    {
        let mut d = victim(2, 40 + i as u64);
        let imported = match i {
            0 => d.import_batch(&[&uq, &ux, &uy]),
            1 => d.import_batch(&[&uy, &uq, &ux]),
            _ => d.import(&one),
        }
        .unwrap();
        d.check_invariants().unwrap();
        assert_eq!((imported.pending, d.pending().ops), (0, 0), "{how}");
        assert_eq!(d.text(), "helloQwww", "{how}");
        // They come again with an update that holds them, within the limits.
        assert_eq!(
            d.import(&uy),
            Err(Error::Limit(LimitKind::PendingOps)),
            "{how}"
        );
    }
    // As a server takes an update: nothing of it waits.
    let mut d = victim(100, 50);
    let imported = d
        .import_with(&one, iw_crdt::ImportPolicy::RejectIfPending)
        .unwrap();
    d.check_invariants().unwrap();
    assert_eq!((imported.pending, d.pending().ops), (0, 0));
    assert_eq!(d.text(), "helloQwww");
}

/// An operation that waits and is longer than one of the same first id that an update brings
/// stays waiting for the rest of its counters when that one is integrated: the plan of what
/// waits counted it as gone, so one more could wait than the limits allow.
#[test]
fn what_waits_beyond_an_operation_of_its_first_id_is_counted() {
    let opts = |max_pending_ops| DocOptions {
        limits: iw_crdt::Limits {
            max_pending_ops,
            ..Default::default()
        },
        ..DocOptions::default()
    };
    let mut hello = Raw::new();
    hello.text((1, 0), 1, None, None, "hello");
    let mut longer = Raw::new();
    longer.text((1, 5), 6, Some((1, 4)), Some((3, 0)), "vwxyz"); // 1@5..10, waits for 3@0
    let mut update = Raw::new();
    update.text((1, 5), 6, Some((1, 4)), None, "ab"); // 1@5..7, ready
    update.text((4, 0), 1, Some((2, 0)), None, "j"); // waits for 2@0
    for (max, ok) in [(1, false), (2, true)] {
        let mut d = Doc::new(PeerId::new(9).unwrap(), DocId::new(5), opts(max));
        d.import(&hello.raw()).unwrap();
        assert_eq!(d.import(&longer.raw()).unwrap().pending, 1);
        let before = (d.text(), d.version(), d.pending());
        let r = d.import(&update.raw());
        d.check_invariants().unwrap();
        if ok {
            assert_eq!(r.unwrap().pending, 1);
            assert_eq!((d.text().as_str(), d.pending().ops), ("helloab", 2));
            // When what it waits for comes, it differs from what was integrated of its id, and
            // is dropped.
            let mut three = Raw::new();
            three.text((3, 0), 1, None, None, "t");
            d.import(&three.raw()).unwrap();
            d.check_invariants().unwrap();
            assert_eq!(d.pending().ops, 1);
            assert_eq!(d.version().get(PeerId::new(1).unwrap()), 7);
        } else {
            assert_eq!(r, Err(Error::Limit(LimitKind::PendingOps)));
            assert_eq!((d.text(), d.version(), d.pending()), before);
        }
    }
}

/// A forked writer's two operations of one id in one snapshot, one integrated and the other, the
/// longer, waiting: the plan of the load took the longer for both, so what needs the integrated
/// one counted as waiting, and the replica's own snapshot was refused with the limits it had.
#[test]
fn a_snapshot_with_two_operations_of_one_id_loads_with_its_limits() {
    let mut base = new_doc(10);
    typed(&mut base, 0, "hello");
    let (s0, v0) = (base.snapshot(), base.version());
    let mut q = limited(100, 2, &s0);
    typed(&mut q, 5, "Q");
    let uq = q.export_since(&v0);
    let mut w = limited(100, 10, &s0);
    w.import(&uq).unwrap();
    let vw = w.version();
    typed(&mut w, 6, "wwwww");
    let uw = w.export_since(&vw); // 10@5..10, after 2@0
    let mut x = limited(100, 10, &s0);
    typed(&mut x, 2, "XXX");
    let ux = x.export_since(&v0); // 10@5..8 after "he": the same first id, shorter
    let mut y = limited(100, 11, &s0);
    y.import(&ux).unwrap();
    let vy = y.version();
    for _ in 0..3 {
        typed(&mut y, 5, "y");
    }
    let uy = y.export_since(&vy);
    let mut d = limited(1, 20, &s0);
    assert_eq!(d.import(&uw).unwrap().pending, 1);
    d.import(&ux).unwrap();
    assert_eq!(d.import(&uy).unwrap().pending, 0);
    d.check_invariants().unwrap();
    assert_eq!((d.text().as_str(), d.pending().ops), ("heXXXyyyllo", 1));
    let snapshot = d.snapshot();
    let loaded = limited(1, 21, &snapshot);
    loaded.check_invariants().unwrap();
    assert_eq!(
        (
            loaded.text(),
            loaded.digest(),
            loaded.version(),
            loaded.pending()
        ),
        (d.text(), d.digest(), d.version(), d.pending())
    );
    let mut e = limited(1, 22, &s0);
    assert_eq!(e.import(&snapshot).unwrap().pending, 1);
    assert_eq!(e.digest(), d.digest());
}

/// An update put together by hand, version 3: `ops` are its operations, written after a table
/// of no strings and the peers `peers`.
fn update_v3(peers: &[u64], count: &[u8], ops: &[u8]) -> Vec<u8> {
    let mut out = b"RTCU".to_vec();
    Raw::vi(3, &mut out);
    out.extend_from_slice(&5u64.to_le_bytes());
    Raw::vi(0, &mut out); // flags
    Raw::vi(0, &mut out); // strings
    Raw::vi(peers.len() as u64, &mut out);
    for p in peers {
        Raw::vi(*p, &mut out);
    }
    out.extend_from_slice(count);
    out.extend_from_slice(ops);
    out
}

/// Each check of the decoder refuses what it is there for, at its edge: a count of operations
/// past what the bytes can hold (nothing is reserved for it), a varint with bits past 64 (they
/// would be lost), a key one byte past the limit, a copy of its own insertion's counters, a range
/// past 2^53.
#[test]
fn each_check_of_the_decoder_refuses_at_its_edge() {
    let mut d = new_doc(9);
    // A count of 2^40 operations, and nothing after it.
    let mut count = Vec::new();
    Raw::vi(1 << 40, &mut count);
    assert!(matches!(
        d.import(&update_v3(&[], &count, &[])),
        Err(Error::Decode(_))
    ));
    // A varint of ten bytes whose last one has a bit past 64: zero, were the bit lost.
    let past = [0x80, 0x80, 0x80, 0x80, 0x80, 0x80, 0x80, 0x80, 0x80, 0x02];
    assert!(matches!(
        d.import(&update_v3(&[], &past, &[])),
        Err(Error::Decode(_))
    ));
    assert!(d.import(&update_v3(&[], &[0], &[])).is_ok());
    assert!(VersionVector::decode(&past).is_err());
    let mut cursor = vec![0, 1];
    cursor.extend_from_slice(&past);
    cursor.push(5);
    assert!(iw_crdt::Cursor::decode(&cursor).is_err());
    // The largest a varint holds is read.
    let mut most = vec![0, 1];
    Raw::vi(u64::MAX, &mut most);
    assert_eq!(most.len(), 12);
    assert!(iw_crdt::Cursor::decode(&most).is_err(), "an id past 2^53");
    // Keys: eight bytes may be, nine may not.
    let opts = DocOptions {
        limits: iw_crdt::Limits {
            max_key_bytes: 8,
            ..Default::default()
        },
        ..DocOptions::default()
    };
    for (key, ok) in [("eightbyt", true), ("ninebytes", false)] {
        let mut k = Doc::new(PeerId::new(9).unwrap(), DocId::new(5), opts.clone());
        let mut r = Raw::new();
        r.text((1, 0), 1, None, None, "ab");
        r.mark((2, 0), 2, key, ((1, 0), 2));
        let got = k.import(&r.raw());
        if ok {
            assert_eq!(got.unwrap().integrated, 2);
        } else {
            assert_eq!(got, Err(Error::Limit(LimitKind::KeyBytes)));
            assert_eq!(k.len(), 0);
        }
    }
    // An insertion of peer 1 at counter 5 with copies (tag 10) of 1@4 (its past), and of 1@5
    // (its own first counter).
    for (of, ok) in [(4, true), (5, false)] {
        let mut op = vec![10];
        for v in [0, 5, 6, 0, 0, 0, 0, 0] {
            Raw::vi(v, &mut op); // peer, counter, Lamport, left, right, rv, vv, marks
        }
        for v in [1, 0, 1, 0, of] {
            Raw::vi(v, &mut op); // one run: at, len, peer, counter
        }
        Raw::vi(1, &mut op);
        op.push(b'a');
        let got = new_doc(9).import(&update_v3(&[1], &[1], &op));
        if ok {
            assert_eq!(got.unwrap().pending, 1);
        } else {
            assert!(matches!(got, Err(Error::Decode(_))), "{got:?}");
        }
    }
    // A deletion of a range that ends at 2^53, and of ranges past it.
    let max = (1u64 << 53) - 1;
    for (c, len, ok) in [(max, 1, true), (max, 2, false), (1 << 63, 1 << 63, false)] {
        let mut r = Raw::new();
        r.delete((2, 0), 1, &[((1, c), len)]);
        let got = new_doc(9).import(&r.raw());
        assert_eq!(got.is_ok(), ok, "{c} + {len}: {got:?}");
    }
}

/// Mutations of real updates and snapshots, and random bytes: no panic, no
/// document broken, and what is refused changes nothing.
#[test]
fn mutated_input_never_panics() {
    fuzz(20_000, 1);
}

#[test]
#[ignore]
fn mutated_input_long() {
    let n: u64 = std::env::var("CRDT_FUZZ")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(2_000_000);
    fuzz(n, 77);
}

/// The same with moves in the session the corpus comes from (insertions of copies, format
/// version 2's tags 10 and 11, and copies of copies).
#[test]
fn mutated_input_with_copies_never_panics() {
    fuzz_with(20_000, 2, true);
}

#[test]
#[ignore]
fn mutated_input_with_copies_long() {
    let n: u64 = std::env::var("CRDT_FUZZ")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(2_000_000);
    fuzz_with(n, 78, true);
}

fn fuzz(n: u64, seed: u64) {
    fuzz_with(n, seed, false)
}

fn fuzz_with(n: u64, seed: u64, moves: bool) {
    let mut rng = Rng::new(seed);
    // A corpus: the updates and the snapshots of an editing session.
    let mut a = new_doc(1);
    let mut b = new_doc(2);
    let mut corpus: Vec<Vec<u8>> = Vec::new();
    for k in 0..30usize {
        let v = a.version();
        let len = a.len();
        if moves && len > 0 && rng.chance(0.3) {
            let s = rng.below(len);
            let e = (s + rng.between(1, 5)).min(len);
            let to = if rng.chance(0.5) {
                rng.between(0, s)
            } else {
                rng.between(e, len)
            };
            super::copies::move_range(&mut a, s..e, to);
        } else {
            super::convergence::random_edit(&mut a, &mut rng);
        }
        if rng.chance(0.4) {
            a.close_group();
        }
        corpus.push(a.export_since(&v));
        if k % 7 == 0 {
            let s = a.snapshot();
            b.import(&s).unwrap();
            corpus.push(s);
        }
        if k % 5 == 0 {
            let vb = b.version();
            super::convergence::random_edit(&mut b, &mut rng);
            corpus.push(b.export_since(&vb));
        }
    }
    let base = a.snapshot();
    for index in 0..n {
        let mut d =
            Doc::from_snapshot(PeerId::new(3).unwrap(), a.options().clone(), &base).unwrap();
        let before = d.version();
        let text = d.text();
        let mut v = corpus[rng.below(corpus.len())].clone();
        match rng.below(9) {
            0 => {
                // Flip bytes.
                for _ in 0..rng.between(1, 6) {
                    let i = rng.below(v.len());
                    v[i] ^= (rng.next() & 0xff) as u8;
                }
            }
            1 => {
                let i = rng.below(v.len());
                v[i] = (rng.next() & 0xff) as u8;
            }
            2 => {
                v.truncate(rng.below(v.len() + 1));
            }
            3 => {
                let i = rng.below(v.len() + 1);
                v.splice(i..i, (0..rng.between(1, 8)).map(|_| 0xff));
            }
            4 => {
                // A huge varint somewhere.
                let i = rng.below(v.len());
                v.splice(i..i, [0xff, 0xff, 0xff, 0xff, 0x7f]);
            }
            5 => {
                let o = &corpus[rng.below(corpus.len())];
                let a = rng.below(v.len());
                let l = rng.between(0, 20).min(o.len());
                let start = rng.below(o.len() + 1 - l);
                v.splice(a..a, o[start..start + l].iter().copied());
            }
            6 => {
                // A chunk repeated.
                let i = rng.below(v.len());
                let l = rng.between(1, 10).min(v.len() - i);
                let part: Vec<u8> = v[i..i + l].to_vec();
                v.splice(i..i, part);
            }
            7 => {
                // Random bytes with the right head.
                v = vec![0u8; rng.between(8, 60)];
                for x in v.iter_mut() {
                    *x = (rng.next() & 0xff) as u8;
                }
            }
            _ => {
                // Two numbers of the input swapped for random ones.
                let i = rng.below(v.len());
                v[i] = v[i].wrapping_add(rng.between(1, 3) as u8);
            }
        }
        let r = d.import(&v);
        match r {
            Ok(_) => {
                d.check_invariants()
                    .unwrap_or_else(|e| panic!("index {index}: {e}"));
                d.check_copies_naively()
                    .unwrap_or_else(|e| panic!("index {index}: {e}"));
                // A replica that took it can say what it is to others.
                let out = d.export_since(&before);
                let mut other =
                    Doc::from_snapshot(PeerId::new(4).unwrap(), a.options().clone(), &d.snapshot())
                        .unwrap();
                other.import(&out).unwrap();
                other.check_invariants().unwrap();
            }
            Err(_) => {
                assert_eq!(d.version(), before);
                assert_eq!(d.text(), text, "an input refused changed something");
                d.check_invariants().unwrap();
            }
        }
        // A snapshot that cannot be read, or a version that is not bytes.
        if index % 50 == 0 {
            let _ = Doc::from_snapshot(PeerId::new(3).unwrap(), a.options().clone(), &v);
            let _ = VersionVector::decode(&v);
            let _ = iw_crdt::Cursor::decode(&v);
        }
    }
    let _ = Id::new(PeerId::new(0).unwrap(), 0);
    let _ = Value::Null;
}
