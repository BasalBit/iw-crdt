//! Round 4 probe: an abandoned transaction takes back its yielding writes, void or not, and the
//! register's last yielding write of each peer is what it was (checked by `check_invariants`, which
//! finds both again from the writes in order).

use crate::craft::{Crafted, Kind, encode};

use iw_crdt::{Doc, DocId, DocOptions, InsertMarks, PeerId, Value, VersionVector};

#[test]
fn an_abandoned_transaction_takes_its_yielding_writes_back() {
    let mut a = Doc::new(
        PeerId::new(1).unwrap(),
        DocId::new(9),
        DocOptions::default(),
    );
    let e = a
        .transact()
        .insert_embed(0, &[("f", Value::Int(0))], InsertMarks::Exact(&[]))
        .unwrap();
    a.close_group();
    // A twin of peer 7 has written y1 naming peer 3 (counter 5); this replica is peer 7 too and lacks it, so
    // its own yielding writes are void, and then one is not.
    let ops = vec![Crafted {
        peer: 7,
        counter: 0,
        lamport: 2,
        kind: Kind::Yield {
            value: 1,
            vv: vec![(1, 1), (3, 5)],
        },
    }];
    let mut t7 = Doc::new(
        PeerId::new(7).unwrap(),
        DocId::new(9),
        DocOptions::default(),
    );
    t7.import(&a.export_since(&VersionVector::new())).unwrap();
    t7.import(&encode(9, (1, 0), &ops)).unwrap();
    t7.check_invariants().unwrap();
    let before = t7.field(e, "f");
    for abort in [true, false] {
        {
            let mut t = t7.transact();
            t.set_field_yielding(e, "f", Value::Int(2)).unwrap(); // void here (lacks peer 3)
            t.set_field_yielding(e, "f", Value::Int(3)).unwrap(); // void too
            t.set_field(e, "f", Value::Int(4)).unwrap();
            if abort {
                t.abort();
            }
        }
        t7.check_invariants().unwrap();
        if abort {
            assert_eq!(t7.field(e, "f"), before);
        } else {
            assert_eq!(t7.field(e, "f"), Some(Value::Int(4)));
        }
        t7.close_group();
    }
    // A replica of peer 3 that writes yielding, aborts, writes again: never void (its own grow).
    let mut b = Doc::new(
        PeerId::new(3).unwrap(),
        DocId::new(9),
        DocOptions::default(),
    );
    b.import(&t7.export_since(&VersionVector::new())).unwrap();
    for abort in [true, false, true] {
        {
            let mut t = b.transact();
            t.set_field_yielding(e, "f", Value::Int(10)).unwrap();
            t.set_field_yielding(e, "f", Value::Int(11)).unwrap();
            if abort {
                t.abort();
            }
        }
        b.check_invariants().unwrap();
        b.close_group();
    }
    assert_eq!(b.field(e, "f"), Some(Value::Int(11)));
    let mut r = Doc::new(
        PeerId::new(5).unwrap(),
        DocId::new(9),
        DocOptions::default(),
    );
    r.import(&b.export_since(&VersionVector::new())).unwrap();
    r.check_invariants().unwrap();
    assert_eq!(r.field(e, "f"), b.field(e, "f"));
    assert_eq!(r.digest(), b.digest());
}
