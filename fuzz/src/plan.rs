//! A session of three replicas as data: what each does through the public API and how their
//! updates travel. Read from the fuzzer's bytes with `arbitrary` (the `session` target), or made
//! at random from a seed (honest sessions: the seeds of the corpora, the `mutated_session`
//! target, the document with history). [`Run`] carries a plan out, checking every step or not.

use arbitrary::Arbitrary;
use iw_crdt::{
    Assoc, Chunk, Cursor, Destination, Doc, DocOptions, Error, Expand, Id, IdRange, ImportPolicy,
    InsertMarks, Limits, MarkRules, PeerId, Reach, RedoDeletion, Transaction, UndoLimits, Unit,
    Value, VersionVector,
};

use crate::check;
use crate::rng::Rng;

/// How a replica is set up.
#[derive(Arbitrary, Debug, Clone, Copy, Default)]
pub struct Config {
    /// Its unit (`% 3`: UTF-8, UTF-16, chars).
    pub unit: u8,
    /// Its rules of marks: the expand rule of keys not named (`% 4`), `Reach::Seen` (bit 2),
    /// a stop at a line break (bit 3).
    pub rules: u8,
    /// Its peer id (`% 4`: small, about a thousand, the largest there are, far apart).
    pub peer: u8,
    /// Its undo history (`% 4 == 0`: the default; else that many steps at most, and few bytes
    /// with bit 7).
    pub undo: u8,
    /// `RedoDeletion::LeaveRestored`.
    pub leave_restored: bool,
}

/// A session: three replicas and what happens.
#[derive(Arbitrary, Debug, Clone)]
pub struct Plan {
    pub replicas: [Config; 3],
    pub steps: Vec<Step>,
}

/// One step. Replica numbers are taken `% 3`, picks `%` what there is.
#[derive(Arbitrary, Debug, Clone)]
pub enum Step {
    /// One edit in a transaction of its own, the group closed after it or not.
    Edit {
        r: u8,
        edit: Edit,
        close: bool,
    },
    /// Several edits in one transaction, committed or aborted.
    Txn {
        r: u8,
        edits: Vec<Edit>,
        abort: bool,
        close: bool,
    },
    /// An undo (keeping the entries of the map "comments" in force, or not).
    Undo {
        r: u8,
        keep: bool,
    },
    Redo {
        r: u8,
    },
    /// `close_group`, or `close_group_as_step`.
    Close {
        r: u8,
        as_step: bool,
    },
    /// `join_group`, `discard_group`, `clear_undo`, `clear_redo`, or the other `RedoDeletion`;
    /// from 250 on, a change and its parameters crossing another's change of what leads them
    /// ([`Run::crossing`]).
    Group {
        r: u8,
        how: u8,
    },
    /// What the replica made since it last sent, as an update in the outbox.
    Send {
        r: u8,
    },
    /// An update of the outbox imported (again, late, in any order).
    Deliver {
        to: u8,
        pick: u16,
        strict: bool,
    },
    /// Several updates of the outbox imported as one batch.
    Batch {
        to: u8,
        picks: Vec<u16>,
    },
    /// What `from` has that `to` lacks; with `older`, since a version `to` had before (what it
    /// has already comes again).
    Sync {
        to: u8,
        from: u8,
        older: u8,
    },
    /// The replica loaded again from its snapshot (in another unit, with `unit`).
    Reload {
        r: u8,
        unit: u8,
    },
    /// A cursor made, which must resolve to a position in the text from then on.
    Cursor {
        r: u8,
        at: u16,
        after: bool,
    },
    /// The read API at picked places, each answer held against the others.
    Query {
        r: u8,
        a: u16,
        b: u16,
    },
    /// `read_without_open_group`: the replica without its open group, then as it was.
    Look {
        r: u8,
    },
}

/// One edit. Positions count chars (`%` the length plus one), turned into the replica's unit.
#[derive(Arbitrary, Debug, Clone)]
pub enum Edit {
    Insert {
        at: u16,
        text: u8,
        marks: u8,
    },
    Embed {
        at: u16,
        fields: u8,
        marks: u8,
    },
    Head {
        at: u16,
        fields: u8,
        marks: u8,
    },
    /// Text, an embed or a head (`kind % 3`) right after an element (`elem % 4`: the start, a
    /// head, the end of a section's run, a visible element).
    After {
        elem: u16,
        kind: u8,
        text: u8,
    },
    /// A run of characters copied elsewhere (and deleted where it was: a move of text).
    Copy {
        from: u16,
        len: u8,
        to: u16,
        delete: bool,
    },
    /// An embed copied elsewhere (and deleted where it was).
    EmbedCopy {
        from: u16,
        to: u16,
        delete: bool,
    },
    Delete {
        at: u16,
        len: u8,
    },
    Mark {
        at: u16,
        len: u8,
        key: u8,
        value: u8,
    },
    Field {
        embed: u16,
        key: u8,
        value: u8,
    },
    Fields {
        embed: u16,
        keys: u8,
        value: u8,
    },
    Map {
        map: u8,
        key: u8,
        value: u8,
    },
    MapAll {
        map: u8,
        keys: u8,
        value: u8,
    },
    /// Sections moved before a section (`to %` the sections plus one: the end).
    Move {
        heads: Vec<u16>,
        to: u16,
    },
    /// Many heads at one place (`n % 100 + 1`), in one transaction.
    Heads {
        at: u16,
        n: u8,
    },
    /// Many moves of one section each into one gap (`n % 80 + 1`), each before the last one or
    /// after it, in one transaction.
    Moves {
        n: u8,
        to: u16,
        first: bool,
    },
    /// One move of every `k`-th section (`every % 3 + 1`): more than 32 sections where there
    /// are, which places every section again.
    MoveMany {
        every: u8,
        to: u16,
    },
    /// Many marks, one a character from `at`, each with a value of its own (`n % 64 + 1`): many
    /// sets of marks.
    Marks {
        at: u16,
        n: u8,
        key: u8,
    },
}

