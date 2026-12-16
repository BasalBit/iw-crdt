//! The bytes this version writes are 0.2.0's (operations are held otherwise in memory since
//! 0.2.1, and the format did not change): the same inputs, read and written by both, give the
//! same snapshots, the same updates and the same digests, and the same edits made after a load
//! give the same bytes again.
//!
//! - `fuzz_corpora`: the seeds kept in `tests/data/same_bytes/` (900 KB, picked from the fuzz corpora of
//!   `import_update`, `import_batch` and `snapshot` by `pick_seeds`) and every file of those
//!   corpora (in `fuzz/corpus/`, when it is there), loaded by both (refused by both, or the same
//!   bytes out). `SAME_BYTES_CORPUS_MAX` caps the files per target. It fails when it compared
//!   nothing.
//! - `dumps`: snapshots that 0.2.0 wrote after 0, 50,000, 100,000 and 200,000 edits of two
//!   peers (typing, deletions, block markers and their fields, yielding fields, map entries,
//!   marks, moves of sections, undo and redo, exchanged updates), made by 0.2.0 itself into
//!   `SAME_BYTES_DUMPS` (or read from there when they are), and `SAME_BYTES_EXTRA`, a list of
//!   other snapshots separated by `:` (a long run's of Inner Word). Ignored: run in release.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicIsize, Ordering};

/// The bytes allocated and not freed (for `memory_against_020`).
struct Counting;
static LIVE: AtomicIsize = AtomicIsize::new(0);
unsafe impl std::alloc::GlobalAlloc for Counting {
    unsafe fn alloc(&self, l: std::alloc::Layout) -> *mut u8 {
        LIVE.fetch_add(l.size() as isize, Ordering::Relaxed);
        unsafe { std::alloc::System.alloc(l) }
    }
    unsafe fn dealloc(&self, p: *mut u8, l: std::alloc::Layout) {
        LIVE.fetch_sub(l.size() as isize, Ordering::Relaxed);
        unsafe { std::alloc::System.dealloc(p, l) }
    }
    unsafe fn realloc(&self, p: *mut u8, l: std::alloc::Layout, new: usize) -> *mut u8 {
        LIVE.fetch_add(new as isize - l.size() as isize, Ordering::Relaxed);
        unsafe { std::alloc::System.realloc(p, l, new) }
    }
}
#[global_allocator]
static COUNTING: Counting = Counting;
fn live() -> isize {
    LIVE.load(Ordering::Relaxed)
}

