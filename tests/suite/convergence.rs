//! Replicas that edit at random and meet converge.

use iw_crdt::{Doc, DocId, DocOptions, InsertMarks, PeerId, Unit};

use super::rng::Rng;

/// The visible state a reader sees, to compare replicas.
pub fn visible(d: &Doc) -> Vec<String> {
    use iw_crdt::Chunk;
    d.chunks()
        .map(|c| match c {
            Chunk::Text { text, marks, .. } => {
                let m: Vec<String> = marks.iter().map(|(k, v)| format!("{k}={v:?}")).collect();
                format!("{text}|{}", m.join(","))
            }
            Chunk::Embed { id, marks, .. } => {
                let m: Vec<String> = marks.iter().map(|(k, v)| format!("{k}={v:?}")).collect();
                let f: Vec<String> = d
                    .fields(id)
                    .iter()
                    .map(|(k, v)| format!("{k}={v:?}"))
                    .collect();
                format!("<{}|{}|{}>", id, m.join(","), f.join(","))
            }
        })
        .collect()
}

/// Merges adjacent texts with equal marks (pieces are an implementation
/// detail).
pub fn merged(v: Vec<String>) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for s in v {
        if let Some((t, m)) = s.split_once('|')
            && let Some(last) = out.last_mut()
            && let Some((lt, lm)) = last
                .split_once('|')
                .map(|(a, b)| (a.to_string(), b.to_string()))
            && !t.starts_with('<')
            && !lt.starts_with('<')
            && lm == m
        {
            *last = format!("{lt}{t}|{m}");
            continue;
        }
        out.push(s);
    }
    out
}

fn new_doc(peer: u64) -> Doc {
    Doc::new(
        PeerId::new(peer).unwrap(),
        DocId::new(7),
        DocOptions {
            unit: Unit::Char,
            ..DocOptions::default()
        },
    )
}

/// Random edits of text only, delivered in random orders.
#[test]
fn text_converges_in_any_delivery() {
    for seed in 0..60u64 {
        let mut rng = Rng::new(seed);
        let n = rng.between(2, 4);
        let mut docs: Vec<Doc> = (0..n).map(|i| new_doc(i as u64 + 1)).collect();
        let mut updates: Vec<(usize, Vec<u8>)> = Vec::new();
        for _ in 0..40 {
            let i = rng.below(n);
            let before = docs[i].version();
            let len = docs[i].len();
            if rng.chance(0.7) || len == 0 {
                let pos = rng.between(0, len);
                let s: String = (0..rng.between(1, 3))
                    .map(|_| (b'a' + rng.below(26) as u8) as char)
                    .collect();
                docs[i]
                    .transact()
                    .insert(pos, &s, InsertMarks::Inherit)
                    .unwrap();
            } else {
                let a = rng.between(0, len);
                let b = rng.between(a, len);
                docs[i].transact().delete(a..b).unwrap();
            }
            let u = docs[i].export_since(&before);
            updates.push((i, u));
            // Deliver some updates at random, sometimes again.
            for _ in 0..rng.below(3) {
                if updates.is_empty() {
                    break;
                }
                let (from, u) = updates[rng.below(updates.len())].clone();
                let to = rng.below(n);
                if to != from {
                    docs[to].import(&u).unwrap();
                    docs[to].check_invariants().unwrap();
                }
            }
        }
        // Everyone gets everything, in random orders.
        for (i, d) in docs.iter_mut().enumerate().take(n) {
            let mut order: Vec<usize> = (0..updates.len()).collect();
            for k in (1..order.len()).rev() {
                order.swap(k, rng.below(k + 1));
            }
            for k in order {
                let (from, u) = &updates[k];
                if *from != i {
                    d.import(u).unwrap();
                }
            }
            d.check_invariants().unwrap();
        }
        let want = merged(visible(&docs[0]));
        for d in &docs[1..] {
            assert_eq!(merged(visible(d)), want, "seed {seed}");
            assert_eq!(d.version(), docs[0].version());
        }
        // A snapshot loads to the same.
        let s = docs[0].snapshot();
        let l =
            Doc::from_snapshot(PeerId::new(99).unwrap(), docs[0].options().clone(), &s).unwrap();
        assert_eq!(merged(visible(&l)), want);
        l.check_invariants().unwrap();
    }
}

