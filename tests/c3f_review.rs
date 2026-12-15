//! The independent review of Inner Word's Release A, C3 follow-up (E1, E2, E4 on this branch):
//! attempts to make 0.2.1 differ from 0.2.0, or replicas differ from one another.
//!
//! - `three_peers_heavy_undo_like_020`: three peers, many writes to a few registers (plain and
//!   yielding fields, map entries), marks, moves, undo and redo at a high rate, transactions
//!   aborted, updates exchanged pairwise in a random order. After every exchange each replica of
//!   0.2.1 gives 0.2.0's snapshot, update, digest and text, holds its invariants (E4's cache of
//!   the shown write is held against the full scan there), and a replica loaded cold from its
//!   snapshot reads every field and map entry alike. At the end the three converge.
//! - `hostile_updates_like_020`: real updates of such a session, bytes flipped, cut and
//!   repeated, imported by both versions in sequence: refused alike or the same bytes out, never
//!   a panic. `C3F_SEEDS` sets the seeds of both (default 12 and 200).

/// The same session for both versions (a macro: the two crates have their own types).
macro_rules! session {
    ($m:ident, $c:path) => {
        pub mod $m {
            use c::{Destination, Doc, DocId, DocOptions, InsertMarks, PeerId, Value};
            use $c as c;

            pub struct Rng(pub u64);
            impl Rng {
                pub fn draw(&mut self) -> u64 {
                    let mut x = self.0;
                    x ^= x << 13;
                    x ^= x >> 7;
                    x ^= x << 17;
                    self.0 = x;
                    x
                }
                pub fn below(&mut self, n: usize) -> usize {
                    if n == 0 {
                        0
                    } else {
                        (self.draw() % n as u64) as usize
                    }
                }
            }

            pub fn peers() -> Vec<Doc> {
                let doc = DocId::new(0xc3f);
                (1..=3)
                    .map(|p| Doc::new(PeerId::new(p).unwrap(), doc, DocOptions::default()))
                    .collect()
            }

            pub fn from_snap(bytes: &[u8]) -> Vec<Doc> {
                (101..=103)
                    .map(|p| {
                        Doc::from_snapshot(PeerId::new(p).unwrap(), DocOptions::default(), bytes)
                            .expect("the snapshot loads")
                    })
                    .collect()
            }

            pub fn out(d: &Doc) -> (Vec<u8>, Vec<u8>, u64, String) {
                let none = c::VersionVector::decode(&[0]).unwrap();
                (d.snapshot(), d.export_since(&none), d.digest(), d.text())
            }

            /// Every field of every section and every map entry, as text (the reads E4 caches).
            pub fn reads(d: &Doc) -> String {
                let mut s = String::new();
                for h in d.sections() {
                    s.push_str(&format!("{:?}\n", d.fields(h)));
                }
                for k in ["k1", "k2", "k3"] {
                    s.push_str(&format!("{:?}\n", d.map_get("threads", k)));
                }
                s
            }

            pub fn cold(d: &Doc) -> Doc {
                Doc::from_snapshot(
                    PeerId::new(77).unwrap(),
                    DocOptions::default(),
                    &d.snapshot(),
                )
                .expect("its own snapshot loads")
            }

            pub fn edit(d: &mut Doc, r: &mut Rng) {
                let n = d.len();
                let heads = d.sections();
                let pick = r.below(100);
                let abort = r.below(12) == 0;
                let mut tx = d.transact();
                let _ = match pick {
                    0..=24 => {
                        let words = ["a", "word ", "é", "\n"];
                        tx.insert(r.below(n + 1), words[r.below(4)], InsertMarks::Inherit)
                    }
                    25..=32 if n > 0 => {
                        let at = r.below(n);
                        tx.delete(at..at + 1 + r.below(3).min(n - at - 1))
                    }
                    33..=37 => tx
                        .insert_head(
                            r.below(n + 1),
                            &[("kind", Value::Str("p".into())), ("level", Value::Int(0))],
                            InsertMarks::Inherit,
                        )
                        .map(|_| ()),
                    // Few registers, many writes: the cache of the shown write is used.
                    38..=57 if !heads.is_empty() => {
                        let h = heads[r.below(heads.len().min(3))];
                        tx.set_field(h, "level", Value::Int(r.below(4) as i64))
                    }
                    58..=69 if !heads.is_empty() => {
                        let h = heads[r.below(heads.len().min(3))];
                        let k = ["p", "h2", "quote"][r.below(3)];
                        tx.set_field_yielding(h, "kind", Value::Str(k.into()))
                    }
                    70..=79 => tx.map_set(
                        "threads",
                        ["k1", "k2", "k3"][r.below(3)],
                        Value::Int(r.below(5) as i64),
                    ),
                    80..=87 if n > 2 => {
                        let at = r.below(n - 1);
                        let v = if r.below(2) == 0 {
                            Value::Bool(true)
                        } else {
                            Value::Null
                        };
                        tx.mark(at..at + 1 + r.below(4).min(n - at - 2), "bold", v)
                    }
                    88..=92 if heads.len() > 1 => tx.move_sections(
                        &[heads[r.below(heads.len())]],
                        Destination::Before(heads[r.below(heads.len())]),
                    ),
                    _ => Ok(()),
                };
                if abort {
                    tx.abort();
                } else {
                    tx.commit();
                }
                d.close_group();
                match r.below(100) {
                    0..=19 => {
                        let _ = d.undo();
                    }
                    20..=29 => {
                        let _ = d.redo();
                    }
                    _ => {}
                }
            }

            /// One step: an edit of a peer, or an update from one peer to another.
            pub fn step(ds: &mut [Doc], r: &mut Rng) -> Option<Vec<u8>> {
                if r.below(4) == 0 {
                    let (a, b) = (r.below(3), r.below(3));
                    if a == b {
                        return None;
                    }
                    let u = ds[a].export_since(&ds[b].version());
                    ds[b].import(&u).expect("a peer's update is taken");
                    Some(u)
                } else {
                    let p = r.below(3);
                    edit(&mut ds[p], r);
                    None
                }
            }

            pub fn sync_all(ds: &mut [Doc]) {
                for _ in 0..2 {
                    for a in 0..3 {
                        for b in 0..3 {
                            if a != b {
                                let u = ds[a].export_since(&ds[b].version());
                                ds[b].import(&u).expect("taken");
                            }
                        }
                    }
                }
            }

            pub fn import_seq(parts: &[Vec<u8>]) -> (Vec<Result<(), String>>, Vec<u8>, u64) {
                let mut d = Doc::new(
                    PeerId::new(9).unwrap(),
                    DocId::new(0xc3f),
                    DocOptions::default(),
                );
                let answers = parts
                    .iter()
                    .map(|p| d.import(p).map(|_| ()).map_err(|e| format!("{e:?}")))
                    .collect();
                (answers, d.snapshot(), d.digest())
            }
        }
    };
}

