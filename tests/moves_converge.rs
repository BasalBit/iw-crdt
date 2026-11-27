//! Convergence over the public API with moves (copies, copies of copies, copies of embeds),
//! undo and redo in force at the end (not only an undo redone at once), registers written one
//! by one and together, transactions aborted, replicas reloaded from their own snapshots in the
//! middle, and updates delivered in random orders, more than once, as batches and as snapshots.
//! At the end every replica, a replica loaded from a snapshot and one that took every update in
//! the reverse order must agree on everything the API shows: the sequence with its marks and
//! fields, every entry of the maps with who chose it and every choice of it with its withdrawal
//! (`map_choices`), the digest and the version; and each must pass `check_invariants`,
//! `check_copies_naively` and `check_marks_naively`.
//!
//! A second property, at every undo and redo: an undo of a group that only typed hides, at its
//! replica, every element it typed and every copy whose root is one of them (`DESIGN.md`,
//! "Copies"); its redo shows again what the undo hid, and nothing else comes or goes but those
//! elements and their copies. The roots are followed by the test itself, from the moves it made
//! (`Model`), not asked of the engine.
//!
//! ```text
//! cargo test --test moves_converge
//! CRDT_SESSIONS=20000 CRDT_SEED=1 cargo test --release --test moves_converge -- --ignored --nocapture
//! ```

use std::collections::{BTreeMap, BTreeSet, HashMap};

use iw_crdt::{
    Chunk, Doc, DocId, DocOptions, Expand, Id, IdRange, InsertMarks, MarkRules, PeerId, Unit, Value,
};

/// SplitMix64.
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
    fn between(&mut self, a: usize, b: usize) -> usize {
        a + self.below(b - a + 1)
    }
    fn chance(&mut self, p: f64) -> bool {
        (self.next() >> 11) as f64 / (1u64 << 53) as f64 <= p
    }
}

fn options() -> DocOptions {
    DocOptions {
        unit: Unit::Char,
        marks: MarkRules::new(Expand::After)
            .with_key("link", Expand::None)
            .with_prefix("comment:", Expand::None)
            .with_key("hl", Expand::Both)
            .with_stop('\n'),
        ..DocOptions::default()
    }
}

fn new_doc(peer: u64) -> Doc {
    Doc::new(PeerId::new(peer).unwrap(), DocId::new(5), options())
}

fn load(peer: PeerId, bytes: &[u8]) -> Doc {
    Doc::from_snapshot(peer, options(), bytes).unwrap()
}

/// Everything the API shows of a document.
#[derive(Debug, PartialEq)]
struct Shown {
    seq: Vec<String>,
    maps: Vec<String>,
    digest: u64,
}

fn marks_text<'a>(m: impl Iterator<Item = (&'a str, &'a Value)>) -> String {
    m.map(|(k, v)| format!("{k}={v:?}"))
        .collect::<Vec<_>>()
        .join(",")
}

fn shown(d: &Doc) -> Shown {
    let mut seq: Vec<String> = Vec::new();
    for c in d.chunks() {
        match c {
            Chunk::Text { text, marks, .. } => {
                let m = marks_text(marks.iter());
                match seq.last_mut() {
                    Some(l) if l.ends_with(&format!("|{m}")) && !l.starts_with('<') => {
                        let at = l.len() - m.len() - 1;
                        l.insert_str(at, text);
                    }
                    _ => seq.push(format!("{text}|{m}")),
                }
            }
            Chunk::Embed { id, marks, .. } => {
                let f: Vec<String> = d
                    .fields(id)
                    .iter()
                    .map(|(k, v)| format!("{k}={v:?}"))
                    .collect();
                seq.push(format!(
                    "<{id}|{}|{}>",
                    marks_text(marks.iter()),
                    f.join(",")
                ));
            }
        }
    }
    let mut maps = Vec::new();
    for m in d.map_names() {
        for (k, v) in d.map_entries(&m) {
            maps.push(format!("{m}/{k}={v:?} by {:?}", d.map_source(&m, &k)));
        }
    }
    // Every choice of every key ever written (an entry whose writes were all undone shows
    // nothing but still has its choices), with its withdrawal.
    for m in ["m", "t"] {
        for k in KEYS {
            let c = d.map_choices(m, k);
            if !c.is_empty() {
                maps.push(format!(
                    "{m}/{k} choices {:?}",
                    c.iter()
                        .map(|c| (c.id, c.value.clone(), c.withdrawn))
                        .collect::<Vec<_>>()
                ));
            }
        }
    }
    Shown {
        seq,
        maps,
        digest: d.digest(),
    }
}