/// Everything: text and embeds with exact or inherited marks, deletions,
/// marks of every expand rule, fields, map entries, undo, redo, group closes,
/// delivered out of order, repeated, in part, in batches; a snapshot imported
/// as an update. Everyone then has everything.
#[test]
fn every_kind_converges_in_any_delivery() {
    for seed in 0..40u64 {
        if let Err(e) = session(seed, 60) {
            panic!("seed {seed}: {e}");
        }
    }
}

/// Longer runs, in release: `cargo test --release -p iw-crdt -- --ignored`.
#[test]
#[ignore]
fn every_kind_converges_long() {
    let n: u64 = std::env::var("CRDT_SESSIONS")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(2_000);
    let seed0: u64 = std::env::var("CRDT_SEED")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(1);
    let mut failed = Vec::new();
    for seed in seed0..seed0 + n {
        if let Err(e) = session(seed, 80) {
            eprintln!("seed {seed}: {e}");
            failed.push(seed);
        }
    }
    assert!(
        failed.is_empty(),
        "{} sessions failed: {:?}",
        failed.len(),
        &failed[..failed.len().min(20)]
    );
}

fn rules() -> iw_crdt::MarkRules {
    use iw_crdt::Expand;
    iw_crdt::MarkRules::new(Expand::After)
        .with_key("link", Expand::None)
        .with_prefix("comment:", Expand::None)
        .with_key("before", Expand::Before)
        .with_key("both", Expand::Both)
}

/// The rules of replica `i` of a session: they reach otherwise and stop at
/// another character, and converge all the same.
fn rules_of(i: usize, seed: u64) -> iw_crdt::MarkRules {
    match (i as u64 + seed) % 3 {
        0 => rules(),
        1 => rules().with_stop('q'),
        _ => rules()
            .with_reach(iw_crdt::Reach::Seen)
            .with_stop('a')
            .with_stop('q'),
    }
}

const KEYS: [&str; 6] = ["bold", "color", "link", "comment:1", "before", "both"];

fn value_for(rng: &mut Rng, key: &str) -> iw_crdt::Value {
    use iw_crdt::Value;
    match key {
        "color" => Value::from(*rng.pick(&["red", "blue", "green"])),
        "link" => Value::from(*rng.pick(&["http://a", "http://b"])),
        _ => Value::Bool(true),
    }
}

/// One session of `steps` local actions; an error says what differed.
pub fn session(seed: u64, steps: usize) -> Result<(), String> {
    use iw_crdt::Value;
    let mut rng = Rng::new(seed);
    let n = rng.between(2, 5);
    let mut docs: Vec<Doc> = (0..n)
        .map(|i| {
            Doc::new(
                PeerId::new(i as u64 + 1).unwrap(),
                DocId::new(7),
                DocOptions {
                    unit: Unit::Char,
                    marks: rules_of(i, seed),
                    ..DocOptions::default()
                },
            )
        })
        .collect();
    // A shared start.
    {
        let mut t = docs[0].transact();
        t.insert(0, "start", InsertMarks::Exact(&[])).unwrap();
        t.insert_embed(2, &[("k", Value::Int(0))], InsertMarks::Exact(&[]))
            .unwrap();
        t.map_set("m", "a", Value::Int(1)).unwrap();
        t.commit();
        docs[0].clear_undo();
        let u = docs[0].snapshot();
        for d in &mut docs[1..] {
            *d = Doc::from_snapshot(d.peer(), d.options().clone(), &u).unwrap();
        }
    }
    let mut updates: Vec<(usize, Vec<u8>)> = Vec::new();
    for step in 0..steps {
        let i = rng.below(n);
        let before = docs[i].version();
        random_edit(&mut docs[i], &mut rng);
        if rng.chance(0.3) {
            docs[i].close_group();
        }
        let u = docs[i].export_since(&before);
        updates.push((i, u));
        docs[i]
            .check_invariants()
            .map_err(|e| format!("step {step}: {e}"))?;
        // Deliver some.
        for _ in 0..rng.below(3) {
            let (from, u) = updates[rng.below(updates.len())].clone();
            let to = rng.below(n);
            if to == from {
                continue;
            }
            if rng.chance(0.1) {
                // A batch of two updates, or a snapshot of the sender.
                if rng.chance(0.5) {
                    let s = docs[from].snapshot();
                    docs[to]
                        .import(&s)
                        .map_err(|e| format!("step {step}: {e}"))?;
                } else {
                    let (f2, u2) = updates[rng.below(updates.len())].clone();
                    if f2 != to {
                        docs[to]
                            .import_batch(&[u2.as_slice(), u.as_slice()])
                            .map_err(|e| format!("step {step}: {e}"))?;
                    }
                }
            } else {
                docs[to]
                    .import(&u)
                    .map_err(|e| format!("step {step}: {e}"))?;
            }
            docs[to]
                .check_invariants()
                .map_err(|e| format!("step {step}: {e}"))?;
            docs[to]
                .check_marks_naively()
                .map_err(|e| format!("step {step}: {e}"))?;
        }
    }
    // Everyone gets everything in random orders, twice.
    for (i, d) in docs.iter_mut().enumerate().take(n) {
        let mut order: Vec<usize> = (0..updates.len()).collect();
        for k in (1..order.len()).rev() {
            order.swap(k, rng.below(k + 1));
        }
        for k in order.into_iter().chain(0..updates.len()) {
            let (from, u) = &updates[k];
            if *from != i {
                d.import(u).map_err(|e| format!("final: {e}"))?;
            }
        }
        d.check_invariants()?;
        d.check_marks_naively()
            .map_err(|e| format!("replica {i}: {e}"))?;
        if d.pending().ops != 0 {
            return Err(format!("{} operations still pending", d.pending().ops));
        }
    }
    let want = (
        merged(visible(&docs[0])),
        docs[0].map_entries("m"),
        docs[0].version(),
    );
    for (i, d) in docs.iter().enumerate().skip(1) {
        let got = (merged(visible(d)), d.map_entries("m"), d.version());
        if got.0 != want.0 {
            return Err(format!(
                "replica {i} differs:\n  {:?}\n  {:?}",
                got.0, want.0
            ));
        }
        if got.1 != want.1 || got.2 != want.2 {
            return Err(format!("replica {i}'s maps or version differ"));
        }
    }
    let s = docs[0].snapshot();
    let l = Doc::from_snapshot(PeerId::new(99).unwrap(), docs[0].options().clone(), &s)
        .map_err(|e| format!("a snapshot: {e}"))?;
    if merged(visible(&l)) != want.0 {
        return Err("a snapshot loads to another document".into());
    }
    l.check_invariants()?;
    Ok(())
}

