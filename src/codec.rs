//! The binary format (FORMAT.md): a bounded reader whose every read is
//! checked, varints, the CRC-32 of snapshots, and updates and snapshots
//! encoded and decoded.
//!
//! Decoding never panics and never allocates more than the input justifies: a
//! count is checked against the bytes left before anything is reserved for it
//! (every item takes at least one byte), strings against what is left and the
//! limits, indices against their tables, ids against 2^53; there is no
//! recursion. The whole input is decoded and checked before an import changes
//! anything.

use std::collections::HashMap;
use std::sync::Arc;

use crate::error::{DecodeError, Error, LimitKind, Limits};
use crate::id::{DocId, Id, IdRange, MAX_ID, PeerId};
use crate::op::{
    Body, Copies, CopyRun, EmbedParts, Ins, MoveOp, Op, Pairs, Prefix, SetMark, UndoTarget, Vv,
    Write, copies_within, ins, ins_like, known_ranges, no_copies, no_pairs, no_str, no_vv,
};
use crate::value::{Expand, Reach, Value};

/// The magic of an update.
pub(crate) const MAGIC_UPDATE: &[u8; 4] = b"RTCU";
/// The magic of a snapshot.
pub(crate) const MAGIC_SNAPSHOT: &[u8; 4] = b"RTCS";
/// The format version this crate writes (and every one before it, which it reads: version 1
/// has no insertions with copies, tags 10 and 11; version 2 has no heads and moves, tags 12 to
/// 14; version 3 has no fields that yield, tag 15).
pub(crate) const VERSION: u64 = 4;

/// Appends bytes.
pub(crate) struct Writer {
    buf: Vec<u8>,
}

impl Writer {
    pub fn new() -> Writer {
        Writer { buf: Vec::new() }
    }

    pub fn with_capacity(n: usize) -> Writer {
        Writer {
            buf: Vec::with_capacity(n),
        }
    }

    pub fn u8(&mut self, b: u8) {
        self.buf.push(b);
    }

    pub fn varint(&mut self, mut v: u64) {
        while v >= 0x80 {
            self.buf.push((v as u8) | 0x80);
            v >>= 7;
        }
        self.buf.push(v as u8);
    }

    pub fn zigzag(&mut self, v: i64) {
        self.varint(((v << 1) ^ (v >> 63)) as u64);
    }

    pub fn u64le(&mut self, v: u64) {
        self.buf.extend_from_slice(&v.to_le_bytes());
    }

    pub fn bytes(&mut self, b: &[u8]) {
        self.buf.extend_from_slice(b);
    }

    pub fn len(&self) -> usize {
        self.buf.len()
    }

    pub fn into_bytes(self) -> Vec<u8> {
        self.buf
    }
}

/// Reads bytes, every read checked.
pub(crate) struct Reader<'a> {
    data: &'a [u8],
    pos: usize,
}

impl<'a> Reader<'a> {
    pub fn new(data: &'a [u8]) -> Reader<'a> {
        Reader { data, pos: 0 }
    }

    pub fn fail(&self, what: &'static str) -> Error {
        Error::Decode(DecodeError {
            offset: self.pos,
            what,
        })
    }

    pub fn pos(&self) -> usize {
        self.pos
    }

    pub fn remaining(&self) -> usize {
        self.data.len() - self.pos
    }

    pub fn is_empty(&self) -> bool {
        self.pos >= self.data.len()
    }

    pub fn peek(&self) -> Option<u8> {
        self.data.get(self.pos).copied()
    }

    pub fn u8(&mut self) -> Result<u8, Error> {
        let b = *self
            .data
            .get(self.pos)
            .ok_or_else(|| self.fail("the input ends early"))?;
        self.pos += 1;
        Ok(b)
    }

    pub fn varint(&mut self) -> Result<u64, Error> {
        let mut v: u64 = 0;
        for i in 0..10 {
            let b = self.u8()?;
            if i == 9 && b > 1 {
                return Err(self.fail("a varint past 64 bits"));
            }
            v |= ((b & 0x7f) as u64) << (7 * i);
            if b & 0x80 == 0 {
                if i > 0 && b == 0 {
                    return Err(self.fail("a varint with a needless byte"));
                }
                return Ok(v);
            }
        }
        Err(self.fail("a varint longer than 10 bytes"))
    }

    /// A count of items each taking at least `min_bytes`: refused when the
    /// bytes left cannot hold it, so nothing is ever reserved for nothing.
    pub fn count(&mut self, min_bytes: usize) -> Result<usize, Error> {
        let n = self.varint()?;
        let left = self.remaining() as u64;
        if n.saturating_mul(min_bytes.max(1) as u64) > left {
            return Err(self.fail("a count larger than the bytes left can hold"));
        }
        Ok(n as usize)
    }

    pub fn zigzag(&mut self) -> Result<i64, Error> {
        let v = self.varint()?;
        Ok(((v >> 1) as i64) ^ -((v & 1) as i64))
    }

    pub fn take(&mut self, n: usize) -> Result<&'a [u8], Error> {
        if n > self.remaining() {
            return Err(self.fail("a length larger than the bytes left"));
        }
        let s = &self.data[self.pos..self.pos + n];
        self.pos += n;
        Ok(s)
    }

