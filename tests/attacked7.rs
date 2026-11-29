//! Writing right after any element (`Transaction::insert_after`, `insert_head_after`,
//! `insert_embed_after`) and the reads that go with it (`Doc::section_end`, `Doc::derived_from`,
//! `Placement::inserted`), attacked: ids that name nothing, invisible elements, elements that are
//! no head, elements of a transaction taken back; what is written after a deleted head stays in
//! its section through moves, undos and concurrent changes, in both orders of delivery and
//! through snapshots; many writes at one place; a property test that writes after the elements a
//! removal left behind while other replicas move them.
//!
//! ```text
//! cargo test -p iw-crdt --test attacked7
//! CRDT_SESSIONS=20000 CRDT_SEED=1 cargo test -p iw-crdt --release --test attacked7 -- --ignored --nocapture
//! ```

use iw_crdt::{
    Destination, Doc, DocId, DocOptions, Error, Expand, Id, InsertMarks, MarkRules, PeerId, Unit,
    Value,
};

fn opts() -> DocOptions {
    DocOptions {
        unit: Unit::Char,
        // Bold grows at its end, a link never grows.
        marks: MarkRules::new(Expand::After).with_key("link", Expand::None),
        ..DocOptions::default()
    }
}

fn doc(peer: u64) -> Doc {
    Doc::new(PeerId::new(peer).unwrap(), DocId::new(9), opts())
}

/// Paragraphs `texts` (a head, then its text), made by peer 1; their heads.
fn paragraphs(texts: &[&str]) -> (Doc, Vec<Id>) {
    let mut d = doc(1);
    let mut heads = Vec::new();
    {
        let mut t = d.transact();
        for s in texts {
            let at = t.doc().len();
            heads.push(t.insert_head(at, &[], InsertMarks::Exact(&[])).unwrap());
            t.insert(at + 1, s, InsertMarks::Exact(&[])).unwrap();
        }
    }
    d.close_group();
    d.clear_undo();
    (d, heads)
}

fn copy(d: &Doc, p: u64) -> Doc {
    Doc::from_snapshot(PeerId::new(p).unwrap(), opts(), &d.snapshot()).unwrap()
}

fn sync(a: &mut Doc, b: &mut Doc) {
    let ua = a.export_since(&b.version());
    let ub = b.export_since(&a.version());
    b.import(&ua).unwrap();
    a.import(&ub).unwrap();
    a.check_invariants().unwrap();
    b.check_invariants().unwrap();
    assert_eq!(a.text(), b.text(), "diverged");
    assert_eq!(a.digest(), b.digest(), "diverged");
    let c = copy(a, 77);
    assert_eq!(
        c.digest(),
        a.digest(),
        "a replica read from a snapshot differs"
    );
}

/// The paragraphs shown: a visible head starts one ("^": text before every visible head).
fn para(d: &Doc) -> Vec<String> {
    let mut out: Vec<String> = vec!["^".into()];
    for c in d.chunks() {
        match c {
            iw_crdt::Chunk::Text { text, .. } => out.last_mut().unwrap().push_str(text),
            iw_crdt::Chunk::Embed { .. } => out.push(String::new()),
        }
    }
    if out[0] == "^" {
        out.remove(0);
    } else {
        out[0] = out[0].trim_start_matches('^').to_string();
    }
    out
}

/// The elements of the text `s` where they are shown (`None` when one is not shown).
fn elems_of(d: &Doc, s: &str) -> Option<Vec<Id>> {
    let text: Vec<char> = d.text().chars().collect();
    let pat: Vec<char> = s.chars().collect();
    let at = text.windows(pat.len()).position(|w| w == pat.as_slice())?;
    (at..at + pat.len()).map(|p| d.elem_at(p).ok()).collect()
}

fn delete_shown(d: &mut Doc, s: &str) {
    let text: Vec<char> = d.text().chars().collect();
    let pat: Vec<char> = s.chars().collect();
    let at = text
        .windows(pat.len())
        .position(|w| w == pat.as_slice())
        .unwrap();
    d.transact().delete(at..at + pat.len()).unwrap();
    d.close_group();
}

fn delete_elem(d: &mut Doc, e: Id) {
    let p = d.position_of(e).unwrap();
    assert!(p.visible);
    d.transact().delete(p.pos..p.pos + 1).unwrap();
    d.close_group();
}