/// One random local action on `d`.
pub fn random_edit(d: &mut Doc, rng: &mut Rng) {
    use iw_crdt::Value;
    let len = d.len();
    match rng.below(20) {
        0..=6 => {
            let pos = rng.between(0, len);
            let s: String = (0..rng.between(1, 3))
                .map(|_| (b'a' + rng.below(26) as u8) as char)
                .collect();
            let marks: Vec<(&str, Value)> = if rng.chance(0.5) {
                let mut v = Vec::new();
                for k in KEYS {
                    if rng.chance(0.3) {
                        v.push((k, value_for(rng, k)));
                    }
                }
                v
            } else {
                Vec::new()
            };
            let im = if rng.chance(0.3) {
                InsertMarks::Inherit
            } else {
                InsertMarks::Exact(&marks)
            };
            d.transact().insert(pos, &s, im).unwrap();
        }
        7 => {
            let pos = rng.between(0, len);
            d.transact()
                .insert_embed(
                    pos,
                    &[("k", Value::Int(rng.below(100) as i64))],
                    InsertMarks::Exact(&[]),
                )
                .unwrap();
        }
        8..=10 => {
            let a = rng.between(0, len);
            let b = (a + rng.between(0, 6)).min(len);
            d.transact().delete(a..b).unwrap();
        }
        11..=13 => {
            let a = rng.between(0, len);
            let b = (a + rng.between(0, 6)).min(len);
            let key = *rng.pick(&KEYS);
            let value = if rng.chance(0.4) {
                Value::Null
            } else {
                value_for(rng, key)
            };
            d.transact().mark(a..b, key, value).unwrap();
        }
        14 => {
            let n = d.embed_count();
            if n > 0 {
                let (id, _) = d.nth_embed(rng.below(n)).unwrap();
                let key = *rng.pick(&["k", "level", "align"]);
                let v = if rng.chance(0.2) {
                    Value::Null
                } else {
                    Value::Int(rng.below(5) as i64)
                };
                d.transact().set_field(id, key, v).unwrap();
            }
        }
        15 => {
            let key = *rng.pick(&["a", "b", "t.exists"]);
            d.transact()
                .map_set("m", key, Value::Int(rng.below(10) as i64))
                .unwrap();
        }
        16 | 17 => {
            let _ = d.undo().unwrap();
        }
        18 => {
            let _ = d.redo().unwrap();
        }
        _ => {
            d.close_group();
        }
    }
}