const TEXTS: [&str; 12] = [
    "a",
    "bc",
    "xyz",
    "\u{e9}",
    "\u{65e5}\u{672c}",
    "\u{1f600}",
    "a\nb",
    "\n",
    "hello world",
    "\u{fb00}",
    "e\u{301}",
    "ab\u{1f600}\u{e9}cd",
];
const MARK_KEYS: [&str; 6] = ["bold", "link", "comment", "em", "code", "k5"];
const FIELD_KEYS: [&str; 5] = ["kind", "level", "src", "alt", "k"];
const MAPS: [&str; 3] = ["settings", "comments", "m2"];
const MAP_KEYS: [&str; 4] = ["a", "b", "c", "d"];

fn value(v: u8) -> Value {
    match v % 10 {
        0 => Value::Bool(true),
        1 => Value::Null,
        2 => Value::Int(i64::from(v) - 128),
        3 => Value::Str("x".into()),
        4 => Value::Bool(false),
        5 => Value::Float(f64::from(v) / 3.0),
        6 => Value::Str("https://example.org/a".into()),
        7 => Value::Bytes(vec![0u8, 1, v].into()),
        8 => Value::Float(f64::NAN),
        _ => Value::Int(i64::MIN + i64::from(v)),
    }
}

fn peer_of(c: &Config, i: usize) -> u64 {
    let i = i as u64;
    match c.peer % 4 {
        0 => 1 + i,
        1 => 1000 + i,
        2 => (1 << 53) - 1 - i,
        _ => 300_000 + i * 70_000,
    }
}

pub fn unit_of(u: u8) -> Unit {
    [Unit::Utf8, Unit::Utf16, Unit::Char][u as usize % 3]
}

/// The options of a replica.
pub fn options(c: &Config) -> DocOptions {
    let default = [Expand::After, Expand::None, Expand::Before, Expand::Both][c.rules as usize % 4];
    let mut marks = MarkRules::new(default)
        .with_key("bold", Expand::After)
        .with_key("link", Expand::None)
        .with_key("comment", Expand::Both)
        .with_prefix("e", Expand::Before);
    if c.rules & 4 != 0 {
        marks = marks.with_reach(Reach::Seen);
    }
    if c.rules & 8 != 0 {
        marks = marks.with_stop('\n');
    }
    let undo = if c.undo.is_multiple_of(4) {
        UndoLimits::default()
    } else {
        UndoLimits {
            steps: usize::from(c.undo % 7),
            bytes: if c.undo & 0x80 != 0 { 4096 } else { 32 << 20 },
        }
    };
    DocOptions {
        unit: unit_of(c.unit),
        marks,
        limits: Limits::default(),
        record_changes: true,
        undo,
        redo_deletion: if c.leave_restored {
            RedoDeletion::LeaveRestored
        } else {
            RedoDeletion::Repeat
        },
    }
}

/// A position in chars (`% len + 1`) in the document's unit.
fn pos(d: &Doc, at: usize) -> usize {
    let n = d.len_in(Unit::Char);
    d.convert(at % (n + 1), Unit::Char, d.options().unit)
        .expect("a char position converts")
}

/// A range of chars in the document's unit.
fn range(d: &Doc, at: usize, len: usize) -> std::ops::Range<usize> {
    let n = d.len_in(Unit::Char);
    let a = at % (n + 1);
    let b = (a + len).min(n);
    let u = d.options().unit;
    d.convert(a, Unit::Char, u).unwrap()..d.convert(b, Unit::Char, u).unwrap()
}

fn marks_of(m: u8) -> InsertMarks<'static> {
    static BOLD: [(&str, Value); 1] = [("bold", Value::Bool(true))];
    static TWO: [(&str, Value); 2] = [("comment", Value::Int(7)), ("link", Value::Bool(true))];
    static NONE: [(&str, Value); 0] = [];
    match m % 4 {
        0 => InsertMarks::Inherit,
        1 => InsertMarks::Exact(&NONE),
        2 => InsertMarks::Exact(&BOLD),
        _ => InsertMarks::Exact(&TWO),
    }
}

fn fields_of(f: u8) -> Vec<(&'static str, Value)> {
    (0..FIELD_KEYS.len())
        .filter(|k| f & (1 << k) != 0)
        .map(|k| (FIELD_KEYS[k], value(f.wrapping_add(k as u8))))
        .collect()
}

fn embed_pick(d: &Doc, k: u16) -> Option<Id> {
    let n = d.embed_count();
    if n == 0 {
        return None;
    }
    d.nth_embed(usize::from(k) % n).map(|(id, _)| id)
}

/// What an edit did: refused (and changed nothing), done, or done in part.
#[derive(Debug)]
pub enum Outcome {
    Done,
    Refused(Error),
    Partly,
}

fn one<T>(r: Result<T, Error>) -> Outcome {
    match r {
        Ok(_) => Outcome::Done,
        Err(e) => Outcome::Refused(e),
    }
}

