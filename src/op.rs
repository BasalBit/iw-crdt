//! Operations as the op log keeps them and the wire carries them.

use std::sync::{Arc, OnceLock};

use crate::id::{Id, IdRange, PeerId, Stamp};
use crate::value::{Expand, Reach, Value};

/// Key and value pairs sorted by key, keys distinct: the explicit marks of an
/// insertion (no `Null` among them), the fields of a new embed.
pub(crate) type Pairs = Arc<[(Arc<str>, Value)]>;

/// A version vector inside an operation: the other peers only, sorted by peer.
/// In a mark operation the writer's version; in an insertion the marks its
/// writer had: for each peer one past its last mark operation integrated
/// (which is all that ever asks for an insertion's past).
pub(crate) type Vv = Arc<[(PeerId, u64)]>;

/// No pairs (one allocation for all of them).
pub(crate) fn no_pairs() -> Pairs {
    static NONE: OnceLock<Pairs> = OnceLock::new();
    NONE.get_or_init(|| Vec::new().into()).clone()
}

/// What the elements of an insertion copy, run by run (sorted by `at`, disjoint, inside
/// the insertion): elements `at .. at + len` of the insertion are copies of the elements
/// `of.counter .. of.counter + len` of peer `of.peer` (DESIGN.md, "Copies").
pub(crate) type Copies = Arc<[CopyRun]>;

/// One run of copies of an insertion.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct CopyRun {
    /// The first copy, as an offset in the insertion.
    pub at: u64,
    /// How many.
    pub len: u64,
    /// The first source.
    pub of: Id,
}

/// No copies (one allocation for all of them).
pub(crate) fn no_copies() -> Copies {
    static NONE: OnceLock<Copies> = OnceLock::new();
    NONE.get_or_init(|| Vec::new().into()).clone()
}

/// The runs of `copies` over elements `from .. to` of their insertion, with offsets from
/// `from` (a part of the insertion, as it is cut or compared).
pub(crate) fn copies_within(copies: &[CopyRun], from: u64, to: u64) -> Vec<CopyRun> {
    copies
        .iter()
        .filter_map(|r| {
            let (a, b) = (r.at.max(from), (r.at + r.len).min(to));
            (a < b).then(|| CopyRun {
                at: a - from,
                len: b - a,
                of: Id::new(r.of.peer, r.of.counter + (a - r.at)),
            })
        })
        .collect()
}

/// A version that holds nothing (the same).
pub(crate) fn no_vv() -> Vv {
    static NONE: OnceLock<Vv> = OnceLock::new();
    NONE.get_or_init(|| Vec::new().into()).clone()
}

/// The empty string (the same).
pub(crate) fn no_str() -> Arc<str> {
    no_str_ref().clone()
}

pub(crate) fn no_str_ref() -> &'static Arc<str> {
    static NONE: OnceLock<Arc<str>> = OnceLock::new();
    NONE.get_or_init(|| Arc::from(""))
}

/// Looks up `peer` in a sorted `Vv`.
pub(crate) fn vv_get(vv: &[(PeerId, u64)], peer: PeerId) -> u64 {
    match vv.binary_search_by_key(&peer, |(p, _)| *p) {
        Ok(i) => vv[i].1,
        Err(_) => 0,
    }
}

/// One undo target: this op's peer's counters `counter .. counter + len` get
/// the undo count `count` (odd: off, even: on).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct UndoTarget {
    pub counter: u64,
    pub len: u64,
    pub count: u64,
}

/// What is written to a register.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Write {
    /// A value its writer chose.
    Choice(Value),
    /// A value its writer chose that yields (a field only): it does not stand while a firm write
    /// of its register that its writer had not integrated (`seen`, the writer's version vector
    /// without its own peer) stands. A firm write is a `Choice`, or a `Back` of a `Choice` or of
    /// what the register was before any write.
    /// (`seen` boxed: a write is then 40 bytes, and a field operation fits the operation's body.)
    Yielding { value: Value, seen: Box<Vv> },
    /// What an undo puts back: the value another write (`of`; none: what the
    /// register was before any) gave it. `None`: no value, as never written.
    Back {
        value: Option<Value>,
        of: Option<Id>,
    },
}

