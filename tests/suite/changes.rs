//! Applying every change set to a model of the text before gives the text
//! after: what an editor does with them.

use iw_crdt::{Change, Content, Doc, DocId, DocOptions, InsertMarks, PeerId, Unit, Value};

use super::convergence::random_edit;
use super::rng::Rng;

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

/// The model: the visible characters (an embed as U+FFFC).
fn apply(model: &mut Vec<char>, d: &mut Doc) {
    for set in d.take_changes() {
        for c in set.changes {
            match c {
                Change::Reset => panic!("too much changed"),
                Change::Insert { at, len, content } => {
                    let chars: Vec<char> = match content {
                        Content::Text { text, elems } => {
                            assert_eq!(elems.len as usize, text.chars().count());
                            text.chars().collect()
                        }
                        Content::Embed { .. } => vec!['\u{FFFC}'],
                    };
                    assert_eq!(chars.len(), len);
                    assert!(at <= model.len(), "an insertion past the end");
                    for (i, ch) in chars.into_iter().enumerate() {
                        model.insert(at + i, ch);
                    }
                }
                Change::Delete { at, len, elems } => {
                    assert_eq!(elems.len as usize, len);
                    model.drain(at..at + len);
                }
                Change::Move { from, len, to, .. } => {
                    assert!(from + len <= model.len(), "a move past the end");
                    let moved: Vec<char> = model.drain(from..from + len).collect();
                    assert!(to <= model.len(), "a move to past the end");
                    for (i, ch) in moved.into_iter().enumerate() {
                        model.insert(to + i, ch);
                    }
                }
                Change::Format { .. } | Change::Field { .. } | Change::Map { .. } => {}
            }
        }
    }
}

fn text(d: &Doc) -> Vec<char> {
    d.text().chars().collect()
}

#[test]
fn change_sets_turn_the_text_before_into_the_text_after() {
    for seed in 0..25u64 {
        let mut rng = Rng::new(seed);
        let n = rng.between(2, 3);
        let mut docs: Vec<Doc> = (0..n).map(|i| new_doc(i as u64 + 1)).collect();
        {
            let mut t = docs[0].transact();
            t.insert(0, "hello", InsertMarks::Exact(&[])).unwrap();
            t.insert_embed(2, &[("k", Value::Int(1))], InsertMarks::Exact(&[]))
                .unwrap();
        }
        let s = docs[0].snapshot();
        for d in &mut docs[1..] {
            let peer = d.peer();
            *d = Doc::from_snapshot(peer, d.options().clone(), &s).unwrap();
        }
        let mut models: Vec<Vec<char>> = docs.iter().map(text).collect();
        for d in &mut docs {
            d.take_changes();
        }
        let mut updates: Vec<Vec<u8>> = Vec::new();
        for step in 0..60 {
            let i = rng.below(n);
            let before = docs[i].version();
            random_edit(&mut docs[i], &mut rng);
            if rng.chance(0.3) {
                docs[i].close_group();
            }
            apply(&mut models[i], &mut docs[i]);
            assert_eq!(
                models[i],
                text(&docs[i]),
                "seed {seed} step {step}: a local edit"
            );
            updates.push(docs[i].export_since(&before));
            for _ in 0..rng.below(2) {
                let k = rng.below(updates.len());
                let to = rng.below(n);
                if docs[to].import(&updates[k]).is_ok() {
                    apply(&mut models[to], &mut docs[to]);
                    assert_eq!(
                        models[to],
                        text(&docs[to]),
                        "seed {seed} step {step}: an import"
                    );
                }
            }
        }
        // And a snapshot imported by everyone.
        for i in 0..n {
            for (k, u) in updates.iter().enumerate() {
                docs[i].import(u).unwrap();
                apply(&mut models[i], &mut docs[i]);
                assert_eq!(models[i], text(&docs[i]), "seed {seed}: final import {k}");
            }
            let s0 = docs[0].snapshot();
            docs[i].import(&s0).unwrap();
            apply(&mut models[i], &mut docs[i]);
            assert_eq!(models[i], text(&docs[i]));
        }
    }
}