/// Carries `e` out in `t`.
pub fn apply(t: &mut Transaction<'_>, e: &Edit) -> Outcome {
    match e {
        Edit::Insert { at, text, marks } => {
            let p = pos(t.doc(), (*at).into());
            one(t.insert(p, TEXTS[*text as usize % TEXTS.len()], marks_of(*marks)))
        }
        Edit::Embed { at, fields, marks } => {
            let p = pos(t.doc(), (*at).into());
            one(t.insert_embed(p, &fields_of(*fields), marks_of(*marks)))
        }
        Edit::Head { at, fields, marks } => {
            let p = pos(t.doc(), (*at).into());
            one(t.insert_head(p, &fields_of(*fields), marks_of(*marks)))
        }
        Edit::After { elem, kind, text } => {
            let d = t.doc();
            let k = usize::from(*elem / 4);
            let heads = d.sections();
            let len = d.len();
            let after = match elem % 4 {
                1 if !heads.is_empty() => Some(heads[k % heads.len()]),
                2 if !heads.is_empty() => d.section_end(heads[k % heads.len()]).ok(),
                3 if len > 0 => d.elem_at(k % len).ok(),
                _ => None,
            };
            match kind % 3 {
                0 => {
                    one(t.insert_after(after, TEXTS[*text as usize % TEXTS.len()], marks_of(*text)))
                }
                1 => one(t.insert_embed_after(after, &fields_of(*text), marks_of(*text))),
                _ => one(t.insert_head_after(after, &fields_of(*text), marks_of(*text))),
            }
        }
        Edit::Copy {
            from,
            len,
            to,
            delete,
        } => {
            // The text chunks, one picked, a run of its characters.
            let d = t.doc();
            let texts: Vec<(Id, String)> = d
                .chunks()
                .filter_map(|c| match c {
                    Chunk::Text { first, text, .. } => Some((first, text.to_string())),
                    Chunk::Embed { .. } => None,
                })
                .collect();
            if texts.is_empty() {
                return Outcome::Done;
            }
            let (first, text) = &texts[usize::from(*from) % texts.len()];
            let chars: Vec<char> = text.chars().collect();
            let a = usize::from(*from / 7) % chars.len();
            let n = (usize::from(*len % 8) + 1).min(chars.len() - a);
            let copied: String = chars[a..a + n].iter().collect();
            let src = Id::new(first.peer, first.counter + a as u64);
            let p = pos(d, (*to).into());
            if let Err(e) = t.insert_copy(
                p,
                &copied,
                InsertMarks::Inherit,
                &[IdRange::new(src, n as u64)],
            ) {
                return Outcome::Refused(e);
            }
            if *delete {
                // Where it was, element by element (the copy may have gone inside it).
                let unit = t.doc().options().unit;
                for (k, c) in chars[a..a + n].iter().enumerate() {
                    let id = Id::new(src.peer, src.counter + k as u64);
                    if let Some(pl) = t.doc().position_of(id)
                        && pl.visible
                    {
                        let w = match unit {
                            Unit::Utf8 => c.len_utf8(),
                            Unit::Utf16 => c.len_utf16(),
                            Unit::Char => 1,
                        };
                        t.delete(pl.pos..pl.pos + w)
                            .expect("a visible character deletes");
                    }
                }
            }
            Outcome::Partly
        }
        Edit::EmbedCopy { from, to, delete } => {
            let d = t.doc();
            let Some(src) = embed_pick(d, *from) else {
                return Outcome::Done;
            };
            let fields = d.fields(src);
            let f: Vec<(&str, Value)> = fields.iter().map(|(k, v)| (&**k, v.clone())).collect();
            let p = pos(d, (*to).into());
            if let Err(e) = t.insert_embed_copy(p, &f, InsertMarks::Inherit, src) {
                return Outcome::Refused(e);
            }
            if *delete
                && let Some(pl) = t.doc().position_of(src)
                && pl.visible
            {
                t.delete(pl.pos..pl.pos + 1)
                    .expect("a visible embed deletes");
            }
            Outcome::Partly
        }
        Edit::Delete { at, len } => {
            let r = range(t.doc(), (*at).into(), usize::from(*len % 12) + 1);
            one(t.delete(r))
        }
        Edit::Mark {
            at,
            len,
            key,
            value: v,
        } => {
            let r = range(t.doc(), (*at).into(), usize::from(*len % 16) + 1);
            one(t.mark(r, MARK_KEYS[*key as usize % MARK_KEYS.len()], value(*v)))
        }
        Edit::Field {
            embed,
            key,
            value: v,
        } => match embed_pick(t.doc(), *embed) {
            None => Outcome::Done,
            Some(id) => {
                one(t.set_field(id, FIELD_KEYS[*key as usize % FIELD_KEYS.len()], value(*v)))
            }
        },
        Edit::Fields {
            embed,
            keys,
            value: v,
        } => match embed_pick(t.doc(), *embed) {
            None => Outcome::Done,
            Some(id) => {
                let f: Vec<(&str, Value)> = (0..FIELD_KEYS.len())
                    .filter(|k| keys & (1 << k) != 0)
                    .map(|k| (FIELD_KEYS[k], value(v.wrapping_add(k as u8))))
                    .collect();
                one(t.set_fields(id, &f))
            }
        },
        Edit::Map { map, key, value: v } => one(t.map_set(
            MAPS[*map as usize % MAPS.len()],
            MAP_KEYS[*key as usize % MAP_KEYS.len()],
            value(*v),
        )),
        Edit::MapAll {
            map,
            keys,
            value: v,
        } => {
            let e: Vec<(&str, Value)> = (0..MAP_KEYS.len())
                .filter(|k| keys & (1 << k) != 0)
                .map(|k| (MAP_KEYS[k], value(v.wrapping_add(k as u8))))
                .collect();
            one(t.map_set_all(MAPS[*map as usize % MAPS.len()], &e))
        }
        Edit::Move { heads, to } => {
            let all = t.doc().sections();
            if all.is_empty() {
                return Outcome::Done;
            }
            let mut hs: Vec<Id> = Vec::new();
            for h in heads.iter().take(8) {
                let h = all[usize::from(*h) % all.len()];
                if !hs.contains(&h) {
                    hs.push(h);
                }
            }
            let k = usize::from(*to) % (all.len() + 1);
            let dest = if k == all.len() {
                Destination::End
            } else {
                Destination::Before(all[k])
            };
            one(t.move_sections(&hs, dest))
        }
        Edit::Heads { at, n } => {
            let p = pos(t.doc(), (*at).into());
            for k in 0..usize::from(*n % 100) + 1 {
                if let Err(e) = t.insert_head(p, &fields_of(k as u8), InsertMarks::Exact(&[])) {
                    return if k == 0 {
                        Outcome::Refused(e)
                    } else {
                        Outcome::Partly
                    };
                }
            }
            Outcome::Done
        }
        Edit::Moves { n, to, first } => {
            // One section after another, each into the gap before `to` (or the end): before the
            // one moved last (each new position before the last), or after it.
            let all = t.doc().sections();
            if all.len() < 2 {
                return Outcome::Done;
            }
            let k = usize::from(*to) % (all.len() + 1);
            let mut dest = if k == all.len() {
                Destination::End
            } else {
                Destination::Before(all[k])
            };
            let mut done = 0;
            for (i, h) in all.iter().enumerate().take(usize::from(*n % 80) + 1) {
                if i == k {
                    continue;
                }
                if t.move_sections(&[*h], dest).is_ok() {
                    done += 1;
                    if *first {
                        dest = Destination::Before(*h);
                    }
                }
            }
            if done == 0 {
                Outcome::Done
            } else {
                Outcome::Partly
            }
        }
        Edit::MoveMany { every, to } => {
            let all = t.doc().sections();
            if all.is_empty() {
                return Outcome::Done;
            }
            let k = usize::from(*to) % (all.len() + 1);
            let dest = if k == all.len() {
                Destination::End
            } else {
                Destination::Before(all[k])
            };
            let hs: Vec<Id> = all
                .iter()
                .enumerate()
                .filter(|(i, _)| *i != k && i.is_multiple_of(usize::from(*every % 3) + 1))
                .map(|(_, h)| *h)
                .collect();
            one(t.move_sections(&hs, dest))
        }
        Edit::Marks { at, n, key } => {
            let key = MARK_KEYS[*key as usize % MARK_KEYS.len()];
            let mut done = 0;
            for j in 0..usize::from(*n % 64) + 1 {
                let r = range(t.doc(), usize::from(*at) + j, 1);
                if t.mark(r, key, Value::Int(j as i64)).is_ok() {
                    done += 1;
                }
            }
            if done == 0 {
                Outcome::Done
            } else {
                Outcome::Partly
            }
        }
    }
}