// ----- ids that name nothing, and elements of every state -----------------------------------

#[test]
fn ids_that_name_nothing_are_refused_and_change_nothing() {
    let (mut d, h) = paragraphs(&["ab", "cd"]);
    let before = d.digest();
    let nobody = Id::new(PeerId::new(55).unwrap(), 0);
    let past = Id::new(PeerId::new(1).unwrap(), 1_000_000);
    let max = Id::new(PeerId::new(1).unwrap(), u64::MAX >> 12);
    for id in [nobody, past, max] {
        let mut t = d.transact();
        assert!(matches!(
            t.insert_after(Some(id), "x", InsertMarks::Exact(&[])),
            Err(Error::UnknownElement(_))
        ));
        assert!(
            t.insert_head_after(Some(id), &[], InsertMarks::Exact(&[]))
                .is_err()
        );
        assert!(
            t.insert_embed_after(Some(id), &[], InsertMarks::Exact(&[]))
                .is_err()
        );
        drop(t);
        assert!(d.section_end(id).is_err());
        assert!(d.derived_from(id).is_err());
        assert!(d.position_of(id).is_none());
    }
    // An element that is no head: the reads refuse it, the writes take it.
    let a = elems_of(&d, "a").unwrap()[0];
    assert!(matches!(d.section_end(a), Err(Error::NotAHead(_))));
    assert!(matches!(d.derived_from(a), Err(Error::NotAHead(_))));
    d.close_group();
    assert_eq!(d.digest(), before, "a refused call changed the document");
    // The last element of the list, and the start.
    let end = d.section_end(h[1]).unwrap();
    d.transact()
        .insert_after(Some(end), "E", InsertMarks::Exact(&[]))
        .unwrap();
    d.transact()
        .insert_after(None, "S", InsertMarks::Exact(&[]))
        .unwrap();
    d.close_group();
    assert_eq!(para(&d), ["S", "ab", "cdE"]);
    d.check_invariants().unwrap();
}

#[test]
fn an_element_of_a_transaction_taken_back_names_nothing_again() {
    let (mut d, h) = paragraphs(&["ab", "cd"]);
    let before = d.digest();
    let made = {
        let mut t = d.transact();
        let x = t
            .insert_head_after(Some(h[0]), &[], InsertMarks::Exact(&[]))
            .unwrap();
        t.insert_after(Some(x), "q", InsertMarks::Exact(&[]))
            .unwrap();
        t.move_sections(&[x], Destination::End).unwrap();
        let e = t.doc().section_end(x).unwrap();
        t.insert_after(Some(e), "r", InsertMarks::Exact(&[]))
            .unwrap();
        t.abort();
        x
    };
    d.check_invariants().unwrap();
    assert_eq!(
        d.digest(),
        before,
        "an abandoned transaction left something"
    );
    let mut t = d.transact();
    assert!(matches!(
        t.insert_after(Some(made), "z", InsertMarks::Exact(&[])),
        Err(Error::UnknownElement(_))
    ));
    drop(t);
    assert!(d.section_end(made).is_err());
    // The next writes of the peer reuse the counters, and a second replica reads them as new.
    let mut e = copy(&d, 2);
    d.transact()
        .insert_head_after(Some(h[1]), &[], InsertMarks::Exact(&[]))
        .unwrap();
    d.close_group();
    sync(&mut d, &mut e);
}

