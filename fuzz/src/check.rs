//! What every input must pass: refused input changes nothing; accepted input leaves the
//! engine's invariants whole, change sets that give the text, what it holds within its limits
//! and what waits as the import counts it, a snapshot that loads back to the same document,
//! memory in proportion to the input, no leak, and no input that takes long.

use std::io::Write as _;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use iw_crdt::{Chunk, Doc, Error, Id, Imported, PeerId, Unit, Value, VersionVector};

use crate::alloc;

/// What a reader of a replica sees, and its version: equal on replicas that hold the same
/// operations.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Shown {
    pub text: String,
    pub digest: u64,
    pub version: VersionVector,
    pub sections: Vec<Id>,
}

pub fn shown(d: &Doc) -> Shown {
    Shown {
        text: d.text(),
        digest: d.digest(),
        version: d.version(),
        sections: d.sections(),
    }
}

/// All of a replica that a refused input or an aborted transaction must leave as it was.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Full {
    pub shown: Shown,
    pub pending: usize,
    pub pending_bytes: usize,
    pub lamport: u64,
    pub records: u32,
    pub elements: u64,
    pub undo: usize,
    pub redo: usize,
    pub can_undo: bool,
    pub can_redo: bool,
}

pub fn full(d: &Doc) -> Full {
    let s = d.stats();
    Full {
        shown: shown(d),
        pending: d.pending().ops,
        pending_bytes: d.pending().bytes,
        lamport: d.lamport(),
        records: s.records,
        elements: s.elements,
        undo: d.undo_steps(),
        redo: d.redo_steps(),
        can_undo: d.can_undo(),
        can_redo: d.can_redo(),
    }
}

/// An embed in a mirror (a unit of its own whatever the unit).
const EMBED: u32 = u32::MAX;

fn push_units(out: &mut Vec<u32>, text: &str, unit: Unit) {
    match unit {
        Unit::Utf8 => out.extend(text.bytes().map(u32::from)),
        Unit::Utf16 => out.extend(text.encode_utf16().map(u32::from)),
        Unit::Char => out.extend(text.chars().map(u32::from)),
    }
}

/// The visible units of a document, in its unit.
pub fn units(d: &Doc) -> Vec<u32> {
    let unit = d.options().unit;
    let mut out = Vec::new();
    for c in d.chunks() {
        match c {
            Chunk::Text { text, .. } => push_units(&mut out, text, unit),
            Chunk::Embed { .. } => out.push(EMBED),
        }
    }
    out
}

/// The changes `d` reported, applied to `mirror` (its units): `Err` when they do not give its
/// text.
pub fn follow(mirror: &mut Vec<u32>, d: &mut Doc) -> Result<(), String> {
    use iw_crdt::{Change, Content};
    let unit = d.options().unit;
    let sets = d.take_changes();
    // A Reset stands for every change taken with it, those after it too (it is what a move of
    // many sections records, and later changes are recorded after it): the whole document
    // is read again, and none of them is applied.
    if sets.iter().any(|s| s.changes.contains(&Change::Reset)) {
        *mirror = units(d);
        return Ok(());
    }
    for set in sets {
        for c in set.changes {
            match c {
                Change::Reset => unreachable!(),
                Change::Insert { at, len, content } => {
                    let mut new = Vec::new();
                    match content {
                        Content::Text { text, .. } => push_units(&mut new, &text, unit),
                        Content::Embed { .. } => new.push(EMBED),
                    }
                    if new.len() != len {
                        return Err(format!("an insertion of {len} units holds {}", new.len()));
                    }
                    if at > mirror.len() {
                        return Err(format!("an insertion at {at} past {}", mirror.len()));
                    }
                    mirror.splice(at..at, new);
                }
                Change::Delete { at, len, .. } => {
                    if at + len > mirror.len() {
                        return Err(format!("a deletion {at}+{len} past {}", mirror.len()));
                    }
                    mirror.drain(at..at + len);
                }
                Change::Move { from, len, to, .. } => {
                    if from + len > mirror.len() {
                        return Err(format!("a move {from}+{len} past {}", mirror.len()));
                    }
                    let moved: Vec<u32> = mirror.drain(from..from + len).collect();
                    if to > mirror.len() {
                        return Err(format!("a move to {to} past {}", mirror.len()));
                    }
                    mirror.splice(to..to, moved);
                }
                Change::Format { at, len, .. } => {
                    if at + len > mirror.len() {
                        return Err(format!("a format {at}+{len} past {}", mirror.len()));
                    }
                }
                Change::Field { .. } | Change::Map { .. } => {}
            }
        }
    }
    if *mirror != units(d) {
        return Err("the changes do not give the text".into());
    }
    Ok(())
}

