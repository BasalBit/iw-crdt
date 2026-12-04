//! Arbitrary bytes imported as one update: into an empty replica, and into a replica with
//! history (sections, moves, marks of every rule, embeds, fields, maps, copies, undos). Refused,
//! nothing changes; taken, the replica is whole (`check_invariants`, change sets that give the
//! text, a snapshot that loads back the same, bounded memory), the same bytes again change
//! nothing, and a replica that imports its snapshot shows the same. A third replica takes the
//! bytes as a server does (`RejectIfPending`: nothing of them waits) with tight limits, and loads
//! again what it took with those limits; a fourth has the same limits and keeps what waits
//! (within them).

use crate::{check, doc_id, empty, history_doc};
use iw_crdt::{Doc, DocOptions, Error, ImportPolicy, Imported, Limits, PeerId};

fn one(mut d: Doc, data: &[u8], policy: ImportPolicy) {
    let take = |d: &mut Doc| -> Result<Imported, Error> { d.import_with(data, policy) };
    let mut mirror = check::units(&d);
    let before = d.pending().ops;
    let Ok(imported) = check::import(&mut d, &mut mirror, data.len(), take) else {
        return;
    };
    if policy == ImportPolicy::RejectIfPending {
        check::nothing_waits(&d, before, &imported);
    }
    let was = check::full(&d);
    let again = take(&mut d);
    assert!(
        again.is_ok(),
        "an update taken once is refused again: {again:?}"
    );
    d.take_changes();
    assert_eq!(
        check::full(&d),
        was,
        "an update taken again changed the replica"
    );
    check::roundtrip(&d);
    let mut e = empty(77);
    e.import(&d.snapshot())
        .expect("an empty replica takes another's snapshot");
    check::same(
        &e,
        &d,
        "a replica that imports another's snapshot shows otherwise",
    );
    assert_eq!(e.pending().ops, d.pending().ops);
}

/// A replica with tight limits.
pub fn tight() -> Doc {
    let limits = Limits {
        max_input_bytes: 8 << 10,
        max_pending_ops: 4,
        max_pending_bytes: 4 << 10,
        max_string_bytes: 64,
        max_key_bytes: 8,
        max_fields: 4,
        max_change_bytes: 1 << 10,
        max_lamport_ahead: 1_000,
    };
    let o = DocOptions {
        limits,
        ..DocOptions::default()
    };
    Doc::new(PeerId::new(9).unwrap(), doc_id(), o)
}

pub fn run(data: &[u8]) {
    check::run("import_update", data, data, |data| {
        one(empty(9), data, ImportPolicy::KeepPending);
        one(history_doc(9), data, ImportPolicy::KeepPending);
        one(tight(), data, ImportPolicy::RejectIfPending);
        one(tight(), data, ImportPolicy::KeepPending);
    });
}