#[test]
fn writes_after_elements_of_every_state_converge() {
    // A deleted character, a deleted head, an undone head, an undone character, a head moved
    // while deleted, the end of a section whose elements are all deleted: each written after by
    // one replica while another changes the same place, in both orders, through snapshots.
    for order in [false, true] {
        for case in 0..6 {
            let (mut a, h) = paragraphs(&["ab", "cd", "ef"]);
            // The state of the element written after, made on `a` and given to `b`.
            let target = match case {
                0 => {
                    let x = elems_of(&a, "c").unwrap()[0];
                    delete_shown(&mut a, "c");
                    x
                }
                1 => {
                    delete_elem(&mut a, h[1]);
                    h[1]
                }
                2 => {
                    let x = a
                        .transact()
                        .insert_head(3, &[], InsertMarks::Exact(&[]))
                        .unwrap();
                    a.close_group();
                    a.undo().unwrap();
                    x
                }
                3 => {
                    a.transact()
                        .insert(6, "Q", InsertMarks::Exact(&[]))
                        .unwrap();
                    a.close_group();
                    let x = a.elem_at(6).unwrap();
                    a.undo().unwrap();
                    x
                }
                4 => {
                    delete_elem(&mut a, h[1]);
                    a.transact()
                        .move_sections(&[h[1]], Destination::End)
                        .unwrap();
                    a.close_group();
                    h[1]
                }
                _ => {
                    delete_shown(&mut a, "cd");
                    delete_elem(&mut a, h[1]);
                    a.section_end(h[1]).unwrap()
                }
            };
            let mut b = copy(&a, if order { 3 } else { 2 });
            let mut c = copy(&a, if order { 2 } else { 3 });
            // b writes after it; c writes there too, deletes around it, moves the section.
            b.transact()
                .insert_after(Some(target), "X", InsertMarks::Exact(&[]))
                .unwrap();
            b.close_group();
            b.transact()
                .insert_head_after(
                    Some(target),
                    &[("k", Value::Int(1))],
                    InsertMarks::Exact(&[]),
                )
                .unwrap();
            b.close_group();
            c.transact()
                .insert_after(Some(target), "Y", InsertMarks::Exact(&[]))
                .unwrap();
            c.close_group();
            if let Some(&s) = c.sections().get(1) {
                c.transact().move_sections(&[s], Destination::End).unwrap();
                c.close_group();
            }
            let (at, end) = (c.len().saturating_sub(1), c.len());
            c.transact().delete(at..end).unwrap();
            c.close_group();
            sync(&mut b, &mut c);
            sync(&mut a, &mut b);
            sync(&mut a, &mut c);
            // Every undo of b and c, then every redo, still one document.
            while b.undo().unwrap() {}
            while c.undo().unwrap() {}
            sync(&mut b, &mut c);
            sync(&mut a, &mut b);
            while c.redo().unwrap() {}
            sync(&mut a, &mut c);
            sync(&mut b, &mut c);
            for d in [&a, &b, &c] {
                d.check_invariants().unwrap();
            }
            let _ = case;
        }
    }
}

// ----- what is written after a deleted head stays in its section ----------------------------

/// The section that holds each character of `s` (shown).
fn sections_of(d: &Doc, s: &str) -> Vec<Option<Id>> {
    elems_of(d, s)
        .unwrap_or_else(|| panic!("{s:?} not shown in {:?}", d.text()))
        .into_iter()
        .map(|e| d.section_of(e).unwrap())
        .collect()
}

#[test]
fn text_written_after_a_deleted_head_is_its_sections_wherever_it_goes() {
    for order in [false, true] {
        for moved_before in [false, true] {
            let (mut a, h) = paragraphs(&["ab", "cd", "ef"]);
            // The second paragraph removed: its head and its text.
            delete_shown(&mut a, "cd");
            delete_elem(&mut a, h[1]);
            let (mut b, mut c) = (
                copy(&a, if order { 3 } else { 2 }),
                copy(&a, if order { 2 } else { 3 }),
            );
            if moved_before {
                c.transact()
                    .move_sections(&[h[1]], Destination::Before(h[0]))
                    .unwrap();
                c.close_group();
                sync(&mut b, &mut c);
            }
            // b writes after the deleted head; c moves the section at the same time.
            b.transact()
                .insert_after(Some(h[1]), "XY", InsertMarks::Exact(&[]))
                .unwrap();
            b.close_group();
            c.transact()
                .move_sections(&[h[1]], Destination::End)
                .unwrap();
            c.close_group();
            sync(&mut b, &mut c);
            sync(&mut a, &mut b);
            for d in [&a, &b, &c] {
                assert_eq!(
                    sections_of(d, "XY"),
                    vec![Some(h[1]); 2],
                    "order {order} moved {moved_before}"
                );
            }
            // Shown after the last section's text: the move put the section at the end.
            assert!(a.text().ends_with("XY"), "{:?}", a.text());
            // c's undo of its move takes the section back, and the text with it.
            c.undo().unwrap();
            sync(&mut a, &mut c);
            assert_eq!(sections_of(&a, "XY"), vec![Some(h[1]); 2]);
            // b's undo takes its text out, its redo brings it back in the same section.
            b.undo().unwrap();
            sync(&mut a, &mut b);
            assert!(elems_of(&a, "XY").is_none());
            b.redo().unwrap();
            sync(&mut a, &mut b);
            sync(&mut b, &mut c);
            assert_eq!(sections_of(&c, "XY"), vec![Some(h[1]); 2]);
        }
    }
}