session!(now, iw_crdt);
session!(old, iw_crdt_020);

fn seeds(default: u64) -> u64 {
    std::env::var("C3F_SEEDS")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(default)
}

#[test]
fn three_peers_heavy_undo_like_020() {
    for seed in 1..=seeds(12) {
        let mut a = now::peers();
        let mut b = old::peers();
        let mut r = now::Rng(0x9e37_79b9_7f4a_7c15 ^ seed);
        let mut s = old::Rng(0x9e37_79b9_7f4a_7c15 ^ seed);
        for i in 0..1500 {
            let ua = now::step(&mut a, &mut r);
            let _ = old::step(&mut b, &mut s);
            if ua.is_some() || i % 97 == 0 {
                for p in 0..3 {
                    assert!(
                        now::out(&a[p]) == old::out(&b[p]),
                        "seed {seed} step {i} peer {p}: 0.2.1 differs from 0.2.0"
                    );
                    if let Err(e) = a[p].check_invariants() {
                        panic!("seed {seed} step {i} peer {p}: {e}");
                    }
                    assert_eq!(
                        now::reads(&a[p]),
                        now::reads(&now::cold(&a[p])),
                        "seed {seed} step {i} peer {p}: warm reads differ from a cold load"
                    );
                }
            }
        }
        now::sync_all(&mut a);
        old::sync_all(&mut b);
        for p in 0..3 {
            assert!(
                now::out(&a[p]).2 == now::out(&a[0]).2,
                "seed {seed}: not converged"
            );
            assert!(
                now::out(&a[p]) == old::out(&b[p]),
                "seed {seed} end peer {p}"
            );
            assert_eq!(now::reads(&a[p]), now::reads(&a[0]), "seed {seed}: reads");
        }
    }
}

#[test]
fn hostile_updates_like_020() {
    // Real updates of a session, then mangled.
    let mut a = now::peers();
    let mut r = now::Rng(0xbad_5eed);
    let mut real: Vec<Vec<u8>> = Vec::new();
    for _ in 0..600 {
        if let Some(u) = now::step(&mut a, &mut r) {
            real.push(u);
        }
    }
    let none = iw_crdt::VersionVector::decode(&[0]).unwrap();
    real.push(a[0].export_since(&none));
    real.push(a[0].snapshot());
    let mut m = now::Rng(0x5a5a);
    for k in 0..seeds(200) {
        let mut parts: Vec<Vec<u8>> = Vec::new();
        for _ in 0..1 + m.below(4) {
            let mut u = real[m.below(real.len())].clone();
            match m.below(4) {
                0 if !u.is_empty() => {
                    let i = m.below(u.len());
                    u[i] ^= 1 << m.below(8);
                }
                1 if !u.is_empty() => {
                    let cut = m.below(u.len());
                    u.truncate(cut);
                }
                2 if !u.is_empty() => {
                    let i = m.below(u.len());
                    u[i] = [0x00, 0x7f, 0x80, 0xff][m.below(4)];
                }
                _ => {}
            }
            parts.push(u);
        }
        let x = std::panic::catch_unwind(|| now::import_seq(&parts));
        let y = std::panic::catch_unwind(|| old::import_seq(&parts));
        match (x, y) {
            (Ok(x), Ok(y)) => assert!(
                x == y,
                "case {k}: 0.2.1 and 0.2.0 differ: {:?} / {:?}",
                x.0,
                y.0
            ),
            (Err(_), Err(_)) => panic!("case {k}: both versions panic on hostile bytes"),
            (Err(_), Ok(_)) => panic!("case {k}: 0.2.1 panics where 0.2.0 does not"),
            (Ok(_), Err(_)) => panic!("case {k}: 0.2.0 panics where 0.2.1 does not"),
        }
    }
}