/// The read API of `d` at picked places, each answer held against another way to the same.
pub fn query(d: &Doc, a: u16, b: u16) {
    let unit = d.options().unit;
    let len = d.len();
    let n = d.len_in(Unit::Char);
    assert_eq!(d.len_in(unit), len, "len_in its unit is not len");
    assert_eq!(d.is_empty(), len == 0);
    let (pa, pb) = (pos(d, a.into()), pos(d, b.into()));
    let (lo, hi) = (pa.min(pb), pa.max(pb));
    // A range's chunks hold its units.
    let chunks = d
        .chunks_in(lo..hi)
        .expect("a range of char positions reads");
    let mut units = 0;
    for c in &chunks {
        units += match c {
            Chunk::Text { text, .. } => match unit {
                Unit::Utf8 => text.len(),
                Unit::Utf16 => text.encode_utf16().count(),
                Unit::Char => text.chars().count(),
            },
            Chunk::Embed { .. } => 1,
        };
    }
    assert_eq!(units, hi - lo, "chunks_in holds other units than its range");
    // An element at a position is placed there; its marks are the position's.
    if lo < len {
        let e = d
            .elem_at(lo)
            .expect("an element at a position before the end");
        let pl = d.position_of(e).expect("an element is placed");
        assert!(
            pl.visible && pl.inserted && pl.pos == lo,
            "elem_at and position_of differ: {pl:?} at {lo}"
        );
        let m = d.marks_at(lo).expect("marks at a position before the end");
        let first = d
            .chunks_in(lo..lo + 1)
            .ok()
            .and_then(|c| c.into_iter().next());
        if let Some(Chunk::Text { marks, .. } | Chunk::Embed { marks, .. }) = first {
            let x: Vec<_> = m.iter().collect();
            let y: Vec<_> = marks.iter().collect();
            assert_eq!(
                format!("{x:?}"),
                format!("{y:?}"),
                "marks_at and chunks_in differ"
            );
        }
        assert!(d.section_of(e).is_some(), "an element in no section");
        let embed = d.is_embed(e).expect("an element is an embed or not");
        if embed {
            let r = d.embed_rank(e).expect("an embed has a rank");
            assert_eq!(
                d.nth_embed(r).map(|x| x.0),
                Some(e),
                "embed_rank and nth_embed differ"
            );
            for (k, v) in d.fields(e) {
                assert_eq!(d.field(e, &k), Some(v), "field and fields differ");
                let _ = d.field_source(e, &k);
            }
        }
    } else {
        assert!(d.elem_at(lo).is_err() && d.marks_at(lo).is_err());
    }
    // Positions convert there and back.
    let c = d
        .convert(lo, unit, Unit::Char)
        .expect("a char boundary converts");
    assert!(c <= n);
    assert_eq!(
        d.convert(c, Unit::Char, unit),
        Ok(lo),
        "a position converts back elsewhere"
    );
    // Embeds: counted, ranked, before a position.
    let ec = d.embed_count();
    assert!(d.embeds_before(lo) <= ec);
    assert!(d.embeds_before(lo) <= d.embeds_before(hi));
    if let Some((e, p)) = d.embed_before(hi) {
        assert!(p < hi.max(1) && d.is_embed(e) == Some(true));
    }
    if ec > 0 {
        let (e, p) = d
            .nth_embed(usize::from(a) % ec)
            .expect("an embed of the count");
        assert_eq!(d.position_of(e).map(|x| x.pos), Some(p));
    }
    for key in FIELD_KEYS {
        for e in d.embeds_with_field(key).iter().take(4) {
            assert_eq!(
                d.is_embed(*e),
                Some(true),
                "embeds_with_field names what is no embed"
            );
        }
    }
    let _ = d.plain_embeds();
    // Maps.
    for name in d.map_names() {
        for (k, v) in d.map_entries(&name) {
            assert_eq!(
                d.map_get(&name, &k),
                Some(v),
                "map_get and map_entries differ"
            );
            let _ = (d.map_source(&name, &k), d.map_choices(&name, &k));
        }
        let _ = d.map_writers(&name);
    }
    // Sections.
    let heads = d.sections();
    for (i, h) in heads.iter().enumerate() {
        assert_eq!(d.is_head(*h), Some(true), "a section's head is no head");
        assert_eq!(
            d.section_of(*h),
            Some(Some(*h)),
            "a head is in another section"
        );
        let end = d.section_end(*h).expect("a section has an end");
        assert_eq!(
            d.section_of(end),
            Some(Some(*h)),
            "a section's end is in another section"
        );
        let _ = d.derived_from(*h);
        if i == usize::from(b) % heads.len().max(1) {
            assert_eq!(
                d.next_section(Some(*h)),
                heads.get(i + 1).copied(),
                "next_section is not the next section"
            );
        }
    }
    assert_eq!(
        d.next_section(None),
        heads.first().copied(),
        "the first section"
    );
    let _ = (
        d.stats(),
        d.pending(),
        d.lamport(),
        d.can_undo(),
        d.can_redo(),
        d.has_open_group(),
    );
}

