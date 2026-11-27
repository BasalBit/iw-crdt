//! Undo and redo of one's own changes while others type in the same text.
//!
//! ```bash
//! cargo run -p iw-crdt --example undo_redo
//! ```

use iw_crdt::{Doc, DocId, DocOptions, InsertMarks, PeerId};

fn main() {
    let options = DocOptions::default();
    let mut a = Doc::new(PeerId::new(1).unwrap(), DocId::random(), options.clone());
    a.transact()
        .insert(0, "The cat sat", InsertMarks::Inherit)
        .unwrap();
    a.clear_undo(); // the shared start is nobody's undo step
    let mut b = Doc::from_snapshot(PeerId::new(2).unwrap(), options, &a.snapshot()).unwrap();

    a.transact()
        .insert(4, "black ", InsertMarks::Inherit)
        .unwrap();
    a.close_group(); // an editor's undo boundary: a word, an insert session
    b.transact()
        .insert(0, "Yesterday ", InsertMarks::Inherit)
        .unwrap();

    let (ua, ub) = (a.export_since(&b.version()), b.export_since(&a.version()));
    a.import(&ub).unwrap();
    b.import(&ua).unwrap();
    println!("{:?}", a.text());

    // A undoes its own step, not B's, and redoes it.
    a.undo().unwrap();
    println!("A undid: {:?}", a.text());
    a.redo().unwrap();
    println!("A redid: {:?}", a.text());
    b.undo().unwrap();
    println!("B undid: {:?}", b.text());
}