/// A workload, the same for both versions (a macro: the two crates have their own types).
macro_rules! workload {
    ($m:ident, $c:path) => {
        mod $m {
            use c::{Destination, Doc, DocId, DocOptions, InsertMarks, PeerId, Value};
            use $c as c;

            pub struct Rng(pub u64);
            impl Rng {
                pub fn next(&mut self) -> u64 {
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
                        (self.next() % n as u64) as usize
                    }
                }
            }

            pub fn options() -> DocOptions {
                DocOptions::default()
            }

            pub fn new_pair() -> (Doc, Doc) {
                let doc = DocId::new(0x5eed);
                (
                    Doc::new(PeerId::new(1).unwrap(), doc, options()),
                    Doc::new(PeerId::new(2).unwrap(), doc, options()),
                )
            }

            pub fn load(peer: u64, bytes: &[u8]) -> Result<Doc, String> {
                Doc::from_snapshot(PeerId::new(peer).unwrap(), options(), bytes)
                    .map_err(|e| format!("{e:?}"))
            }

            /// An update imported into an empty replica of the fuzz targets' document (`DOC`
            /// of `fuzz/src/lib.rs`: an update of another is refused at its header).
            pub fn import(bytes: &[u8]) -> Result<Vec<u8>, String> {
                let mut d = Doc::new(PeerId::new(9).unwrap(), DocId::new(5), options());
                match d.import(bytes) {
                    Ok(_) => Ok(d.snapshot()),
                    Err(e) => Err(format!("{e:?}")),
                }
            }

            /// The parts imported one after another: each answer, and what the document then is.
            pub fn import_seq(parts: &[&[u8]]) -> (Vec<Result<(), String>>, Vec<u8>, u64) {
                let mut d = Doc::new(PeerId::new(9).unwrap(), DocId::new(5), options());
                let answers = parts
                    .iter()
                    .map(|p| d.import(p).map(|_| ()).map_err(|e| format!("{e:?}")))
                    .collect();
                (answers, d.snapshot(), d.digest())
            }

            pub fn out(d: &Doc) -> (Vec<u8>, Vec<u8>, u64, String) {
                let none = c::VersionVector::decode(&[0]).unwrap();
                (d.snapshot(), d.export_since(&none), d.digest(), d.text())
            }

            /// One edit of `d`, chosen by `r`.
            pub fn edit(d: &mut Doc, r: &mut Rng) {
                let n = d.len();
                let pick = r.below(100);
                let heads = d.sections();
                let mut tx = d.transact();
                let _ = match pick {
                    0..=44 => {
                        let at = r.below(n + 1);
                        let words = ["a", "word ", "é", "日本", "\n", "the end. "];
                        tx.insert(at, words[r.below(words.len())], InsertMarks::Inherit)
                    }
                    45..=59 if n > 0 => {
                        let at = r.below(n);
                        let len = 1 + r.below(4).min(n - at - 1);
                        tx.delete(at..at + len)
                    }
                    60..=66 => {
                        let at = r.below(n + 1);
                        let kinds = ["p", "h1", "h2", "li"];
                        tx.insert_head(
                            at,
                            &[
                                ("kind", Value::Str(kinds[r.below(4)].into())),
                                ("level", Value::Int(r.below(3) as i64)),
                                ("align", Value::Str("left".into())),
                            ],
                            InsertMarks::Inherit,
                        )
                        .map(|_| ())
                    }
                    67..=72 if !heads.is_empty() => {
                        let h = heads[r.below(heads.len())];
                        if r.below(4) == 0 {
                            tx.set_field_yielding(h, "kind", Value::Str("quote".into()))
                        } else {
                            tx.set_field(h, "level", Value::Int(r.below(6) as i64))
                        }
                    }
                    73..=76 => tx.map_set(
                        "threads",
                        ["t1", "t2", "t3"][r.below(3)],
                        Value::Str(format!("reply {}", r.below(50)).into()),
                    ),
                    77..=82 if n > 2 => {
                        let at = r.below(n - 1);
                        let len = 1 + r.below(8).min(n - at - 1);
                        let (k, v) = match r.below(3) {
                            0 => ("bold", Value::Bool(true)),
                            1 => ("bold", Value::Null),
                            _ => ("link", Value::Str("https://example.com".into())),
                        };
                        tx.mark(at..at + len, k, v)
                    }
                    83..=88 if heads.len() > 1 => {
                        let a = heads[r.below(heads.len())];
                        let to = if r.below(5) == 0 {
                            Destination::End
                        } else {
                            Destination::Before(heads[r.below(heads.len())])
                        };
                        tx.move_sections(&[a], to)
                    }
                    _ => Ok(()),
                };
                tx.commit();
                let undo = r.below(100);
                d.close_group();
                if undo < 5 {
                    let _ = d.undo();
                } else if undo < 8 {
                    let _ = d.redo();
                }
            }

            /// Edits `a` and `b` from edit `from` to `to`, exchanging updates every 50 edits.
            pub fn run(a: &mut Doc, b: &mut Doc, r: &mut Rng, from: usize, to: usize) {
                for i in from..to {
                    if r.below(2) == 0 {
                        edit(a, r);
                    } else {
                        edit(b, r);
                    }
                    if i % 50 == 49 {
                        let (va, vb) = (a.version(), b.version());
                        let ua = a.export_since(&vb);
                        let ub = b.export_since(&va);
                        b.import(&ua).expect("b imports a's update");
                        a.import(&ub).expect("a imports b's update");
                    }
                }
            }
        }
    };
}

workload!(now, iw_crdt);
workload!(old, iw_crdt_020);

/// The parts of an `import_batch` input, as the fuzz target reads them (`fuzz/src/lib.rs`,
/// `split`): each a length (two bytes, little-endian) and its bytes, the rest last.
fn split(data: &[u8], max: usize) -> Vec<&[u8]> {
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

fn corpus_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("fuzz/corpus")
}