#[test]
fn a_head_written_after_a_deleted_head_takes_its_whole_run() {
    for order in [false, true] {
        let (mut a, h) = paragraphs(&["ab", "cd", "ef"]);
        let mut b = copy(&a, if order { 3 } else { 2 });
        // a removes the second paragraph's head (its text stays, joined to the first); b types
        // into it at the same time.
        delete_elem(&mut a, h[1]);
        b.transact()
            .insert(4, "Q", InsertMarks::Exact(&[]))
            .unwrap();
        b.close_group();
        sync(&mut a, &mut b);
        assert_eq!(para(&a), ["abQcd", "ef"]);
        // b writes a head right after the deleted one: it takes the run, deleted head's text and
        // all; a moves the deleted head's section at the same time.
        let n = b
            .transact()
            .insert_head_after(Some(h[1]), &[], InsertMarks::Exact(&[]))
            .unwrap();
        b.close_group();
        a.transact()
            .move_sections(&[h[1]], Destination::End)
            .unwrap();
        a.close_group();
        sync(&mut a, &mut b);
        let s = sections_of(&a, "Qcd");
        assert!(
            s.iter().all(|x| *x == Some(n)),
            "order {order}: {s:?} ({:?})",
            para(&a)
        );
        assert_eq!(a.section_end(n).unwrap(), elems_of(&a, "d").unwrap()[0]);
    }
}

#[test]
fn derived_from_and_inserted_say_the_same_on_every_replica() {
    for order in [false, true] {
        let (mut a, h) = paragraphs(&["abcd", "ef"]);
        let mut b = copy(&a, if order { 3 } else { 2 });
        // a splits the first paragraph and undoes it; b moves the first paragraph meanwhile.
        let x = a
            .transact()
            .insert_head(3, &[], InsertMarks::Exact(&[]))
            .unwrap();
        a.close_group();
        sync(&mut a, &mut b);
        a.undo().unwrap();
        b.transact()
            .move_sections(&[h[0]], Destination::End)
            .unwrap();
        b.close_group();
        sync(&mut a, &mut b);
        for d in [&a, &b] {
            assert_eq!(
                d.derived_from(x).unwrap(),
                Some(Some(h[0])),
                "order {order}"
            );
            assert!(!d.position_of(x).unwrap().inserted);
            assert_eq!(d.derived_from(h[0]).unwrap(), None);
        }
        a.redo().unwrap();
        sync(&mut a, &mut b);
        for d in [&a, &b] {
            assert_eq!(d.derived_from(x).unwrap(), None);
            assert!(d.position_of(x).unwrap().inserted);
        }
    }
}

// ----- many writes at one place -------------------------------------------------------------

/// `n` writes right after one deleted head (a head every fifty, text otherwise), each its own
/// group, into a fresh document: the document, the head, and the seconds the writes took.
fn writes_after_a_deleted_head(n: usize) -> (Doc, Vec<Id>, f64) {
    let (mut d, h) = paragraphs(&["ab", "cd", "ef"]);
    delete_shown(&mut d, "cd");
    delete_elem(&mut d, h[1]);
    let t0 = std::time::Instant::now();
    for i in 0..n {
        let mut t = d.transact();
        if i % 50 == 0 {
            t.insert_head_after(Some(h[1]), &[], InsertMarks::Exact(&[]))
                .unwrap();
        } else {
            t.insert_after(Some(h[1]), "w", InsertMarks::Exact(&[]))
                .unwrap();
        }
        drop(t);
        d.close_group();
    }
    (d, h, t0.elapsed().as_secs_f64())
}

/// How time grows with size: the slope of the least-squares line through the points (log size,
/// log seconds), so 1 is a cost in proportion and 2 the square, judged over every size at once.
fn growth(points: &[(f64, f64)]) -> f64 {
    let n = points.len() as f64;
    let mx = points.iter().map(|p| p.0.ln()).sum::<f64>() / n;
    let my = points.iter().map(|p| p.1.ln()).sum::<f64>() / n;
    let sxy: f64 = points
        .iter()
        .map(|p| (p.0.ln() - mx) * (p.1.ln() - my))
        .sum();
    let sxx: f64 = points.iter().map(|p| (p.0.ln() - mx).powi(2)).sum();
    sxy / sxx
}

