//! A rough timing of the engine on a book-sized document: 10,000 blocks (an
//! embed with 13 fields, then about 360 characters in spans, one in six bold),
//! typed in pieces of 1 to 5 characters, an undo group closed at every space.
//!
//! ```bash
//! cargo run -p iw-crdt --release --example perf
//! ```

use std::time::{Duration, Instant};

use iw_crdt::{Doc, DocId, DocOptions, Expand, InsertMarks, MarkRules, PeerId, Value};

struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }
    fn below(&mut self, n: usize) -> usize {
        (self.next() % n.max(1) as u64) as usize
    }
}

fn opts() -> DocOptions {
    DocOptions {
        marks: MarkRules::new(Expand::After)
            .with_key("link", Expand::None)
            .with_prefix("comment:", Expand::None),
        ..DocOptions::default()
    }
}

fn fields(i: usize) -> Vec<(String, Value)> {
    vec![
        ("id".into(), Value::Int(i as i64 + 1)),
        ("kind".into(), Value::from("paragraph")),
        ("align".into(), Value::from("left")),
        ("indent".into(), Value::Int(0)),
        ("size".into(), Value::Null),
        ("level".into(), Value::Null),
        ("checked".into(), Value::Null),
        ("lang".into(), Value::Null),
    ]
}

fn text_of(rng: &mut Rng, n: usize) -> String {
    let mut s = String::new();
    while s.len() < n {
        let w = 2 + rng.below(8);
        for _ in 0..w {
            s.push((b'a' + rng.below(26) as u8) as char);
        }
        s.push(' ');
    }
    s
}

fn ms(d: Duration) -> f64 {
    d.as_secs_f64() * 1000.0
}

fn pct(v: &mut [f64], p: f64) -> f64 {
    v.sort_by(|a, b| a.partial_cmp(b).unwrap());
    v[((v.len() - 1) as f64 * p).round() as usize]
}

/// A document cut into many pieces (a character typed at a random place each
/// time), then keystrokes in it and a load: the cost of a leaf split and of a
/// history unlike the book's.
fn many_pieces(n: usize) {
    let mut rng = Rng(3);
    let mut d = Doc::new(PeerId::new(1).unwrap(), DocId::new(2), opts());
    let t = Instant::now();
    for _ in 0..n {
        let at = rng.below(d.len() + 1);
        d.transact()
            .insert(at, "x", InsertMarks::Exact(&[]))
            .unwrap();
    }
    println!(
        "{n} insertions at random places: {:.2} s, {:?}",
        t.elapsed().as_secs_f64(),
        d.stats()
    );
    let mut lat = Vec::new();
    for _ in 0..20_000 {
        let at = rng.below(d.len() + 1);
        let v = d.version();
        let t = Instant::now();
        d.transact()
            .insert(at, "y", InsertMarks::Exact(&[]))
            .unwrap();
        let u = d.export_since(&v);
        lat.push(ms(t.elapsed()));
        assert!(!u.is_empty());
    }
    println!(
        "a keystroke at a random place: p50 {:.4} ms, p99 {:.4} ms, max {:.4} ms",
        pct(&mut lat.clone(), 0.5),
        pct(&mut lat.clone(), 0.99),
        pct(&mut lat, 1.0)
    );
    let snap = d.snapshot();
    let t = Instant::now();
    let l = Doc::from_snapshot(PeerId::new(2).unwrap(), opts(), &snap).unwrap();
    println!(
        "its load: {:.0} ms of {:.1} MB",
        ms(t.elapsed()),
        snap.len() as f64 / 1e6
    );
    l.check_invariants().unwrap();
}

