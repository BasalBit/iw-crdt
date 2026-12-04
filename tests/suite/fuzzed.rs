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
        self.text_after(peer, counter, lamport, None, text);
    }
    /// A text after `left` (at the end of the list: no right origin, no visible neighbour).
    fn text_after(&mut self, peer: u64, counter: u64, lamport: u64, left: Option<Id>, text: &str) {
        self.op(1, peer, counter, lamport);
        self.id(left);
        self.id(None);
        self.id(None);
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

/// An operation that waited, woken by an import, took the counter of a later operation of that
/// input: a text of peer 2 at counter 1 waited for 0@2; an update brought 0@2 and then a move of
/// peer 2 over counters 1 and 2. Everything of the update was ready in order, so it was
/// integrated as it came, without the plan of what waits: 0@2 woke the text, and the move was
/// integrated over its counter (`debug_assert` in a debug build; in a release build a replica
/// whose positions' labels are stale). Found by the `mutated_session` target, among replicas
/// that took each other's snapshots after one took a crafted one. Now the move is compared
/// first, and dropped whole: the replica is what it is when the text comes before the update's
/// move, which is then refused.
#[test]
fn an_operation_woken_by_an_import_keeps_its_counter_from_a_later_one() {
    let mut waits = Raw::new(&[2]);
    waits.text_after(2, 1, 2, Some(pid(2, 0)), "x");
    let mut update = Raw::new(&[1, 2, 3]);
    update.head(1, 0, 1);
    update.head(3, 0, 1);
    update.text(2, 0, 2, "a");
    update.move_op(2, 1, 3, &[pid(1, 0), pid(3, 0)], None); // 1..3@2, over 1@2
    let mut x = new_doc(9);
    x.import(&waits.bytes(b"RTCU")).unwrap();
    assert_eq!(x.pending().ops, 1);
    x.import(&update.bytes(b"RTCU")).unwrap();
    x.check_invariants().unwrap();
    assert_eq!(
        x.version().get(PeerId::new(2).unwrap()),
        2,
        "the move is not integrated"
    );
    assert_eq!(x.pending().ops, 0);
    // The text between the update's text and its move: the move is refused.
    let mut first = Raw::new(&[1, 2, 3]);
    first.head(1, 0, 1);
    first.head(3, 0, 1);
    first.text(2, 0, 2, "a");
    let mut then = Raw::new(&[1, 2, 3]);
    then.move_op(2, 1, 3, &[pid(1, 0), pid(3, 0)], None);
    let mut z = new_doc(9);
    z.import(&first.bytes(b"RTCU")).unwrap();
    z.import(&waits.bytes(b"RTCU")).unwrap();
    assert_eq!(
        z.import(&then.bytes(b"RTCU")),
        Err(Error::Conflict(pid(2, 1)))
    );
    z.check_invariants().unwrap();
    assert_eq!(
        (x.text(), x.digest(), x.version(), x.sections()),
        (z.text(), z.digest(), z.version(), z.sections())
    );
    loads_whole(&x.snapshot());
}

/// What an input drops is missing for a later operation of it, which then waits: a text of peer
/// 2 at counter 1 ("x") waited for 0@2; an update brought 0@2, then a text of peer 2 over its
/// counters 1 and 2 ("yz", which says otherwise of 1@2 than "x" and is dropped whole once the
/// import has woken "x"), and a text of peer 3 after 2@2. Every operation of the update is ready
/// in order, so none is looked at again as it is integrated, until one is dropped: then 2@2 is
/// not there, and the text of peer 3 waits for it, as it does when "yz" never came.
#[test]
fn what_an_input_drops_a_later_operation_of_it_waits_for() {
    let mut waits = Raw::new(&[2]);
    waits.text_after(2, 1, 2, Some(pid(2, 0)), "x");
    let mut update = Raw::new(&[2, 3]);
    update.text(2, 0, 1, "a");
    update.text_after(2, 1, 2, Some(pid(2, 0)), "yz"); // 1..3@2, over 1@2
    update.text_after(3, 0, 4, Some(pid(2, 2)), "q"); // after 2@2
    let mut x = new_doc(9);
    x.import(&waits.bytes(b"RTCU")).unwrap();
    assert_eq!(x.pending().ops, 1);
    let imported = x.import(&update.bytes(b"RTCU")).unwrap();
    x.check_invariants().unwrap();
    assert_eq!(x.text(), "ax");
    assert_eq!(
        x.version().get(PeerId::new(2).unwrap()),
        2,
        "\"yz\" is dropped"
    );
    assert_eq!(x.version().get(PeerId::new(3).unwrap()), 0, "\"q\" waits");
    assert_eq!(
        (imported.integrated, imported.pending, x.pending().ops),
        (2, 1, 1),
        "\"q\" waits, and is counted"
    );
    // The same without "yz": the same replica.
    let mut without = Raw::new(&[2, 3]);
    without.text(2, 0, 1, "a");
    without.text_after(3, 0, 4, Some(pid(2, 2)), "q");
    let mut y = new_doc(9);
    y.import(&waits.bytes(b"RTCU")).unwrap();
    y.import(&without.bytes(b"RTCU")).unwrap();
    y.check_invariants().unwrap();
    assert_eq!(
        (x.text(), x.digest(), x.version(), x.pending()),
        (y.text(), y.digest(), y.version(), y.pending())
    );
    // 2@2 from the writer of "x" brings "q" in.
    let mut then = Raw::new(&[2]);
    then.text_after(2, 2, 3, Some(pid(2, 1)), "w");
    x.import(&then.bytes(b"RTCU")).unwrap();
    x.check_invariants().unwrap();
    assert_eq!((x.text().as_str(), x.pending().ops), ("axwq", 0));
    loads_whole(&x.snapshot());
}

/// An update (not a snapshot) given to `Doc::from_snapshot` was read as a snapshot is, its
/// waiting operations compared with nothing: an update with two operations of one id that both
/// wait was loaded, where `import` refuses it whole. Found by the `snapshot` target, which loads
/// what it is given and imports it too. Now `from_snapshot` refuses it as `import` does.
#[test]
fn an_update_loaded_as_a_snapshot_is_compared_as_an_update() {
    let mut r = Raw::new(&[2]);
    r.text(2, 3, 4, "a"); // waits for 2@2
    r.text(2, 3, 4, "b"); // another operation of the same id, waiting too
    let update = r.bytes(b"RTCU");
    let conflict = Err(Error::Conflict(pid(2, 3)));
    assert_eq!(new_doc(9).import(&update).map(|_| ()), conflict);
    let loaded = Doc::from_snapshot(PeerId::new(9).unwrap(), DocOptions::default(), &update);
    assert_eq!(loaded.map(|_| ()), conflict);
    // A snapshot's waiting operations came from several inputs, and are not compared.
    let snapshot = r.bytes(b"RTCS");
    let d = Doc::from_snapshot(PeerId::new(9).unwrap(), DocOptions::default(), &snapshot).unwrap();
    d.check_invariants().unwrap();
    assert_eq!(d.pending().ops, 1);
    // The update the fuzzer found: three deletions of one peer, two of one id, all waiting.
    assert!(
        Doc::from_snapshot(
            PeerId::new(9).unwrap(),
            DocOptions::default(),
            &hex(FOUND_UPDATE_AS_SNAPSHOT)
        )
        .is_err()
    );
}

const FOUND_UPDATE_AS_SNAPSHOT: &[&str] = &[
    "525443550305000000000000000010026d3201610142046b696e640178056c6576656c07636f6d6d650f07046c696e6b",
    "03616c1b037372630163156874746a733a2f2f657861046c696e6b6f72672f61016b02656d010a045e6f32640402ffff",
    "ffff9bff0fffffffffffffff0ffefffbffffffff03030303030303030304030303030303030003030303020303030303",
    "030303030303030303030001b103002303",
];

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

/// The replica and the update the fuzzer found (the `mutated_session` target, 2026-12-03): the
/// replica holds a crafted move of peer 1000 over its counters 54 and 55 that waits, and the
/// update brings what wakes it and then that peer's own head at 54 and move over 55 and 56.
const FOUND_WOKEN_REPLICA: &[&str] = &[
    "52544353030500000000000000000c04626f6c64046b696e64056c6576656c0178037372631568747470733a2f2f6578",
    "616d706c652e6f72672f6103616c74016b08636f6d6d656e747301610162016303ea07e807e9075d0100000100000000",
    "01000206e697a5e69cac03000203010001010c010001000000000000000c01010200020002000000010100000c010203",
    "0002010201000001020503000c01030400020202020000020105030201000c0104050002030203000001040505000c01",
    "050600020402040000020104abaaaaaaaaaafa3f040603000107000c0106070002050205000002020603000107040400",
    "0000000000f87f000c01070800020602060000030106030001070204000000000000f87f0403edffffffffffffffff01",
    "000c01080900020702070000010600000c01090a00020802080000020603e7010103edffffffffffffffff01000c010a",
    "0b00020902090000020605030200000c010b0c00020a020a000003060101000203e701000c010c0d00020b020b000002",
    "060400000000000014400401000c010d0e00020c020c00000306050501050304040000000000001440000c010e0f0002",
    "0d020d00000306060300011102040000000000001440040505000c010f1000020e020e0000040604000000000000f87f",
    "01040000000000001440020505040603000111000c01101100020f020f0000010702000c011112000210021000000207",
    "00010603000111000c01121300021102110000020703d3010203d9ffffffffffffffff01000c02000100000000000206",
    "05030200000d020102010300000000000c01131400022602120000030705030103d9ffffffffffffffff010202000c01",
    "1415000213021300000207010403d301000c01151600021402140000030704abaaaaaaaaaa20400100040503000c0116",
    "1700021502150000030705050205030401000c011718000216021600000407060300011b01050302010404abaaaaaaaa",
    "aa2040000c011819000217021700000206060300011b0704000000000000f87f000c01191a0002180218000003060400",
    "0000000000f87f0703c5ffffffffffffffff0101044f5555555555dfbf000c011a1b00021902190000030603c5ffffff",
    "ffffffffff01070202060300011b000c011b1c00021a021a0000040602070001060300011b0204000000000000f87f00",
    "0c011c1d00021b021b00000306000703bf010402000c011d1e00021c021c0000040603bf010705030103c5ffffffffff",
    "ffffff010400000c011e1f00021d021d000004060503070102000403bf01000c011f2000021e021e0000050601070455",
    "5555555555274001000203bf01040503000c01202100021f021f000000000c0121220002200220000001010503000c01",
    "2223000221022100000102045555555555552740000c012324000222022200000201045555555555552740020505000c",
    "01242500022302230000010404000000000000f87f000c01252600022402240000020106030001250403b1ffffffffff",
    "ffffff01000c01262700022502250000020203b1ffffffffffffffff010402000c01272800022602260000030103b1ff",
    "ffffffffffffff0102020400000c0128290002270227000001060503000c01292a000228022800000206010100000c01",
    "2a2b000229022900000206040000000000002e40020503000c012b2c00022a022a0000030605050105030201000c012c",
    "2d00022b022b00000206060300012f040505000c012d2e00022c022c0000030604000000000000f87f01040000000000",
    "002e4004060300012f000c012e2f00022d022d00000306039dffffffffffffffff0102060300012f0404000000000000",
    "f87f000c012f3400022e022e000004060201060300012f0204000000000000f87f04039dffffffffffffffff01000c01",
    "303100022f022f00000107039701000c013132000230023000000207050301039dffffffffffffffff01000c01323300",
    "0231023100000207010200000c013334000232023200000307045555555555553240010002039701000c013435000233",
    "02330000020705050401000c013536000234023400000307060300013901050304045555555555553240000d01363702",
    "020b021300022500000701393a0137020107013a3b0100370106013b3c0809050506013c3d080a06030001b106013d3e",
    "080b04000000000000f87f0a013e3f0101000000010002010002000006e697a5e69cac03014041010000010301414201",
    "0021010d00033801023600000003010d00043901023500000001030d00053a01023400000001040d00063b0102330000",
    "0001050d00073c01023200000001060d00083d01023100000001070d00093e01023000000001080d000a3f01022f0000",
    "0001090d000b4001022e000000010a0d000c4101022d000000010b0d000d4201022c000000010c0d000e4301022b0000",
    "00010d0d000f4401022a000000010e0c0010450002360221000100020306050307010200000b00114602000300022a00",
    "000100010112020703d3010203d9ffffffffffffffff0103001247010112010300134801012009020014490300010001",
    "00000100020307000106030001930204000000000000f87f0100154a03000114011400000b68656c6f6c20776f726c64",
    "0a002055011a011b011b0000010005001b05776f726c640300255a01001b010300265b01001c010300275c01001d0103",
    "00285d01001e010300295e01001f0107002a5f01200a011413607c",
];
const FOUND_WOKEN_UPDATE: &[&str] = &[
    "52544355030500000000000000000c016b0178046b696e64056c6576656c037372631568747470733a2f2f6578616d70",
    "6c652e6f72672f6103616c7408636f6d6d656e747301610162016304626f6c6403e807ea07e907480c00131400011201",
    "120000030005010203d9ffffffffffffffff010302000c001415000113011300000200010403d301000c001516000114",
    "01140000030004abaaaaaaaaaa20400200040501000c00161700011501150000030005050305010401000c0017180001",
    "16011600000400060300011b02050103010404abaaaaaaaaaa2040000c001819000117011700000206060300011b0004",
    "000000000000f87f000c00191a00011801180000030604000000000000f87f0003c5ffffffffffffffff010204abaaaa",
    "aaaaaa2040000c001a1b00011901190000030603c5ffffffffffffffff01000203060300011b000c001b1c00011a011a",
    "0000040602000002060300011b0304000000000000f87f000c001c1d00011b011b00000306000003bf010402000c001d",
    "1e00011c011c0000040603bf010005010203c5ffffffffffffffff010400000c001e1f00011d011d0000040605010001",
    "03000403bf01000c001f2000011e011e00000506010004555555555555274002000303bf01040501000c00202100011f",
    "011f000000000c0021220001200120000001020501000c002223000121012100000103045555555555552740000c0023",
    "24000122012200000202045555555555552740030505000c00242500012301230000010404000000000000f87f000c00",
    "252600012401240000020206030001250403b1ffffffffffffffff01000c00262700012501250000020303b1ffffffff",
    "ffffffff010402000c00272800012601260000030203b1ffffffffffffffff0103020400000c00282900012701270000",
    "01060501000c00292a000128012800000206010200000c002a2b000129012900000206040000000000002e4003050100",
    "0c002b2c00012a012a0000030605050205010301000c002c2d00012b012b00000206060300012f040505000c002d2e00",
    "012c012c0000030604000000000000f87f02040000000000002e4004060300012f000c002e2f00012d012d0000030603",
    "9dffffffffffffffff0103060300012f0404000000000000f87f000c002f3000012e012e000004060202060300012f03",
    "04000000000000f87f04039dffffffffffffffff01000c00303100012f012f00000100039701000c0031320001300130",
    "00000200050102039dffffffffffffffff01000c003233000131013100000200010300000c0033340001320132000003",
    "00045555555555553240020003039701000c00343500013301330000020005050401000c003536000134013400000300",
    "060300013902050104045555555555553240000c00363700013501350000030004000000000000f87f03045555555555",
    "553240040505000d00373802010b011300012500000700393a0137020107003a3b0100370106003b3c0708050506003c",
    "3d070906030001b106003d3e070a04000000000000f87f0a003e3f0201000000010b02010002010006e697a5e69cac03",
    "0040410101000103004142010101010300424302003e020200010d01033801013600000003010d010439010135000000",
    "02030d01053a01013400000002040d01063b01013300000002050d01073c01013200000002060d01083d010131000000",
    "02070d01093e01013000000002080d010a3f01012f00000002090d010b4001012e000000020a0d010c4101012d000000",
    "020b0d010d4201012c000000020c0d010e4301012b000000020d0d010f4401012a000000020e0c011045000136012900",
    "010b020306050100010300000b01114601000300012a00000100010012020003d3010303d9ffffffffffffffff010301",
    "12470100120103011348010020090201144903000200020000010b020300000206030001930304000000000000f87f01",
    "01154a03000214021400000b68656c6c6f20776f726c640a012055021a021b021b0000010005011b05776f726c640301",
    "255a01011b010301265b01011c010301275c01011d010301285d01011e010301295e01011f0107012a5f01200a01",
];

#[test]
fn the_update_the_fuzzer_found_with_a_woken_operation_imports_whole() {
    let mut d = Doc::from_snapshot(
        PeerId::new(9).unwrap(),
        DocOptions::default(),
        &hex(FOUND_WOKEN_REPLICA),
    )
    .unwrap();
    d.check_invariants().unwrap();
    let _ = d.import(&hex(FOUND_WOKEN_UPDATE));
    d.check_invariants().unwrap();
    loads_whole(&d.snapshot());
}
