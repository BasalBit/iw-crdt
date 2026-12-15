//! The memory a loaded document holds, part by part, and the first mark operation after a load
//! (Inner Word's Release A, the C3 follow-up's E1 and E2). Ignored: run in release on a snapshot,
//!
//! ```text
//! IW_PROBE_SNAP=<file> cargo test --release --lib mem_probe -- --ignored --nocapture
//! ```
//!
//! Each part is measured by the bytes that are given back when it alone is dropped (a counting
//! allocator, this test binary's only), so the parts and the rest add up to the whole.

use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicIsize, Ordering};
use std::time::Instant;

use crate::{Doc, DocOptions, PeerId, Unit, Value};

static LIVE: AtomicIsize = AtomicIsize::new(0);

struct Counting;

unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, l: Layout) -> *mut u8 {
        let p = unsafe { System.alloc(l) };
        if !p.is_null() {
            LIVE.fetch_add(l.size() as isize, Ordering::Relaxed);
        }
        p
    }
    unsafe fn dealloc(&self, p: *mut u8, l: Layout) {
        unsafe { System.dealloc(p, l) };
        LIVE.fetch_sub(l.size() as isize, Ordering::Relaxed);
    }
    unsafe fn realloc(&self, p: *mut u8, l: Layout, new: usize) -> *mut u8 {
        let q = unsafe { System.realloc(p, l, new) };
        if !q.is_null() {
            LIVE.fetch_add(new as isize - l.size() as isize, Ordering::Relaxed);
        }
        q
    }
}

#[global_allocator]
static ALLOC: Counting = Counting;

fn live() -> isize {
    LIVE.load(Ordering::Relaxed)
}

fn mib(b: isize) -> f64 {
    b as f64 / (1024.0 * 1024.0)
}

fn options() -> DocOptions {
    DocOptions {
        unit: Unit::Utf8,
        ..DocOptions::default()
    }
}

fn load(snap: &[u8]) -> Doc {
    Doc::from_snapshot(PeerId::new(77).unwrap(), options(), snap).expect("the snapshot loads")
}

/// The bytes given back when `f` drops what it takes out of `d`.
fn part(d: &mut Doc, f: impl FnOnce(&mut Doc)) -> isize {
    let before = live();
    f(d);
    before - live()
}