const KEYS: [&str; 5] = ["a", "b", "1.exists", "1.body", "1.reply.7"];
const MARKS: [&str; 4] = ["bold", "link", "comment:1", "hl"];

fn check(d: &Doc, at: &str) -> Result<(), String> {
    d.check_invariants().map_err(|e| format!("{at}: {e}"))?;
    d.check_copies_naively().map_err(|e| format!("{at}: {e}"))?;
    d.check_marks_naively().map_err(|e| format!("{at}: {e}"))
}

/// What the test knows of the elements it made, by id: the root of a copy (followed back
/// through copies of copies), and the elements each local insertion made.
#[derive(Default)]
struct Model {
    root: HashMap<Id, Id>,
    /// The last element each replica typed (by its peer id): typing that goes on after it is
    /// one operation in the engine, so an undo of a later group takes part of an operation.
    last_typed: HashMap<u64, Id>,
    /// Whether each replica's last action was an undo that did something (a redo follows
    /// more often then, or every local edit would clear what can be redone first).
    undid: HashMap<u64, bool>,
}

impl Model {
    fn root_of(&self, id: Id) -> Id {
        *self.root.get(&id).unwrap_or(&id)
    }
}

/// The position right after the visible element `id`.
fn pos_after(d: &Doc, id: Id) -> Option<usize> {
    let mut pos = 0usize;
    for c in d.chunks() {
        match c {
            Chunk::Text { first, text, .. } => {
                let n = text.chars().count() as u64;
                if first.peer == id.peer
                    && id.counter >= first.counter
                    && id.counter < first.counter + n
                {
                    return Some(pos + (id.counter - first.counter) as usize + 1);
                }
                pos += n as usize;
            }
            Chunk::Embed { .. } => pos += 1,
        }
    }
    None
}

/// The visible elements of a document, with their ids.
fn visible_ids(d: &Doc) -> BTreeSet<Id> {
    let mut out = BTreeSet::new();
    for c in d.chunks() {
        match c {
            Chunk::Text { first, text, .. } => {
                for k in 0..text.chars().count() as u64 {
                    out.insert(Id::new(first.peer, first.counter + k));
                }
            }
            Chunk::Embed { id, .. } => {
                out.insert(id);
            }
        }
    }
    out
}

