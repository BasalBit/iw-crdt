//! Two peers edit the same text at once and meet: the convergence, the marks
//! and the way updates are exchanged.
//!
//! ```bash
//! cargo run -p iw-crdt --example two_peers
//! ```

use iw_crdt::{Doc, DocId, DocOptions, Expand, InsertMarks, MarkRules, PeerId, Value};

fn main() {
    let rules = MarkRules::new(Expand::After).with_key("link", Expand::None);
    let options = DocOptions {
        marks: rules,
        ..DocOptions::default()
    };
    let mut alice = Doc::new(PeerId::new(1).unwrap(), DocId::random(), options.clone());
    alice
        .transact()
        .insert(0, "Hello world", InsertMarks::Exact(&[]))
        .unwrap();
    let mut bob = Doc::from_snapshot(PeerId::new(2).unwrap(), options, &alice.snapshot()).unwrap();

    // At the same time: Alice makes "world" bold, Bob types at its end.
    alice
        .transact()
        .mark(6..11, "bold", Value::Bool(true))
        .unwrap();
    bob.transact()
        .insert(11, "!", InsertMarks::Exact(&[]))
        .unwrap();
    bob.transact()
        .insert(0, "> ", InsertMarks::Exact(&[]))
        .unwrap();

    // Each sends what the other lacks; any order and any repetition will do.
    let to_bob = alice.export_since(&bob.version());
    let to_alice = bob.export_since(&alice.version());
    bob.import(&to_bob).unwrap();
    alice.import(&to_alice).unwrap();

    assert_eq!(alice.text(), bob.text());
    for c in alice.chunks() {
        if let iw_crdt::Chunk::Text { text, marks, .. } = c {
            let m: Vec<String> = marks.iter().map(|(k, v)| format!("{k}={v:?}")).collect();
            println!("{text:?} {m:?}");
        }
    }
    println!("text: {:?}", alice.text());
}
