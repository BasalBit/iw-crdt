//! Several updates in one input (`u16le length | bytes` each) imported with `import_batch`, in
//! the order given and reversed, into an empty replica, into one with history and into one with
//! tight limits: the two orders are taken or refused alike and give the same replica; one by one
//! each import is checked as an import is (what waits from the parts before it among what it
//! wakes, and within the limits); a batch of one is an import.

use crate::{check, empty, history_doc, split};
use iw_crdt::Doc;

fn batch(mut d: Doc, parts: &[&[u8]], n: usize) -> (Doc, bool) {
    let mut mirror = check::units(&d);
    let ok = check::import(&mut d, &mut mirror, n, |d| d.import_batch(parts)).is_ok();
    (d, ok)
}

fn both(make: impl Fn() -> Doc, parts: &[&[u8]], n: usize) {
    let (a, a_ok) = batch(make(), parts, n);
    let reversed: Vec<&[u8]> = parts.iter().rev().copied().collect();
    let (b, b_ok) = batch(make(), &reversed, n);
    assert_eq!(
        a_ok, b_ok,
        "a batch is taken in one order and refused in the other"
    );
    if a_ok {
        check::same(&a, &b, "a batch in two orders gives two replicas");
        assert_eq!(
            a.pending().ops,
            b.pending().ops,
            "a batch in two orders waits otherwise"
        );
        check::roundtrip(&a);
    }
    // One by one, each checked.
    let mut c = make();
    let mut mirror = check::units(&c);
    for p in parts {
        let _ = check::import(&mut c, &mut mirror, p.len(), |d| d.import(p));
    }
    // A batch of one is an import.
    if let Some(first) = parts.first() {
        let mut x = make();
        let mut y = make();
        let rx = x.import(first).map(|_| ());
        let ry = y.import_batch(&[first]).map(|_| ());
        assert_eq!(rx, ry, "a batch of one and an import answer otherwise");
        check::same(&x, &y, "a batch of one and an import differ");
    }
}

pub fn run(data: &[u8]) {
    check::run("import_batch", data, data, |data| {
        let parts = split(data, 8);
        both(|| empty(9), &parts, data.len());
        both(|| history_doc(9), &parts, data.len());
        both(super::import_update::tight, &parts, data.len());
    });
}