/// The seeds kept in the repository, picked from the three corpora (`pick_seeds`): one file a
/// target, `tests/data/same_bytes/<target>.seeds`, each input a length (four bytes,
/// little-endian) and its bytes.
fn seeds(target: &str) -> Vec<(PathBuf, Vec<u8>)> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/data/same_bytes")
        .join(format!("{target}.seeds"));
    let Ok(all) = std::fs::read(&path) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    let mut rest = &all[..];
    while !rest.is_empty() {
        assert!(rest.len() >= 4, "{}: cut short", path.display());
        let n = u32::from_le_bytes(rest[..4].try_into().unwrap()) as usize;
        assert!(rest.len() >= 4 + n, "{}: cut short", path.display());
        out.push((
            path.join(format!("#{}", out.len())),
            rest[4..4 + n].to_vec(),
        ));
        rest = &rest[4 + n..];
    }
    out
}

const TARGETS: [&str; 3] = ["import_update", "import_batch", "snapshot"];

/// The files of a folder, by name; none when it is not there.
fn files_in(dir: &Path) -> Vec<PathBuf> {
    let Ok(dir) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut files: Vec<PathBuf> = dir
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.is_file())
        .collect();
    files.sort();
    files
}

/// One input read by both versions, the same answer: for it and for it without its first byte,
/// whether it loaded as a snapshot and whether it was imported (else refused alike).
fn compare(f: &Path, target: &str, bytes: &[u8]) -> [(bool, bool); 2] {
    let mut loaded = [(false, false); 2];
    for (i, input) in [bytes, bytes.get(1..).unwrap_or(&[])]
        .into_iter()
        .enumerate()
    {
        let (a, b) = (now::load(3, input), old::load(3, input));
        match (&a, &b) {
            (Ok(a), Ok(b)) => {
                assert!(
                    now::out(a) == old::out(b),
                    "{}: not the same bytes",
                    f.display()
                );
                loaded[i].0 = true;
            }
            (Err(x), Err(y)) => assert_eq!(x, y, "{}: refused otherwise", f.display()),
            _ => panic!("{}: one loads and the other does not", f.display()),
        }
        let imported = now::import(input);
        assert_eq!(imported, old::import(input), "{}: import", f.display());
        loaded[i].1 = imported.is_ok();
    }
    if target == "import_batch" {
        let parts = split(bytes, 8);
        assert!(
            now::import_seq(&parts) == old::import_seq(&parts),
            "{}: the parts imported in turn",
            f.display()
        );
    }
    loaded
}

/// Every input of the seeds kept in `tests/data/same_bytes/` and, when it is there, of the three
/// fuzz corpora: read by both, the same answer. Fails when it compared nothing.
#[test]
fn fuzz_corpora() {
    let max: usize = std::env::var("SAME_BYTES_CORPUS_MAX")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(usize::MAX);
    let mut seen = 0;
    for what in ["seeds", "corpus"] {
        for target in TARGETS {
            let inputs: Vec<(PathBuf, Vec<u8>)> = if what == "seeds" {
                seeds(target)
            } else {
                files_in(&corpus_dir().join(target))
                    .into_iter()
                    .map(|f| {
                        let bytes = std::fs::read(&f).unwrap();
                        (f, bytes)
                    })
                    .collect()
            };
            if inputs.is_empty() {
                eprintln!("same_bytes: no {what} of {target}");
                continue;
            }
            let [mut loaded, mut refused, mut imported, mut not] = [0; 4];
            for (f, bytes) in inputs.into_iter().take(max) {
                for (l, i) in compare(&f, target, &bytes) {
                    *if l { &mut loaded } else { &mut refused } += 1;
                    *if i { &mut imported } else { &mut not } += 1;
                }
                seen += 1;
            }
            eprintln!(
                "same_bytes: {what} of {target}: as a snapshot {loaded} loaded alike, {refused} \
                 refused alike; as an update {imported} imported alike, {not} refused alike"
            );
        }
    }
    eprintln!("same_bytes: {seen} files");
    assert!(
        seen > 0,
        "same_bytes: no seed and no corpus: nothing compared"
    );
}