/// Moves visible units `range` to `to` (a position before the move, outside the range): a
/// deletion of them and an insertion of copies with their marks and fields, as an editor's
/// move of a paragraph does. Notes the copies' roots in `model`.
fn move_range(d: &mut Doc, model: &mut Model, range: std::ops::Range<usize>, to: usize) {
    enum Part {
        Text(String, Vec<(String, Value)>, Id),
        Embed(Vec<(String, Value)>, Vec<(String, Value)>, Id),
    }
    let parts: Vec<Part> = d
        .chunks_in(range.clone())
        .unwrap()
        .into_iter()
        .map(|c| match c {
            Chunk::Text {
                first, text, marks, ..
            } => Part::Text(
                text.to_string(),
                marks
                    .iter()
                    .map(|(k, v)| (k.to_string(), v.clone()))
                    .collect(),
                first,
            ),
            Chunk::Embed { id, marks, .. } => Part::Embed(
                d.fields(id)
                    .into_iter()
                    .map(|(k, v)| (k.to_string(), v))
                    .collect(),
                marks
                    .iter()
                    .map(|(k, v)| (k.to_string(), v.clone()))
                    .collect(),
                id,
            ),
        })
        .collect();
    let n = range.end - range.start;
    let mut at = if to > range.start { to - n } else { to };
    let mut t = d.transact();
    t.delete(range).unwrap();
    for p in &parts {
        match p {
            Part::Text(text, marks, first) => {
                let m: Vec<(&str, Value)> =
                    marks.iter().map(|(k, v)| (k.as_str(), v.clone())).collect();
                let len = text.chars().count();
                t.insert_copy(
                    at,
                    text,
                    InsertMarks::Exact(&m),
                    &[IdRange::new(*first, len as u64)],
                )
                .unwrap();
                for k in 0..len {
                    let made = t.doc().elem_at(at + k).unwrap();
                    let src = Id::new(first.peer, first.counter + k as u64);
                    let r = model.root_of(src);
                    model.root.insert(made, r);
                }
                at += len;
            }
            Part::Embed(fields, marks, id) => {
                let f: Vec<(&str, Value)> = fields
                    .iter()
                    .map(|(k, v)| (k.as_str(), v.clone()))
                    .collect();
                let m: Vec<(&str, Value)> =
                    marks.iter().map(|(k, v)| (k.as_str(), v.clone())).collect();
                let made = t
                    .insert_embed_copy(at, &f, InsertMarks::Exact(&m), *id)
                    .unwrap();
                let r = model.root_of(*id);
                model.root.insert(made, r);
                at += 1;
            }
        }
    }
}

fn random_text(rng: &mut Rng) -> String {
    (0..rng.between(1, 4))
        .map(|_| match rng.below(12) {
            0 => '\n',
            _ => (b'a' + rng.below(26) as u8) as char,
        })
        .collect()
}

fn random_value(rng: &mut Rng, key: &str) -> Value {
    match key {
        "link" => Value::Str(format!("https://x/{}", rng.below(3)).into()),
        "1.exists" => Value::Bool(rng.chance(0.7)),
        "1.body" | "1.reply.7" => match rng.below(4) {
            0 => Value::Str("".into()),
            1 => Value::Null,
            n => Value::Str(format!("w{n}").into()),
        },
        _ => match rng.below(4) {
            0 => Value::Bool(true),
            n => Value::Int(n as i64),
        },
    }
}

