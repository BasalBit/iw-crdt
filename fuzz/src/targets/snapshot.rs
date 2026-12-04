//! Arbitrary bytes as a snapshot (`Doc::from_snapshot`), as they are and with the checksum
//! made right (so that mutations reach the decoder, not only the checksum). Loaded, the replica
//! is whole, holds memory in proportion, loads back the same from its own snapshot (the same
//! bytes again), shows the same in another unit, and is what an empty replica that imports the
//! same bytes holds.

use crate::{alloc, check, fix_crc};
use iw_crdt::{Doc, DocOptions, Error, PeerId, Unit};

fn load(data: &[u8]) {
    let live = alloc::live();
    alloc::reset_peak();
    let r = Doc::from_snapshot(PeerId::new(9).unwrap(), DocOptions::default(), data);
    let peak = alloc::peak().saturating_sub(live);
    assert!(
        peak <= check::peak_bound(data.len()),
        "a snapshot of {} bytes took {peak} bytes at once",
        data.len()
    );
    let d = match r {
        Ok(d) => d,
        Err(_) => return,
    };
    let held = alloc::live().saturating_sub(live);
    check::guide(data.len(), held, peak);
    assert!(
        held <= check::held_bound(data.len()),
        "a snapshot of {} bytes is held in {held} bytes",
        data.len()
    );
    if let Err(e) = d.check_invariants() {
        panic!("loaded: {e}");
    }
    check::within_limits(&d);
    check::roundtrip(&d);
    // In another unit, the same.
    let o = DocOptions {
        unit: Unit::Char,
        ..DocOptions::default()
    };
    let c = Doc::from_snapshot(PeerId::new(9).unwrap(), o, data).expect("loads in chars");
    check::same(&c, &d, "a snapshot loads otherwise in chars");
    // Imported into an empty replica of its document: the same (a snapshot is read as an
    // update; its checksum is not asked).
    let mut e = Doc::new(PeerId::new(9).unwrap(), d.id(), DocOptions::default());
    match e.import(data) {
        Ok(_) => {
            check::same(
                &e,
                &d,
                "an imported snapshot shows otherwise than a loaded one",
            );
            assert_eq!(e.pending().ops, d.pending().ops);
        }
        Err(Error::Damaged) => unreachable!(),
        Err(err) => panic!("loaded, but its import is refused: {err}"),
    }
}

pub fn run(data: &[u8]) {
    check::run("snapshot", data, data, |data| {
        load(data);
        if let Some(fixed) = fix_crc(data) {
            load(&fixed);
        }
    });
}
