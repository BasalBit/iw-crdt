//! An independent check of format 4 (f4-check, 2026-12-12): the digest's ids of what is shown
//! (decision 4), around the shape of R12-C's mutated update 912,068.
//!
//! ```text
//! cargo test --test f4_attack
//! cargo test --test f4_attack -- --ignored   # the case that fails on purpose
//! ```

use iw_crdt::{Destination, Doc, DocId, DocOptions, Error, InsertMarks, PeerId, Unit, Value};

fn opts() -> DocOptions {
    DocOptions {
        unit: Unit::Char,
        ..DocOptions::default()
    }
}

fn new_doc(peer: u64) -> Doc {
    Doc::new(PeerId::new(peer).unwrap(), DocId::new(9), opts())
}

fn replica(d: &Doc, peer: u64) -> Doc {
    Doc::from_snapshot(PeerId::new(peer).unwrap(), opts(), &d.snapshot()).unwrap()
}

/// Two replicas of one writer (peer 7) each make one operation of the id (7, 0) from `base`;
/// the two forks, then two replicas of other peers that took one each.
fn forks(base: &Doc, one: impl Fn(&mut Doc), other: impl Fn(&mut Doc)) -> (Doc, Doc, Doc, Doc) {
    let v = base.version();
    let mut c = replica(base, 7);
    let mut d = replica(base, 7);
    one(&mut c);
    other(&mut d);
    assert_eq!(c.version(), d.version(), "one version");
    let (uc, ud) = (c.export_since(&v), d.export_since(&v));
    let mut e = replica(base, 3);
    let mut f = replica(base, 4);
    e.import(&uc).unwrap();
    f.import(&ud).unwrap();
    assert!(matches!(e.import(&ud), Err(Error::Conflict(_))));
    assert!(matches!(f.import(&uc), Err(Error::Conflict(_))));
    (c, d, e, f)
}

fn assert_told_apart(base: &Doc, one: impl Fn(&mut Doc), other: impl Fn(&mut Doc)) {
    let (c, d, e, f) = forks(base, one, other);
    assert_eq!(c.text(), d.text(), "the same text");
    assert_ne!(c.digest(), d.digest());
    assert_ne!(e.digest(), f.digest());
    // No false difference: a replica of each, loaded from its snapshot, has its digest.
    assert_eq!(replica(&e, 5).digest(), e.digest());
    assert_eq!(replica(&f, 6).digest(), f.digest());
    assert_eq!(replica(&c, 8).digest(), e.digest());
}

/// Two equal characters: one fork deletes the first, the other the second.
#[test]
fn a_digest_tells_apart_forks_that_show_another_equal_character() {
    let mut a = new_doc(1);
    a.transact()
        .insert(0, "xaay", InsertMarks::Exact(&[]))
        .unwrap();
    assert_told_apart(
        &a,
        |c| c.transact().delete(1..2).unwrap(),
        |d| d.transact().delete(2..3).unwrap(),
    );
}

/// Two plain embeds with equal fields, then two heads with equal fields one of which is
/// undone-looking (deleted): which is shown differs.
#[test]
fn a_digest_tells_apart_forks_that_show_another_equal_embed() {
    let mut a = new_doc(1);
    {
        let mut t = a.transact();
        t.insert(0, "p", InsertMarks::Exact(&[])).unwrap();
        t.insert_embed(1, &[("k", Value::Int(1))], InsertMarks::Exact(&[]))
            .unwrap();
        t.insert_embed(2, &[("k", Value::Int(1))], InsertMarks::Exact(&[]))
            .unwrap();
        t.insert(3, "q", InsertMarks::Exact(&[])).unwrap();
    }
    assert_told_apart(
        &a,
        |c| c.transact().delete(1..2).unwrap(),
        |d| d.transact().delete(2..3).unwrap(),
    );
}