/// One local action of replica `d`; answers what kind it was ("undo" and "redo" only when they
/// did something).
fn local(d: &mut Doc, model: &mut Model, rng: &mut Rng) -> Result<&'static str, String> {
    let len = d.len();
    let me = d.peer().get();
    if model.undid.insert(me, false).unwrap_or(false) && rng.chance(0.4) {
        return Ok(if d.redo().unwrap() {
            "redo"
        } else {
            "redo of nothing"
        });
    }
    Ok(match rng.below(26) {
        0..=5 => {
            let after_last = model.last_typed.get(&me).and_then(|&l| pos_after(d, l));
            let (pos, goes_on) = match after_last {
                Some(p) if rng.chance(0.5) => (p, true),
                _ => (rng.between(0, len), false),
            };
            let s = random_text(rng);
            let mut v: Vec<(&str, Value)> = Vec::new();
            for k in MARKS {
                if rng.chance(0.2) {
                    v.push((k, random_value(rng, k)));
                }
            }
            let im = if goes_on || rng.chance(0.4) {
                InsertMarks::Inherit
            } else {
                InsertMarks::Exact(&v)
            };
            d.transact().insert(pos, &s, im).unwrap();
            let n = s.chars().count();
            let last = d.elem_at(pos + n - 1).unwrap();
            model.last_typed.insert(me, last);
            if goes_on { "type on" } else { "type" }
        }
        6 => {
            let pos = rng.between(0, len);
            d.transact()
                .insert_embed(
                    pos,
                    &[("k", Value::Int(rng.below(9) as i64)), ("of", Value::Null)],
                    InsertMarks::Exact(&[]),
                )
                .unwrap();
            "embed"
        }
        7 | 8 => {
            let a = rng.between(0, len);
            let b = (a + rng.between(0, 5)).min(len);
            d.transact().delete(a..b).unwrap();
            "delete"
        }
        9 | 10 => {
            let a = rng.between(0, len);
            let b = (a + rng.between(0, 6)).min(len);
            let key = MARKS[rng.below(MARKS.len())];
            let value = if rng.chance(0.3) {
                Value::Null
            } else {
                random_value(rng, key)
            };
            d.transact().mark(a..b, key, value).unwrap();
            "mark"
        }
        11 => {
            let n = d.embed_count();
            if n == 0 {
                return Ok("nothing");
            }
            let (id, _) = d.nth_embed(rng.below(n)).unwrap();
            let key = ["k", "level", "align"][rng.below(3)];
            let v = if rng.chance(0.2) {
                Value::Null
            } else {
                Value::Int(rng.below(4) as i64)
            };
            if rng.chance(0.5) {
                d.transact().set_field(id, key, v).unwrap();
            } else {
                d.transact()
                    .set_fields(id, &[(key, v), ("x", Value::Int(rng.below(3) as i64))])
                    .unwrap();
            }
            "field"
        }
        12 | 13 => {
            let map = if rng.chance(0.5) { "m" } else { "t" };
            let key = KEYS[rng.below(KEYS.len())];
            let v = random_value(rng, key);
            if rng.chance(0.6) {
                d.transact().map_set(map, key, v).unwrap();
            } else {
                // Set together (a thread made: its existence and its body).
                let w = random_value(rng, "1.body");
                let mut all: Vec<(&str, Value)> = vec![("1.exists", Value::Bool(true))];
                for (k, x) in [(key, v), ("1.body", w)] {
                    if !all.iter().any(|(a, _)| *a == k) {
                        all.push((k, x));
                    }
                }
                d.transact().map_set_all(map, &all).unwrap();
            }
            "map"
        }
        14..=17 => {
            if len == 0 {
                return Ok("nothing");
            }
            let a = rng.below(len);
            let b = (a + rng.between(1, 7)).min(len);
            let to = if rng.chance(0.5) {
                rng.between(0, a)
            } else {
                rng.between(b, len)
            };
            if to >= a && to <= b {
                return Ok("nothing");
            }
            move_range(d, model, a..b, to);
            "move"
        }
        18..=20 => {
            if d.undo().unwrap() {
                model.undid.insert(me, true);
                "undo"
            } else {
                "undo of nothing"
            }
        }
        21 | 22 => {
            if d.redo().unwrap() {
                "redo"
            } else {
                "redo of nothing"
            }
        }
        23 => {
            // A transaction that types, moves and sets, taken back whole.
            let before = shown(d);
            {
                let mut t = d.transact();
                let pos = rng.between(0, len);
                t.insert(pos, "zz", InsertMarks::Inherit).unwrap();
                t.map_set("m", "a", Value::Int(99)).unwrap();
                t.abort();
            }
            if len > 2 {
                // A move inside an aborted transaction: its copies must be forgotten.
                let a = rng.below(len - 1);
                let parts: Vec<(String, Id)> = d
                    .chunks_in(a..a + 1)
                    .unwrap()
                    .into_iter()
                    .filter_map(|c| match c {
                        Chunk::Text { text, first, .. } => Some((text.to_string(), first)),
                        _ => None,
                    })
                    .collect();
                if let Some((text, first)) = parts.first() {
                    let mut t = d.transact();
                    t.delete(a..a + 1).unwrap();
                    t.insert_copy(
                        0,
                        text,
                        InsertMarks::Exact(&[]),
                        &[IdRange::new(*first, text.chars().count() as u64)],
                    )
                    .unwrap();
                    t.abort();
                }
            }
            if shown(d) != before {
                return Err("an aborted transaction changed the document".into());
            }
            d.check_copies_naively()?;
            "abort"
        }
        _ => {
            d.close_group();
            "close"
        }
    })
}