/// Many writes right after one deleted head stay in proportion to their number. Judged by how
/// the time grows from 1,000 to 8,000 writes, each size the fastest of five runs taken in turns
/// (a shared machine adds time to a run and never takes it away), and never by a time of the
/// machine's: about 1.0 (1,000 writes 5 ms in a debug build on a laptop, 8,000 writes 40 ms); a
/// cost of the square of the writes is 2, and fails from 1.5 on.
#[test]
fn many_writes_right_after_one_deleted_head_stay_cheap() {
    let sizes = [1_000usize, 2_000, 4_000, 8_000];
    let mut fastest = [f64::MAX; 4];
    for _ in 0..5 {
        for (i, &n) in sizes.iter().enumerate() {
            fastest[i] = fastest[i].min(writes_after_a_deleted_head(n).2);
        }
    }
    let (mut d, h, _) = writes_after_a_deleted_head(4_000);
    d.check_invariants().unwrap();
    let mut e = copy(&d, 2);
    e.transact()
        .move_sections(&[h[1]], Destination::Before(h[0]))
        .unwrap();
    e.close_group();
    sync(&mut d, &mut e);
    let points: Vec<(f64, f64)> = sizes
        .iter()
        .zip(fastest)
        .map(|(&n, t)| (n as f64, t.max(1e-9)))
        .collect();
    let g = growth(&points);
    for (n, t) in &points {
        println!("{n} writes right after one deleted head: {:.1} ms", t * 1e3);
    }
    println!("growth {g:.2} (1: in proportion, 2: the square)");
    assert!(
        g < 1.5,
        "the cost of writes right after one deleted head grows as their number to the power {g:.2}: {points:?}"
    );
}

// ----- the property test ------------------------------------------------------------------

/// SplitMix64.
struct Rng(u64);

impl Rng {
    fn new(seed: u64) -> Rng {
        Rng(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ 0x2545_F491_4F6C_DD1D)
    }
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }
    fn below(&mut self, n: usize) -> usize {
        (self.next() % n.max(1) as u64) as usize
    }
    fn chance(&mut self, p: f64) -> bool {
        (self.next() >> 11) as f64 / (1u64 << 53) as f64 <= p
    }
}

/// The heads of `d` that are not shown (deleted, or their making undone).
fn hidden_heads(d: &Doc) -> Vec<Id> {
    d.sections()
        .into_iter()
        .filter(|h| !d.position_of(*h).is_some_and(|p| p.visible))
        .collect()
}

/// One action aimed at the heads a removal left behind: a removal of a paragraph (its head and
/// text) while others type into it, writes right after a hidden head or at the end of its run, a
/// head there, moves of hidden heads, undo and redo. What it was.
fn act(d: &mut Doc, rng: &mut Rng) -> String {
    let len = d.len();
    let heads = d.sections();
    let hidden = hidden_heads(d);
    let what = match rng.below(14) {
        0 | 1 if !heads.is_empty() => {
            // A paragraph removed: its head and its visible text.
            let h = heads[rng.below(heads.len())];
            let Some(p) = d.position_of(h).filter(|p| p.visible) else {
                return "nothing".into();
            };
            let next = d
                .next_section(Some(h))
                .and_then(|n| d.position_of(n))
                .map_or(len, |x| x.pos);
            d.transact()
                .delete(p.pos..next.max(p.pos + 1).min(len))
                .unwrap();
            format!("remove {h:?}")
        }
        2..=4 if !hidden.is_empty() => {
            let h = hidden[rng.below(hidden.len())];
            let after = if rng.chance(0.3) {
                d.section_end(h).unwrap()
            } else {
                h
            };
            d.transact()
                .insert_after(Some(after), "w", InsertMarks::Exact(&[]))
                .unwrap();
            format!("w after {after:?}")
        }
        5 if !hidden.is_empty() => {
            let h = hidden[rng.below(hidden.len())];
            match d
                .transact()
                .insert_head_after(Some(h), &[], InsertMarks::Exact(&[]))
            {
                Ok(_) => format!("head after {h:?}"),
                Err(Error::Limit(_)) => "too deep".into(),
                Err(e) => panic!("{e}"),
            }
        }
        6 | 7 if !heads.is_empty() => {
            let pick = if !hidden.is_empty() && rng.chance(0.7) {
                &hidden
            } else {
                &heads
            };
            let h = pick[rng.below(pick.len())];
            let rest: Vec<Id> = heads.iter().copied().filter(|x| *x != h).collect();
            let to = if rest.is_empty() || rng.chance(0.3) {
                Destination::End
            } else {
                Destination::Before(rest[rng.below(rest.len())])
            };
            match d.transact().move_sections(&[h], to) {
                Ok(()) => format!("move {h:?} to {to:?}"),
                Err(Error::Limit(_)) => "too deep".into(),
                Err(e) => panic!("{e}"),
            }
        }
        8 => {
            let pos = rng.below(len + 1);
            d.transact()
                .insert(pos, "t", InsertMarks::Exact(&[]))
                .unwrap();
            format!("t at {pos}")
        }
        9 => {
            let pos = rng.below(len + 1);
            match d.transact().insert_head(pos, &[], InsertMarks::Exact(&[])) {
                Ok(_) => format!("head at {pos}"),
                Err(Error::Limit(_)) => "too deep".into(),
                Err(e) => panic!("{e}"),
            }
        }
        10 | 11 => format!("undo {}", d.undo().unwrap()),
        12 => format!("redo {}", d.redo().unwrap()),
        _ => {
            if len == 0 {
                return "nothing".into();
            }
            let a = rng.below(len);
            d.transact().delete(a..a + 1).unwrap();
            format!("delete {a}")
        }
    };
    if rng.chance(0.7) {
        d.close_group();
    }
    what
}

