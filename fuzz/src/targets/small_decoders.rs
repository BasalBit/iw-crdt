//! What a server reads first, on arbitrary bytes: `update_info` (and an import of the same
//! bytes, which it must foretell), a version vector (and what a replica exports since it, which
//! any replica takes), and a cursor (and where it resolves).

use crate::{check, empty, history_doc};
use iw_crdt::{Cursor, Doc, DocOptions, Error, Limits, PeerId, VersionVector, update_info};

fn info(data: &[u8]) {
    let i = update_info(data, &Limits::default());
    let mut d = empty(9);
    match &i {
        Err(e) => {
            let r = d.import(data);
            assert_eq!(
                r.as_ref().err(),
                Some(e),
                "update_info and import refuse otherwise"
            );
        }
        Ok(i) => {
            let mut d = Doc::new(PeerId::new(9).unwrap(), i.doc, DocOptions::default());
            let mut mirror = check::units(&d);
            match check::import(&mut d, &mut mirror, data.len(), |d| d.import(data)) {
                Err(
                    Error::Decode(_)
                    | Error::UnsupportedFormat { .. }
                    | Error::WrongDocument { .. },
                ) => {
                    panic!("update_info reads what import cannot")
                }
                Err(_) => {}
                Ok(_) => {
                    for (p, c) in d.version().iter() {
                        let range = i.peers.iter().find(|x| x.0 == p);
                        assert!(
                            range.is_some_and(|r| c <= r.2),
                            "an import holds {p:?} up to {c}, past what update_info says"
                        );
                    }
                    assert!(
                        d.lamport() <= i.max_lamport,
                        "past update_info's Lamport time"
                    );
                }
            }
        }
    }
}

fn version(data: &[u8]) {
    let Ok(v) = VersionVector::decode(data) else {
        return;
    };
    assert!(v.includes(&VersionVector::new()) && v.includes(&v));
    for (p, c) in v.iter() {
        assert!(
            c > 0 && v.get(p) == c,
            "a version holds an entry it does not give"
        );
        assert!(v.has(iw_crdt::Id::new(p, c - 1)) && !v.has(iw_crdt::Id::new(p, c)));
    }
    assert_eq!(
        VersionVector::decode(&v.encode()),
        Ok(v.clone()),
        "a version reads back otherwise"
    );
    let h = history_doc(9);
    let u = h.export_since(&v);
    assert_eq!(h.export_job(&v)(), u, "an export job writes other bytes");
    let mut e = empty(10);
    let mut mirror = check::units(&e);
    check::import(&mut e, &mut mirror, u.len(), |d| d.import(&u))
        .expect("an empty replica takes an export since any version");
    let mut c = history_doc(11);
    let before = check::shown(&c);
    let mut mirror = check::units(&c);
    check::import(&mut c, &mut mirror, u.len(), |d| d.import(&u))
        .expect("a replica takes what it has");
    assert_eq!(check::shown(&c), before, "what a replica has changes it");
}

fn cursor(data: &[u8]) {
    let Ok(c) = Cursor::decode(data) else {
        return;
    };
    assert_eq!(
        c.encode(),
        data,
        "a cursor writes other bytes than it was read from"
    );
    let h = history_doc(9);
    if let Some(p) = h.resolve(&c) {
        assert!(p <= h.len(), "a cursor resolves past the end");
    }
}

pub fn run(data: &[u8]) {
    check::run("small_decoders", data, data, |data| {
        info(data);
        version(data);
        cursor(data);
    });
}