/// Whether the replicas of the target that runs grow with a session (`session`,
/// `mutated_session`), set by [`run`].
static SESSIONS: AtomicBool = AtomicBool::new(false);

/// The most a replica may hold after taking `input` bytes, more than it held before, its change
/// sets not counted (they are bounded by `Limits::max_change_bytes`, and an editor takes them):
/// the README's bound (about 50 bytes a byte in the worst shapes known, up to about 300 for a
/// move of many sections) with room, beside what does not depend on the input. That is 256 KB
/// where a replica starts empty or from the small document with history (the 95 KB of tables a
/// replica makes at its first operation, with room; every input of those targets' corpora of
/// 2026-12-03 is within it), and 2 MB where it grew in a session, where a table that doubles at
/// one import adds its own size.
pub fn held_bound(input: usize) -> usize {
    let fixed = if SESSIONS.load(Ordering::Relaxed) {
        2 << 20
    } else {
        256 << 10
    };
    fixed + 400 * input
}

/// The most it may hold with the change sets of the import not taken yet (a `session` input of
/// 1,356 bytes, 96 mark operations over a text of 259 characters, made change sets of 0.62 MB).
pub fn held_with_changes_bound(input: usize) -> usize {
    (2 << 20) + 400 * input
}

/// The most it may allocate at once while taking it.
pub fn peak_bound(input: usize) -> usize {
    (8 << 20) + 2_000 * input
}

/// An import (or a batch, or anything that takes `input` bytes into `d`) checked: refused, it
/// changed nothing and reported no change; taken, the invariants hold, the change sets give the
/// text, nothing can be undone that could not before, and the memory held and used is bounded.
pub fn import(
    d: &mut Doc,
    mirror: &mut Vec<u32>,
    input: usize,
    f: impl FnOnce(&mut Doc) -> Result<Imported, Error>,
) -> Result<Imported, Error> {
    let before = full(d);
    let live = alloc::live();
    alloc::reset_peak();
    let r = f(d);
    let peak = alloc::peak().saturating_sub(live);
    let held = alloc::live().saturating_sub(live);
    note_memory(input, held, peak);
    match &r {
        Err(e) => {
            // What a server would log.
            std::hint::black_box(e.to_string());
            assert_eq!(full(d), before, "a refused input ({e}) changed the replica");
            let sets = d.take_changes();
            assert!(
                sets.iter().all(|s| s.changes.is_empty()),
                "a refused input ({e}) reported changes: {sets:?}"
            );
        }
        Ok(imported) => {
            if let Err(e) = d.check_invariants() {
                panic!("after an import: {e}");
            }
            let mirror_was = 4 * mirror.capacity();
            if let Err(e) = follow(mirror, d) {
                panic!("after an import: {e}");
            }
            // Its change sets taken and dropped, the mirror's growth left out.
            let held_doc = (alloc::live() + mirror_was)
                .saturating_sub(live)
                .saturating_sub(4 * mirror.capacity());
            let after = full(d);
            assert_eq!(
                (after.undo, after.redo),
                (before.undo, before.redo),
                "an import changed what can be undone"
            );
            within_limits(d);
            // What waits after it is what waited and was not woken, and what of it waits, which
            // it counts.
            assert!(
                imported.pending <= after.pending,
                "an import says {} of it wait, and {} wait",
                imported.pending,
                after.pending
            );
            assert!(
                after.pending <= before.pending + imported.pending,
                "an import that says {} of it wait left {} waiting where {} waited",
                imported.pending,
                after.pending,
                before.pending
            );
            assert!(
                held <= held_with_changes_bound(input),
                "an input of {input} bytes made the replica hold {held} bytes more"
            );
            assert!(
                held_doc <= held_bound(input),
                "an input of {input} bytes made the replica hold {held_doc} bytes more, its change \
                 sets taken"
            );
        }
    }
    assert!(
        peak <= peak_bound(input),
        "an input of {input} bytes took {peak} bytes at once"
    );
    r
}

