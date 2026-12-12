//! Round 4 probe: what crafted yielding writes that are void cost, one update into a fresh replica,
//! then 10,000 reads of the field; growth by doubling. `RV4_SIZES` (n), `RV4_P` (the peers a version
//! names, default 1,000).
//!
//! - `empty`: y0 names `p` peers; then `n` yielding writes of the same peer with empty versions (each
//!   void at the first peer it lacks).
//! - `late`: y0 names `p` peers; then `n` yielding writes each naming the same `p` peers, the last one
//!   a counter lower (each void at its last entry: O(p) a write, O(input) in all).
//! - `lamport`: `n` yielding writes whose Lamport times go down (each void at once).
//! - `alternate`: `n` yielding writes, every other one void (its version lacks the plain write the
//!   others name), and one plain write of another peer that only the void ones do not name.
//! - `writers`: `q = n / 8` crafted peers, each 8 yielding writes, versions down and up in turns.

use crate::craft::{Crafted, Kind, encode};

use iw_crdt::{Doc, DocId, DocOptions, Id, InsertMarks, PeerId, Value, VersionVector};
use std::time::Instant;

fn base() -> (Doc, Id) {
    let mut a = Doc::new(
        PeerId::new(1).unwrap(),
        DocId::new(9),
        DocOptions::default(),
    );
    let e = a
        .transact()
        .insert_embed(0, &[("f", Value::Int(0))], InsertMarks::Exact(&[]))
        .unwrap();
    a.close_group();
    (a, e)
}

fn measure(name: &str, n: usize, ops: &[Crafted], extra: Option<Vec<u8>>) -> (usize, f64, f64) {
    let (a, e) = base();
    let u = encode(9, (1, 0), ops);
    let mut x = Doc::new(
        PeerId::new(2).unwrap(),
        DocId::new(9),
        DocOptions::default(),
    );
    x.import(&a.export_since(&VersionVector::new())).unwrap();
    if let Some(p) = &extra {
        x.import(p).unwrap();
    }
    let t = Instant::now();
    x.import(&u).unwrap();
    let ti = t.elapsed().as_secs_f64();
    let t = Instant::now();
    let mut s = 0u64;
    for _ in 0..10_000 {
        if x.field(e, "f").is_some() {
            s += 1;
        }
    }
    let tr = t.elapsed().as_secs_f64();
    let _ = (name, n, s);
    (u.len(), ti, tr)
}

fn y(peer: u64, counter: u64, lamport: u64, vv: Vec<(u64, u64)>) -> Crafted {
    Crafted {
        peer,
        counter,
        lamport,
        kind: Kind::Yield {
            value: counter as i64,
            vv,
        },
    }
}

/// A register read by writer grows as 0.1.0's, with void writes in it (the void shapes of the
/// review, each linear in its writes): integration x2.6 or less a doubling. With the long tests.
#[test]
#[ignore]
fn a_register_read_by_writer_grows_as_today() {
    let sizes: Vec<usize> = std::env::var("RV4_SIZES")
        .ok()
        .map(|s| s.split(',').map(|x| x.parse().unwrap()).collect())
        .unwrap_or(vec![1000, 2000, 4000, 8000]);
    let p: u64 = std::env::var("RV4_P")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(1000);
    let big: Vec<(u64, u64)> = (0..p).map(|i| (1000 + i, 5)).collect();
    let mut last: std::collections::HashMap<&str, f64> = std::collections::HashMap::new();
    for &n in &sizes {
        let shapes: Vec<(&str, Vec<Crafted>)> = vec![
            ("empty", {
                let mut v = vec![y(9, 0, 10, big.clone())];
                v.extend((1..=n as u64).map(|c| y(9, c, 10 + c, vec![])));
                v
            }),
            ("late", {
                let mut v = vec![y(9, 0, 10, big.clone())];
                let mut low = big.clone();
                low.last_mut().unwrap().1 = 4;
                v.extend((1..=n as u64).map(|c| y(9, c, 10 + c, low.clone())));
                v
            }),
            (
                "lamport",
                (0..n as u64)
                    .map(|c| y(9, c, 1_000_000 - c, vec![(1, 1)]))
                    .collect(),
            ),
            (
                "alternate",
                (0..n as u64)
                    .map(|c| {
                        y(
                            9,
                            c,
                            10 + c,
                            if c % 2 == 0 {
                                vec![(1, 1), (3, 1)]
                            } else {
                                vec![(1, 1)]
                            },
                        )
                    })
                    .collect(),
            ),
            ("writers", {
                let q = (n / 8).max(1) as u64;
                let mut v = Vec::new();
                for w in 0..q {
                    for c in 0..8u64 {
                        let vv = if c % 2 == 0 {
                            vec![(1, 1), (3, 1)]
                        } else {
                            vec![(1, 1)]
                        };
                        v.push(y(10 + w, c, 10 + c, vv));
                    }
                }
                v
            }),
        ];
        for (name, ops) in shapes {
            // (A plain write of peer 3 that the versions naming (3, 1) had integrated.)
            let plain = encode(
                9,
                (1, 0),
                &[Crafted {
                    peer: 3,
                    counter: 0,
                    lamport: 5,
                    kind: Kind::Field { value: -1 },
                }],
            );
            let (bytes, ti, tr) = measure(name, n, &ops, Some(plain));
            let g = last
                .get(name)
                .map(|l| format!(", x{:.1} for x2", ti / l))
                .unwrap_or_default();
            if let Some(l) = last.get(name)
                && n >= 4000
            {
                assert!(ti / l <= 2.6, "{name} at {n}: x{:.2} a doubling", ti / l);
            }
            println!(
                "{name:<9} n = {n:>6}: input {bytes:>9} bytes, integration {ti:.3} s{g}, 10,000 reads {tr:.3} s, {:.2} s per 100 KB",
                ti / (bytes as f64 / 1e5)
            );
            last.insert(name, ti);
        }
    }
}