    pub fn u64le(&mut self) -> Result<u64, Error> {
        let b = self.take(8)?;
        let mut a = [0u8; 8];
        a.copy_from_slice(b);
        Ok(u64::from_le_bytes(a))
    }
}

const fn crc_table() -> [u32; 256] {
    let mut t = [0u32; 256];
    let mut i = 0;
    while i < 256 {
        let mut c = i as u32;
        let mut k = 0;
        while k < 8 {
            c = if c & 1 != 0 {
                0xEDB8_8320 ^ (c >> 1)
            } else {
                c >> 1
            };
            k += 1;
        }
        t[i] = c;
        i += 1;
    }
    t
}

static CRC: [u32; 256] = crc_table();

/// CRC-32 (IEEE 802.3, as zlib's).
pub(crate) fn crc32(data: &[u8]) -> u32 {
    let mut c = 0xFFFF_FFFFu32;
    for &b in data {
        c = CRC[((c ^ b as u32) & 0xff) as usize] ^ (c >> 8);
    }
    c ^ 0xFFFF_FFFF
}

/// Encodes operations: the string and peer tables are collected while the
/// operations are written, then put before them.
pub(crate) struct Encoder<'a> {
    strings: HashMap<&'a str, u64>,
    string_list: Vec<&'a str>,
    peers: HashMap<PeerId, u64>,
    peer_list: Vec<PeerId>,
    body: Writer,
    ops: u64,
}