impl Write {
    pub fn value(&self) -> Option<&Value> {
        match self {
            Write::Choice(v) | Write::Yielding { value: v, .. } => Some(v),
            Write::Back { value, .. } => value.as_ref(),
        }
    }

    pub fn is_back(&self) -> bool {
        matches!(self, Write::Back { .. })
    }

    pub fn is_yielding(&self) -> bool {
        matches!(self, Write::Yielding { .. })
    }
}

/// What an insertion carries beside its place and its content: mostly nothing, and then one
/// allocation shared by all of them ([`ins`]); consecutive insertions with the same parts share
/// one too (the decoder and the writer keep the last).
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct InsParts {
    /// The mark operations its writer had.
    pub seen: Vv,
    /// The elements' own marks.
    pub marks: Pairs,
    /// Which elements they are copies of (a move).
    pub copies: Copies,
}

/// An insertion's [`InsParts`].
pub(crate) type Ins = Arc<InsParts>;

/// The parts of an insertion: the one shared allocation when all three are empty.
pub(crate) fn ins(seen: Vv, marks: Pairs, copies: Copies) -> Ins {
    if seen.is_empty() && marks.is_empty() && copies.is_empty() {
        static NONE: OnceLock<Ins> = OnceLock::new();
        return NONE
            .get_or_init(|| {
                Arc::new(InsParts {
                    seen: no_vv(),
                    marks: no_pairs(),
                    copies: no_copies(),
                })
            })
            .clone();
    }
    Arc::new(InsParts {
        seen,
        marks,
        copies,
    })
}

/// The same parts as `last` when they are equal (one allocation for a run of insertions).
pub(crate) fn ins_like(last: &mut Option<Ins>, made: Ins) -> Ins {
    if let Some(l) = last
        && (Arc::ptr_eq(l, &made) || **l == *made)
    {
        return l.clone();
    }
    *last = Some(made.clone());
    made
}

/// What an embed carries beside its place and its insertion's parts.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct EmbedParts {
    /// Its first fields.
    pub fields: Pairs,
    /// It is the head of a section, whose initial key is these positions and itself
    /// (`sections.rs`); `None`: a plain embed.
    pub head: Option<Prefix>,
}

/// What an operation does. Kept small (the log holds every operation for ever): the rare and
/// large variants are boxed, an insertion's parts are shared ([`InsParts`]).
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Body {
    /// Characters, one element each, inserted between `left` and the element
    /// after it (`right`, which is what the order needs); `rv` is the visible
    /// element after the insertion point at the writer (what marks are decided
    /// by), `ins` the mark operations the writer had, the characters'
    /// own marks and which elements they are copies of (a move).
    Text {
        /// Its characters ([`Op::len`]; kept beside the text, which would be counted in a
        /// time linear in it; a `u32` sits in the room after the variant's tag, so the body is
        /// no larger for it). A text of more than `u32::MAX` characters is refused.
        len: u32,
        left: Option<Id>,
        right: Option<Id>,
        rv: Option<Id>,
        ins: Ins,
        text: Box<str>,
    },
    /// One embedded object with its first fields, and whether it is the head of a section
    /// ([`EmbedParts`]).
    Embed {
        left: Option<Id>,
        right: Option<Id>,
        rv: Option<Id>,
        ins: Ins,
        parts: Box<EmbedParts>,
    },
    /// Elements made invisible (ranges sorted and disjoint).
    Delete {
        targets: Box<[IdRange]>,
        /// FORMAT 4 (tag 17, a deletion again): the deletions of its writer's own (tag 3 or 17)
        /// that this one repeats: a redo deletes anew what its step's deletions deleted, and
        /// names them, so that a link whose cause is one of them still holds. Empty for tag 3.
        repeats: Prefix,
    },
    /// A mark set (or cleared with `Null`): [`SetMark`].
    Mark(Box<SetMark>),
    /// A field of an embedded object written.
    Field {
        target: Id,
        key: Arc<str>,
        write: Write,
    },
    /// An entry of a named map written.
    MapSet {
        map: Arc<str>,
        key: Arc<str>,
        write: Write,
    },
    /// Undo counts of this peer's own earlier operations.
    Undo { targets: Box<[UndoTarget]> },
    /// Sections shown at a place: [`MoveOp`].
    Move(Box<MoveOp>),
    /// What an undo or a redo shows of the key of the section of `head`: the key its choice
    /// `of` gave it (none: its initial key). `write` is that, as the registers keep it.
    KeyBack { head: Id, write: Write },
}

