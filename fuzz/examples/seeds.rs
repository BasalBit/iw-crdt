//! Writes the seed corpora of the fuzz targets, from honest sessions (the same bytes on every
//! machine): `cargo run --release --example seeds -- <corpus dir>` writes
//! `<dir>/<target>/seed-<n>` for every target.

use std::path::Path;

use iw_crdt::{Assoc, Unit};
use iw_crdt_fuzz::plan::{Plan, Run};
use iw_crdt_fuzz::rng::Rng;
use iw_crdt_fuzz::{HISTORY, history_doc, join};

/// The largest seed written (the targets run with `-max_len` above it).
const MAX: usize = 16 << 10;

struct Out<'a> {
    dir: &'a Path,
    n: usize,
}

impl Out<'_> {
    fn put(&mut self, target: &str, bytes: &[u8]) {
        if bytes.len() > MAX {
            return;
        }
        let d = self.dir.join(target);
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(d.join(format!("seed-{:05}", self.n)), bytes).unwrap();
        self.n += 1;
    }
}

fn main() {
    let dir = std::env::args().nth(1).expect("the corpus directory");
    let mut out = Out {
        dir: Path::new(&dir),
        n: 0,
    };
    // The session of the document with history: its updates, and exports since points of it.
    let mut run = Run::plan(&Plan::random(HISTORY.0, HISTORY.1), false);
    for (_, u) in &run.outbox {
        out.put("import_update", u);
    }
    run.sync_all();
    let h = history_doc(9);
    // Honest sessions of every size.
    for seed in 0..240u64 {
        let steps = 8 + (seed as usize * 7) % 120;
        let mut run = Run::plan(&Plan::random(1_000 + seed, steps), false);
        let mut g = Rng::new(seed);
        for (_, u) in run.outbox.iter().step_by(3) {
            out.put("import_update", u);
            out.put("small_decoders", u);
        }
        // Batches: a few updates of the session, out of order.
        for _ in 0..2 {
            if run.outbox.is_empty() {
                break;
            }
            let k = g.below(4) + 1;
            let parts: Vec<&[u8]> = (0..k)
                .map(|_| &run.outbox[g.below(run.outbox.len())].1[..])
                .collect();
            out.put("import_batch", &join(&parts));
        }
        // What one replica has and another lacks; snapshots.
        let (a, b) = (g.below(3), g.below(3));
        let u = run.docs[a].export_since(&run.docs[b].version());
        out.put("import_update", &u);
        out.put("snapshot", &run.docs[a].snapshot());
        out.put("small_decoders", &run.docs[a].version().encode());
        out.put("small_decoders", &run.docs[b].version().encode());
        let d = &run.docs[a];
        if !d.is_empty() {
            let p = g.below(d.len_in(Unit::Char) + 1);
            let p = d.convert(p, Unit::Char, d.options().unit).unwrap();
            let side = if g.chance(0.5) {
                Assoc::Before
            } else {
                Assoc::After
            };
            out.put("small_decoders", &d.cursor(p, side).unwrap().encode());
        }
        run.sync_all();
        out.put("snapshot", &run.docs[b].snapshot());
        // Exports of the document with history since this session's versions (other peers:
        // much of it), and cursors into it.
        out.put("small_decoders", &h.export_since(&run.docs[a].version()));
        if !h.is_empty() {
            let p = h
                .convert(g.below(h.len_in(Unit::Char)), Unit::Char, Unit::Utf8)
                .unwrap();
            out.put(
                "small_decoders",
                &h.cursor(p, Assoc::After).unwrap().encode(),
            );
        }
    }
    // The mutated session: a header and an honest update its receiver lacks (or a snapshot).
    for seed in 0..360u32 {
        let mut g = Rng::new(u64::from(seed) + 7);
        let mut head = [0u8; 6];
        head[..4].copy_from_slice(&(seed * 2_654_435_761u32 % 1_000_003).to_le_bytes());
        head[4] = g.byte();
        head[5] = (seed % 9) as u8;
        let run = Run::of_head(&head);
        let to = usize::from(head[5] % 3);
        let how = (head[5] / 3) % 3;
        let from = (to + 1 + g.below(2)) % 3;
        let body = if how == 2 {
            run.docs[from].snapshot()
        } else {
            run.docs[from].export_since(&run.docs[to].version())
        };
        let mut input = head.to_vec();
        input.extend_from_slice(&body);
        out.put("mutated_session", &input);
    }
    // The session target reads its plan with `arbitrary`: random bytes of every length.
    let mut g = Rng::new(42);
    for k in 0..200usize {
        let n = 16 + (k * 37) % 4096;
        let bytes: Vec<u8> = (0..n).map(|_| g.byte()).collect();
        out.put("session", &bytes);
    }
    println!("{} seeds written to {dir}", out.n);
}