impl<'a> Encoder<'a> {
    pub fn new() -> Encoder<'a> {
        Encoder {
            strings: HashMap::new(),
            string_list: Vec::new(),
            peers: HashMap::new(),
            peer_list: Vec::new(),
            body: Writer::with_capacity(256),
            ops: 0,
        }
    }

    fn string(&mut self, s: &'a str) -> u64 {
        if let Some(i) = self.strings.get(s) {
            return *i;
        }
        let i = self.string_list.len() as u64;
        self.strings.insert(s, i);
        self.string_list.push(s);
        i
    }

    fn peer(&mut self, p: PeerId) -> u64 {
        if let Some(i) = self.peers.get(&p) {
            return *i;
        }
        let i = self.peer_list.len() as u64;
        self.peers.insert(p, i);
        self.peer_list.push(p);
        i
    }

    fn id_ref(&mut self, id: Option<Id>) {
        match id {
            None => self.body.varint(0),
            Some(id) => {
                let p = self.peer(id.peer);
                self.body.varint(p + 1);
                self.body.varint(id.counter);
            }
        }
    }

    fn value(&mut self, v: &'a Value) {
        match v {
            Value::Null => self.body.u8(0),
            Value::Bool(false) => self.body.u8(1),
            Value::Bool(true) => self.body.u8(2),
            Value::Int(i) => {
                self.body.u8(3);
                self.body.zigzag(*i);
            }
            Value::Float(f) => {
                self.body.u8(4);
                self.body.u64le(f.to_bits());
            }
            Value::Str(s) => {
                self.body.u8(5);
                let i = self.string(s);
                self.body.varint(i);
            }
            Value::Bytes(b) => {
                self.body.u8(6);
                self.body.varint(b.len() as u64);
                self.body.bytes(b);
            }
        }
    }

    fn write(&mut self, w: &'a Write) {
        match w {
            Write::Choice(v) => self.value(v),
            Write::Yielding { value, seen } => {
                self.value(value);
                self.vv(seen);
            }
            Write::Back { value, of } => {
                match value {
                    Some(v) => self.value(v),
                    None => self.body.u8(7),
                }
                self.id_ref(*of);
            }
        }
    }

    fn pairs(&mut self, p: &'a Pairs) {
        self.body.varint(p.len() as u64);
        for (k, v) in p.iter() {
            let i = self.string(k);
            self.body.varint(i);
            self.value(v);
        }
    }

    fn vv(&mut self, vv: &'a Vv) {
        self.body.varint(vv.len() as u64);
        for (p, c) in vv.iter() {
            let i = self.peer(*p);
            self.body.varint(i);
            self.body.varint(*c);
        }
    }

    fn ranges(&mut self, rs: &[IdRange]) {
        self.body.varint(rs.len() as u64);
        for r in rs {
            let p = self.peer(r.start.peer);
            self.body.varint(p);
            self.body.varint(r.start.counter);
            self.body.varint(r.len);
        }
    }

    fn copies(&mut self, copies: &[CopyRun]) {
        self.body.varint(copies.len() as u64);
        for c in copies {
            self.body.varint(c.at);
            self.body.varint(c.len);
            let p = self.peer(c.of.peer);
            self.body.varint(p);
            self.body.varint(c.of.counter);
        }
    }

    /// One operation, without its first `skip` elements (a text only).
    pub fn op(&mut self, op: &'a Op, skip: u64) {
        self.ops += 1;
        let peer = self.peer(op.id.peer);
        // An insertion with copies (of the part written) is written with tags of its own.
        let copies: Vec<CopyRun> = match &op.body {
            Body::Text { ins, .. } | Body::Embed { ins, .. } if !ins.copies.is_empty() => {
                copies_within(&ins.copies, skip, op.len())
            }
            _ => Vec::new(),
        };
        let head = matches!(&op.body, Body::Embed { parts, .. } if parts.head.is_some());
        let tag = match (op.tag(), copies.is_empty()) {
            (1, false) => 10,
            (2, false) => 11,
            // (A head is never a copy.)
            (2, true) if head => 12,
            (t, _) => t,
        };
        self.body.u8(tag);
        self.body.varint(peer);
        self.body.varint(op.id.counter + skip);
        self.body.varint(op.lamport + skip);
        match &op.body {
            Body::Text {
                len: _,
                left,
                right,
                rv,
                ins,
                text,
            } => {
                let (seen, marks) = (&ins.seen, &ins.marks);
                let (left, text) = if skip == 0 {
                    (*left, &text[..])
                } else {
                    let at = text
                        .char_indices()
                        .nth(skip as usize)
                        .map(|(i, _)| i)
                        .unwrap_or(text.len());
                    (
                        Some(Id::new(op.id.peer, op.id.counter + skip - 1)),
                        &text[at..],
                    )
                };
                self.id_ref(left);
                self.id_ref(*right);
                self.id_ref(*rv);
                self.vv(seen);
                self.pairs(marks);
                if !copies.is_empty() {
                    self.copies(&copies);
                }
                self.body.varint(text.len() as u64);
                self.body.bytes(text.as_bytes());
            }
            Body::Embed {
                left,
                right,
                rv,
                ins,
                parts,
            } => {
                let (seen, marks, fields, head) =
                    (&ins.seen, &ins.marks, &parts.fields, &parts.head);
                self.id_ref(*left);
                self.id_ref(*right);
                self.id_ref(*rv);
                self.vv(seen);
                self.pairs(marks);
                if !copies.is_empty() {
                    self.copies(&copies);
                }
                self.pairs(fields);
                if let (Some(prefix), true) = (head, copies.is_empty()) {
                    self.body.varint(prefix.len() as u64);
                    for id in prefix.iter() {
                        self.id_ref(Some(*id));
                    }
                }
            }
            Body::Move(m) => {
                let MoveOp {
                    heads,
                    prefix,
                    gap,
                    left,
                    right,
                    links,
                    releases,
                    causes,
                    ..
                } = &**m;
                self.body.varint(heads.len() as u64);
                for h in heads.iter() {
                    self.id_ref(Some(*h));
                }
                self.body.varint(prefix.len() as u64);
                for id in prefix.iter() {
                    self.id_ref(Some(*id));
                }
                self.id_ref(*gap);
                self.id_ref(*left);
                self.id_ref(*right);
                // FORMAT 4: tag 16 adds the linked places and the released choices.
                if !links.is_empty() || !releases.is_empty() {
                    self.body.varint(links.len() as u64);
                    for (j, i) in links.iter().enumerate() {
                        self.body.varint(u64::from(*i));
                        let cs: &[Id] = causes.get(j).map_or(&[], |c| &c[..]);
                        self.body.varint(cs.len() as u64);
                        for c in cs {
                            self.id_ref(Some(*c));
                        }
                    }
                    self.body.varint(releases.len() as u64);
                    for c in releases.iter() {
                        self.id_ref(Some(*c));
                    }
                }
            }
            Body::KeyBack { head, write } => {
                self.id_ref(Some(*head));
                let of = match write {
                    Write::Back { of, .. } => *of,
                    Write::Choice(_) | Write::Yielding { .. } => None,
                };
                self.id_ref(of);
            }
            Body::Delete { targets, repeats } => {
                self.ranges(targets);
                // FORMAT 4: tag 17 adds the deletions it repeats.
                if !repeats.is_empty() {
                    self.body.varint(repeats.len() as u64);
                    for id in repeats.iter() {
                        self.id_ref(Some(*id));
                    }
                }
            }
            Body::Mark(m) => {
                let SetMark {
                    key,
                    value,
                    rule,
                    reach,
                    stops,
                    vv,
                    direct,
                } = &**m;
                let k = self.string(key);
                self.body.varint(k);
                self.value(value);
                let seen = (*reach == Reach::Seen) as u8;
                self.body
                    .u8(rule.code() | seen << 2 | (!stops.is_empty() as u8) << 3);
                if !stops.is_empty() {
                    let i = self.string(stops);
                    self.body.varint(i);
                }
                self.vv(vv);
                self.ranges(direct);
            }
            Body::Field { target, key, write } => {
                self.id_ref(Some(*target));
                let k = self.string(key);
                self.body.varint(k);
                self.write(write);
            }
            Body::MapSet { map, key, write } => {
                let m = self.string(map);
                self.body.varint(m);
                let k = self.string(key);
                self.body.varint(k);
                self.write(write);
            }
            Body::Undo { targets } => {
                self.body.varint(targets.len() as u64);
                for t in targets.iter() {
                    self.body.varint(t.counter);
                    self.body.varint(t.len);
                    self.body.varint(t.count);
                }
            }
        }
    }

    /// The whole input: an update, or a snapshot with its checksum.
    pub fn finish(self, snapshot: bool, doc: DocId) -> Vec<u8> {
        let size: usize = self.string_list.iter().map(|s| s.len() + 2).sum::<usize>()
            + self.peer_list.len() * 9
            + self.body.len()
            + 40;
        let mut w = Writer::with_capacity(size);
        w.bytes(if snapshot {
            MAGIC_SNAPSHOT
        } else {
            MAGIC_UPDATE
        });
        w.varint(VERSION);
        w.u64le(doc.get());
        w.varint(0);
        w.varint(self.string_list.len() as u64);
        for s in &self.string_list {
            w.varint(s.len() as u64);
            w.bytes(s.as_bytes());
        }
        w.varint(self.peer_list.len() as u64);
        for p in &self.peer_list {
            w.varint(p.get());
        }
        w.varint(self.ops);
        w.bytes(&self.body.into_bytes());
        let mut bytes = w.into_bytes();
        if snapshot {
            let c = crc32(&bytes);
            bytes.extend_from_slice(&c.to_le_bytes());
        }
        bytes
    }
}