fn session(seed: u64, steps: usize) -> Result<(), String> {
    let mut rng = Rng::new(seed);
    let n = 2 + rng.below(3);
    let (base, _) = paragraphs(&["ab", "cd", "ef", "gh"]);
    let mut ds: Vec<Doc> = (0..n).map(|i| copy(&base, 2 + i as u64)).collect();
    let mut log: Vec<String> = Vec::new();
    for _ in 0..steps {
        let r = rng.below(n);
        match rng.below(10) {
            0..=5 => {
                let w = act(&mut ds[r], &mut rng);
                log.push(format!("r{r}: {w}"));
            }
            6 | 7 => {
                let from = rng.below(n);
                if from != r {
                    let u = ds[from].export_since(&ds[r].version());
                    ds[r].import(&u).map_err(|e| format!("{e}"))?;
                    log.push(format!("r{from} -> r{r}"));
                }
            }
            8 => {
                let peer = ds[r].peer();
                ds[r].close_group();
                ds[r] = Doc::from_snapshot(peer, opts(), &ds[r].snapshot())
                    .map_err(|e| format!("{e}"))?;
                log.push(format!("r{r} read again"));
            }
            _ => {}
        }
        ds[r]
            .check_invariants()
            .map_err(|e| format!("r{r}: {e}\n{}", log.join("\n")))?;
    }
    for _ in 0..2 {
        for i in 0..n {
            for j in 0..n {
                if i != j {
                    let u = ds[i].export_since(&ds[j].version());
                    ds[j].import(&u).map_err(|e| format!("{e}"))?;
                }
            }
        }
    }
    for i in 1..n {
        if ds[i].digest() != ds[0].digest() || ds[i].text() != ds[0].text() {
            return Err(format!(
                "r{i} diverged: {:?} / {:?}\n{}",
                ds[0].text(),
                ds[i].text(),
                log.join("\n")
            ));
        }
        // Every hidden head's section is the same on every replica.
        for h in ds[0].sections() {
            if ds[0].section_end(h).ok() != ds[i].section_end(h).ok()
                || ds[0].derived_from(h).ok() != ds[i].derived_from(h).ok()
                || ds[0].position_of(h) != ds[i].position_of(h)
            {
                return Err(format!(
                    "r{i}: head {h:?} read otherwise\n{}",
                    log.join("\n")
                ));
            }
        }
    }
    let c = copy(&ds[0], 99);
    if c.digest() != ds[0].digest() {
        return Err(format!(
            "a replica read from a snapshot differs\n{}",
            log.join("\n")
        ));
    }
    Ok(())
}

