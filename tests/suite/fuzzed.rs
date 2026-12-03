//! What the coverage-guided fuzzer (`fuzz/`) found, each held here: the input it made (or the
//! smallest one it came down to), and a hand-made input of the same shape.

use iw_crdt::{Doc, DocId, DocOptions, Error, Id, PeerId};

const DOC: u64 = 5;

fn pid(p: u64, c: u64) -> Id {
    Id::new(PeerId::new(p).unwrap(), c)
}

/// Bytes written in hexadecimal, a line at a time.
fn hex(lines: &[&str]) -> Vec<u8> {
    let s: String = lines.concat();
    (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap())
        .collect()
}

/// A replica loaded from `bytes`, whole, that loads again to the same from its own snapshot
/// and is what an empty replica that imports the bytes holds.
fn loads_whole(bytes: &[u8]) -> Doc {
    let d = Doc::from_snapshot(PeerId::new(9).unwrap(), DocOptions::default(), bytes).unwrap();
    d.check_invariants().unwrap();
    let again = Doc::from_snapshot(
        PeerId::new(9).unwrap(),
        DocOptions::default(),
        &d.snapshot(),
    )
    .unwrap();
    again.check_invariants().unwrap();
    assert_eq!(
        (again.text(), again.digest(), again.version()),
        (d.text(), d.digest(), d.version())
    );
    let mut e = Doc::new(PeerId::new(9).unwrap(), d.id(), DocOptions::default());
    e.import(bytes).unwrap();
    e.check_invariants().unwrap();
    assert_eq!(
        (e.text(), e.digest(), e.version()),
        (d.text(), d.digest(), d.version())
    );
    d
}

fn new_doc(peer: u64) -> Doc {
    Doc::new(
        PeerId::new(peer).unwrap(),
        DocId::new(DOC),
        DocOptions::default(),
    )
}

/// CRC-32 (IEEE 802.3), a snapshot's checksum.
fn crc32(data: &[u8]) -> u32 {
    let mut c = 0xFFFF_FFFFu32;
    for &b in data {
        c ^= u32::from(b);
        for _ in 0..8 {
            c = if c & 1 != 0 {
                0xEDB8_8320 ^ (c >> 1)
            } else {
                c >> 1
            };
        }
    }
    !c
}

/// A writer of operations in the format of FORMAT.md (no strings).
struct Raw {
    peers: Vec<u64>,
    ops: Vec<u8>,
    n: u64,
}

impl Raw {
    fn new(peers: &[u64]) -> Raw {
        Raw {
            peers: peers.to_vec(),
            ops: Vec::new(),
            n: 0,
        }
    }
    fn vi(out: &mut Vec<u8>, mut v: u64) {
        while v >= 0x80 {
            out.push(v as u8 | 0x80);
            v >>= 7;
        }
        out.push(v as u8);
    }
    fn op(&mut self, tag: u8, peer: u64, counter: u64, lamport: u64) {
        self.ops.push(tag);
        let i = self.peers.iter().position(|x| *x == peer).unwrap() as u64;
        Self::vi(&mut self.ops, i);
        Self::vi(&mut self.ops, counter);
        Self::vi(&mut self.ops, lamport);
        self.n += 1;
    }
    fn id(&mut self, id: Option<Id>) {
        match id {
            None => Self::vi(&mut self.ops, 0),
            Some(id) => {
                let i = self.peers.iter().position(|x| *x == id.peer.get()).unwrap() as u64;
                Self::vi(&mut self.ops, i + 1);
                Self::vi(&mut self.ops, id.counter);
            }
        }
    }
    /// A head at the start, with no prefix.
    fn head(&mut self, peer: u64, counter: u64, lamport: u64) {
        self.op(12, peer, counter, lamport);
        for _ in 0..3 {
            self.id(None); // left, right, rv
        }
        self.ops.extend([0, 0, 0, 0]); // vv, marks, fields, prefix
    }
    /// A move of `heads` into the gap of `gap`, with no prefix and no origins.
    fn move_op(&mut self, peer: u64, counter: u64, lamport: u64, heads: &[Id], gap: Option<Id>) {
        self.op(13, peer, counter, lamport);
        Self::vi(&mut self.ops, heads.len() as u64);
        for h in heads {
            self.id(Some(*h));
        }
        Self::vi(&mut self.ops, 0); // prefix
        self.id(gap);
        self.id(None);
        self.id(None);
    }
    /// A text at the start.
    fn text(&mut self, peer: u64, counter: u64, lamport: u64, text: &str) {
        self.op(1, peer, counter, lamport);
        for _ in 0..3 {
            self.id(None);
        }
        self.ops.extend([0, 0]); // vv, marks
        Self::vi(&mut self.ops, text.len() as u64);
        self.ops.extend_from_slice(text.as_bytes());
    }
    fn bytes(&self, magic: &[u8; 4]) -> Vec<u8> {
        let mut out = magic.to_vec();
        out.push(3);
        out.extend(DOC.to_le_bytes());
        out.push(0); // flags
        out.push(0); // strings
        Self::vi(&mut out, self.peers.len() as u64);
        for p in &self.peers {
            Self::vi(&mut out, *p);
        }
        Self::vi(&mut out, self.n);
        out.extend(&self.ops);
        if magic == b"RTCS" {
            let c = crc32(&out);
            out.extend(c.to_le_bytes());
        }
        out
    }
}

