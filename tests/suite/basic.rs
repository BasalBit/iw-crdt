//! Local editing against a plain model, in every unit.

use iw_crdt::{Doc, DocId, DocOptions, InsertMarks, PeerId, Unit, Value};

use super::rng::Rng;

fn doc(unit: Unit) -> Doc {
    Doc::new(
        PeerId::new(1).unwrap(),
        DocId::new(1),
        DocOptions {
            unit,
            ..DocOptions::default()
        },
    )
}

const CHARS: [char; 8] = ['a', 'b', 'é', '日', '🙂', 'x', ' ', '\n'];

/// A model element: a character or an embed.
#[derive(Clone, Copy, PartialEq, Debug)]
enum E {
    C(char),
    Emb,
}

impl E {
    fn units(self, u: Unit) -> usize {
        match (self, u) {
            (E::Emb, _) => 1,
            (E::C(c), Unit::Utf8) => c.len_utf8(),
            (E::C(c), Unit::Utf16) => c.len_utf16(),
            (E::C(_), Unit::Char) => 1,
        }
    }
}

fn model_text(m: &[E]) -> String {
    m.iter()
        .map(|e| match e {
            E::C(c) => *c,
            E::Emb => '\u{FFFC}',
        })
        .collect()
}

#[test]
fn random_local_edits_match_a_list_in_every_unit() {
    for unit in [Unit::Utf8, Unit::Utf16, Unit::Char] {
        for seed in 0..12u64 {
            let mut rng = Rng::new(seed);
            let mut d = doc(unit);
            let mut m: Vec<E> = Vec::new();
            for step in 0..120 {
                let total: usize = m.iter().map(|e| e.units(unit)).sum();
                assert_eq!(d.len(), total, "seed {seed} step {step}");
                let boundaries: Vec<usize> = {
                    let mut v = vec![0];
                    let mut p = 0;
                    for e in &m {
                        p += e.units(unit);
                        v.push(p);
                    }
                    v
                };
                let k = rng.below(10);
                if k < 5 || m.is_empty() {
                    let i = rng.below(boundaries.len());
                    let n = rng.between(1, 4);
                    let s: String = (0..n).map(|_| *rng.pick(&CHARS)).collect();
                    d.transact()
                        .insert(boundaries[i], &s, InsertMarks::Inherit)
                        .unwrap();
                    for (j, c) in s.chars().enumerate() {
                        m.insert(i + j, E::C(c));
                    }
                } else if k < 6 {
                    let i = rng.below(boundaries.len());
                    d.transact()
                        .insert_embed(
                            boundaries[i],
                            &[("k", Value::Int(step as i64))],
                            InsertMarks::Inherit,
                        )
                        .unwrap();
                    m.insert(i, E::Emb);
                } else {
                    let a = rng.below(boundaries.len());
                    let b = (a + rng.between(0, 5)).min(boundaries.len() - 1);
                    d.transact().delete(boundaries[a]..boundaries[b]).unwrap();
                    m.drain(a..b);
                }
                d.check_invariants().unwrap();
                assert_eq!(d.text(), model_text(&m), "seed {seed} step {step}");
                assert_eq!(d.len_in(Unit::Char), m.len());
                assert_eq!(
                    d.embed_count(),
                    m.iter().filter(|e| matches!(e, E::Emb)).count()
                );
                // Every boundary converts between units and back.
                let boundaries: Vec<usize> = {
                    let mut v = vec![0];
                    let mut p = 0;
                    for e in &m {
                        p += e.units(unit);
                        v.push(p);
                    }
                    v
                };
                for (i, b) in boundaries.iter().enumerate() {
                    let c = d.convert(*b, unit, Unit::Char).unwrap();
                    assert_eq!(c, i);
                    assert_eq!(d.convert(c, Unit::Char, unit).unwrap(), *b);
                }
                // A chunk range gives the same characters as the whole.
                if !m.is_empty() {
                    let a = rng.below(boundaries.len());
                    let b = rng.between(a, boundaries.len() - 1);
                    let part: String = d
                        .chunks_in(boundaries[a]..boundaries[b])
                        .unwrap()
                        .into_iter()
                        .map(|c| match c {
                            iw_crdt::Chunk::Text { text, .. } => text.to_string(),
                            iw_crdt::Chunk::Embed { .. } => "\u{FFFC}".into(),
                        })
                        .collect();
                    assert_eq!(part, model_text(&m[a..b]), "seed {seed} step {step}");
                }
            }
        }
    }
}

#[test]
fn positions_inside_a_character_are_refused() {
    let mut d = doc(Unit::Utf8);
    d.transact()
        .insert(0, "aé🙂", InsertMarks::Inherit)
        .unwrap();
    assert!(d.transact().insert(2, "x", InsertMarks::Inherit).is_err());
    assert!(d.transact().insert(5, "x", InsertMarks::Inherit).is_err());
    assert!(d.transact().delete(0..2).is_err());
    assert!(d.transact().delete(0..9).is_err());
    assert_eq!(d.text(), "aé🙂");
    d.check_invariants().unwrap();
}

#[test]
fn embeds_by_rank_and_position() {
    let mut d = doc(Unit::Utf8);
    let mut ids = Vec::new();
    {
        let mut t = d.transact();
        for i in 0..10 {
            t.insert(t.doc().len(), "ab", InsertMarks::Inherit).unwrap();
            let id = t
                .insert_embed(t.doc().len(), &[("n", Value::Int(i))], InsertMarks::Inherit)
                .unwrap();
            ids.push(id);
        }
    }
    for (i, id) in ids.iter().enumerate() {
        assert_eq!(d.embed_rank(*id), Some(i));
        assert_eq!(d.nth_embed(i).map(|x| x.0), Some(*id));
        let (e, pos) = d.embed_before(d.len()).map(|x| (x.0, x.1)).unwrap();
        if i == 9 {
            assert_eq!(e, *id);
            assert_eq!(pos, 9 * 3 + 2);
        }
        assert_eq!(d.field(*id, "n"), Some(Value::Int(i as i64)));
    }
    assert_eq!(d.embed_before(2).map(|x| x.0), None);
    assert_eq!(d.embed_before(3).map(|x| x.0), Some(ids[0]));
    assert_eq!(d.position_of(ids[3]).unwrap().pos, 3 * 3 + 2);
}