/// A check of a whole replica.
type Check = fn(&Doc) -> Result<(), String>;

/// A plan carried out: the replicas, what each sent, and the checks.
pub struct Run {
    pub docs: Vec<Doc>,
    pub mirrors: Vec<Vec<u32>>,
    /// Updates sent: who sent it, and the bytes.
    pub outbox: Vec<(usize, Vec<u8>)>,
    last_sent: Vec<VersionVector>,
    versions: Vec<Vec<VersionVector>>,
    cursors: Vec<(usize, Cursor)>,
    check: bool,
    /// Steps checked so far.
    checks: u64,
}

/// Steps a plan carries out at most (the fuzzer's inputs stay quick).
pub const MAX_STEPS: usize = 96;

impl Run {
    pub fn new(replicas: &[Config; 3], check: bool) -> Run {
        let docs: Vec<Doc> = replicas
            .iter()
            .enumerate()
            .map(|(i, c)| {
                Doc::new(
                    PeerId::new(peer_of(c, i)).unwrap(),
                    crate::doc_id(),
                    options(c),
                )
            })
            .collect();
        Run {
            mirrors: vec![Vec::new(); 3],
            outbox: Vec::new(),
            last_sent: vec![VersionVector::new(); 3],
            versions: vec![Vec::new(); 3],
            cursors: Vec::new(),
            docs,
            check,
            checks: 0,
        }
    }

    /// Carries out a whole plan (checking every step and the end when `check`).
    pub fn plan(plan: &Plan, check: bool) -> Run {
        let mut run = Run::new(&plan.replicas, check);
        // `IW_FUZZ_TRACE`: every step and what each replica shows after it (a replay).
        let trace = std::env::var_os("IW_FUZZ_TRACE").is_some();
        if trace {
            eprintln!("{:?}", plan.replicas);
        }
        for s in plan.steps.iter().take(MAX_STEPS) {
            if trace {
                eprintln!("{s:?}");
            }
            run.step(s);
            if trace {
                for (i, d) in run.docs.iter().enumerate() {
                    eprintln!("    r{i} {:?} {:?}", d.text(), d.sections());
                }
            }
        }
        if check {
            run.finish();
        }
        run
    }

    fn after(&mut self, r: usize) {
        if !self.check {
            self.docs[r].take_changes();
            return;
        }
        self.checks += 1;
        let d = &mut self.docs[r];
        // The invariants after every step while the replica is small, every eighth step once it
        // is large (they take time in proportion to it, and a large one is reached by many
        // steps); always at the end.
        if (d.stats().elements <= 512 || self.checks.is_multiple_of(8))
            && let Err(e) = d.check_invariants()
        {
            panic!("replica {r}: {e}");
        }
        if let Err(e) = check::follow(&mut self.mirrors[r], d) {
            panic!("replica {r}: {e}");
        }
        let len = d.len();
        for (i, c) in &self.cursors {
            if *i == r
                && let Some(p) = d.resolve(c)
            {
                assert!(p <= len, "a cursor resolves to {p} past {len}");
            }
        }
    }

    fn import(&mut self, to: usize, bytes: &[&[u8]]) {
        let d = &mut self.docs[to];
        let n: usize = bytes.iter().map(|b| b.len()).sum();
        let r = if self.check {
            check::import(d, &mut self.mirrors[to], n, |d| {
                if bytes.len() == 1 {
                    d.import(bytes[0])
                } else {
                    d.import_batch(bytes)
                }
            })
        } else if bytes.len() == 1 {
            d.import(bytes[0])
        } else {
            d.import_batch(bytes)
        };
        if let Err(e) = r {
            panic!("replica {to} refused an honest update: {e}");
        }
    }