#[test]
#[allow(clippy::vec_init_then_push)]
#[ignore = "a probe: IW_PROBE_SNAP=<snapshot>, in release"]
fn mem_probe() {
    let Ok(path) = std::env::var("IW_PROBE_SNAP") else {
        eprintln!("mem_probe: IW_PROBE_SNAP is not set; nothing measured");
        return;
    };
    let snap = std::fs::read(&path).expect("the snapshot is read");
    let before = live();
    let mut d = load(&snap);
    let whole = live() - before;
    let ops = d.log.len();
    histogram(&d);
    let t = Instant::now();
    let rebuilt = d.deps_from_the_log();
    let rebuild_ms = t.elapsed().as_secs_f64() * 1e3;
    let rebuilt = rebuilt.len();
    let mut rows: Vec<(&str, isize)> = Vec::new();
    rows.push((
        "the operation log",
        part(&mut d, |d| d.log = crate::oplog::OpLog::new()),
    ));
    rows.push((
        "the rope",
        part(&mut d, |d| d.rope = crate::rope::Rope::new()),
    ));
    rows.push((
        "the walk forest: walk",
        part(&mut d, |d| d.sections.walk = Default::default()),
    ));
    rows.push((
        "the walk forest: walk_kids",
        part(&mut d, |d| d.sections.walk_kids = Default::default()),
    ));
    rows.push((
        "the walk forest: walk_starts",
        part(&mut d, |d| d.sections.walk_starts = Default::default()),
    ));
    rows.push((
        "off_cut_by_left",
        part(&mut d, |d| d.sections.off_cut_by_left = Default::default()),
    ));
    rows.push((
        "followed_by",
        part(&mut d, |d| d.sections.followed_by = Default::default()),
    ));
    rows.push((
        "the gaps' positions (gaps)",
        part(&mut d, |d| d.sections.gaps = Default::default()),
    ));
    rows.push((
        "positions",
        part(&mut d, |d| d.sections.positions = Default::default()),
    ));
    rows.push(("deps", part(&mut d, |d| d.deps = Default::default())));
    rows.push((
        "ids (pieces by counter)",
        part(&mut d, |d| d.ids = Default::default()),
    ));
    rows.push((
        "sections: keys",
        part(&mut d, |d| d.sections.keys = Default::default()),
    ));
    rows.push((
        "sections: order",
        part(&mut d, |d| d.sections.order = Default::default()),
    ));
    rows.push((
        "copies (copied, copies, made_of)",
        part(&mut d, |d| {
            d.copied = Default::default();
            d.copies = Default::default();
            d.made_of = Default::default();
        }),
    ));
    rows.push(("counts", part(&mut d, |d| d.counts = Default::default())));
    rows.push((
        "the undo state",
        part(&mut d, |d| d.undo = Default::default()),
    ));
    let (mut writes, mut room, mut regs) = (0usize, 0usize, 0usize);
    for r in d
        .fields
        .values()
        .chain(d.maps.values())
        .chain(d.places.values())
    {
        writes += r.writes.len();
        room += r.writes.capacity();
        regs += 1;
    }
    eprintln!("mem_probe: {regs} registers hold {writes} writes in room for {room}");
    rows.push((
        "the registers",
        part(&mut d, |d| {
            d.fields = Default::default();
            d.maps = Default::default();
            d.places = Default::default();
        }),
    ));
    drop(d);
    eprintln!(
        "mem_probe: {path}: {} bytes of snapshot, {ops} operations, loaded {:.2} MiB",
        snap.len(),
        mib(whole)
    );
    eprintln!(
        "mem_probe: deps read again from the log (what a build at the first mark operation would cost): {} entries in {rebuild_ms:.1} ms",
        rebuilt
    );
    let mut parts = 0;
    for (name, b) in &rows {
        parts += b;
        eprintln!("mem_probe:   {name:<48} {:>8.2} MiB", mib(*b));
    }
    eprintln!(
        "mem_probe:   {:<48} {:>8.2} MiB",
        "the rest",
        mib(whole - parts)
    );

    // The rope live: typing at places spread over the document (a leaf that is typed in fills,
    // splits and keeps typing), then how much of its leaves' room the pieces use.
    let mut d = load(&snap);
    let mut x: u64 = 0x2545_F491_4F6C_DD1D;
    for i in 0..30_000u32 {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        let n = d.len();
        let at = (x % n as u64) as usize;
        let mut tx = d.transact();
        if i % 5 == 4 && at + 1 < n {
            let _ = tx.delete(at..at + 1);
        } else {
            let _ = tx.insert(at, "e", crate::InsertMarks::Inherit);
        }
        tx.commit();
    }
    let (mut used, mut room) = (0usize, 0usize);
    for l in &d.rope.leaves {
        used += l.pieces.len();
        room += l.pieces.capacity();
    }
    let rope = part(&mut d, |d| d.rope = crate::rope::Rope::new());
    eprintln!(
        "mem_probe: the rope after 30,000 edits at random places: {:.2} MiB, its leaves' room {:.0} % used ({used} pieces, room for {room})",
        mib(rope),
        100.0 * used as f64 / room.max(1) as f64
    );
    drop(d);

    // The first mark operation after a load, and a second one.
    let mut firsts = Vec::new();
    let mut seconds = Vec::new();
    for _ in 0..5 {
        let mut d = load(&snap);
        let mid = d.len() / 2;
        let t = Instant::now();
        {
            let mut tx = d.transact();
            tx.mark(mid..mid + 5, "bold", Value::Bool(true))
                .expect("a mark");
            tx.commit();
        }
        firsts.push(t.elapsed().as_secs_f64() * 1e3);
        let t = Instant::now();
        {
            let mut tx = d.transact();
            tx.mark(mid + 10..mid + 15, "italic", Value::Bool(true))
                .expect("a mark");
            tx.commit();
        }
        seconds.push(t.elapsed().as_secs_f64() * 1e3);
    }
    firsts.sort_by(f64::total_cmp);
    seconds.sort_by(f64::total_cmp);
    eprintln!(
        "mem_probe: the first mark operation after the load {:.3} ms (median of 5; worst {:.3}), a second {:.3} ms (worst {:.3})",
        firsts[2], firsts[4], seconds[2], seconds[4]
    );
}

/// The operations of the log by kind, the sizes of an operation and of its parts, and how many
/// allocations the insertions' parts take.
fn histogram(d: &Doc) {
    use crate::op::Body;
    let mut rows: std::collections::BTreeMap<u8, usize> = Default::default();
    let mut parts: std::collections::HashSet<*const crate::op::InsParts> = Default::default();
    let mut inserts = 0usize;
    for i in 0..d.log.len() {
        let op = d.log.get(i);
        *rows.entry(op.tag()).or_default() += 1;
        if let Body::Text { ins, .. } | Body::Embed { ins, .. } = &op.body {
            inserts += 1;
            parts.insert(std::sync::Arc::as_ptr(ins));
        }
    }
    eprintln!(
        "mem_probe: size_of Op {} Body {} Value {} Write {} Option<Id> {}; {inserts} insertions hold {} allocations of their parts",
        std::mem::size_of::<crate::op::Op>(),
        std::mem::size_of::<Body>(),
        std::mem::size_of::<Value>(),
        std::mem::size_of::<crate::op::Write>(),
        std::mem::size_of::<Option<crate::Id>>(),
        parts.len()
    );
    for (tag, n) in rows {
        eprintln!("mem_probe:   tag {tag:>2}: {n:>7} operations");
    }
}