/// The 912,068 shape with three breaks: the forks delete the first and the third; the text and
/// the number of breaks shown are the same.
#[test]
fn a_digest_tells_apart_forks_that_delete_breaks_apart() {
    let mut a = new_doc(1);
    {
        let mut t = a.transact();
        t.insert(0, "pp", InsertMarks::Exact(&[])).unwrap();
        for i in 0..3 {
            t.insert_head(2 + i, &[], InsertMarks::Exact(&[])).unwrap();
        }
        t.insert(5, "qq", InsertMarks::Exact(&[])).unwrap();
    }
    assert_told_apart(
        &a,
        |c| c.transact().delete(2..3).unwrap(),
        |d| d.transact().delete(4..5).unwrap(),
    );
}

/// Two empty sections moved: the forks move another one of two equal empty sections to the end,
/// so the order of the breaks shown differs and nothing else.
#[test]
fn a_digest_tells_apart_forks_that_move_another_equal_section() {
    let mut a = new_doc(1);
    let mut hs = Vec::new();
    {
        let mut t = a.transact();
        t.insert(0, "pp", InsertMarks::Exact(&[])).unwrap();
        for i in 0..2 {
            hs.push(t.insert_head(2 + i, &[], InsertMarks::Exact(&[])).unwrap());
        }
        let h = t.insert_head(4, &[], InsertMarks::Exact(&[])).unwrap();
        t.insert(5, "qq", InsertMarks::Exact(&[])).unwrap();
        hs.push(h);
    }
    let (h0, h1) = (hs[0], hs[1]);
    assert_told_apart(
        &a,
        |c| c.transact().move_sections(&[h0], Destination::End).unwrap(),
        |d| d.transact().move_sections(&[h1], Destination::End).unwrap(),
    );
}

/// Replicas that converged by different ways (typing piece by piece, a snapshot, updates one
/// by one in the reverse order) have one digest, also with runs of ids that meet across
/// operations.
#[test]
fn a_digest_has_no_false_difference_between_converged_replicas() {
    let mut a = new_doc(1);
    let mut b = new_doc(2);
    let mut ups = Vec::new();
    let mut v = a.version();
    for i in 0..40 {
        let d = if i % 3 == 0 { &mut b } else { &mut a };
        let len = d.len();
        {
            let mut t = d.transact();
            t.insert((i * 7) % (len + 1), "ab", InsertMarks::Inherit)
                .unwrap();
            if len > 4 && i % 5 == 0 {
                t.delete(1..3).unwrap();
            }
            if i % 4 == 0 {
                let at = (i * 3) % (t.doc().len() + 1);
                t.insert_head(at, &[], InsertMarks::Exact(&[])).unwrap();
            }
        }
        let u = d.export_since(&v);
        ups.push(u.clone());
        if i % 3 == 0 {
            a.import(&u).unwrap();
        } else {
            b.import(&u).unwrap();
        }
        v = a.version();
    }
    let mut r = new_doc(9);
    for u in ups.iter().rev() {
        r.import(u).unwrap();
    }
    assert_eq!(a.text(), b.text());
    assert_eq!(a.digest(), b.digest());
    assert_eq!(r.digest(), a.digest());
    assert_eq!(replica(&a, 5).digest(), a.digest());
}