    pub fn step(&mut self, s: &Step) {
        match s {
            Step::Edit { r, edit, close } => {
                let r = usize::from(*r % 3);
                let before = self.check.then(|| check::full(&self.docs[r]));
                let out = {
                    let mut t = self.docs[r].transact();
                    apply(&mut t, edit)
                };
                if let (Outcome::Refused(e), Some(before)) = (&out, before) {
                    assert_eq!(
                        check::full(&self.docs[r]),
                        before,
                        "a refused edit ({e}) changed the replica"
                    );
                }
                if *close {
                    self.docs[r].close_group();
                }
                self.after(r);
            }
            Step::Txn {
                r,
                edits,
                abort,
                close,
            } => {
                let r = usize::from(*r % 3);
                let before = self.check.then(|| check::full(&self.docs[r]));
                {
                    let mut t = self.docs[r].transact();
                    for e in edits.iter().take(8) {
                        apply(&mut t, e);
                    }
                    if *abort {
                        t.abort();
                    }
                }
                if *abort && let Some(before) = before {
                    assert_eq!(
                        check::full(&self.docs[r]),
                        before,
                        "an aborted transaction changed the replica"
                    );
                }
                if *close {
                    self.docs[r].close_group();
                }
                self.after(r);
            }
            Step::Undo { r, keep } => {
                let r = usize::from(*r % 3);
                let d = &mut self.docs[r];
                let res = if *keep {
                    d.undo_keeping(|_, map, _| map == "comments")
                } else {
                    d.undo()
                };
                res.expect("an undo is not refused");
                self.after(r);
            }
            Step::Redo { r } => {
                let r = usize::from(*r % 3);
                self.docs[r].redo().expect("a redo is not refused");
                self.after(r);
            }
            Step::Close { r, as_step } => {
                let r = usize::from(*r % 3);
                if *as_step {
                    self.docs[r].close_group_as_step();
                } else {
                    self.docs[r].close_group();
                }
                self.after(r);
            }
            Step::Group { r, how } if *how >= 250 => {
                self.crossing(usize::from(*r % 3), *how - 250);
            }
            Step::Group { r, how } => {
                let r = usize::from(*r % 3);
                let d = &mut self.docs[r];
                match how % 5 {
                    0 => d.join_group(),
                    1 => d.discard_group(),
                    2 => d.clear_undo(),
                    3 => d.clear_redo(),
                    _ => {
                        let other = match d.options().redo_deletion {
                            RedoDeletion::Repeat => RedoDeletion::LeaveRestored,
                            RedoDeletion::LeaveRestored => RedoDeletion::Repeat,
                        };
                        d.set_redo_deletion(other);
                    }
                }
                self.after(r);
            }
            Step::Send { r } => {
                let r = usize::from(*r % 3);
                self.send(r);
            }
            Step::Deliver { to, pick, strict } => {
                if self.outbox.is_empty() {
                    return;
                }
                let to = usize::from(*to % 3);
                let u = self.outbox[usize::from(*pick) % self.outbox.len()]
                    .1
                    .clone();
                if *strict {
                    // As a server takes it: refused whole when anything of it would wait.
                    let d = &mut self.docs[to];
                    let before = d.pending().ops;
                    let r = if self.check {
                        check::import(d, &mut self.mirrors[to], u.len(), |d| {
                            d.import_with(&u, ImportPolicy::RejectIfPending)
                        })
                    } else {
                        d.import_with(&u, ImportPolicy::RejectIfPending)
                    };
                    match r {
                        Ok(imported) => {
                            if self.check {
                                check::nothing_waits(d, before, &imported);
                            }
                        }
                        Err(Error::WouldWait { .. }) => {}
                        Err(e) => panic!("replica {to} refused an honest update: {e}"),
                    }
                } else {
                    self.import(to, &[&u]);
                }
                self.after(to);
            }
            Step::Batch { to, picks } => {
                if self.outbox.is_empty() || picks.is_empty() {
                    return;
                }
                let to = usize::from(*to % 3);
                let us: Vec<Vec<u8>> = picks
                    .iter()
                    .take(6)
                    .map(|p| self.outbox[usize::from(*p) % self.outbox.len()].1.clone())
                    .collect();
                let refs: Vec<&[u8]> = us.iter().map(|u| &u[..]).collect();
                self.import(to, &refs);
                self.after(to);
            }
            Step::Sync { to, from, older } => {
                let (to, from) = (usize::from(*to % 3), usize::from(*from % 3));
                if to == from {
                    return;
                }
                let since = if *older == 0 || self.versions[to].is_empty() {
                    self.docs[to].version()
                } else {
                    let v = &self.versions[to];
                    v[usize::from(*older) % v.len()].clone()
                };
                let u = self.docs[from].export_since(&since);
                self.import(to, &[&u]);
                let v = self.docs[to].version();
                let vs = &mut self.versions[to];
                vs.push(v);
                if vs.len() > 8 {
                    vs.remove(0);
                }
                self.after(to);
            }
            Step::Reload { r, unit } => {
                let r = usize::from(*r % 3);
                let d = &self.docs[r];
                let s = d.snapshot();
                if self.check {
                    assert_eq!(d.snapshot_job()(), s, "a snapshot job writes other bytes");
                }
                let mut o = d.options().clone();
                if *unit % 4 != 3 {
                    o.unit = unit_of(*unit);
                }
                let peer = d.peer();
                let l = Doc::from_snapshot(peer, o, &s)
                    .unwrap_or_else(|e| panic!("replica {r}'s snapshot is refused: {e}"));
                if self.check {
                    check::same(&l, &self.docs[r], "a reload shows another document");
                }
                self.docs[r] = l;
                self.mirrors[r] = check::units(&self.docs[r]);
                self.after(r);
            }
            Step::Cursor { r, at, after } => {
                let r = usize::from(*r % 3);
                let d = &self.docs[r];
                let p = pos(d, (*at).into());
                let assoc = if *after { Assoc::After } else { Assoc::Before };
                let c = d.cursor(p, assoc).expect("a cursor at a char position");
                if self.check {
                    assert_eq!(d.resolve(&c), Some(p), "a new cursor resolves elsewhere");
                }
                if self.cursors.len() < 16 {
                    self.cursors.push((r, c));
                }
            }
            Step::Query { r, a, b } => {
                if self.check {
                    query(&self.docs[usize::from(*r % 3)], *a, *b);
                }
            }
            Step::Look { r } => {
                let r = usize::from(*r % 3);
                let check = self.check;
                let d = &mut self.docs[r];
                let before = check.then(|| check::full(d));
                d.read_without_open_group(|d| {
                    // What a reader sees of it holds together (the engine's own invariants
                    // count the open group in: it is only turned off for the reading).
                    if check {
                        assert_eq!(check::units(d).len(), d.len(), "without its open group");
                        query(d, 31 * r as u16, 7);
                    }
                    check::shown(d)
                });
                if let Some(before) = before {
                    assert_eq!(
                        check::full(&self.docs[r]),
                        before,
                        "read_without_open_group changed the replica"
                    );
                }
                self.after(r);
            }
        }
    }