/// A decoded input: whether it is a snapshot, its document, and its
/// operations.
pub(crate) struct Decoded {
    pub snapshot: bool,
    pub doc: DocId,
    pub ops: Vec<Op>,
    /// For a snapshot, whether its checksum matched.
    pub checksum_ok: bool,
}

struct Tables {
    strings: Vec<Arc<str>>,
    peers: Vec<PeerId>,
}

fn check_id(r: &Reader<'_>, counter: u64) -> Result<(), Error> {
    if counter > MAX_ID {
        Err(r.fail("an id past 2^53"))
    } else {
        Ok(())
    }
}

fn read_peer(r: &mut Reader<'_>, t: &Tables) -> Result<PeerId, Error> {
    let i = r.varint()?;
    t.peers
        .get(i as usize)
        .copied()
        .ok_or_else(|| r.fail("a peer index past the table"))
}

fn read_ref(r: &mut Reader<'_>, t: &Tables) -> Result<Option<Id>, Error> {
    let p = r.varint()?;
    if p == 0 {
        return Ok(None);
    }
    let peer = t
        .peers
        .get((p - 1) as usize)
        .copied()
        .ok_or_else(|| r.fail("a peer index past the table"))?;
    let c = r.varint()?;
    check_id(r, c)?;
    Ok(Some(Id::new(peer, c)))
}

fn read_string(r: &mut Reader<'_>, t: &Tables) -> Result<Arc<str>, Error> {
    let i = r.varint()?;
    t.strings
        .get(i as usize)
        .cloned()
        .ok_or_else(|| r.fail("a string index past the table"))
}

fn read_key(r: &mut Reader<'_>, t: &Tables, limits: &Limits) -> Result<Arc<str>, Error> {
    let k = read_string(r, t)?;
    if k.len() > limits.max_key_bytes {
        return Err(Error::Limit(LimitKind::KeyBytes));
    }
    Ok(k)
}

fn read_value(r: &mut Reader<'_>, t: &Tables, limits: &Limits) -> Result<Value, Error> {
    Ok(match r.u8()? {
        0 => Value::Null,
        1 => Value::Bool(false),
        2 => Value::Bool(true),
        3 => Value::Int(r.zigzag()?),
        4 => Value::Float(f64::from_bits(r.u64le()?)),
        5 => Value::Str(read_string(r, t)?),
        6 => {
            let n = r.varint()?;
            if n > limits.max_string_bytes as u64 {
                return Err(Error::Limit(LimitKind::StringBytes));
            }
            Value::Bytes(Arc::from(r.take(n as usize)?))
        }
        _ => return Err(r.fail("an unknown value tag")),
    })
}

