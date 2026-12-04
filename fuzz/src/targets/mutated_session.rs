//! An honest session made from the input's first six bytes (a seed, its length, who receives
//! and how), and the rest of the input taken by one replica of it as an update (alone, or in a
//! batch with honest updates), or as a snapshot with its checksum made right. The seeds of its
//! corpus put there an honest update that replica lacks, so libFuzzer's mutations of it reach
//! the decoder and the integration deep, against a replica it was meant for. Taken, the
//! replica is whole; then the replicas share everything, and unless they forked (two operations
//! of one id, refused), they show the same.

use crate::plan::Run;
use crate::{check, fix_crc};
use iw_crdt::{Doc, Error, PeerId};

/// Replica `t` takes `u`; a refusal for two operations of one id is a fork.
fn take_one(run: &mut Run, t: usize, u: &[u8], forked: &mut bool) {
    match run.docs[t].import(u) {
        Ok(_) => {
            if let Err(e) = run.docs[t].check_invariants() {
                panic!("replica {t}: {e}");
            }
            check::within_limits(&run.docs[t]);
        }
        Err(Error::Conflict(_)) => *forked = true,
        Err(e) => panic!("an export of a replica that took the input is refused: {e}"),
    }
}

fn mutated(data: &[u8]) {
    if data.len() < 6 {
        return;
    }
    let head: [u8; 6] = data[..6].try_into().unwrap();
    let body = &data[6..];
    let mut run = Run::of_head(&head);
    let to = usize::from(head[5] % 3);
    let how = (head[5] / 3) % 3;
    let mut mirror = check::units(&run.docs[to]);
    run.docs[to].take_changes();
    let taken = match how {
        0 => check::import(&mut run.docs[to], &mut mirror, body.len(), |d| {
            d.import(body)
        })
        .is_ok(),
        1 => {
            let others: Vec<Vec<u8>> = run
                .outbox
                .iter()
                .filter(|(from, _)| *from != to)
                .take(4)
                .map(|(_, u)| u.clone())
                .collect();
            let mut parts: Vec<&[u8]> = vec![body];
            parts.extend(others.iter().map(|u| &u[..]));
            let n = parts.iter().map(|p| p.len()).sum();
            check::import(&mut run.docs[to], &mut mirror, n, |d| {
                d.import_batch(&parts)
            })
            .is_ok()
        }
        _ => {
            let bytes = fix_crc(body).unwrap_or_else(|| body.to_vec());
            let peer = run.docs[to].peer();
            match Doc::from_snapshot(
                PeerId::new(peer.get() ^ 1).unwrap(),
                run.docs[to].options().clone(),
                &bytes,
            ) {
                Ok(d) => {
                    if let Err(e) = d.check_invariants() {
                        panic!("loaded: {e}");
                    }
                    check::roundtrip(&d);
                    // A snapshot of another document is no replica of this one.
                    let ours = d.id() == crate::doc_id();
                    run.docs[to] = d;
                    ours
                }
                Err(_) => false,
            }
        }
    };
    if !taken {
        return;
    }
    // Everyone gets everything. A crafted operation with the id of an honest one is a fork
    // (two writers with one peer id), which an export by version hides; where it meets the
    // other it is refused (`Conflict`). So the replicas then take each other's snapshots (whole
    // logs, where the two meet), and unless one was refused they show the same.
    let mut forked = false;
    // `IW_FUZZ_DUMP=<dir>`: the replica and the update of each import, before it (the last pair
    // written before a failure is the failing one, on its own: a test needs nothing else).
    let dump = std::env::var_os("IW_FUZZ_DUMP").map(std::path::PathBuf::from);
    let mut take = |run: &mut Run, t: usize, u: &[u8]| {
        if let Some(dir) = &dump {
            let _ = std::fs::write(dir.join("replica.snapshot"), run.docs[t].snapshot());
            let _ = std::fs::write(dir.join("update"), u);
        }
        take_one(run, t, u, &mut forked)
    };
    for _ in 0..2 {
        for t in 0..3 {
            for f in 0..3 {
                if t != f {
                    let u = run.docs[f].export_since(&run.docs[t].version());
                    take(&mut run, t, &u);
                }
            }
        }
    }
    for t in 0..3 {
        for f in 0..3 {
            if t != f {
                let s = run.docs[f].snapshot();
                take(&mut run, t, &s);
            }
        }
    }
    if !forked {
        for t in 1..3 {
            check::same(
                &run.docs[t],
                &run.docs[0],
                "replicas differ after a crafted update",
            );
        }
    }
}

pub fn run(data: &[u8]) {
    check::run("mutated_session", data, data, mutated);
}