impl Body {
    /// An insertion's parts; `None` for any other operation.
    pub fn ins(&self) -> Option<&InsParts> {
        match self {
            Body::Text { ins, .. } | Body::Embed { ins, .. } => Some(ins),
            _ => None,
        }
    }
}

/// A mark set (or cleared with `Null`) over the elements of a range its
/// writer had, those deleted between the first and the last it saw
/// included (`direct`, sorted and disjoint).
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct SetMark {
    pub key: Arc<str>,
    pub value: Value,
    pub rule: Expand,
    pub reach: Reach,
    pub stops: Arc<str>,
    pub vv: Vv,
    pub direct: Box<[IdRange]>,
}

/// The sections of `heads` shown, in that order, at a place: `heads.len()` positions
/// (this operation's counters) inserted into the positions list of `gap` (a head; none:
/// the end of the list) between `left` and `right` (positions of that list), and for each
/// head a choice of its key: `prefix`, its position, itself (`sections.rs`). The choices
/// keep no copy of their keys: a choice is named by its position, which is enough to tell
/// it from every other (`MOVE_CHOICE`), and its key is made from the move when it is read
/// (`Doc::choice_prefix`), so a move holds its heads and its prefix once, whatever their
/// numbers. `order` is the places of `heads` in the order of their ids ([`head_order`]),
/// so that the place of a head in the move is found by a binary search and not by a scan of
/// every head (a scan for each head is the square of the heads).
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct MoveOp {
    pub heads: Prefix,
    pub prefix: Prefix,
    pub gap: Option<Id>,
    pub left: Option<Id>,
    pub right: Option<Id>,
    pub order: HeadOrder,
    /// FORMAT 4 (tag 16): the places `i` (ascending, `1 <= i < heads.len()`) of the heads
    /// whose choices are **linked** to the head named before them: while such a link is in
    /// force, the head is shown right after the part of that head's text it continues,
    /// wherever that is (`sections.rs`, "Links"). Empty for a move of version 3 (tag 13).
    pub links: Arc<[u32]>,
    /// FORMAT 4 (tag 16): the linked choices (ids of linked places of earlier
    /// moves, none twice) this move **releases**: while this move has effect and is on, each
    /// of them is out of force. A writer names the linked choices it has seen: a release never
    /// takes a link its writer had not heard of. Empty for tag 13.
    pub releases: Prefix,
    /// FORMAT 4 (tag 16): for each linked place (parallel to `links`), its **causes**: what
    /// hid the head when the move was made, each the head itself (its insertion was off) or
    /// a deletion (tag 3 or 17) that was on and named it. A link holds while one of them
    /// still hides the head, or while the head is visible and its place register shows the
    /// linked choice.
    pub causes: Arc<[Prefix]>,
}

/// Positions, or heads: the components of a key but its last, or the heads a move names.
pub(crate) type Prefix = Arc<[Id]>;