/// An import taken with `ImportPolicy::RejectIfPending` (`imported`; `before`: what waited
/// before it): nothing of it waits, and nothing more waits than before.
pub fn nothing_waits(d: &Doc, before: usize, imported: &Imported) {
    assert_eq!(
        imported.pending, 0,
        "an import that refuses what would wait says some of it waits"
    );
    assert!(
        d.pending().ops <= before,
        "an import that refuses what would wait left {} waiting where {before} waited",
        d.pending().ops
    );
}

/// What a replica holds is within its limits: what waits (operations and bytes), and the keys
/// and strings it shows (every one came through the decoder or a transaction, which refuse
/// longer ones).
pub fn within_limits(d: &Doc) {
    let limits = &d.options().limits;
    let p = d.pending();
    assert!(
        p.ops <= limits.max_pending_ops && p.bytes <= limits.max_pending_bytes,
        "{} operations and {} bytes wait, past the limits ({} and {})",
        p.ops,
        p.bytes,
        limits.max_pending_ops,
        limits.max_pending_bytes
    );
    let key = |k: &str, what: &str| {
        assert!(
            k.len() <= limits.max_key_bytes,
            "{what} of {} bytes, past max_key_bytes ({})",
            k.len(),
            limits.max_key_bytes
        );
    };
    let value = |v: &Value, what: &str| {
        let n = match v {
            Value::Str(s) => s.len(),
            Value::Bytes(b) => b.len(),
            _ => 0,
        };
        assert!(
            n <= limits.max_string_bytes,
            "{what} of {n} bytes, past max_string_bytes ({})",
            limits.max_string_bytes
        );
    };
    for c in d.chunks() {
        let marks = match &c {
            Chunk::Text { marks, .. } | Chunk::Embed { marks, .. } => marks,
        };
        for (k, v) in marks.iter() {
            key(k, "a mark's key");
            value(v, "a mark's value");
        }
        if let Chunk::Embed { id, .. } = c {
            for (k, v) in d.fields(id) {
                key(&k, "a field's name");
                value(&v, "a field's value");
            }
        }
    }
    for m in d.map_names() {
        key(&m, "a map's name");
        for (k, v) in d.map_entries(&m) {
            key(&k, "a map's key");
            value(&v, "a map's value");
        }
    }
}

/// A snapshot of `d` loads back to the same replica (with its peer: the same bytes again).
pub fn roundtrip(d: &Doc) {
    let s = d.snapshot();
    let l = Doc::from_snapshot(d.peer(), d.options().clone(), &s)
        .unwrap_or_else(|e| panic!("a replica's own snapshot is refused: {e}"));
    if let Err(e) = l.check_invariants() {
        panic!("loaded from a snapshot: {e}");
    }
    assert_eq!(shown(&l), shown(d), "a snapshot loads to another document");
    assert_eq!(
        l.pending().ops,
        d.pending().ops,
        "a snapshot loses what waits"
    );
    assert_eq!(l.snapshot(), s, "a loaded snapshot writes other bytes");
    // Another peer, and another unit: the same document.
    let mut o = d.options().clone();
    o.unit = match o.unit {
        Unit::Utf8 => Unit::Utf16,
        Unit::Utf16 => Unit::Char,
        Unit::Char => Unit::Utf8,
    };
    let other = PeerId::new(d.peer().get() ^ 0x5a5a).unwrap();
    let l = Doc::from_snapshot(other, o, &s).expect("a snapshot loads in another unit");
    assert_eq!(
        shown(&l),
        shown(d),
        "a snapshot loads otherwise in another unit"
    );
}

/// Two replicas that hold the same operations show the same.
pub fn same(a: &Doc, b: &Doc, what: &str) {
    assert_eq!(shown(a), shown(b), "{what}");
}

// ----- what a run of the fuzzer notes: the most held, slow inputs -------------------------

struct Notes {
    target: &'static str,
    most_held: usize,
    most_ratio: f64,
    most_peak: usize,
}

static NOTES: Mutex<Notes> = Mutex::new(Notes {
    target: "",
    most_held: 0,
    most_ratio: 0.0,
    most_peak: 0,
});

fn out_dir() -> Option<std::path::PathBuf> {
    std::env::var_os("IW_FUZZ_OUT").map(Into::into)
}

fn note(line: &str) {
    let Some(dir) = out_dir() else { return };
    let target = NOTES.lock().map(|n| n.target).unwrap_or("");
    let path = dir.join(format!("{target}-notes-{}.txt", std::process::id()));
    if let Ok(mut f) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
    {
        let _ = writeln!(f, "{line}");
    }
}

