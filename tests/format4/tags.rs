//! Round 5 of design C (format 4), on the build with H9 (g) (tag 15) beside it: one update that
//! holds tags 15, 16 and 17 is read whole and alike by another replica and by a reload, every
//! order of its parts imported, and refused whole when it says version 3.
use iw_crdt::{Destination, Doc, DocId, DocOptions, Id, InsertMarks, PeerId, Unit, Value};

fn opts() -> DocOptions {
    DocOptions {
        unit: Unit::Char,
        ..DocOptions::default()
    }
}
fn step(d: &mut Doc, f: impl FnOnce(&mut iw_crdt::Transaction<'_>)) {
    let mut t = d.transact();
    f(&mut t);
    drop(t);
    d.close_group();
}
fn texts(d: &Doc) -> Vec<String> {
    let mut out: Vec<String> = vec![String::new()];
    for c in d.chunks() {
        match c {
            iw_crdt::Chunk::Text { text, .. } => out.last_mut().unwrap().push_str(text),
            iw_crdt::Chunk::Embed { .. } => out.push(String::new()),
        }
    }
    if out[0].is_empty() {
        out.remove(0);
    }
    out
}
fn head_pos(d: &Doc, h: Id) -> usize {
    d.position_of(h).unwrap().pos
}

/// Writer A, from a shared start (P "abc", J "def", Q "qq"): joins J into P; then, in one step,
/// writes P's field `kind` (tag 15 when `yielding`) and moves P and J to the end (tag 16, J
/// linked); undoes both steps and redoes them (the redo of the join a tag 17). Writer B at the same
/// time writes P's `kind` plainly and moves Q before P. A's update and B's are imported in both
/// orders, by A, B, two others and a reload of one of them; all must agree. Returns that document,
/// P's `kind`, what J follows, A's update and the start's snapshot.
fn race(yielding: bool) -> (Vec<String>, Option<Value>, Option<Id>, Id, Vec<u8>, Vec<u8>) {
    let mut d = Doc::new(PeerId::new(8).unwrap(), DocId::new(7), opts());
    let (p, j, q);
    {
        let mut t = d.transact();
        p = t.insert_head(0, &[], InsertMarks::Exact(&[])).unwrap();
        t.insert(1, "abc", InsertMarks::Exact(&[])).unwrap();
        j = t.insert_head(4, &[], InsertMarks::Exact(&[])).unwrap();
        t.insert(5, "def", InsertMarks::Exact(&[])).unwrap();
        q = t.insert_head(8, &[], InsertMarks::Exact(&[])).unwrap();
        t.insert(9, "qq", InsertMarks::Exact(&[])).unwrap();
    }
    d.close_group();
    d.clear_undo();
    let v0 = d.version();
    let snap = d.snapshot();
    let mut a = Doc::from_snapshot(PeerId::new(2).unwrap(), opts(), &snap).unwrap();
    let at = head_pos(&a, j);
    step(&mut a, |t| t.delete(at..at + 1).unwrap());
    step(&mut a, |t| {
        if yielding {
            t.set_field_yielding(p, "kind", Value::Str("heading".into()))
                .unwrap();
        } else {
            t.set_field(p, "kind", Value::Str("heading".into()))
                .unwrap();
        }
        t.move_sections(&[p, j], Destination::End).unwrap();
    });
    a.undo().unwrap();
    a.undo().unwrap();
    a.redo().unwrap();
    a.redo().unwrap();
    let ua = a.export_since(&v0);
    let mut b = Doc::from_snapshot(PeerId::new(3).unwrap(), opts(), &snap).unwrap();
    step(&mut b, |t| {
        t.set_field(p, "kind", Value::Str("quote".into())).unwrap();
        t.move_sections(&[q], Destination::Before(p)).unwrap();
    });
    let ub = b.export_since(&v0);
    let mut x = Doc::from_snapshot(PeerId::new(4).unwrap(), opts(), &snap).unwrap();
    x.import(&ua).unwrap();
    x.import(&ub).unwrap();
    let mut y = Doc::from_snapshot(PeerId::new(5).unwrap(), opts(), &snap).unwrap();
    y.import(&ub).unwrap();
    y.import(&ua).unwrap();
    a.import(&ub).unwrap();
    b.import(&ua).unwrap();
    x.check_invariants().unwrap();
    y.check_invariants().unwrap();
    let r = Doc::from_snapshot(PeerId::new(6).unwrap(), opts(), &x.snapshot()).unwrap();
    for z in [&b, &x, &y, &r] {
        assert_eq!(texts(z), texts(&a));
        assert_eq!(z.field(p, "kind"), a.field(p, "kind"));
        assert_eq!(z.follows(j), a.follows(j));
    }
    (texts(&a), a.field(p, "kind"), a.follows(j), p, ua, snap)
}

/// One update holding tags 15, 16 and 17, each read and acted on: on every replica and the reload,
/// - tag 15: B's plain write stands against A's yielding one, where A's plain write (the control,
///   the same history with a plain `Field`, tag 5) stands against B's: A's write is the later and yields;
/// - tag 16: J follows P (only a linked move links), the paragraph whole at A's place;
/// - tag 17: the link holds after the join was undone and redone: the redo repeats the join's
///   first deletion (the link's cause), which a plain deletion would leave off, J then shown alone.
/// Relabelled version 3, A's update is refused whole, with the sentence of the first new tag in it.
#[test]
fn tags_15_16_and_17_in_one_update() {
    let (doc, kind, follows, p, ua, snap) = race(true);
    let (doc_plain, kind_plain, follows_plain, _, _, _) = race(false);
    println!(
        "yielding: {doc:?}, kind {kind:?}, J follows {follows:?}; A's update {} B",
        ua.len()
    );
    println!(
        "A's write plain (the control): {doc_plain:?}, kind {kind_plain:?}, J follows {follows_plain:?}"
    );
    assert_eq!(kind, Some(Value::Str("quote".into())));
    assert_eq!(kind_plain, Some(Value::Str("heading".into())));
    assert_eq!(follows, Some(p));
    assert_eq!(follows_plain, Some(p));
    assert_eq!(doc, vec!["qq".to_string(), "abcdef".into()]);
    let mut v3 = ua.clone();
    assert_eq!(v3[4], 4);
    v3[4] = 3;
    let mut z = Doc::from_snapshot(PeerId::new(7).unwrap(), opts(), &snap).unwrap();
    let before = z.snapshot();
    let e = z.import(&v3).unwrap_err();
    println!("relabelled 3: {e}");
    assert!(format!("{e}").contains("format version 1 to 3"));
    assert_eq!(z.snapshot(), before);
}