fn read_write(r: &mut Reader<'_>, t: &Tables, limits: &Limits, back: bool) -> Result<Write, Error> {
    if !back {
        return Ok(Write::Choice(read_value(r, t, limits)?));
    }
    let value = if r.peek() == Some(7) {
        r.u8()?;
        None
    } else {
        Some(read_value(r, t, limits)?)
    };
    Ok(Write::Back {
        value,
        of: read_ref(r, t)?,
    })
}

fn read_pairs(
    r: &mut Reader<'_>,
    t: &Tables,
    limits: &Limits,
    drop_null: bool,
) -> Result<Pairs, Error> {
    let n = r.count(2)?;
    if n > limits.max_fields {
        return Err(Error::Limit(LimitKind::Fields));
    }
    let mut v: Vec<(Arc<str>, Value)> = Vec::with_capacity(n);
    for _ in 0..n {
        let k = read_key(r, t, limits)?;
        let val = read_value(r, t, limits)?;
        v.push((k, val));
    }
    Ok(normalize_pairs(v, drop_null))
}

/// Sorts pairs by key; a repeated key keeps its last value; `drop_null`
/// leaves `Null` values out (explicit marks).
pub(crate) fn normalize_pairs(v: Vec<(Arc<str>, Value)>, drop_null: bool) -> Pairs {
    let mut v: Vec<(usize, Arc<str>, Value)> = v
        .into_iter()
        .enumerate()
        .map(|(i, (k, x))| (i, k, x))
        .collect();
    v.sort_by(|a, b| a.1.cmp(&b.1).then(b.0.cmp(&a.0)));
    v.dedup_by(|b, a| a.1 == b.1);
    let v: Vec<(Arc<str>, Value)> = v
        .into_iter()
        .filter(|(_, _, x)| !(drop_null && x.is_null()))
        .map(|(_, k, x)| (k, x))
        .collect();
    if v.is_empty() {
        return no_pairs();
    }
    v.into()
}

fn read_vv(r: &mut Reader<'_>, t: &Tables, own: PeerId) -> Result<Vv, Error> {
    let n = r.count(2)?;
    let mut v: Vec<(PeerId, u64)> = Vec::with_capacity(n);
    for _ in 0..n {
        let p = read_peer(r, t)?;
        let c = r.varint()?;
        if c > MAX_ID + 1 {
            return Err(r.fail("a version entry past 2^53"));
        }
        if p == own {
            return Err(r.fail("a version that names its own peer"));
        }
        if c > 0 {
            v.push((p, c));
        }
    }
    v.sort_by_key(|x| x.0);
    if v.windows(2).any(|w| w[0].0 == w[1].0) {
        return Err(r.fail("a version that names a peer twice"));
    }
    if v.is_empty() {
        return Ok(no_vv());
    }
    Ok(v.into())
}

fn read_ranges(r: &mut Reader<'_>, t: &Tables) -> Result<Vec<IdRange>, Error> {
    let n = r.count(3)?;
    let mut v = Vec::with_capacity(n);
    for _ in 0..n {
        let p = read_peer(r, t)?;
        let c = r.varint()?;
        let len = r.varint()?;
        if len == 0 {
            return Err(r.fail("an empty range"));
        }
        if c > MAX_ID || len > MAX_ID + 1 - c {
            return Err(r.fail("a range past 2^53"));
        }
        v.push(IdRange::new(Id::new(p, c), len));
    }
    Ok(crate::op::normalize_ranges(v))
}

