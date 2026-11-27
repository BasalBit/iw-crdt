//! Sync: what waits, what is refused, duplicates, partial runs, batches.

use iw_crdt::{
    Doc, DocId, DocOptions, Error, ImportPolicy, InsertMarks, PeerId, Unit, Value, VersionVector,
};

fn new_doc(peer: u64) -> Doc {
    Doc::new(
        PeerId::new(peer).unwrap(),
        DocId::new(3),
        DocOptions {
            unit: Unit::Char,
            ..DocOptions::default()
        },
    )
}

fn ins(d: &mut Doc, at: usize, text: &str) -> Vec<u8> {
    let v = d.version();
    d.transact().insert(at, text, InsertMarks::Inherit).unwrap();
    d.close_group();
    d.export_since(&v)
}

/// No update is kept waiting for ever. A chain of updates
/// where a later one fills the gap an earlier one waits for: after every
/// import nothing that is ready waits, and everything integrates.
#[test]
fn a_cause_that_arrives_last_frees_what_waits_on_it() {
    let mut a = new_doc(1);
    let u: Vec<Vec<u8>> = (0..6).map(|i| ins(&mut a, i, &format!("{i}"))).collect();
    // Every delivery order of the six updates.
    let mut perm: Vec<usize> = (0..u.len()).collect();
    let mut rng = super::rng::Rng::new(1);
    for round in 0..200 {
        for k in (1..perm.len()).rev() {
            perm.swap(k, rng.below(k + 1));
        }
        let mut b = new_doc(2);
        for &k in &perm {
            b.import(&u[k]).unwrap();
            b.check_invariants().unwrap();
        }
        assert_eq!(b.text(), "012345", "round {round}: {perm:?}");
        assert_eq!(b.pending().ops, 0);
    }
    // And from two peers whose updates depend on each other.
    let mut b = new_doc(2);
    b.import(&u[0]).unwrap();
    let bu = ins(&mut b, 1, "B");
    let mut c = new_doc(3);
    c.import(&bu).unwrap();
    c.check_invariants().unwrap();
    assert_eq!(c.pending().ops, 1);
    c.import(&u[0]).unwrap();
    assert_eq!(c.pending().ops, 0);
    assert_eq!(c.text(), b.text());
}

/// A server refuses, whole, an update that would wait.
#[test]
fn reject_if_pending_changes_nothing() {
    let mut a = new_doc(1);
    let first = ins(&mut a, 0, "one ");
    let second = ins(&mut a, 4, "two");
    let mut s = new_doc(9);
    let before = s.version();
    let e = s
        .import_with(&second, ImportPolicy::RejectIfPending)
        .unwrap_err();
    assert!(matches!(e, Error::WouldWait { .. }), "{e}");
    assert_eq!(s.version(), before);
    assert_eq!(s.len(), 0);
    assert_eq!(s.pending().ops, 0);
    s.import_with(&first, ImportPolicy::RejectIfPending)
        .unwrap();
    s.import_with(&second, ImportPolicy::RejectIfPending)
        .unwrap();
    assert_eq!(s.text(), "one two");
}

/// Twice the same update, and one that a replica has in part (a run that went
/// on growing after it was first sent): only the rest is taken.
#[test]
fn duplicates_and_partial_runs() {
    let mut a = new_doc(1);
    let mut b = new_doc(2);
    a.transact().insert(0, "ab", InsertMarks::Inherit).unwrap();
    let one = a.export_since(&VersionVector::new());
    b.import(&one).unwrap();
    let r = b.import(&one).unwrap();
    assert_eq!(r.integrated, 0);
    assert_eq!(r.duplicates, 1);
    // a goes on typing in one run: the next export is the whole record.
    a.transact().insert(2, "cd", InsertMarks::Inherit).unwrap();
    let whole = a.export_since(&VersionVector::new());
    let r = b.import(&whole).unwrap();
    assert_eq!(r.integrated, 1);
    assert_eq!(b.text(), "abcd");
    let rest = a.export_since(&b.version());
    assert_eq!(b.import(&rest).unwrap().integrated, 0);
    assert_eq!(b.version(), a.version());
    b.check_invariants().unwrap();
    // An export from a version that has part of a record cuts it.
    let mut v = VersionVector::new();
    v.set(PeerId::new(1).unwrap(), 1);
    let cut = a.export_since(&v);
    let mut c = new_doc(5);
    assert!(
        c.import(&cut).unwrap().pending == 1,
        "it waits for the first character"
    );
    assert!(c.import(&a.export_since(&VersionVector::new())).is_ok());
    assert_eq!(c.text(), "abcd");
}