fn sessions(count: u64, seed: u64, steps: usize) -> Vec<(u64, String)> {
    let mut failed = Vec::new();
    for s in seed..seed + count {
        match std::panic::catch_unwind(|| session(s, steps)) {
            Ok(Ok(())) => {}
            Ok(Err(e)) => failed.push((s, e)),
            Err(p) => failed.push((
                s,
                p.downcast_ref::<String>()
                    .cloned()
                    .or_else(|| p.downcast_ref::<&str>().map(|x| x.to_string()))
                    .unwrap_or_default(),
            )),
        }
    }
    failed
}

#[test]
fn writes_after_what_a_removal_left_converge() {
    let failed = sessions(300, 1, 80);
    for (s, e) in failed.iter().take(3) {
        println!("seed {s}: {}", e.chars().take(3000).collect::<String>());
    }
    assert!(
        failed.is_empty(),
        "{} of 300 failed: {:?}",
        failed.len(),
        failed.iter().map(|f| f.0).collect::<Vec<_>>()
    );
}

#[test]
#[ignore]
fn writes_after_what_a_removal_left_converge_long() {
    let env = |k: &str, d: u64| {
        std::env::var(k)
            .ok()
            .and_then(|s| s.parse().ok())
            .unwrap_or(d)
    };
    let (count, seed, steps) = (
        env("CRDT_SESSIONS", 20_000),
        env("CRDT_SEED", 1),
        env("CRDT_STEPS", 150) as usize,
    );
    let t0 = std::time::Instant::now();
    let failed = sessions(count, seed, steps);
    for (s, e) in failed.iter().take(3) {
        println!("seed {s}: {}", e.chars().take(3000).collect::<String>());
    }
    println!(
        "{count} sessions of {steps} steps from {seed}: {} failed, {:.0} s",
        failed.len(),
        t0.elapsed().as_secs_f64()
    );
    assert!(failed.is_empty());
}

// ----- a transaction taken back that cut the text holding an undone split's `left` ----------

#[test]
fn an_abandoned_head_gives_back_the_undone_splits_cut_from_its_text() {
    for variant in 0..4 {
        let (mut a, h) = paragraphs(&["abcdef", "gh"]);
        // An undone split of "abc|def": its head's `left` is "c", in the first section.
        let u = a
            .transact()
            .insert_head(4, &[], InsertMarks::Exact(&[]))
            .unwrap();
        a.close_group();
        a.undo().unwrap();
        a.check_invariants().unwrap();
        let mut b = copy(&a, 2);
        // A head made before "c" (so "c" is in its section), in a transaction taken back.
        {
            let mut t = a.transact();
            let x = match variant {
                0 => t.insert_head(2, &[], InsertMarks::Exact(&[])).unwrap(),
                1 => {
                    let after_a = t.doc().elem_at(1).unwrap();
                    t.insert_head_after(Some(after_a), &[], InsertMarks::Exact(&[]))
                        .unwrap()
                }
                2 => t
                    .insert_head_after(Some(h[0]), &[], InsertMarks::Exact(&[]))
                    .unwrap(),
                _ => {
                    let x = t.insert_head(3, &[], InsertMarks::Exact(&[])).unwrap();
                    t.move_sections(&[x], Destination::End).unwrap();
                    x
                }
            };
            let _ = x;
            t.abort();
        }
        a.check_invariants()
            .unwrap_or_else(|e| panic!("variant {variant}: {e}"));
        // The undone split still rejoins the first section, and comes back where it was made.
        assert_eq!(
            a.derived_from(u).unwrap(),
            Some(Some(h[0])),
            "variant {variant}"
        );
        a.redo().unwrap();
        a.check_invariants()
            .unwrap_or_else(|e| panic!("variant {variant}, after the redo: {e}"));
        assert_eq!(para(&a), ["abc", "def", "gh"], "variant {variant}");
        sync(&mut a, &mut b);
    }
}

// ----- marks of what is written right after an element -------------------------------------

fn bold_at(d: &Doc, pos: usize) -> bool {
    d.marks_at(pos)
        .ok()
        .and_then(|m| m.get("bold").cloned())
        .is_some_and(|v| v == Value::Bool(true))
}