/// Two histories of `n` insertions each, made apart, all at one place: the scan
/// of concurrent siblings.
fn one_place(n: usize) {
    for backwards in [false, true] {
        let mut a = Doc::new(PeerId::new(1).unwrap(), DocId::new(2), opts());
        a.transact()
            .insert(0, "[]", InsertMarks::Exact(&[]))
            .unwrap();
        let mut b = Doc::from_snapshot(PeerId::new(2).unwrap(), opts(), &a.snapshot()).unwrap();
        let (va, vb) = (a.version(), b.version());
        for d in [&mut a, &mut b] {
            for k in 0..n {
                // Typed before the last one, or with an embed between, so that nothing
                // coalesces.
                let at = if backwards { 1 } else { d.len() - 1 };
                if k % 2 == 0 {
                    d.transact()
                        .insert(at, "x", InsertMarks::Exact(&[]))
                        .unwrap();
                } else {
                    d.transact()
                        .insert_embed(at, &[], InsertMarks::Exact(&[]))
                        .unwrap();
                }
            }
        }
        let u = b.export_since(&va);
        let t = Instant::now();
        a.import(&u).unwrap();
        println!(
            "{n} + {n} insertions at one place, {}: merged in {:.1} ms",
            if backwards { "backwards" } else { "forwards" },
            ms(t.elapsed())
        );
        let u = a.export_since(&vb);
        b.import(&u).unwrap();
        assert_eq!(a.text(), b.text());
    }
}