/// What an input does, for `pick_seeds`: for it and for it without its first byte, the load and
/// the import, each `ok` or its error without the numbers in it (`Truncated { at: 12 }` and
/// `Truncated { at: 40 }` are one kind), and for `import_batch` which answers its parts had.
fn kind_of(target: &str, bytes: &[u8]) -> String {
    let class = |r: Result<(), String>| match r {
        Ok(()) => "ok".to_string(),
        Err(e) => e.chars().filter(|c| !c.is_ascii_digit()).collect(),
    };
    let mut k = String::new();
    for input in [bytes, bytes.get(1..).unwrap_or(&[])] {
        k += &class(now::load(3, input).map(|_| ()));
        k += "|";
        k += &class(now::import(input).map(|_| ()));
        k += "|";
    }
    if target == "import_batch" {
        let answers: std::collections::BTreeSet<String> = now::import_seq(&split(bytes, 8))
            .0
            .into_iter()
            .map(class)
            .collect();
        for a in answers {
            k += &a;
            k += ",";
        }
    }
    k
}

/// Picks the seeds of `fuzz_corpora` from the fuzz corpora into `SAME_BYTES_PICK` (a folder; there
/// `<target>.seeds`, the form `seeds` reads; the repository's are `tests/data/same_bytes/`): for
/// each target, smallest first, the first
/// input of every kind (`kind_of`: loaded and refused, each refusal by its error), then more of the
/// smallest that load or import, while the target's seeds weigh under `SAME_BYTES_PICK_BYTES` (300,000).
/// Without the variable it does nothing.
#[test]
#[ignore = "makes the seeds: SAME_BYTES_PICK=<folder>, with the fuzz corpora there"]
fn pick_seeds() {
    let Ok(out) = std::env::var("SAME_BYTES_PICK") else {
        println!("same_bytes: pick_seeds did nothing: set SAME_BYTES_PICK=<folder>");
        return;
    };
    let budget: usize = std::env::var("SAME_BYTES_PICK_BYTES")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(300_000);
    for target in TARGETS {
        let mut files: Vec<(Vec<u8>, PathBuf)> = files_in(&corpus_dir().join(target))
            .into_iter()
            .map(|f| (std::fs::read(&f).unwrap(), f))
            .collect();
        assert!(!files.is_empty(), "no corpus of {target}");
        files.sort();
        let mut kinds = std::collections::BTreeSet::new();
        let (mut picked, mut more) = (Vec::new(), Vec::new());
        let mut weight = 0;
        for (bytes, _) in &files {
            let k = kind_of(target, bytes);
            if kinds.insert(k.clone()) {
                if weight + bytes.len() <= budget {
                    weight += bytes.len();
                    picked.push(bytes);
                }
            } else if k.split(['|', ',']).any(|c| c == "ok") {
                more.push(bytes);
            }
        }
        let kinds_kept = picked.len();
        for bytes in more {
            if weight + bytes.len() > budget {
                break;
            }
            weight += bytes.len();
            picked.push(bytes);
        }
        let mut packed = Vec::new();
        for bytes in &picked {
            packed.extend_from_slice(&u32::try_from(bytes.len()).unwrap().to_le_bytes());
            packed.extend_from_slice(bytes);
        }
        std::fs::create_dir_all(&out).unwrap();
        std::fs::write(Path::new(&out).join(format!("{target}.seeds")), packed).unwrap();
        println!(
            "same_bytes: {target}: {} of {} kinds, {} inputs, {weight} bytes",
            kinds_kept,
            kinds.len(),
            picked.len()
        );
    }
}