/// Steps of a quarter of a power of two: 4 log2(x + 1), at most 63.
fn step(x: f64) -> u32 {
    ((4.0 * (x + 1.0).log2()) as u32).min(63)
}

/// One branch for each step reached, so that libFuzzer keeps an input that reaches a new one
/// and goes on from it: memory becomes coverage, and the fuzzer looks for inputs that hold
/// more for their size.
#[inline(never)]
fn reach(kind: u32, s: u32) {
    macro_rules! steps {
        ($($k:literal)*) => {$(
            if s >= $k {
                std::hint::black_box(kind * 64 + $k);
            }
        )*};
    }
    steps!(1 2 3 4 5 6 7 8 9 10 11 12 13 14 15 16 17 18 19 20 21 22 23 24 25 26 27 28 29 30 31
        32 33 34 35 36 37 38 39 40 41 42 43 44 45 46 47 48 49 50 51 52 53 54 55 56 57 58 59 60);
}

/// What an input of `input` bytes made a replica hold, and use at once, as coverage.
pub fn guide(input: usize, held: usize, peak: usize) {
    let n = input.max(16) as f64;
    reach(0, step(held as f64 / n));
    reach(1, step(peak as f64 / n));
    reach(2, step(held as f64 / 1024.0));
}

/// Keeps the most held and the most used at once (written to `$IW_FUZZ_OUT` when they grow).
fn note_memory(input: usize, held: usize, peak: usize) {
    guide(input, held, peak);
    let mut line = None;
    if let Ok(mut n) = NOTES.lock() {
        if n.target.is_empty() {
            // Warming up, before the first input.
            return;
        }
        let ratio = held as f64 / input.max(256) as f64;
        if held > n.most_held + n.most_held / 10 + 4096 {
            n.most_held = held;
            line = Some(format!("held {held} bytes for an input of {input} bytes"));
        }
        if input >= 256 && ratio > n.most_ratio * 1.1 && held > 16_384 {
            n.most_ratio = ratio;
            line = Some(format!(
                "held {held} bytes for an input of {input} bytes ({ratio:.1} a byte)"
            ));
        }
        if peak > n.most_peak + n.most_peak / 10 + 65_536 {
            n.most_peak = peak;
            line = Some(format!(
                "{peak} bytes at once for an input of {input} bytes"
            ));
        }
    }
    if let Some(l) = line {
        note(&l);
    }
}

/// How long an input may take before it is kept as slow (`IW_FUZZ_SLOW_MS`, 1000 ms).
fn slow() -> Duration {
    let ms = std::env::var("IW_FUZZ_SLOW_MS")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(1000);
    Duration::from_millis(ms)
}

/// Runs one input of `target`: kept (in `$IW_FUZZ_OUT`) when it is slow, and run again when
/// it left memory allocated, which a second run that leaves as much again makes a leak (a
/// first run may make what is made once, such as a static).
pub fn run<T: ?Sized>(target: &'static str, data: &T, raw: &[u8], body: impl Fn(&T)) {
    // A coverage run (`IW_FUZZ_COVERAGE`) measures what inputs reach: no warming up, and no
    // leak check, which a first input that makes a static would fail without it.
    let coverage = std::env::var_os("IW_FUZZ_COVERAGE").is_some();
    if !coverage {
        crate::warm();
    }
    if let Ok(mut n) = NOTES.lock() {
        n.target = target;
    }
    SESSIONS.store(
        matches!(target, "session" | "mutated_session"),
        Ordering::Relaxed,
    );
    let live = alloc::live();
    let t = Instant::now();
    body(data);
    let took = t.elapsed();
    if took >= slow()
        && let Some(dir) = out_dir()
    {
        let name = format!(
            "{target}-slow-{}ms-{}-{}.bin",
            took.as_millis(),
            std::process::id(),
            raw.len()
        );
        let _ = std::fs::write(dir.join(name), raw);
        note(&format!(
            "slow: {} ms for an input of {} bytes",
            took.as_millis(),
            raw.len()
        ));
    }
    let left = alloc::live().saturating_sub(live);
    if left > 0 && !coverage {
        let again = alloc::live();
        body(data);
        let more = alloc::live().saturating_sub(again);
        assert!(
            more == 0,
            "a leak: {more} bytes left allocated after everything the input made was dropped"
        );
    }
}