/// The places of a move's heads in the order of their ids (`Body::Move`'s `order`).
pub(crate) type HeadOrder = Arc<[usize]>;

/// The places of `heads` (no head twice) in the order of their ids.
pub(crate) fn head_order(heads: &[Id]) -> HeadOrder {
    let mut order: Vec<usize> = (0..heads.len()).collect();
    order.sort_unstable_by_key(|&i| heads[i]);
    order.into()
}

/// The place of `h` among `heads` (`order`: their [`head_order`]).
pub(crate) fn head_place(heads: &[Id], order: &[usize], h: Id) -> Option<usize> {
    order
        .binary_search_by(|&i| heads[i].cmp(&h))
        .ok()
        .map(|j| order[j])
}

/// No links (one allocation for all of them).
pub(crate) fn no_links() -> Arc<[u32]> {
    static NONE: OnceLock<Arc<[u32]>> = OnceLock::new();
    NONE.get_or_init(|| Vec::new().into()).clone()
}

/// No causes (one allocation for all of them).
pub(crate) fn no_causes() -> Arc<[Prefix]> {
    static NONE: OnceLock<Arc<[Prefix]>> = OnceLock::new();
    NONE.get_or_init(|| Vec::new().into()).clone()
}

/// No positions (one allocation for all of them).
pub(crate) fn no_prefix() -> Prefix {
    static NONE: OnceLock<Prefix> = OnceLock::new();
    NONE.get_or_init(|| Vec::new().into()).clone()
}

/// What the place register of a head keeps of a move's choice for it: no value. A choice of a
/// key is told from every other by its id, the position the move made for the head (two choices
/// never give one key: their last positions differ), so its value is made from that id when it
/// is read (`position_value`), and nothing is kept or copied for each head (a move of `k` heads
/// with a prefix of `m` positions holds `k + m` ids, not `k * m`).
pub(crate) static MOVE_CHOICE: Write = Write::Choice(Value::Null);

/// The value of a move's choice of a key: its position, as its peer and counter, little-endian
/// (equal for one choice, different for any two).
pub(crate) fn position_value(id: Id) -> Value {
    let mut b = Vec::with_capacity(16);
    b.extend_from_slice(&id.peer.get().to_le_bytes());
    b.extend_from_slice(&id.counter.to_le_bytes());
    Value::Bytes(b.into())
}

/// What [`Op::weight`] counts for the operation itself: its size in 0.2.0.
const OP_WEIGHT: usize = 200;

/// An operation: its first id, its Lamport time (each element of a text takes
/// one), how many counters it takes, and what it does.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Op {
    pub id: Id,
    pub lamport: u64,
    pub body: Body,
}

impl Op {
    /// How many counters it takes: a text's characters, a move's heads, else one.
    pub fn len(&self) -> u64 {
        match &self.body {
            Body::Text { len, .. } => u64::from(*len),
            Body::Move(m) => m.heads.len() as u64,
            _ => 1,
        }
    }

    pub fn end(&self) -> u64 {
        self.id.counter + self.len()
    }

    pub fn stamp(&self) -> Stamp {
        Stamp {
            lamport: self.lamport,
            peer: self.id.peer,
            counter: self.id.counter,
        }
    }

    /// What it is (the tag of FORMAT.md; an insertion with copies is written with 10
    /// or 11, and is a text or an embed all the same).
    pub fn tag(&self) -> u8 {
        match &self.body {
            Body::Text { .. } => 1,
            Body::Embed { .. } => 2,
            Body::Delete { repeats, .. } => {
                if repeats.is_empty() {
                    3
                } else {
                    17
                }
            }
            Body::Mark(_) => 4,
            Body::Field { write, .. } => {
                if write.is_back() {
                    8
                } else if write.is_yielding() {
                    15
                } else {
                    5
                }
            }
            Body::MapSet { write, .. } => {
                if write.is_back() {
                    9
                } else {
                    6
                }
            }
            Body::Undo { .. } => 7,
            Body::Move(m) => {
                if m.links.is_empty() && m.releases.is_empty() {
                    13
                } else {
                    16
                }
            }
            Body::KeyBack { .. } => 14,
        }
    }