/// An old snapshot (`C3F_SNAP`, a long run's that 0.2.0 wrote: cf-a0's writer-200000.snap) loaded
/// by both versions as three peers, written back, then edited by the session above: the same
/// bytes, digests and texts, and 0.2.1's invariants (E4's cache against the full scan) hold.
#[test]
fn an_old_snapshot_edited_like_020() {
    let Ok(path) = std::env::var("C3F_SNAP") else {
        eprintln!("an_old_snapshot_edited_like_020: C3F_SNAP not set, nothing to read");
        return;
    };
    let bytes = std::fs::read(&path).expect("C3F_SNAP reads");
    let mut a = now::from_snap(&bytes);
    let mut b = old::from_snap(&bytes);
    assert!(
        a[0].snapshot() == bytes,
        "0.2.1 does not write the snapshot back as it read it"
    );
    assert!(
        b[0].snapshot() == bytes,
        "0.2.0 does not write the snapshot back as it read it"
    );
    let mut r = now::Rng(0x01d5_0a90_0077);
    let mut s = old::Rng(0x01d5_0a90_0077);
    for i in 0..600 {
        now::step(&mut a, &mut r);
        old::step(&mut b, &mut s);
        if i % 150 == 149 {
            for p in 0..3 {
                assert!(
                    a[p].digest() == b[p].digest(),
                    "step {i} peer {p}: digests differ"
                );
                assert!(
                    a[p].text() == b[p].text(),
                    "step {i} peer {p}: texts differ"
                );
                assert_eq!(
                    now::reads(&a[p]),
                    now::reads(&now::cold(&a[p])),
                    "step {i} peer {p}"
                );
            }
        }
    }
    now::sync_all(&mut a);
    old::sync_all(&mut b);
    for p in 0..3 {
        assert!(now::out(&a[p]) == old::out(&b[p]), "the end, peer {p}");
        a[p].check_invariants().expect("invariants");
    }
}

/// E4's cache of the shown write is two atomics stored and loaded `Relaxed` (`Reg::shown`, then
/// `Reg::shown_at`), and `Doc` is `Sync`: a reader on another core may see the new epoch with
/// the old write (Apple Silicon reorders such stores). Readers on several threads, right after
/// each undo or redo turns the register's answer over, must all read what a cold load reads.
/// `C3F_RACE` rounds (default 2,000).
#[test]
fn concurrent_reads_after_an_undo_agree() {
    use iw_crdt::{Doc, DocId, DocOptions, InsertMarks, PeerId, Value};
    let mut d = Doc::new(
        PeerId::new(1).unwrap(),
        DocId::new(7),
        DocOptions::default(),
    );
    let h = {
        let mut tx = d.transact();
        let h = tx
            .insert_head(0, &[("level", Value::Int(0))], InsertMarks::Inherit)
            .expect("a head");
        tx.commit();
        h
    };
    d.close_group();
    for v in 1..=3 {
        let mut tx = d.transact();
        tx.set_field(h, "level", Value::Int(v)).expect("a write");
        tx.commit();
        d.close_group();
    }
    d.undo().expect("undo of 3");
    let rounds = seeds(2000);
    let mut wrong = 0;
    for k in 0..rounds {
        if k % 2 == 0 {
            d.undo().expect("undo");
        } else {
            d.redo().expect("redo");
        }
        let want = Doc::from_snapshot(
            PeerId::new(77).unwrap(),
            DocOptions::default(),
            &d.snapshot(),
        )
        .expect("loads")
        .field(h, "level");
        let barrier = std::sync::Barrier::new(4);
        let got: Vec<Option<Value>> = std::thread::scope(|s| {
            let hs: Vec<_> = (0..4)
                .map(|_| {
                    s.spawn(|| {
                        barrier.wait();
                        (0..8).map(|_| d.field(h, "level")).collect::<Vec<_>>()
                    })
                })
                .collect();
            hs.into_iter().flat_map(|t| t.join().unwrap()).collect()
        });
        wrong += got.iter().filter(|g| **g != want).count();
    }
    assert_eq!(
        wrong, 0,
        "reads on other threads that saw a stale shown write"
    );
}