/// README guarantee 1, as narrowed for 0.2.0 (the f4-check finding): replicas that hold one
/// operation of one id each are told apart by `digest` when their documents differ. A fork that
/// shows nothing different yet has one digest, because the digest reads what is shown and one
/// document gives one digest. Here one writer (peer 7) on two replicas types a character and
/// deletes it, `x` on one and `y` on the other: one version, one document, one digest. Then
/// something shows the difference (peer 7 undoes its deletion on one fork, and both replicas take
/// the undo), and the digests differ. Where the two forks' operations meet, the second is refused.
/// `y_at` is where `y` is typed: elsewhere, and at the place of `x`.
fn a_fork_shows_in_the_digest_once_its_documents_differ(y_at: usize) {
    let mut a = new_doc(1);
    a.transact()
        .insert(0, "abc", InsertMarks::Exact(&[]))
        .unwrap();
    let v = a.version();
    let mut c = replica(&a, 7);
    let mut d = replica(&a, 7);
    c.transact()
        .insert(1, "x", InsertMarks::Exact(&[]))
        .unwrap();
    c.close_group();
    c.transact().delete(1..2).unwrap();
    c.close_group();
    d.transact()
        .insert(y_at, "y", InsertMarks::Exact(&[]))
        .unwrap();
    d.close_group();
    d.transact().delete(y_at..y_at + 1).unwrap();
    d.close_group();
    assert_eq!(c.version(), d.version());
    assert_eq!(c.text(), "abc");
    assert_eq!(d.text(), "abc");
    assert_eq!(c.digest(), d.digest(), "one document, one digest");
    let mut e = replica(&a, 3);
    let mut f = replica(&a, 4);
    e.import(&c.export_since(&v)).unwrap();
    f.import(&d.export_since(&v)).unwrap();
    assert_eq!(e.digest(), f.digest(), "the fork shows nothing yet");
    // Where the two forks' operations meet, the second is refused (Error::Conflict).
    let (mut g, mut h) = (replica(&e, 5), replica(&f, 6));
    assert!(matches!(
        g.import(&d.export_since(&v)),
        Err(Error::Conflict(_))
    ));
    assert!(matches!(
        h.import(&c.export_since(&v)),
        Err(Error::Conflict(_))
    ));
    // Something shows the difference: peer 7 undoes its deletion on c, and both take it.
    let before = c.version();
    assert!(c.undo().unwrap());
    let u = c.export_since(&before);
    e.import(&u).unwrap();
    f.import(&u).unwrap();
    assert_eq!(e.version(), f.version());
    assert_ne!(e.text(), f.text(), "the fork shows now");
    assert_ne!(e.digest(), f.digest(), "and the digest tells it");
}

#[test]
fn a_fork_typed_elsewhere_shows_in_the_digest_once_its_documents_differ() {
    a_fork_shows_in_the_digest_once_its_documents_differ(2);
}

#[test]
fn a_fork_typed_at_one_place_shows_in_the_digest_once_its_documents_differ() {
    a_fork_shows_in_the_digest_once_its_documents_differ(1);
}

// ----- H9 (g): round 2's m2 (a redo that would act as a removal) --------------------------------

fn sync(a: &mut Doc, b: &mut Doc) {
    let ua = a.export_since(&b.version());
    let ub = b.export_since(&a.version());
    b.import(&ua).unwrap();
    a.import(&ub).unwrap();
}

/// H9 round 2's m2, which §R3.13 names and the build has not written: writer A's step clears a
/// field (plain) and keeps it (yielding); B clears it at the same time; A undoes its step, B undoes
/// its clear, A redoes. The redo must put back the step's keep (`true`, as with a plain keep), not
/// write back the step's own clear over it. Both peer orders, both orders of the last sync.
#[test]
fn a_redo_of_a_clear_then_keep_puts_back_the_keep() {
    for (pa, pb) in [(2u64, 3u64), (3, 2)] {
        for yielding in [true, false] {
            for late_first in [false, true] {
                let mut base = new_doc(1);
                let e = {
                    let mut t = base.transact();
                    t.insert(0, "p", InsertMarks::Exact(&[])).unwrap();
                    t.insert_embed(1, &[("f", Value::Int(5))], InsertMarks::Exact(&[]))
                        .unwrap()
                };
                let mut a = replica(&base, pa);
                let mut b = replica(&base, pb);
                {
                    let mut t = a.transact();
                    t.set_field(e, "f", Value::Null).unwrap();
                    if yielding {
                        t.set_field_yielding(e, "f", Value::Bool(true)).unwrap();
                    } else {
                        t.set_field(e, "f", Value::Bool(true)).unwrap();
                    }
                }
                a.close_group();
                b.transact().set_field(e, "f", Value::Null).unwrap();
                b.close_group();
                sync(&mut a, &mut b);
                assert!(a.undo().unwrap());
                sync(&mut a, &mut b);
                assert!(b.undo().unwrap());
                if late_first {
                    sync(&mut a, &mut b);
                }
                assert!(a.redo().unwrap());
                sync(&mut a, &mut b);
                assert_eq!(a.field(e, "f"), b.field(e, "f"));
                assert_eq!(a.digest(), b.digest());
                // With a plain keep the redo shows the keep when B's clear was undone before the
                // redo was made, and the clear by stamp otherwise; a yielding keep may only do
                // better (it never acts as a removal).
                if late_first {
                    assert_eq!(
                        a.field(e, "f"),
                        Some(Value::Bool(true)),
                        "peers {pa},{pb} yielding {yielding}: the redo acted as a removal"
                    );
                }
            }
        }
    }
}