fn main() {
    match std::env::args().nth(1).as_deref() {
        Some("pieces") => {
            let n = std::env::args()
                .nth(2)
                .and_then(|s| s.parse().ok())
                .unwrap_or(1_000_000);
            return many_pieces(n);
        }
        Some("one-place") => {
            let n = std::env::args()
                .nth(2)
                .and_then(|s| s.parse().ok())
                .unwrap_or(3_000);
            return one_place(n);
        }
        _ => {}
    }
    let blocks: usize = std::env::args()
        .nth(1)
        .and_then(|s| s.parse().ok())
        .unwrap_or(10_000);
    let mut rng = Rng(1);
    let mut d = Doc::new(PeerId::new(1).unwrap(), DocId::new(1), opts());
    let t0 = Instant::now();
    let mut ops = 0usize;
    let bold: [(&str, Value); 1] = [("bold", Value::Bool(true))];
    for i in 0..blocks {
        {
            let f = fields(i);
            let refs: Vec<(&str, Value)> = f.iter().map(|(k, v)| (k.as_str(), v.clone())).collect();
            let at = d.len();
            d.transact()
                .insert_embed(at, &refs, InsertMarks::Exact(&[]))
                .unwrap();
            ops += 1;
        }
        d.close_group();
        let spans = [
            (text_of(&mut rng, 200), false),
            (text_of(&mut rng, 60), true),
            (text_of(&mut rng, 100), false),
        ];
        for (text, b) in spans {
            let mut rest = text.as_str();
            while !rest.is_empty() {
                let n = (1 + rng.below(5)).min(rest.len());
                let (piece, r) = rest.split_at(n);
                rest = r;
                let at = d.len();
                d.transact()
                    .insert(
                        at,
                        piece,
                        if b {
                            InsertMarks::Exact(&bold)
                        } else {
                            InsertMarks::Exact(&[])
                        },
                    )
                    .unwrap();
                ops += 1;
                if piece.contains(' ') {
                    d.close_group();
                }
            }
        }
    }
    println!(
        "replay: {} ops in {:.1} s, stats {:?}",
        ops,
        t0.elapsed().as_secs_f64(),
        d.stats()
    );
    let t = Instant::now();
    let job = d.snapshot_job();
    let under_lock = t.elapsed();
    let t = Instant::now();
    let snap = job();
    println!(
        "snapshot: {:.2} MB, job made in {:.3} ms, bytes in {:.1} ms",
        snap.len() as f64 / 1e6,
        ms(under_lock),
        ms(t.elapsed())
    );
    let t = Instant::now();
    let loaded = Doc::from_snapshot(PeerId::new(2).unwrap(), opts(), &snap).unwrap();
    println!("load: {:.1} ms, {} chars", ms(t.elapsed()), loaded.len());
    // local keystrokes at the end
    let mut local = loaded;
    let mut lat = Vec::new();
    let mut updates = Vec::new();
    let n = 2000;
    for _ in 0..n {
        let v = local.version();
        let t = Instant::now();
        let at = local.len();
        local
            .transact()
            .insert(at, "e", InsertMarks::Exact(&[]))
            .unwrap();
        let u = local.export_since(&v);
        lat.push(ms(t.elapsed()));
        updates.push(u);
    }
    println!(
        "local keystroke: p50 {:.4} ms, p99 {:.4} ms, max {:.4} ms",
        pct(&mut lat.clone(), 0.5),
        pct(&mut lat.clone(), 0.99),
        pct(&mut lat.clone(), 1.0)
    );
    let mut remote = Doc::from_snapshot(PeerId::new(3).unwrap(), opts(), &snap).unwrap();
    let mut lat = Vec::new();
    for u in &updates {
        let t = Instant::now();
        remote.import(u).unwrap();
        let c = remote.take_changes();
        assert_eq!(c.len(), 1);
        lat.push(ms(t.elapsed()));
    }
    println!(
        "remote keystroke: p50 {:.4} ms, p99 {:.4} ms, max {:.4} ms",
        pct(&mut lat.clone(), 0.5),
        pct(&mut lat.clone(), 0.99),
        pct(&mut lat.clone(), 1.0)
    );
    // offline merge
    let mut a = Doc::from_snapshot(PeerId::new(4).unwrap(), opts(), &snap).unwrap();
    let mut b = Doc::from_snapshot(PeerId::new(5).unwrap(), opts(), &snap).unwrap();
    let ops_n = 3000usize;
    let run = |d: &mut Doc, seed: u64| {
        let mut rng = Rng(seed);
        let before = d.version();
        for _ in 0..ops_n {
            let n_embeds = d.embed_count();
            let k = rng.below(n_embeds);
            let (_, at) = d.nth_embed(k).unwrap();
            let (end, len) = match d.nth_embed(k + 1) {
                Some((_, e)) => (e, e - at - 1),
                None => (d.len(), d.len() - at - 1),
            };
            let _ = end;
            let r = rng.below(100);
            if r < 70 || len < 6 {
                let off = rng.below(len + 1);
                let s: String = (0..1 + rng.below(5))
                    .map(|_| (b'a' + rng.below(26) as u8) as char)
                    .collect();
                d.transact()
                    .insert(at + 1 + off, &s, InsertMarks::Exact(&[]))
                    .unwrap();
            } else if r < 85 {
                let off = rng.below(len - 5);
                d.transact()
                    .delete(at + 1 + off..at + 1 + off + 1 + rng.below(5))
                    .unwrap();
            } else if r < 90 {
                let off = rng.below(len + 1);
                let f = fields(0);
                let refs: Vec<(&str, Value)> =
                    f.iter().map(|(k, v)| (k.as_str(), v.clone())).collect();
                d.transact()
                    .insert_embed(at + 1 + off, &refs, InsertMarks::Exact(&[]))
                    .unwrap();
            } else if r < 93 && k > 0 {
                let (id, _) = d.nth_embed(k).unwrap();
                d.transact().delete(at..at + 1).unwrap();
                let _ = id;
            } else {
                let off = rng.below(len - 5);
                d.transact()
                    .mark(at + 1 + off..at + 1 + off + 5, "bold", Value::Bool(true))
                    .unwrap();
            }
        }
        d.export_since(&before)
    };
    let ua = run(&mut a, 11);
    let ub = run(&mut b, 22);
    let t = Instant::now();
    a.import(&ub).unwrap();
    println!(
        "merge of {} offline ops: {:.1} ms ({} bytes)",
        ops_n,
        ms(t.elapsed()),
        ub.len()
    );
    let t = Instant::now();
    b.import(&ua).unwrap();
    println!(
        "merge of {} offline ops: {:.1} ms ({} bytes)",
        ops_n,
        ms(t.elapsed()),
        ua.len()
    );
    assert_eq!(a.text(), b.text());
    let merged = a.snapshot();
    let t = Instant::now();
    let m = Doc::from_snapshot(PeerId::new(9).unwrap(), opts(), &merged).unwrap();
    println!(
        "load after the merge: {:.1} ms, {} mark ops",
        ms(t.elapsed()),
        m.stats().mark_ops
    );
    a.check_invariants().unwrap();
    m.check_invariants().unwrap();
    println!("{:?}", m.stats());
}
