//! What the inputs of a corpus cost the crate itself, without the checks of the targets: for
//! each file, the memory an empty replica (and one with history) holds after taking it as an
//! update, and after loading it as a snapshot, with no change kept for an editor (a server's
//! replica), and the time each took. Prints the inputs that held the most for their size and
//! those that took longest: `cargo run --release --example measure -- <dir>...`.

use std::time::Instant;

use iw_crdt::{Doc, DocOptions, PeerId};
use iw_crdt_fuzz::{alloc, doc_id, fix_crc, history};

struct One {
    file: String,
    len: usize,
    held: usize,
    secs: f64,
    how: &'static str,
}

fn options() -> DocOptions {
    DocOptions {
        record_changes: false,
        ..DocOptions::default()
    }
}

fn measure(data: &[u8], how: &'static str, file: &str, out: &mut Vec<One>) {
    let base = (how == "history")
        .then(|| Doc::from_snapshot(PeerId::new(9).unwrap(), options(), history()).unwrap());
    let live = alloc::live();
    let t = Instant::now();
    let kept = match how {
        "snapshot" => {
            let bytes = fix_crc(data).unwrap_or_else(|| data.to_vec());
            Doc::from_snapshot(PeerId::new(9).unwrap(), options(), &bytes).ok()
        }
        _ => {
            let mut d =
                base.unwrap_or_else(|| Doc::new(PeerId::new(9).unwrap(), doc_id(), options()));
            d.import(data).ok().map(|_| d)
        }
    };
    let secs = t.elapsed().as_secs_f64();
    let held = alloc::live().saturating_sub(live);
    if kept.is_some() {
        out.push(One {
            file: file.to_string(),
            len: data.len(),
            held,
            secs,
            how,
        });
    }
    drop(kept);
}

fn main() {
    let mut all = Vec::new();
    for dir in std::env::args().skip(1) {
        for e in std::fs::read_dir(&dir).unwrap() {
            let p = e.unwrap().path();
            let data = std::fs::read(&p).unwrap();
            let f = p.display().to_string();
            for how in ["empty", "history", "snapshot"] {
                measure(&data, how, &f, &mut all);
            }
        }
    }
    println!("{} inputs taken", all.len());
    // What a replica holds whatever it takes (its tables made at the first operation): the
    // least any input left, for each way.
    let base = |how: &str| {
        all.iter()
            .filter(|o| o.how == how)
            .map(|o| o.held)
            .min()
            .unwrap_or(0)
    };
    let bases: Vec<(&str, usize)> = ["empty", "history", "snapshot"]
        .iter()
        .map(|h| (*h, base(h)))
        .collect();
    println!("held whatever the input: {bases:?}");
    let over = |o: &One| {
        let b = bases.iter().find(|x| x.0 == o.how).unwrap().1;
        o.held.saturating_sub(b) as f64 / o.len as f64
    };
    let mut big: Vec<&One> = all.iter().filter(|o| o.len >= 1024).collect();
    big.sort_by(|a, b| over(b).total_cmp(&over(a)));
    println!("most held for their size beyond that (inputs of 1 KB or more):");
    for o in big.iter().take(8) {
        println!(
            "  {:7.1} bytes a byte: {} bytes held for {} bytes ({}) {}",
            over(o),
            o.held,
            o.len,
            o.how,
            o.file
        );
    }
    if let Some(most) = all.iter().max_by_key(|o| o.held) {
        println!(
            "most held: {} bytes for {} bytes ({}) {}",
            most.held, most.len, most.how, most.file
        );
    }
    all.sort_by(|a, b| b.secs.total_cmp(&a.secs));
    println!("slowest:");
    for o in all.iter().take(8) {
        println!(
            "  {:9.3} ms for {} bytes ({}) {}",
            o.secs * 1000.0,
            o.len,
            o.how,
            o.file
        );
    }
}