// ----- the rerelease rule's bytes (S.2, "What a release costs") -----------------------------------

fn step(d: &mut Doc, f: impl FnOnce(&mut iw_crdt::Transaction<'_>)) {
    let mut t = d.transact();
    f(&mut t);
    drop(t);
    d.close_group();
}

/// HOSTILE-3's bytes in the default suite: one writer links the chain's last part (a move of the
/// paragraph with it) and releases it (a move of the part alone) `k` times, on a chain of `f` parts.
/// S.2 has 60 bytes a pair, linear; a release that names again the choices its writer's own
/// releases still take (the review's "every linked choice", R12REV_RERELEASEALL) makes them
/// quadratic (1,157,871 B for 1,000 pairs against 59,816 B). Deterministic: bytes, not time. No
/// default test of the crate held this (f4-check's mutant M2b of `links_to_release` passed them).
#[test]
fn links_released_and_relinked_in_turn_write_linear_bytes() {
    let bytes_of = |k: usize| -> usize {
        let f = 100;
        let mut d = new_doc(1);
        let (x, mut hs) = {
            let mut t = d.transact();
            let x = t.insert_head(0, &[], InsertMarks::Exact(&[])).unwrap();
            t.insert(
                1,
                &format!("x{}", "ab".repeat(f + 1)),
                InsertMarks::Exact(&[]),
            )
            .unwrap();
            let hs: Vec<_> = (0..f)
                .map(|i| {
                    t.insert_head(3 + 3 * i, &[], InsertMarks::Exact(&[]))
                        .unwrap()
                })
                .collect();
            (x, hs)
        };
        let z = {
            let e = d.len();
            let mut t = d.transact();
            let z = t.insert_head(e, &[], InsertMarks::Exact(&[])).unwrap();
            t.insert(e + 1, "zz", InsertMarks::Exact(&[])).unwrap();
            z
        };
        d.close_group();
        for &h in hs.iter().rev() {
            let at = d.position_of(h).unwrap().pos;
            step(&mut d, |t| t.delete(at..at + 1).unwrap());
        }
        d.clear_undo();
        let last = hs.pop().unwrap();
        let mut w = replica(&d, 2);
        let v = w.version();
        for i in 0..k {
            let to = if i % 2 == 0 {
                Destination::End
            } else {
                Destination::Before(z)
            };
            step(&mut w, |t| t.move_sections(&[x, last], to).unwrap());
            step(&mut w, |t| {
                t.move_sections(&[last], Destination::End).unwrap()
            });
        }
        w.export_since(&v).len()
    };
    let (a, b, c) = (bytes_of(100), bytes_of(200), bytes_of(400));
    // Linear: each doubling at most x2.3 (the varints grow a little), and at most 80 bytes a pair.
    assert!(
        b * 10 <= a * 23 && c * 10 <= b * 23,
        "bytes {a}, {b}, {c}: not linear"
    );
    assert!(c <= 400 * 80, "{c} bytes for 400 pairs");
}
