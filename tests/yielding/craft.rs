//! Round 4 probes: crafted updates written byte by byte (FORMAT.md, version 4), for operations an
//! honest writer never makes: a yielding field whose version or Lamport time is below the one
//! before it of its own peer in the same register.

#![allow(dead_code)]

/// One crafted operation of peer `peer` (every one a field of the embed `embed`, key "f").
#[derive(Clone, Debug)]
pub struct Crafted {
    pub peer: u64,
    pub counter: u64,
    pub lamport: u64,
    pub kind: Kind,
}

#[derive(Clone, Debug)]
pub enum Kind {
    /// Tag 15: a yielding write of `value`, with this version (peer id, counter).
    Yield { value: i64, vv: Vec<(u64, u64)> },
    /// Tag 5: a plain write.
    Field { value: i64 },
    /// Tag 7: undo counts for operations of its own peer (counter, length, count).
    Undo { targets: Vec<(u64, u64, u64)> },
}

fn varint(out: &mut Vec<u8>, mut v: u64) {
    loop {
        let b = (v & 0x7f) as u8;
        v >>= 7;
        if v == 0 {
            out.push(b);
            return;
        }
        out.push(b | 0x80);
    }
}

fn zigzag(n: i64) -> u64 {
    ((n << 1) ^ (n >> 63)) as u64
}

/// An update (version 4) of document `doc` holding `ops`, in this order; the embed is
/// `(embed_peer, embed_counter)`.
pub fn encode(doc: u64, embed: (u64, u64), ops: &[Crafted]) -> Vec<u8> {
    let mut peers: Vec<u64> = vec![embed.0];
    let add = |p: u64, peers: &mut Vec<u64>| {
        if !peers.contains(&p) {
            peers.push(p);
        }
    };
    for o in ops {
        add(o.peer, &mut peers);
        if let Kind::Yield { vv, .. } = &o.kind {
            for &(p, _) in vv {
                add(p, &mut peers);
            }
        }
    }
    let idx = |p: u64| peers.iter().position(|&x| x == p).unwrap() as u64;
    let mut out = Vec::new();
    out.extend_from_slice(b"RTCU");
    varint(&mut out, 4);
    out.extend_from_slice(&doc.to_le_bytes());
    varint(&mut out, 0);
    // strings: "f"
    varint(&mut out, 1);
    varint(&mut out, 1);
    out.push(b'f');
    varint(&mut out, peers.len() as u64);
    for &p in &peers {
        varint(&mut out, p);
    }
    varint(&mut out, ops.len() as u64);
    for o in ops {
        let tag = match o.kind {
            Kind::Yield { .. } => 15,
            Kind::Field { .. } => 5,
            Kind::Undo { .. } => 7,
        };
        out.push(tag);
        varint(&mut out, idx(o.peer));
        varint(&mut out, o.counter);
        varint(&mut out, o.lamport);
        match &o.kind {
            Kind::Yield { value, vv } => {
                varint(&mut out, idx(embed.0) + 1);
                varint(&mut out, embed.1);
                varint(&mut out, 0);
                out.push(3);
                varint(&mut out, zigzag(*value));
                let mut v: Vec<(u64, u64)> = vv
                    .iter()
                    .copied()
                    .filter(|&(p, c)| p != o.peer && c > 0)
                    .collect();
                v.sort();
                v.dedup_by_key(|x| x.0);
                varint(&mut out, v.len() as u64);
                for (p, c) in v {
                    varint(&mut out, idx(p));
                    varint(&mut out, c);
                }
            }
            Kind::Field { value } => {
                varint(&mut out, idx(embed.0) + 1);
                varint(&mut out, embed.1);
                varint(&mut out, 0);
                out.push(3);
                varint(&mut out, zigzag(*value));
            }
            Kind::Undo { targets } => {
                varint(&mut out, targets.len() as u64);
                for &(c, l, n) in targets {
                    varint(&mut out, c);
                    varint(&mut out, l);
                    varint(&mut out, n);
                }
            }
        }
    }
    out
}