/// One session; `Err` says what went wrong.
pub fn session(seed: u64, steps: usize) -> Result<BTreeMap<&'static str, usize>, String> {
    let mut rng = Rng(seed.wrapping_mul(0x2545_F491_4F6C_DD1D) ^ 0x5EED);
    let n = rng.between(2, 4);
    let mut kinds: BTreeMap<&'static str, usize> = BTreeMap::new();
    let mut model = Model::default();
    let mut docs: Vec<Doc> = (0..n).map(|i| new_doc(i as u64 + 1)).collect();
    {
        let mut t = docs[0].transact();
        t.insert(
            0,
            "abc\ndef",
            InsertMarks::Exact(&[("bold", Value::Bool(true))]),
        )
        .unwrap();
        t.insert_embed(3, &[("k", Value::Int(0))], InsertMarks::Exact(&[]))
            .unwrap();
        t.insert(8, "ghij", InsertMarks::Exact(&[])).unwrap();
        t.map_set_all(
            "t",
            &[
                ("1.exists", Value::Bool(true)),
                ("1.body", Value::Str("x".into())),
            ],
        )
        .unwrap();
        t.commit();
        docs[0].clear_undo();
    }
    let first = docs[0].snapshot();
    for d in &mut docs[1..] {
        *d = load(d.peer(), &first);
    }
    let mut updates: Vec<(usize, Vec<u8>)> = Vec::new();
    for step in 0..steps {
        let i = rng.below(n);
        let before_version = docs[i].version();
        let before_ids = visible_ids(&docs[i]);
        let before_shown = shown(&docs[i]);
        let kind =
            local(&mut docs[i], &mut model, &mut rng).map_err(|e| format!("step {step}: {e}"))?;
        *kinds.entry(kind).or_default() += 1;
        if kind == "undo" || kind == "redo" {
            // An undo hides, and a redo shows, only elements of this replica's own insertions
            // (its typing, its moves' copies) and copies (whosever) whose root is one of them:
            // never another's typing or another's copy of a third's (an undo takes back its
            // own step only; a copy follows its root, not its source).
            let after_ids = visible_ids(&docs[i]);
            let me = docs[i].peer();
            let judged: Vec<&Id> = if kind == "undo" {
                before_ids.difference(&after_ids).collect()
            } else {
                after_ids.difference(&before_ids).collect()
            };
            for id in judged {
                if id.peer != me && model.root_of(*id).peer != me {
                    return Err(format!(
                        "step {step}: replica {i}'s {kind} {} {id} (root {}), another's element \
                         not rooted in this replica's insertions",
                        if kind == "undo" { "hid" } else { "showed" },
                        model.root_of(*id)
                    ));
                }
            }
        }
        if kind == "undo" && rng.chance(0.3) {
            // Redone at once: the document as it was before the undo (README, guarantee 4).
            let mid = shown(&docs[i]);
            if docs[i].redo().unwrap() {
                let now = shown(&docs[i]);
                if now != before_shown {
                    return Err(format!(
                        "step {step}: replica {i}'s undo and redo at once:\n  {:?}\n  {:?}\n  {:?}\n  {:?}\n  (between {:?})",
                        now.seq, before_shown.seq, now.maps, before_shown.maps, mid.seq
                    ));
                }
            } else {
                return Err(format!(
                    "step {step}: replica {i}'s undo could not be redone"
                ));
            }
        }
        if rng.chance(0.3) {
            docs[i].close_group();
        }
        check(&docs[i], &format!("step {step} local {kind}"))?;
        updates.push((i, docs[i].export_since(&before_version)));
        // Deliveries: some updates to some replicas, in any order, again or as snapshots.
        for _ in 0..rng.below(4) {
            let (f, u) = updates[rng.below(updates.len())].clone();
            let to = rng.below(n);
            if to == f {
                continue;
            }
            match rng.below(10) {
                0 => {
                    let s = docs[f].snapshot();
                    docs[to]
                        .import(&s)
                        .map_err(|e| format!("step {step}: {e}"))?;
                }
                1 => {
                    let k = rng.below(updates.len());
                    let batch: Vec<&[u8]> = vec![u.as_slice(), updates[k].1.as_slice()];
                    docs[to]
                        .import_batch(&batch)
                        .map_err(|e| format!("step {step}: {e}"))?;
                }
                _ => {
                    docs[to]
                        .import(&u)
                        .map_err(|e| format!("step {step}: {e}"))?;
                }
            }
            check(&docs[to], &format!("step {step} import"))?;
        }
        // A reload of a replica from its own snapshot (its undo history goes).
        if rng.chance(0.03) {
            let k = rng.below(n);
            let s = docs[k].snapshot();
            let p = docs[k].peer();
            let was = shown(&docs[k]);
            docs[k] = load(p, &s);
            if shown(&docs[k]) != was {
                return Err(format!(
                    "step {step}: replica {k} reloaded is another document"
                ));
            }
            check(&docs[k], &format!("step {step} reload"))?;
        }
    }
    // Everything to everyone, in a random order each.
    for (i, d) in docs.iter_mut().enumerate().take(n) {
        let mut order: Vec<usize> = (0..updates.len()).collect();
        for k in (1..order.len()).rev() {
            order.swap(k, rng.below(k + 1));
        }
        for k in order {
            let (f, u) = &updates[k];
            if *f != i {
                d.import(u).map_err(|e| format!("final: {e}"))?;
            }
        }
        check(d, &format!("final replica {i}"))?;
    }
    let want = shown(&docs[0]);
    let v0 = docs[0].version();
    for (i, d) in docs.iter().enumerate().skip(1) {
        let s = shown(d);
        if s != want || d.version() != v0 {
            return Err(format!(
                "replica {i} differs:\n  {:?}\n  {:?}\n  {:?}\n  {:?}",
                s.seq, want.seq, s.maps, want.maps
            ));
        }
    }
    // One that loads the first snapshot and takes every update last first, and one that
    // takes all of them as one batch.
    let mut late = load(PeerId::new(50).unwrap(), &first);
    for (_, u) in updates.iter().rev() {
        late.import(u).map_err(|e| format!("late: {e}"))?;
    }
    check(&late, "late")?;
    if shown(&late) != want {
        return Err(format!(
            "the late replica differs:\n  {:?}\n  {:?}\n  {:?}\n  {:?}",
            shown(&late).seq,
            want.seq,
            shown(&late).maps,
            want.maps
        ));
    }
    let mut batch = load(PeerId::new(51).unwrap(), &first);
    let all: Vec<&[u8]> = updates.iter().map(|(_, u)| u.as_slice()).collect();
    batch
        .import_batch(&all)
        .map_err(|e| format!("batch: {e}"))?;
    check(&batch, "batch")?;
    if shown(&batch) != want {
        return Err("the batch replica differs".into());
    }
    let l = load(PeerId::new(52).unwrap(), &docs[0].snapshot());
    check(&l, "loaded")?;
    if shown(&l) != want {
        return Err("a snapshot loads to another document".into());
    }
    // Every visible element's root, as the test followed it, is an element the engine knows.
    for id in visible_ids(&docs[0]) {
        let r = model.root_of(id);
        if r != id && docs[0].is_embed(r).is_none() {
            return Err(format!("{id}: its root {r} is unknown to the engine"));
        }
    }
    Ok(kinds)
}

