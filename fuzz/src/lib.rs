//! What the fuzz targets of iw-crdt share: a counting allocator ([`alloc`]: the memory held
//! for an input, leaks), the checks every input must pass ([`check`]), sessions of three
//! replicas as data ([`plan`]: read from the fuzzer's bytes, or honest ones made from a seed),
//! the document with history inputs are also imported into, and the framing of several updates
//! in one input.

pub mod alloc;
pub mod check;
pub mod plan;
pub mod rng;
pub mod targets;

use std::sync::OnceLock;

use iw_crdt::{Doc, DocId, DocOptions, PeerId};

/// The id of every document of the targets (an update of another is refused at its header).
pub const DOC: u64 = 5;

pub fn doc_id() -> DocId {
    DocId::new(DOC)
}

/// An empty replica.
pub fn empty(peer: u64) -> Doc {
    Doc::new(PeerId::new(peer).unwrap(), doc_id(), DocOptions::default())
}

/// The honest session of the document with history: its seed and steps.
pub const HISTORY: (u64, usize) = (1, 160);

/// The snapshot of a document with history (sections, moves, marks of every rule, embeds,
/// fields, maps, copies, undos and redos of three peers), made once.
pub fn history() -> &'static [u8] {
    static H: OnceLock<Vec<u8>> = OnceLock::new();
    H.get_or_init(|| {
        let mut run = plan::Run::plan(&plan::Plan::random(HISTORY.0, HISTORY.1), false);
        run.sync_all();
        run.docs[0].snapshot()
    })
}

/// A replica loaded from [`history`].
pub fn history_doc(peer: u64) -> Doc {
    Doc::from_snapshot(PeerId::new(peer).unwrap(), DocOptions::default(), history())
        .expect("the history loads")
}

/// Everything a target makes once, made before the first input is measured (statics of the
/// crate made on first use would look like a leak of the first input that reaches them).
pub fn warm() {
    static W: OnceLock<()> = OnceLock::new();
    W.get_or_init(|| {
        history();
        for seed in 0..8 {
            let mut run = plan::Run::plan(&plan::Plan::random(seed, 60), true);
            run.finish();
        }
    });
}

/// Several updates in one input: each `u16le length | bytes`, the last one what is left when
/// the length passes the end. At most `max`.
pub fn split(data: &[u8], max: usize) -> Vec<&[u8]> {
    let mut out = Vec::new();
    let mut rest = data;
    while !rest.is_empty() && out.len() + 1 < max {
        if rest.len() < 2 {
            break;
        }
        let n = usize::from(u16::from_le_bytes([rest[0], rest[1]]));
        rest = &rest[2..];
        if n > rest.len() {
            break;
        }
        out.push(&rest[..n]);
        rest = &rest[n..];
    }
    if !rest.is_empty() || out.is_empty() {
        out.push(rest);
    }
    out
}

/// What [`split`] reads (parts longer than 65,535 bytes are cut).
pub fn join(parts: &[&[u8]]) -> Vec<u8> {
    let mut out = Vec::new();
    for p in parts {
        let p = &p[..p.len().min(usize::from(u16::MAX))];
        out.extend_from_slice(&(p.len() as u16).to_le_bytes());
        out.extend_from_slice(p);
    }
    out
}

/// CRC-32 (IEEE 802.3), as a snapshot's checksum.
pub fn crc32(data: &[u8]) -> u32 {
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

/// A snapshot's bytes with the checksum made right (so that mutations reach the decoder of a
/// snapshot, not only its checksum): `None` when it is no snapshot.
pub fn fix_crc(data: &[u8]) -> Option<Vec<u8>> {
    if data.len() < 8 || &data[..4] != b"RTCS" {
        return None;
    }
    let mut v = data.to_vec();
    let n = v.len() - 4;
    let c = crc32(&v[..n]);
    v[n..].copy_from_slice(&c.to_le_bytes());
    Some(v)
}