    /// What `from` has that `to` lacks, imported (checked as every import).
    fn sync(&mut self, to: usize, from: usize) {
        let u = self.docs[from].export_since(&self.docs[to].version());
        self.import(to, &[&u]);
        self.after(to);
    }

    /// Replica `a` writes registers together (a map's entries, or an embed's fields: the first
    /// leads, the others are its parameters), `b` changes the one that leads them, seeing `a`'s
    /// change or not, and both undo, in either order, then maybe redo: an undo that leaves a
    /// register to another's change leaves its parameters with it, and that other's undo puts
    /// them back (the registers an undo repairs, which random steps seldom reach). `how` (0 to
    /// 5): whether `b` saw `a`'s change, who undoes first, and maps or fields.
    fn crossing(&mut self, a: usize, how: u8) {
        let b = (a + 1) % 3;
        let fields = how >= 4;
        let embed = if fields {
            self.sync(b, a);
            match embed_pick(&self.docs[a], u16::from(how)) {
                Some(e) if self.docs[b].is_embed(e) == Some(true) => Some(e),
                _ => return,
            }
        } else {
            None
        };
        let lead = ("kind", Value::Int(i64::from(how) + 1));
        let param = ("level", Value::Int(i64::from(how) + 2));
        // What they show before: a change of `a`'s of its own, a step of its own.
        {
            let mut t = self.docs[a].transact();
            let was = [("kind", Value::Int(0)), ("level", Value::Int(0))];
            let _ = match embed {
                Some(e) => t.set_fields(e, &was),
                None => t.map_set_all("comments", &was),
            };
        }
        self.docs[a].close_group();
        self.after(a);
        {
            let mut t = self.docs[a].transact();
            let _ = match embed {
                Some(e) => t.set_fields(e, &[lead.clone(), param]),
                None => t.map_set_all("comments", &[lead.clone(), param]),
            };
        }
        self.docs[a].close_group();
        self.after(a);
        if how & 1 == 0 {
            self.sync(b, a);
        }
        {
            let mut t = self.docs[b].transact();
            let v = Value::Str("other".into());
            let _ = match embed {
                Some(e) => t.set_field(e, lead.0, v),
                None => t.map_set("comments", lead.0, v),
            };
        }
        self.docs[b].close_group();
        self.after(b);
        self.sync(a, b);
        self.sync(b, a);
        let (first, second) = if how & 2 == 0 { (a, b) } else { (b, a) };
        for r in [first, second] {
            self.docs[r].undo().expect("an undo is not refused");
            self.after(r);
            self.sync(a, b);
            self.sync(b, a);
        }
        if how.is_multiple_of(3) {
            for r in [second, first] {
                self.docs[r].redo().expect("a redo is not refused");
                self.after(r);
                self.sync(a, b);
                self.sync(b, a);
            }
        }
    }

    /// What replica `r` made since it last sent, into the outbox.
    pub fn send(&mut self, r: usize) {
        let v = self.docs[r].version();
        if v == self.last_sent[r] {
            return;
        }
        let u = self.docs[r].export_since(&self.last_sent[r]);
        if self.check {
            let job = self.docs[r].export_job(&self.last_sent[r]);
            assert_eq!(
                job(),
                u,
                "an export job writes other bytes than export_since"
            );
        }
        self.last_sent[r] = v;
        self.outbox.push((r, u));
    }

    /// Everyone gets everything (an honest update is never refused).
    pub fn sync_all(&mut self) {
        for _ in 0..2 {
            for to in 0..3 {
                for from in 0..3 {
                    if to != from {
                        let u = self.docs[from].export_since(&self.docs[to].version());
                        self.import(to, &[&u]);
                        self.after(to);
                    }
                }
            }
        }
    }

    /// Everyone gets everything (an honest update is never refused); then every replica shows
    /// the same, by every check there is, and loads back from its snapshot.
    pub fn finish(&mut self) {
        self.sync_all();
        for (i, d) in self.docs.iter().enumerate() {
            assert_eq!(
                d.pending().ops,
                0,
                "replica {i} waits after everyone has everything"
            );
            let checks: [Check; 4] = [
                Doc::check_invariants,
                Doc::check_marks_naively,
                Doc::check_copies_naively,
                Doc::check_reads_naively,
            ];
            // The naive check of marks takes the elements times the mark operations: on the
            // replicas the fuzzer makes large it would be most of an input's time.
            let st = d.stats();
            let naive_marks = st.elements as usize * st.mark_ops <= 200_000;
            for (k, check) in checks.iter().enumerate() {
                if (k != 1 || naive_marks)
                    && let Err(e) = check(d)
                {
                    panic!("replica {i} at the end: {e}");
                }
            }
            check::same(d, &self.docs[0], "replicas differ at the end");
            check::roundtrip(d);
        }
    }
}