/// The snapshots of a long workload, 0.2.0's, read and written again and edited on.
#[test]
#[ignore = "long: run in release with SAME_BYTES_DUMPS=<folder>"]
fn dumps() {
    let Ok(dir) = std::env::var("SAME_BYTES_DUMPS") else {
        eprintln!("same_bytes: SAME_BYTES_DUMPS is not set; nothing compared");
        return;
    };
    let dir = PathBuf::from(dir);
    std::fs::create_dir_all(&dir).unwrap();
    // (`SAME_BYTES_UPTO` stops the workload sooner: its last stretch is slow, the sections
    // being read at every edit.)
    let upto: usize = std::env::var("SAME_BYTES_UPTO")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(200_000);
    let marks: Vec<usize> = [0usize, 50_000, 100_000, 200_000]
        .into_iter()
        .filter(|&n| n <= upto)
        .collect();
    let name = |n: usize| dir.join(format!("old-{n}.snap"));
    if !marks.iter().all(|&n| name(n).exists()) {
        let (mut a, mut b) = old::new_pair();
        let mut r = old::Rng(0x9E37_79B9_7F4A_7C15);
        let mut at = 0;
        for &n in &marks {
            old::run(&mut a, &mut b, &mut r, at, n);
            at = n;
            std::fs::write(name(n), a.snapshot()).unwrap();
            eprintln!(
                "same_bytes: 0.2.0 wrote {} after {n} edits",
                name(n).display()
            );
        }
    }
    let mut files: Vec<PathBuf> = marks.iter().map(|&n| name(n)).collect();
    if let Ok(extra) = std::env::var("SAME_BYTES_EXTRA") {
        files.extend(
            extra
                .split(':')
                .filter(|s| !s.is_empty())
                .map(PathBuf::from),
        );
    }
    for f in files {
        let bytes = std::fs::read(&f).unwrap();
        let mut a = now::load(1, &bytes).unwrap();
        let mut b = old::load(1, &bytes).unwrap();
        assert!(
            now::out(&a) == old::out(&b),
            "{}: not the same bytes",
            f.display()
        );
        assert_eq!(a.snapshot(), bytes, "{}: not the bytes read", f.display());
        // The same edits after the load, on a second peer that imports them.
        let (mut a2, mut b2) = (now::load(2, &bytes).unwrap(), old::load(2, &bytes).unwrap());
        let (mut ra, mut rb) = (now::Rng(7), old::Rng(7));
        now::run(&mut a, &mut a2, &mut ra, 0, 2_000);
        old::run(&mut b, &mut b2, &mut rb, 0, 2_000);
        assert!(
            now::out(&a) == old::out(&b),
            "{}: edited, not the same bytes",
            f.display()
        );
        assert!(
            now::out(&a2) == old::out(&b2),
            "{}: the second peer",
            f.display()
        );
        eprintln!(
            "same_bytes: {}: the same bytes, before and after 2,000 edits",
            f.display()
        );
    }
}

/// A short workload from nothing, both versions side by side, compared every 100 edits.
#[test]
fn a_session_writes_the_same_bytes() {
    let (mut a, mut b) = now::new_pair();
    let (mut c, mut d) = old::new_pair();
    let (mut r, mut s) = (now::Rng(0xDEAD_BEEF), old::Rng(0xDEAD_BEEF));
    for k in 0..20 {
        now::run(&mut a, &mut b, &mut r, k * 100, (k + 1) * 100);
        old::run(&mut c, &mut d, &mut s, k * 100, (k + 1) * 100);
        assert!(
            now::out(&a) == old::out(&c),
            "after {} edits",
            (k + 1) * 100
        );
        assert!(
            now::out(&b) == old::out(&d),
            "after {} edits, b",
            (k + 1) * 100
        );
    }
    // (The workload does what it says: text, sections, marks.)
    assert!(
        a.len() > 500 && a.sections().len() > 20,
        "{} {}",
        a.len(),
        a.sections().len()
    );
    assert!(a.snapshot().len() > 10_000);
}