/// Decodes an update or a snapshot (whose checksum is checked and reported,
/// not required: `import` of a snapshot reads it like any update).
pub(crate) fn decode(bytes: &[u8], limits: &Limits) -> Result<Decoded, Error> {
    let mut r = Reader::new(bytes);
    let magic = r.take(4)?;
    let snapshot = if magic == MAGIC_UPDATE {
        false
    } else if magic == MAGIC_SNAPSHOT {
        true
    } else {
        return Err(r.fail("not an update or a snapshot of this format"));
    };
    let version = r.varint()?;
    if version == 0 {
        return Err(r.fail("format version 0"));
    }
    if version > VERSION {
        return Err(Error::UnsupportedFormat { version });
    }
    let doc = DocId::new(r.u64le()?);
    let flags = r.varint()?;
    if flags != 0 {
        return Err(r.fail("unknown flags"));
    }
    let checksum_ok = if snapshot {
        if bytes.len() < 4 {
            return Err(r.fail("no checksum"));
        }
        let body = &bytes[..bytes.len() - 4];
        let stored = u32::from_le_bytes([
            bytes[bytes.len() - 4],
            bytes[bytes.len() - 3],
            bytes[bytes.len() - 2],
            bytes[bytes.len() - 1],
        ]);
        crc32(body) == stored
    } else {
        true
    };
    // The operations end where the checksum begins.
    let end = if snapshot {
        bytes.len().saturating_sub(4)
    } else {
        bytes.len()
    };
    if end < r.pos() {
        return Err(r.fail("the input ends early"));
    }
    let mut r = Reader {
        data: &bytes[..end],
        pos: r.pos(),
    };
    let ns = r.count(1)?;
    let mut strings: Vec<Arc<str>> = Vec::with_capacity(ns);
    for _ in 0..ns {
        let n = r.varint()?;
        if n > limits.max_string_bytes as u64 {
            return Err(Error::Limit(LimitKind::StringBytes));
        }
        let b = r.take(n as usize)?;
        let s = std::str::from_utf8(b).map_err(|_| r.fail("a string that is not UTF-8"))?;
        strings.push(Arc::from(s));
    }
    let np = r.count(1)?;
    let mut peers = Vec::with_capacity(np);
    let mut seen = std::collections::HashSet::with_capacity(np);
    for _ in 0..np {
        let p = r.varint()?;
        if p > MAX_ID {
            return Err(r.fail("a peer id past 2^53"));
        }
        if !seen.insert(p) {
            return Err(r.fail("a peer listed twice"));
        }
        peers.push(PeerId::from_raw(p));
    }
    let t = Tables { strings, peers };
    let n = r.count(4)?;
    let mut ops = Vec::with_capacity(n);
    // (Consecutive insertions with the same parts share one allocation of them.)
    let mut last_ins: Option<Ins> = None;
    for _ in 0..n {
        ops.push(read_op(&mut r, &t, limits, version, &mut last_ins)?);
    }
    if !r.is_empty() {
        return Err(r.fail("bytes after the operations"));
    }
    Ok(Decoded {
        snapshot,
        doc,
        ops,
        checksum_ok,
    })
}

/// The copies of an insertion of peer `peer` at `counter` (checked against its length once
/// it is known).
fn read_copies(
    r: &mut Reader<'_>,
    t: &Tables,
    peer: PeerId,
    counter: u64,
) -> Result<Copies, Error> {
    let n = r.count(4)?;
    if n == 0 {
        return Err(r.fail("an insertion with copies that names none"));
    }
    let mut v: Vec<CopyRun> = Vec::with_capacity(n);
    for _ in 0..n {
        let at = r.varint()?;
        let len = r.varint()?;
        let p = read_peer(r, t)?;
        let c = r.varint()?;
        if len == 0 {
            return Err(r.fail("an empty run of copies"));
        }
        if at > MAX_ID || c > MAX_ID || len > MAX_ID + 1 - c || len > MAX_ID + 1 - at {
            return Err(r.fail("a run of copies past 2^53"));
        }
        if v.last().is_some_and(|l: &CopyRun| l.at + l.len > at) {
            return Err(r.fail("runs of copies out of order"));
        }
        if p == peer && c + len > counter {
            return Err(r.fail("a copy of what is not this peer's past"));
        }
        v.push(CopyRun {
            at,
            len,
            of: Id::new(p, c),
        });
    }
    Ok(v.into())
}