#[test]
fn moves_and_undos_converge_in_any_delivery() {
    let mut all: BTreeMap<&'static str, usize> = BTreeMap::new();
    for seed in 0..150u64 {
        match session(seed, 90) {
            Ok(k) => {
                for (a, b) in k {
                    *all.entry(a).or_default() += b;
                }
            }
            Err(e) => panic!("seed {seed}: {e}"),
        }
    }
    println!("{all:?}");
    assert!(all.get("move").copied().unwrap_or(0) > 1000);
    assert!(all.get("undo").copied().unwrap_or(0) > 1000);
}

/// `CRDT_SESSIONS` sessions (5,000 by default) of `CRDT_STEPS` steps (150) from seed
/// `CRDT_SEED` (1), in release.
#[test]
#[ignore]
fn moves_and_undos_converge_long() {
    let n: u64 = std::env::var("CRDT_SESSIONS")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(5_000);
    let s0: u64 = std::env::var("CRDT_SEED")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(1);
    let steps: usize = std::env::var("CRDT_STEPS")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(150);
    let mut failed = Vec::new();
    let mut all: BTreeMap<&'static str, usize> = BTreeMap::new();
    let started = std::time::Instant::now();
    for seed in s0..s0 + n {
        match session(seed, steps) {
            Ok(k) => {
                for (a, b) in k {
                    *all.entry(a).or_default() += b;
                }
            }
            Err(e) => {
                eprintln!("seed {seed}: {e}");
                failed.push(seed);
            }
        }
    }
    println!(
        "{n} sessions of {steps} steps from seed {s0}: {} failed, {:.0} s, {all:?}",
        failed.len(),
        started.elapsed().as_secs_f64()
    );
    assert!(failed.is_empty(), "{:?}", &failed[..failed.len().min(20)]);
}