    /// About the bytes it holds in memory: the same wherever it came from (an
    /// update, a snapshot), so what may wait on one replica may wait on one
    /// loaded from its snapshot.
    pub fn weight(&self) -> usize {
        let value = |v: &Value| match v {
            Value::Str(s) => s.len(),
            Value::Bytes(b) => b.len(),
            _ => 0,
        };
        let pairs = |p: &Pairs| -> usize { p.iter().map(|(_, v)| 48 + value(v)).sum() };
        // The operation, and its place among those that wait.
        let held = match &self.body {
            Body::Text { ins, text, .. } => {
                ins.seen.len() * 16 + pairs(&ins.marks) + ins.copies.len() * 32 + text.len()
            }
            Body::Embed { ins, parts, .. } => {
                ins.seen.len() * 16
                    + pairs(&ins.marks)
                    + ins.copies.len() * 32
                    + pairs(&parts.fields)
                    + parts.head.as_ref().map_or(0, |h| h.len() * 16)
            }
            Body::Delete { targets, repeats } => targets.len() * 24 + repeats.len() * 16,
            Body::Mark(m) => value(&m.value) + m.vv.len() * 16 + m.direct.len() * 24,
            Body::Field { write, .. } | Body::MapSet { write, .. } => {
                write.value().map_or(0, value)
                    + match write {
                        Write::Yielding { seen, .. } => seen.len() * 16,
                        _ => 0,
                    }
            }
            Body::Undo { targets } => targets.len() * 24,
            Body::Move(m) => {
                m.heads.len() * 24
                    + m.prefix.len() * 16
                    + m.links.len() * 4
                    + m.releases.len() * 16
                    + m.causes.iter().map(|c| c.len() * 16 + 16).sum::<usize>()
            }
            Body::KeyBack { .. } => 0,
        };
        // (200: what an operation took in 0.2.0, before operations were made compact. The weight
        // decides what may wait, so it stays what it was: the same operations wait.)
        OP_WEIGHT + 160 + held
    }

    /// The same operation without its first `skip` elements (a text an
    /// importer has in part, or an export from a version that has part of it).
    /// `skip` must be below `len`; only a text has more than one element.
    pub fn sliced(&self, skip: u64) -> Op {
        if skip == 0 {
            return self.clone();
        }
        match &self.body {
            Body::Text {
                right,
                rv,
                ins: parts,
                text,
                ..
            } => {
                let at = text
                    .char_indices()
                    .nth(skip as usize)
                    .map_or(text.len(), |(i, _)| i);
                let ins = if parts.copies.is_empty() {
                    parts.clone()
                } else {
                    let copies: Copies = copies_within(&parts.copies, skip, self.len()).into();
                    ins(
                        parts.seen.clone(),
                        parts.marks.clone(),
                        if copies.is_empty() {
                            no_copies()
                        } else {
                            copies
                        },
                    )
                };
                Op {
                    id: Id::new(self.id.peer, self.id.counter + skip),
                    lamport: self.lamport + skip,
                    body: Body::Text {
                        len: (self.len() - skip) as u32,
                        left: Some(Id::new(self.id.peer, self.id.counter + skip - 1)),
                        right: *right,
                        rv: *rv,
                        ins,
                        text: text[at..].into(),
                    },
                }
            }
            _ => self.clone(),
        }
    }