fn read_op(
    r: &mut Reader<'_>,
    t: &Tables,
    limits: &Limits,
    version: u64,
    last_ins: &mut Option<Ins>,
) -> Result<Op, Error> {
    let tag = r.u8()?;
    let peer = read_peer(r, t)?;
    let counter = r.varint()?;
    let lamport = r.varint()?;
    check_id(r, counter)?;
    check_id(r, lamport)?;
    if matches!(tag, 10 | 11) && version < 2 {
        return Err(r.fail("an insertion with copies in format version 1"));
    }
    if matches!(tag, 12..=14) && version < 3 {
        return Err(r.fail("a head or a move in format version 1 or 2"));
    }
    if tag == 15 && version < 4 {
        return Err(r.fail("a field that yields in format version 1 to 3"));
    }
    if tag == 16 && version < 4 {
        return Err(r.fail("a linked move in format version 1 to 3"));
    }
    if tag == 17 && version < 4 {
        return Err(r.fail("a deletion again in format version 1 to 3"));
    }
    let (body, len) = match tag {
        1 | 2 | 10 | 11 | 12 => {
            let left = read_ref(r, t)?;
            let right = read_ref(r, t)?;
            let rv = read_ref(r, t)?;
            let seen = read_vv(r, t, peer)?;
            let marks = read_pairs(r, t, limits, true)?;
            let copies = if tag == 10 || tag == 11 {
                read_copies(r, t, peer, counter)?
            } else {
                no_copies()
            };
            if let Some(last) = copies.last() {
                // (A text's length is known once its bytes are read.)
                if tag == 11 && last.at + last.len > 1 {
                    return Err(r.fail("copies past the insertion"));
                }
            }
            if tag == 1 || tag == 10 {
                let n = r.varint()?;
                if n == 0 {
                    return Err(r.fail("an empty text"));
                }
                if n > limits.max_string_bytes as u64 {
                    return Err(Error::Limit(LimitKind::StringBytes));
                }
                let b = r.take(n as usize)?;
                let s = std::str::from_utf8(b).map_err(|_| r.fail("a text that is not UTF-8"))?;
                let len = s.chars().count() as u64;
                if copies.last().is_some_and(|l| l.at + l.len > len) {
                    return Err(r.fail("copies past the insertion"));
                }
                // (An operation counts a text's characters in a `u32`: past it only with a
                // `max_string_bytes` raised past 4 GiB.)
                let Ok(len32) = u32::try_from(len) else {
                    return Err(Error::Limit(LimitKind::StringBytes));
                };
                (
                    Body::Text {
                        len: len32,
                        left,
                        right,
                        rv,
                        ins: ins_like(last_ins, ins(seen, marks, copies)),
                        text: s.into(),
                    },
                    len,
                )
            } else {
                let fields = read_pairs(r, t, limits, false)?;
                let head = if tag == 12 {
                    let n = r.count(1)?;
                    let mut p = Vec::with_capacity(n);
                    for _ in 0..n {
                        p.push(read_ref(r, t)?.ok_or_else(|| r.fail("a position that is none"))?);
                    }
                    Some(p.into())
                } else {
                    None
                };
                (
                    Body::Embed {
                        left,
                        right,
                        rv,
                        ins: ins_like(last_ins, ins(seen, marks, copies)),
                        parts: Box::new(EmbedParts { fields, head }),
                    },
                    1,
                )
            }
        }
        13 | 16 => {
            let k = r.count(1)?;
            if k == 0 {
                return Err(r.fail("a move of no section"));
            }
            let mut heads = Vec::with_capacity(k);
            for _ in 0..k {
                heads.push(read_ref(r, t)?.ok_or_else(|| r.fail("a head that is none"))?);
            }
            let mut sorted = heads.clone();
            sorted.sort_unstable();
            if sorted.windows(2).any(|w| w[0] == w[1]) {
                return Err(r.fail("a move that names a head twice"));
            }
            let m = r.count(1)?;
            let mut prefix = Vec::with_capacity(m);
            for _ in 0..m {
                prefix.push(read_ref(r, t)?.ok_or_else(|| r.fail("a position that is none"))?);
            }
            let gap = read_ref(r, t)?;
            let left = read_ref(r, t)?;
            let right = read_ref(r, t)?;
            let (links, releases, causes) = if tag == 16 {
                let n = r.count(1)?;
                let mut links: Vec<u32> = Vec::with_capacity(n);
                let mut causes: Vec<Prefix> = Vec::with_capacity(n);
                for _ in 0..n {
                    let i = r.varint()?;
                    if i == 0 || i >= k as u64 {
                        return Err(r.fail("a linked place that is no later head of the move"));
                    }
                    if links.last().is_some_and(|l| u64::from(*l) >= i) {
                        return Err(r.fail("linked places that do not ascend"));
                    }
                    links.push(i as u32);
                    let c = r.count(1)?;
                    if c == 0 {
                        return Err(r.fail("a link without a cause"));
                    }
                    let mut cs: Vec<Id> = Vec::with_capacity(c);
                    // (Each id checked against those read before it in a set: a crafted list
                    // is read in time linear in its length.)
                    let mut named: std::collections::HashSet<Id> =
                        std::collections::HashSet::with_capacity(c);
                    for _ in 0..c {
                        let id = read_ref(r, t)?.ok_or_else(|| r.fail("a cause that is none"))?;
                        if !named.insert(id) {
                            return Err(r.fail("a cause named twice"));
                        }
                        cs.push(id);
                    }
                    causes.push(cs.into());
                }
                let m = r.count(1)?;
                let mut releases: Vec<Id> = Vec::with_capacity(m);
                let mut named: std::collections::HashSet<Id> =
                    std::collections::HashSet::with_capacity(m);
                for _ in 0..m {
                    let id =
                        read_ref(r, t)?.ok_or_else(|| r.fail("a released choice that is none"))?;
                    if !named.insert(id) {
                        return Err(r.fail("a choice released twice"));
                    }
                    releases.push(id);
                }
                if links.is_empty() && releases.is_empty() {
                    return Err(r.fail("a linked move that links and releases nothing"));
                }
                (links.into(), releases.into(), causes.into())
            } else {
                (
                    crate::op::no_links(),
                    crate::op::no_prefix(),
                    crate::op::no_causes(),
                )
            };
            (
                Body::Move(Box::new(MoveOp {
                    order: crate::op::head_order(&heads),
                    heads: heads.into(),
                    prefix: prefix.into(),
                    gap,
                    left,
                    right,
                    links,
                    releases,
                    causes,
                })),
                k as u64,
            )
        }
        14 => {
            let head = read_ref(r, t)?.ok_or_else(|| r.fail("a key back without its head"))?;
            let of = read_ref(r, t)?;
            (
                Body::KeyBack {
                    head,
                    write: Write::Back { value: None, of },
                },
                1,
            )
        }
        3 => (
            Body::Delete {
                targets: read_ranges(r, t)?.into(),
                repeats: crate::op::no_prefix(),
            },
            1,
        ),
        17 => {
            let targets = read_ranges(r, t)?;
            let n = r.count(1)?;
            if n == 0 {
                return Err(r.fail("a deletion again that repeats nothing"));
            }
            let mut repeats: Vec<Id> = Vec::with_capacity(n);
            let mut named: std::collections::HashSet<Id> =
                std::collections::HashSet::with_capacity(n);
            for _ in 0..n {
                let id =
                    read_ref(r, t)?.ok_or_else(|| r.fail("a repeated deletion that is none"))?;
                if !named.insert(id) {
                    return Err(r.fail("a deletion repeated twice"));
                }
                repeats.push(id);
            }
            (
                Body::Delete {
                    targets: targets.into(),
                    repeats: repeats.into(),
                },
                1,
            )
        }
        4 => {
            let key = read_key(r, t, limits)?;
            let value = read_value(r, t, limits)?;
            let code = r.u8()?;
            if code > 0b1111 {
                return Err(r.fail("an unknown expand rule"));
            }
            let rule =
                Expand::from_code(code & 3).ok_or_else(|| r.fail("an unknown expand rule"))?;
            let reach = if code & 4 == 0 {
                Reach::Inside
            } else {
                Reach::Seen
            };
            let stops = if code & 8 == 0 {
                no_str()
            } else {
                read_key(r, t, limits)?
            };
            let vv = read_vv(r, t, peer)?;
            // What it names beyond its own version has no effect.
            let direct = known_ranges(read_ranges(r, t)?, &vv, peer, counter);
            (
                Body::Mark(Box::new(SetMark {
                    key,
                    value,
                    rule,
                    reach,
                    stops,
                    vv,
                    direct: direct.into(),
                })),
                1,
            )
        }
        5 | 8 => {
            let target = read_ref(r, t)?.ok_or_else(|| r.fail("a field without its object"))?;
            let key = read_key(r, t, limits)?;
            let write = read_write(r, t, limits, tag == 8)?;
            (Body::Field { target, key, write }, 1)
        }
        15 => {
            let target = read_ref(r, t)?.ok_or_else(|| r.fail("a field without its object"))?;
            let key = read_key(r, t, limits)?;
            let value = read_value(r, t, limits)?;
            let seen = read_vv(r, t, peer)?;
            (
                Body::Field {
                    target,
                    key,
                    write: Write::Yielding {
                        value,
                        seen: Box::new(seen),
                    },
                },
                1,
            )
        }
        6 | 9 => {
            let map = read_key(r, t, limits)?;
            let key = read_key(r, t, limits)?;
            let write = read_write(r, t, limits, tag == 9)?;
            (Body::MapSet { map, key, write }, 1)
        }
        7 => {
            let n = r.count(3)?;
            let mut targets = Vec::with_capacity(n);
            for _ in 0..n {
                let c = r.varint()?;
                let len = r.varint()?;
                let count = r.varint()?;
                if len == 0 || c >= counter || len > counter - c {
                    return Err(r.fail("an undo of what is not this peer's past"));
                }
                if count > MAX_ID {
                    return Err(r.fail("an undo count past 2^53"));
                }
                targets.push(UndoTarget {
                    counter: c,
                    len,
                    count,
                });
            }
            (
                Body::Undo {
                    targets: targets.into(),
                },
                1,
            )
        }
        _ => return Err(r.fail("an unknown operation")),
    };
    if len > MAX_ID + 1 - counter || len > MAX_ID + 1 - lamport {
        return Err(r.fail("an operation past 2^53"));
    }
    Ok(Op {
        id: Id::new(peer, counter),
        lamport,
        body,
    })
}