impl Run {
    /// The honest session of the first six bytes of a `mutated_session` input: a seed (four
    /// bytes), its steps (4 to 51), then who receives and how (read by the target).
    pub fn of_head(head: &[u8; 6]) -> Run {
        let seed = u64::from(u32::from_le_bytes([head[0], head[1], head[2], head[3]]));
        let steps = usize::from(head[4] % 48) + 4;
        Run::plan(&Plan::random(seed, steps), false)
    }
}

impl Plan {
    /// An honest plan made at random from `seed`: `steps` steps, most of them edits, sent
    /// often.
    pub fn random(seed: u64, steps: usize) -> Plan {
        let mut g = Rng::new(seed);
        let mut cfg = || Config {
            unit: g.byte(),
            rules: g.byte(),
            peer: 0,
            undo: if g.chance(0.7) { 0 } else { g.byte() },
            leave_restored: g.chance(0.3),
        };
        let mut replicas = [cfg(), cfg(), cfg()];
        let peer = g.byte();
        for c in &mut replicas {
            c.peer = peer;
        }
        let mut s = Vec::with_capacity(steps);
        for _ in 0..steps {
            let r = g.byte();
            let step = match g.below(20) {
                0..=8 => Step::Edit {
                    r,
                    edit: random_edit(&mut g),
                    close: g.chance(0.6),
                },
                9 => Step::Txn {
                    r,
                    edits: (0..g.below(4) + 1).map(|_| random_edit(&mut g)).collect(),
                    abort: g.chance(0.3),
                    close: g.chance(0.6),
                },
                10 | 11 => Step::Undo {
                    r,
                    keep: g.chance(0.2),
                },
                12 => Step::Redo { r },
                13 => Step::Close {
                    r,
                    as_step: g.chance(0.3),
                },
                14 => Step::Deliver {
                    to: g.byte(),
                    pick: g.word(),
                    strict: g.chance(0.2),
                },
                15 => Step::Sync {
                    to: g.byte(),
                    from: g.byte(),
                    older: if g.chance(0.5) { 0 } else { g.byte() },
                },
                16 => Step::Reload { r, unit: g.byte() },
                17 => Step::Batch {
                    to: g.byte(),
                    picks: (0..g.below(4) + 1).map(|_| g.word()).collect(),
                },
                18 => Step::Group { r, how: g.byte() },
                _ => Step::Send { r },
            };
            s.push(step);
            if g.chance(0.1) {
                s.push(Step::Query {
                    r: g.byte(),
                    a: g.word(),
                    b: g.word(),
                });
            }
            if g.chance(0.05) {
                s.push(Step::Look { r: g.byte() });
            }
            // Sent often, so that there are many updates to deliver.
            if g.chance(0.5) {
                s.push(Step::Send { r });
            }
        }
        Plan { replicas, steps: s }
    }
}

fn random_edit(g: &mut Rng) -> Edit {
    match g.below(16) {
        0..=3 => Edit::Insert {
            at: g.word(),
            text: g.byte(),
            marks: g.byte(),
        },
        4 => Edit::Embed {
            at: g.word(),
            fields: g.byte(),
            marks: g.byte(),
        },
        5 => Edit::Head {
            at: g.word(),
            fields: g.byte(),
            marks: g.byte(),
        },
        6 => Edit::After {
            elem: g.word(),
            kind: g.byte(),
            text: g.byte(),
        },
        7 => Edit::Copy {
            from: g.word(),
            len: g.byte(),
            to: g.word(),
            delete: g.chance(0.7),
        },
        8 => Edit::EmbedCopy {
            from: g.word(),
            to: g.word(),
            delete: g.chance(0.7),
        },
        9 | 10 => Edit::Delete {
            at: g.word(),
            len: g.byte(),
        },
        11 if g.chance(0.05) => Edit::Marks {
            at: g.word(),
            n: g.byte(),
            key: g.byte(),
        },
        11 => Edit::Mark {
            at: g.word(),
            len: g.byte(),
            key: g.byte(),
            value: g.byte(),
        },
        12 => {
            if g.chance(0.5) {
                Edit::Field {
                    embed: g.word(),
                    key: g.byte(),
                    value: g.byte(),
                }
            } else {
                Edit::Fields {
                    embed: g.word(),
                    keys: g.byte(),
                    value: g.byte(),
                }
            }
        }
        13 => {
            if g.chance(0.5) {
                Edit::Map {
                    map: g.byte(),
                    key: g.byte(),
                    value: g.byte(),
                }
            } else {
                Edit::MapAll {
                    map: g.byte(),
                    keys: g.byte(),
                    value: g.byte(),
                }
            }
        }
        14 if g.chance(0.1) => Edit::Heads {
            at: g.word(),
            n: g.byte(),
        },
        14 if g.chance(0.1) => Edit::Moves {
            n: g.byte(),
            to: g.word(),
            first: g.chance(0.5),
        },
        14 if g.chance(0.05) => Edit::MoveMany {
            every: g.byte(),
            to: g.word(),
        },

        _ => Edit::Move {
            heads: (0..g.below(3) + 1).map(|_| g.word()).collect(),
            to: g.word(),
        },
    }
}