/// Two updates in one batch, the second depending on the first.
#[test]
fn a_batch_is_integrated_together() {
    let mut a = new_doc(1);
    let u1 = ins(&mut a, 0, "xy");
    let u2 = ins(&mut a, 1, "Z");
    let mut b = new_doc(2);
    let r = b.import_batch(&[&u2, &u1]).unwrap();
    assert_eq!(r.integrated, 2);
    assert_eq!(b.text(), "xZy");
    // A batch with one unreadable input changes nothing.
    let before = b.version();
    assert!(b.import_batch(&[&u1, b"garbage"]).is_err());
    assert_eq!(b.version(), before);
}

#[test]
fn another_documents_update_is_refused() {
    let mut a = new_doc(1);
    let u = ins(&mut a, 0, "x");
    let mut other = Doc::new(
        PeerId::new(2).unwrap(),
        DocId::new(99),
        DocOptions::default(),
    );
    assert!(matches!(other.import(&u), Err(Error::WrongDocument { .. })));
    assert_eq!(other.len(), 0);
}

#[test]
fn snapshots_round_trip_and_notice_damage() {
    let mut a = new_doc(1);
    ins(&mut a, 0, "hello world");
    a.transact().mark(0..5, "bold", Value::Bool(true)).unwrap();
    a.transact()
        .insert_embed(5, &[("k", Value::Int(7))], InsertMarks::Inherit)
        .unwrap();
    let s = a.snapshot();
    let b = Doc::from_snapshot(PeerId::new(2).unwrap(), a.options().clone(), &s).unwrap();
    assert_eq!(b.text(), a.text());
    assert_eq!(b.version(), a.version());
    b.check_invariants().unwrap();
    let mut bad = s.clone();
    let k = bad.len() / 2;
    bad[k] ^= 1;
    assert!(Doc::from_snapshot(PeerId::new(2).unwrap(), a.options().clone(), &bad).is_err());
    // A snapshot imported as an update, and a truncated one refused.
    let mut c = new_doc(3);
    c.import(&s).unwrap();
    assert_eq!(c.text(), a.text());
    assert!(c.import(&s[..s.len() - 9]).is_err());
}

/// The snapshot job and the export job run on another thread while the
/// document goes on being edited.
#[test]
fn jobs_run_beside_edits() {
    let mut a = new_doc(1);
    for i in 0..200 {
        a.transact()
            .insert(0, &format!("{i} "), InsertMarks::Inherit)
            .unwrap();
    }
    let job = a.snapshot_job();
    let v = VersionVector::new();
    let ejob = a.export_job(&v);
    for _ in 0..50 {
        a.transact()
            .insert(0, "after ", InsertMarks::Inherit)
            .unwrap();
    }
    let snap = std::thread::spawn(job).join().unwrap();
    let exported = std::thread::spawn(ejob).join().unwrap();
    let l = Doc::from_snapshot(PeerId::new(2).unwrap(), a.options().clone(), &snap).unwrap();
    assert!(a.text().starts_with("after "));
    assert!(!l.text().starts_with("after "));
    let mut e = new_doc(3);
    e.import(&exported).unwrap();
    assert_eq!(e.text(), l.text());
    assert_eq!(l.check_invariants(), Ok(()));
}