#[test]
fn text_written_after_an_element_inherits_from_its_neighbours_shown() {
    // "ab" bold: text written right after "b", inheriting, is bold (bold grows at its end), as
    // text typed there at its position is.
    let (mut a, _) = paragraphs(&["ab", "cd"]);
    a.transact().mark(1..3, "bold", Value::Bool(true)).unwrap();
    a.close_group();
    let b_elem = a.elem_at(2).unwrap();
    a.transact()
        .insert_after(Some(b_elem), "x", InsertMarks::Inherit)
        .unwrap();
    a.close_group();
    assert_eq!(para(&a), ["abx", "cd"]);
    assert!(
        bold_at(&a, 3),
        "written after a bold character, inheriting: bold"
    );
    // And right after a deleted character between two bold ones.
    let (mut c, _) = paragraphs(&["abc", "d"]);
    c.transact().mark(1..4, "bold", Value::Bool(true)).unwrap();
    c.close_group();
    let b_elem = c.elem_at(2).unwrap();
    c.transact().delete(2..3).unwrap();
    c.close_group();
    c.transact()
        .insert_after(Some(b_elem), "y", InsertMarks::Inherit)
        .unwrap();
    c.close_group();
    assert_eq!(para(&c), ["ayc", "d"]);
    assert!(bold_at(&c, 2), "between two bold characters: bold");
}

#[test]
fn text_written_after_an_element_inside_a_concurrent_style_takes_it_in_both_orders() {
    // One replica makes "abcd" bold while another writes right after "b" (between two characters
    // the style covers): the text takes the style on both, in both orders of delivery.
    for order in [false, true] {
        let (base, _) = paragraphs(&["abcd", "e"]);
        let mut a = copy(&base, if order { 3 } else { 2 });
        let mut b = copy(&base, if order { 2 } else { 3 });
        a.transact().mark(1..5, "bold", Value::Bool(true)).unwrap();
        a.transact()
            .mark(1..5, "link", Value::Str("https://example.com".into()))
            .unwrap();
        a.close_group();
        let b_elem = b.elem_at(2).unwrap();
        b.transact()
            .insert_after(Some(b_elem), "x", InsertMarks::Exact(&[]))
            .unwrap();
        b.close_group();
        sync(&mut a, &mut b);
        assert_eq!(para(&a), ["abxcd", "e"], "order {order}");
        for d in [&a, &b] {
            assert!(
                bold_at(d, 3),
                "order {order}: the text written inside the style is bold"
            );
            assert!(
                d.marks_at(3)
                    .unwrap()
                    .get("link")
                    .is_some_and(|v| !v.is_null()),
                "order {order}: and linked (strictly inside the link)"
            );
        }
    }
}

#[test]
fn text_written_after_an_element_at_the_edges_of_concurrent_styles() {
    // Styles that end right before, or start right after, the place written while another
    // replica writes right after the character before it: the text has the marks the same text
    // typed at that position gets (whatever the rule of each key), in both orders.
    let mut results = Vec::new();
    for order in [false, true] {
        for typed in [false, true] {
            let (base, _) = paragraphs(&["abcd", "e"]);
            let mut a = copy(&base, if order { 3 } else { 2 });
            let mut b = copy(&base, if order { 2 } else { 3 });
            // "ab" bold and linked; "cd" italic.
            a.transact().mark(1..3, "bold", Value::Bool(true)).unwrap();
            a.transact()
                .mark(1..3, "link", Value::Str("https://example.com".into()))
                .unwrap();
            a.transact()
                .mark(3..5, "italic", Value::Bool(true))
                .unwrap();
            a.close_group();
            if typed {
                b.transact()
                    .insert(3, "x", InsertMarks::Exact(&[]))
                    .unwrap();
            } else {
                let b_elem = b.elem_at(2).unwrap();
                b.transact()
                    .insert_after(Some(b_elem), "x", InsertMarks::Exact(&[]))
                    .unwrap();
            }
            b.close_group();
            sync(&mut a, &mut b);
            assert_eq!(para(&a), ["abxcd", "e"]);
            let m = a.marks_at(3).unwrap();
            let got: Vec<(String, String)> = m
                .iter()
                .map(|(k, v)| (k.to_string(), format!("{v:?}")))
                .collect();
            results.push((order, typed, got));
        }
    }
    // The text written right after the element has the marks of the text typed at its position.
    for order in [false, true] {
        let at = |typed: bool| {
            results
                .iter()
                .find(|r| r.0 == order && r.1 == typed)
                .map(|r| r.2.clone())
        };
        assert_eq!(
            at(false),
            at(true),
            "order {order}: written after the element / typed at its position"
        );
    }
}