/// A snapshot holds a move that takes the counter of a head it names (as its gap, or as one of
/// the heads it moves: it can only be ready once an operation of its own id is there), and that
/// head before it; something else of the snapshot waits, so the move is planned as waiting and
/// compared with nothing. Loaded, the head was integrated and then the move over its counter: a
/// replica with two operations of one id (`debug_assert` in a debug build; in a release build a
/// document that holds both). Now the move is dropped whole when it is ready, as an operation
/// that waited and differs from the one of its id is, and the replica is what the same
/// operations delivered one by one give.
fn a_move_over_a_counter_it_names(heads: &[Id], gap: Option<Id>) {
    let mut r = Raw::new(&[1, 2, 3]);
    r.head(1, 0, 1); // 0@1
    r.head(1, 1, 2); // 1@1, which the move names
    r.head(2, 0, 3); // 0@2
    r.move_op(1, 1, 4, heads, gap); // 1..3@1, over 1@1
    r.text(3, 5, 5, "w"); // waits for 4@3
    let snapshot = r.bytes(b"RTCS");
    let d = Doc::from_snapshot(PeerId::new(9).unwrap(), DocOptions::default(), &snapshot)
        .expect("loads");
    d.check_invariants().unwrap();
    assert_eq!(
        d.version().get(PeerId::new(1).unwrap()),
        2,
        "the move is not integrated"
    );
    assert_eq!(d.sections().len(), 3);
    assert_eq!(d.pending().ops, 1);
    // Imported as a snapshot, the same.
    let mut e = new_doc(9);
    e.import(&snapshot).unwrap();
    e.check_invariants().unwrap();
    assert_eq!(
        (e.text(), e.digest(), e.version()),
        (d.text(), d.digest(), d.version())
    );
    // As an update, the head and the move meet in one input: refused whole.
    let update = r.bytes(b"RTCU");
    assert_eq!(new_doc(9).import(&update), Err(Error::Conflict(pid(1, 1))));
    // One by one: the move waits, and is dropped when the head of its counter comes.
    let mut first = Raw::new(&[1, 2]);
    first.head(1, 0, 1);
    first.head(2, 0, 3);
    first.move_op(1, 1, 4, heads, gap);
    let mut then = Raw::new(&[1]);
    then.head(1, 1, 2);
    let mut f = new_doc(9);
    f.import(&first.bytes(b"RTCU")).unwrap();
    f.import(&then.bytes(b"RTCU")).unwrap();
    f.check_invariants().unwrap();
    assert_eq!(
        (f.text(), f.digest(), f.version()),
        (d.text(), d.digest(), d.version())
    );
    assert_eq!(f.sections(), d.sections());
    // What was loaded loads again from its own snapshot.
    let again = Doc::from_snapshot(
        PeerId::new(9).unwrap(),
        DocOptions::default(),
        &d.snapshot(),
    )
    .unwrap();
    again.check_invariants().unwrap();
    assert_eq!(again.digest(), d.digest());
}

#[test]
fn a_waiting_move_over_the_counter_of_its_own_gap_is_dropped() {
    a_move_over_a_counter_it_names(&[pid(1, 0), pid(2, 0)], Some(pid(1, 1)));
}

#[test]
fn a_waiting_move_over_the_counter_of_a_head_it_moves_is_dropped() {
    a_move_over_a_counter_it_names(&[pid(1, 1), pid(2, 0)], None);
}

/// The snapshot the fuzzer found (the `snapshot` target, 2026-12-03; minimized, its checksum
/// made right): a `Move` of two counters (10 and 11 of peer 15) whose gap is 10@15, a `Head`
/// before it in the list, and operations of another peer that wait.
const FOUND_MOVE_OVER_ITS_GAP: &[&str] = &[
    "525443530305000000f4ffffff000f03616c74016b046b696e64056c6576656c0373726307636f6d6d656e74046c696e",
    "6b00000000000873657474696e677302656d010a030ffe0ffd0f210c000001000000000004000201000206011b030400",
    "0000000000f87f000c0001020000000000040002020601cf0304000000000000f87f0401000700020301010101010003",
    "0400010100000205030e06020a6162f09f9880c3a963640100090a0105010601060001070202c3a90c000a0b00000000",
    "0205030e06020000060100010809010c01010200000000010702010402000d000a0c020100010100010a000002000d0e",
    "01070108010800010702030004000000000000f87f0204000000000000394003050a02000e0100010a010a0001070203",
    "0006019d0104000000000000f87f03045555555555d5494003000f1001000a01070102030101010105001011010e0001",
    "0400111205050a03010108010003030101030400020100000006e697a5e69cac03010506010104010a01061300020302",
    "0301001200010001000504f09f988003010714010005010101081501010101000100120205030e06020262630a020607",
    "030303040304000205030e060201000302030378797a0302090a0102030103020a0b0102040103020b0c010205010402",
    "0c0d0d040000000000804640090e000102070207020d0e0106070107020e0f020603020c010203020f10010203030101",
    "030400020100000006e697a5e69cac03010506010104010a010613000203020301001200010001000504f09f98800301",
    "0714010005010101081501010101000100120205030e060202626325d1ed66",
];

#[test]
fn the_snapshot_the_fuzzer_found_with_a_move_over_its_gap_loads_whole() {
    loads_whole(&hex(FOUND_MOVE_OVER_ITS_GAP));
}