    /// The ids this operation names (beyond its own peer's previous counter):
    /// each must be integrated before it is. A mark's whole version too, and what
    /// an insertion copies.
    pub fn for_each_dependency(&self, mut f: impl FnMut(Id) -> bool) -> bool {
        match &self.body {
            Body::Text {
                left,
                right,
                rv,
                ins,
                ..
            }
            | Body::Embed {
                left,
                right,
                rv,
                ins,
                ..
            } => {
                for id in [left, right, rv].into_iter().flatten() {
                    if !f(*id) {
                        return false;
                    }
                }
                for r in ins.copies.iter() {
                    if !f(Id::new(r.of.peer, r.of.counter + r.len - 1)) {
                        return false;
                    }
                }
                if let Body::Embed { parts, .. } = &self.body
                    && let Some(p) = &parts.head
                {
                    for id in p.iter() {
                        if !f(*id) {
                            return false;
                        }
                    }
                }
            }
            Body::Delete { targets, .. } => {
                for r in targets.iter() {
                    if !f(Id::new(r.start.peer, r.end() - 1)) {
                        return false;
                    }
                }
            }
            Body::Mark(m) => {
                let (vv, direct) = (&m.vv, &m.direct);
                for r in direct.iter() {
                    if !f(Id::new(r.start.peer, r.end() - 1)) {
                        return false;
                    }
                }
                for (p, c) in vv.iter() {
                    if *c > 0 && !f(Id::new(*p, c - 1)) {
                        return false;
                    }
                }
            }
            Body::Field { target, .. } => {
                if !f(*target) {
                    return false;
                }
            }
            Body::Move(m) => {
                let named = m.heads.iter().chain(m.prefix.iter());
                for id in named.chain([&m.gap, &m.left, &m.right].into_iter().flatten()) {
                    if !f(*id) {
                        return false;
                    }
                }
            }
            Body::KeyBack { head, .. } => {
                if !f(*head) {
                    return false;
                }
            }
            Body::MapSet { .. } | Body::Undo { .. } => {}
        }
        true
    }
}

/// The parts of `ranges` a writer with version `vv` had (its own peer `own`,
/// next counter `at`, included): a mark operation that names more names it
/// without effect.
pub(crate) fn known_ranges(
    ranges: Vec<IdRange>,
    vv: &[(PeerId, u64)],
    own: PeerId,
    at: u64,
) -> Vec<IdRange> {
    ranges
        .into_iter()
        .filter_map(|mut r| {
            let have = if r.start.peer == own {
                at
            } else {
                vv_get(vv, r.start.peer)
            };
            if r.start.counter >= have {
                return None;
            }
            r.len = r.len.min(have - r.start.counter);
            Some(r)
        })
        .collect()
}

/// Sorts ranges and merges those that touch or overlap (per peer).
pub(crate) fn normalize_ranges(mut v: Vec<IdRange>) -> Vec<IdRange> {
    v.sort_by_key(|r| (r.start.peer, r.start.counter));
    let mut out: Vec<IdRange> = Vec::with_capacity(v.len());
    for r in v.into_iter().filter(|r| r.len > 0) {
        if let Some(last) = out.last_mut()
            && last.start.peer == r.start.peer
            && last.end() >= r.start.counter
        {
            let end = last.end().max(r.end());
            last.len = end - last.start.counter;
            continue;
        }
        out.push(r);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::{head_order, head_place};
    use crate::id::{Id, PeerId};

    /// Every head of a move is found at its place in the move, in any order of the heads and of
    /// their peers, and an id that is none of them is not.
    #[test]
    fn a_head_is_found_at_its_place() {
        let id = |p: u64, c: u64| Id::new(PeerId::new(p).unwrap(), c);
        let heads = [id(3, 7), id(1, 9), id(3, 2), id(2, 0), id(1, 1), id(9, 4)];
        let order = head_order(&heads);
        for (i, h) in heads.iter().enumerate() {
            assert_eq!(head_place(&heads, &order, *h), Some(i));
        }
        for other in [id(3, 3), id(1, 0), id(4, 4), id(9, 5)] {
            assert_eq!(head_place(&heads, &order, other), None);
        }
        assert_eq!(head_place(&[], &head_order(&[]), id(1, 1)), None);
    }
}