/// What the compact operations cost against 0.2.0, in one process, the two interleaved: the load
/// of a snapshot (`SAME_BYTES_LOAD`, else 0.2.0's after 200,000 edits in `SAME_BYTES_DUMPS`), a
/// snapshot written, a run of typing (each key goes on in the last operation), keys at places
/// spread over the document, and the import of those keys by a second replica. Medians of
/// `SAME_BYTES_ROUNDS` (5) rounds, in ms.
#[test]
#[ignore = "a measurement: run in release, quiet"]
fn costs_against_020() {
    let path = std::env::var("SAME_BYTES_LOAD").ok().or_else(|| {
        std::env::var("SAME_BYTES_DUMPS")
            .ok()
            .map(|d| format!("{d}/old-200000.snap"))
    });
    let Some(path) = path else {
        eprintln!("same_bytes: no snapshot named; nothing measured");
        return;
    };
    let bytes = std::fs::read(&path).unwrap();
    let rounds: usize = std::env::var("SAME_BYTES_ROUNDS")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(5);
    macro_rules! measure {
        ($m:ident) => {{
            use std::time::Instant;
            let ms = |t: Instant| t.elapsed().as_secs_f64() * 1e3;
            let t = Instant::now();
            let mut a = $m::load(1, &bytes).unwrap();
            let load = ms(t);
            let t = Instant::now();
            let snap = a.snapshot();
            let snapshot = ms(t);
            std::hint::black_box(snap);
            let mut b = $m::load(2, &bytes).unwrap();
            let since = a.version();
            let mid = a.len() / 2;
            let t = Instant::now();
            for i in 0..2_000 {
                let mut tx = a.transact();
                tx.insert(mid + i, "e", InsertMarks::Inherit).unwrap();
                tx.commit();
            }
            let run = ms(t) / 2_000.0;
            let mut r = $m::Rng(11);
            let t = Instant::now();
            for _ in 0..2_000 {
                let at = r.below(a.len());
                let mut tx = a.transact();
                tx.insert(at, "x", InsertMarks::Inherit).unwrap();
                tx.commit();
            }
            let spread = ms(t) / 2_000.0;
            let update = a.export_since(&since);
            let t = Instant::now();
            b.import(&update).unwrap();
            let import = ms(t);
            [load, snapshot, run, spread, import]
        }};
    }
    let mut now_rows: Vec<[f64; 5]> = Vec::new();
    let mut old_rows: Vec<[f64; 5]> = Vec::new();
    for _ in 0..rounds {
        {
            use iw_crdt_020::InsertMarks;
            old_rows.push(measure!(old));
        }
        {
            use iw_crdt::InsertMarks;
            now_rows.push(measure!(now));
        }
    }
    let median = |rows: &[[f64; 5]], k: usize| {
        let mut v: Vec<f64> = rows.iter().map(|r| r[k]).collect();
        v.sort_by(f64::total_cmp);
        v[v.len() / 2]
    };
    let names = [
        "load",
        "snapshot",
        "a key of a run",
        "a key at a spread place",
        "import of 4,000 keys",
    ];
    for (k, name) in names.iter().enumerate() {
        eprintln!(
            "same_bytes: {name:<24} 0.2.0 {:>9.4} ms   now {:>9.4} ms",
            median(&old_rows, k),
            median(&now_rows, k)
        );
    }
}

/// The memory of a document against 0.2.0's, in one process (a counting allocator): live, a
/// replica after `SAME_BYTES_LIVE` (50,000) edits of the workload, and loaded, each snapshot of
/// `SAME_BYTES_DUMPS` and `SAME_BYTES_EXTRA`; in MiB and in bytes an operation of the log.
#[test]
#[ignore = "a measurement: run in release, alone (--test-threads 1)"]
fn memory_against_020() {
    let n: usize = std::env::var("SAME_BYTES_LIVE")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(50_000);
    let say = |what: &str, old: (isize, u32), now: (isize, u32)| {
        let mib = |b: isize| b as f64 / (1 << 20) as f64;
        eprintln!(
            "same_bytes: {what:<28} 0.2.0 {:>7.2} MiB {:>5.0} B/op   now {:>7.2} MiB {:>5.0} B/op ({} operations)",
            mib(old.0),
            old.0 as f64 / f64::from(old.1),
            mib(now.0),
            now.0 as f64 / f64::from(now.1),
            now.1
        );
    };
    macro_rules! live_doc {
        ($m:ident) => {{
            let before = live();
            let (mut a, mut b) = $m::new_pair();
            let mut r = $m::Rng(0x9E37_79B9_7F4A_7C15);
            $m::run(&mut a, &mut b, &mut r, 0, n);
            drop(b);
            let bytes = live() - before;
            let records = a.stats().records;
            drop(a);
            (bytes, records)
        }};
    }
    let old = live_doc!(old);
    let now = live_doc!(now);
    say(&format!("live after {n} edits"), old, now);
    let mut files = Vec::new();
    if let Ok(dir) = std::env::var("SAME_BYTES_DUMPS") {
        for k in [0usize, 50_000, 100_000, 200_000] {
            let f = PathBuf::from(&dir).join(format!("old-{k}.snap"));
            if f.exists() && k > 0 {
                files.push(f);
            }
        }
    }
    if let Ok(extra) = std::env::var("SAME_BYTES_EXTRA") {
        files.extend(
            extra
                .split(':')
                .filter(|s| !s.is_empty())
                .map(PathBuf::from),
        );
    }
    for f in files {
        let bytes = std::fs::read(&f).unwrap();
        macro_rules! loaded {
            ($m:ident) => {{
                let before = live();
                let d = $m::load(1, &bytes).unwrap();
                let b = live() - before;
                let records = d.stats().records;
                drop(d);
                (b, records)
            }};
        }
        let old = loaded!(old);
        let now = loaded!(now);
        say(
            &format!("loaded {}", f.file_name().unwrap().to_string_lossy()),
            old,
            now,
        );
    }
}