/// Two writers with one peer id (a fork) type the same two characters at the same place, one
/// as a copy of what is there and one as plain typing: one operation id, two contents. A third
/// replica that has the first must refuse the second (`Doc::digest`'s "forked"; the decoder's
/// comparison of a resent operation), not take it for the same. Without this case an engine
/// that left copies out of that comparison would pass every other default test.
#[test]
fn a_fork_that_differs_only_in_its_copies_is_refused() {
    let mut base = new_doc(1);
    base.transact()
        .insert(0, "xy", InsertMarks::Exact(&[]))
        .unwrap();
    let s = base.snapshot();
    let first = base.elem_at(0).unwrap();
    let mut x = load(PeerId::new(5).unwrap(), &s);
    let mut y = load(PeerId::new(5).unwrap(), &s);
    let v = x.version();
    x.transact()
        .insert_copy(2, "xy", InsertMarks::Exact(&[]), &[IdRange::new(first, 2)])
        .unwrap();
    y.transact()
        .insert(2, "xy", InsertMarks::Exact(&[]))
        .unwrap();
    let (ux, uy) = (x.export_since(&v), y.export_since(&v));
    assert_ne!(ux, uy, "the two contents are written alike");
    for (a, b, what) in [(&ux, &uy, "the copy first"), (&uy, &ux, "the typing first")] {
        let mut z = load(PeerId::new(9).unwrap(), &s);
        z.import(a).unwrap();
        let r = z.import(b);
        assert!(
            r.is_err(),
            "{what}: the second content of one operation was taken ({r:?}), digests {} and {}",
            x.digest(),
            y.digest()
        );
        // The two in one batch: the batch is refused whole (`check_input`).
        let mut w = load(PeerId::new(10).unwrap(), &s);
        let before = w.digest();
        let r = w.import_batch(&[a.as_slice(), b.as_slice()]);
        assert!(r.is_err(), "{what}, as one batch: taken ({r:?})");
        assert_eq!(
            w.digest(),
            before,
            "{what}: a refused batch changed the document"
        );
    }
}
