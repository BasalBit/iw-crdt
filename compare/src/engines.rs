//! The three libraries behind one small interface, each used through its public API the way its
//! own documentation shows. What each call does in each library is written beside it; the
//! choices that could favour one of them are in README.md ("Choices that could favour one
//! library").

use std::collections::BTreeMap;
use std::ops::Range;
use std::sync::{Arc, Mutex};

/// One patch of an editing trace: at `pos` (characters; every text here is ASCII, so bytes, UTF-16
/// units and characters are the same numbers) delete `del` characters, then insert `ins`.
pub type Patch = (usize, usize, String);

/// A mark's value.
#[derive(Clone, Debug)]
pub enum MarkValue {
    Bool(bool),
    Str(String),
}

/// Formatted text as runs: the text and its marks (key to value as text), adjacent runs with
/// equal marks joined.
pub type Spans = Vec<(String, BTreeMap<String, String>)>;

/// Joins adjacent runs with equal marks and drops empty ones.
pub fn normalize(runs: impl IntoIterator<Item = (String, BTreeMap<String, String>)>) -> Spans {
    let mut out: Spans = Vec::new();
    for (t, m) in runs {
        if t.is_empty() {
            continue;
        }
        match out.last_mut() {
            Some((lt, lm)) if *lm == m => lt.push_str(&t),
            _ => out.push((t, m)),
        }
    }
    out
}

/// The expand rule of each mark key the workloads use: bold and italic grow over text typed at
/// their end, a link and a comment never grow (the defaults editors use).
pub const MARK_KEYS: [(&str, bool); 4] = [
    ("bold", true),
    ("italic", true),
    ("link", false),
    ("comment", false),
];

pub trait Engine: Sized {
    const NAME: &'static str;
    type Version;

    fn new(peer: u64) -> Self;
    /// Reads a snapshot. Reading the text afterwards is part of what the workloads time as a
    /// load (Loro decodes some state lazily, on first access).
    fn load(peer: u64, bytes: &[u8]) -> Self;
    fn len(&self) -> usize;
    fn text(&self) -> String;
    /// One transaction: the patches in sequence.
    fn edit(&mut self, patches: &[Patch]);
    /// One transaction, and the update it makes, got the way the library documents for sending a
    /// local change to others.
    fn edit_update(&mut self, patches: &[Patch]) -> Vec<u8>;
    /// Every patch of every transaction in one transaction.
    fn edit_all(&mut self, txns: &[Vec<Patch>]);
    fn snapshot(&self) -> Vec<u8>;
    /// The snapshot in another encoding the library offers, for its size only.
    fn snapshot_other(&self) -> Option<(&'static str, Vec<u8>)> {
        None
    }
    fn version(&self) -> Self::Version;
    fn export_since(&self, v: &Self::Version) -> Vec<u8>;
    fn export_all(&self) -> Vec<u8>;
    fn import(&mut self, bytes: &[u8]);
    /// One transaction: sets `key` to `value` over `range`, or removes it (`None`).
    fn mark(&mut self, range: Range<usize>, key: &str, value: Option<&MarkValue>);
    fn spans(&self) -> Spans;
    /// Turns on undo of this replica's own changes, keeping at least `steps` steps.
    fn start_undo(&mut self, steps: usize);
    /// What comes next, up to `end_step`, is one step of undo.
    fn begin_step(&mut self);
    fn end_step(&mut self);
    fn undo(&mut self) -> bool;
    fn redo(&mut self) -> bool;
}

// ---------------------------------------------------------------------------------------------
// iw-crdt

pub mod iw {
    use super::*;
    use iw_crdt::{
        Chunk, Doc, DocId, DocOptions, Expand, InsertMarks, MarkRules, PeerId, UndoLimits, Value,
        VersionVector,
    };

    pub struct Iw {
        doc: Doc,
    }

    fn options(undo_steps: usize) -> DocOptions {
        let mut marks = MarkRules::new(Expand::After);
        for (k, grows) in MARK_KEYS {
            marks = marks.with_key(k, if grows { Expand::After } else { Expand::None });
        }
        DocOptions {
            marks,
            // Nothing here reads the change sets an editor applies (`take_changes`); Yrs and
            // Loro run without observers too.
            record_changes: false,
            undo: UndoLimits {
                steps: undo_steps,
                bytes: 1 << 30,
            },
            ..DocOptions::default()
        }
    }

    const DOC: u64 = 7;

    fn apply(t: &mut iw_crdt::Transaction<'_>, p: &Patch) {
        if p.1 > 0 {
            t.delete(p.0..p.0 + p.1).unwrap();
        }
        if !p.2.is_empty() {
            t.insert(p.0, &p.2, InsertMarks::Inherit).unwrap();
        }
    }

    impl Engine for Iw {
        const NAME: &'static str = "iw-crdt";
        type Version = VersionVector;

        fn new(peer: u64) -> Self {
            Iw {
                doc: Doc::new(PeerId::new(peer).unwrap(), DocId::new(DOC), options(1000)),
            }
        }
        fn load(peer: u64, bytes: &[u8]) -> Self {
            Iw {
                doc: Doc::from_snapshot(PeerId::new(peer).unwrap(), options(1000), bytes).unwrap(),
            }
        }
        fn len(&self) -> usize {
            self.doc.len()
        }
        fn text(&self) -> String {
            self.doc.text()
        }
        fn edit(&mut self, patches: &[Patch]) {
            let mut t = self.doc.transact();
            for p in patches {
                apply(&mut t, p);
            }
        }
        fn edit_update(&mut self, patches: &[Patch]) -> Vec<u8> {
            let v = self.doc.version();
            self.edit(patches);
            self.doc.export_since(&v)
        }
        fn edit_all(&mut self, txns: &[Vec<Patch>]) {
            let mut t = self.doc.transact();
            for txn in txns {
                for p in txn {
                    apply(&mut t, p);
                }
            }
        }
        fn snapshot(&self) -> Vec<u8> {
            self.doc.snapshot()
        }
        fn version(&self) -> VersionVector {
            self.doc.version()
        }
        fn export_since(&self, v: &VersionVector) -> Vec<u8> {
            self.doc.export_since(v)
        }
        fn export_all(&self) -> Vec<u8> {
            self.doc.export_since(&VersionVector::new())
        }
        fn import(&mut self, bytes: &[u8]) {
            self.doc.import(bytes).unwrap();
        }
        fn mark(&mut self, range: Range<usize>, key: &str, value: Option<&MarkValue>) {
            let v = match value {
                None => Value::Null,
                Some(MarkValue::Bool(b)) => Value::Bool(*b),
                Some(MarkValue::Str(s)) => Value::from(s.as_str()),
            };
            self.doc.transact().mark(range, key, v).unwrap();
        }
        fn spans(&self) -> Spans {
            normalize(self.doc.chunks().map(|c| match c {
                Chunk::Text { text, marks, .. } => {
                    let m = marks
                        .iter()
                        .filter_map(|(k, v)| match v {
                            Value::Null => None,
                            Value::Bool(b) => Some((k.to_string(), b.to_string())),
                            Value::Str(s) => Some((k.to_string(), s.to_string())),
                            other => Some((k.to_string(), format!("{other:?}"))),
                        })
                        .collect();
                    (text.to_string(), m)
                }
                Chunk::Embed { .. } => ("\u{FFFC}".to_string(), BTreeMap::new()),
            }))
        }
        fn start_undo(&mut self, steps: usize) {
            // The limits are options of the replica: made again with room for `steps`.
            assert!(self.doc.is_empty(), "undo is started on an empty replica");
            self.doc = Doc::new(self.doc.peer(), DocId::new(DOC), options(steps));
        }
        fn begin_step(&mut self) {}
        fn end_step(&mut self) {
            self.doc.close_group();
        }
        fn undo(&mut self) -> bool {
            self.doc.undo().unwrap()
        }
        fn redo(&mut self) -> bool {
            self.doc.redo().unwrap()
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Yrs

pub mod y {
    use super::*;
    use yrs::types::Attrs;
    use yrs::types::text::YChange;
    use yrs::undo::{Options as UndoOptions, UndoManager};
    use yrs::updates::decoder::Decode;
    use yrs::{
        Any, Doc, GetString, Out, ReadTxn, StateVector, Text, TextRef, Transact, TransactionMut,
        Update,
    };

    pub struct Y {
        doc: Doc,
        text: TextRef,
        undo: Option<UndoManager<()>>,
    }

    /// Local edits are made in transactions of this origin once undo is on, so that the undo
    /// manager tracks them and not the updates applied from others.
    const LOCAL: &str = "local";

    fn doc(peer: u64) -> Doc {
        // The defaults (garbage collection of deleted content on, offsets in UTF-8 bytes), with
        // a fixed client id.
        Doc::with_client_id(peer)
    }

    fn apply(text: &TextRef, txn: &mut TransactionMut, p: &Patch) {
        if p.1 > 0 {
            text.remove_range(txn, p.0 as u32, p.1 as u32);
        }
        if !p.2.is_empty() {
            text.insert(txn, p.0 as u32, &p.2);
        }
    }

    impl Y {
        fn write(&self) -> TransactionMut<'_> {
            if self.undo.is_some() {
                self.doc.transact_mut_with(LOCAL)
            } else {
                self.doc.transact_mut()
            }
        }
    }

    impl Engine for Y {
        const NAME: &'static str = "Yrs";
        type Version = StateVector;

        fn new(peer: u64) -> Self {
            let doc = doc(peer);
            let text = doc.get_or_insert_text("t");
            Y {
                doc,
                text,
                undo: None,
            }
        }
        fn load(peer: u64, bytes: &[u8]) -> Self {
            let y = Y::new(peer);
            y.doc
                .transact_mut()
                .apply_update(Update::decode_v2(bytes).unwrap())
                .unwrap();
            y
        }
        fn len(&self) -> usize {
            self.text.len(&self.doc.transact()) as usize
        }
        fn text(&self) -> String {
            self.text.get_string(&self.doc.transact())
        }
        fn edit(&mut self, patches: &[Patch]) {
            let mut txn = self.write();
            for p in patches {
                apply(&self.text, &mut txn, p);
            }
        }
        fn edit_update(&mut self, patches: &[Patch]) -> Vec<u8> {
            // The update of a transaction, encoded by the transaction itself.
            let mut txn = self.write();
            for p in patches {
                apply(&self.text, &mut txn, p);
            }
            txn.encode_update_v1()
        }
        fn edit_all(&mut self, txns: &[Vec<Patch>]) {
            let mut txn = self.write();
            for t in txns {
                for p in t {
                    apply(&self.text, &mut txn, p);
                }
            }
        }
        fn snapshot(&self) -> Vec<u8> {
            // The whole document as one update, in the v2 encoding, which Yjs's documentation
            // says compresses much better than the default v1 and which crdt-benchmarks stores
            // Yjs's documents in. Updates between replicas stay v1, the default.
            self.doc
                .transact()
                .encode_state_as_update_v2(&StateVector::default())
        }
        fn snapshot_other(&self) -> Option<(&'static str, Vec<u8>)> {
            Some((
                "v1",
                self.doc
                    .transact()
                    .encode_state_as_update_v1(&StateVector::default()),
            ))
        }
        fn version(&self) -> StateVector {
            self.doc.transact().state_vector()
        }
        fn export_since(&self, v: &StateVector) -> Vec<u8> {
            self.doc.transact().encode_diff_v1(v)
        }
        fn export_all(&self) -> Vec<u8> {
            // Yrs has one form for both: the whole state as an update.
            self.doc
                .transact()
                .encode_state_as_update_v1(&StateVector::default())
        }
        fn import(&mut self, bytes: &[u8]) {
            self.doc
                .transact_mut()
                .apply_update(Update::decode_v1(bytes).unwrap())
                .unwrap();
        }
        fn mark(&mut self, range: Range<usize>, key: &str, value: Option<&MarkValue>) {
            let v = match value {
                None => Any::Null,
                Some(MarkValue::Bool(b)) => Any::Bool(*b),
                Some(MarkValue::Str(s)) => Any::from(s.as_str()),
            };
            let attrs = Attrs::from([(Arc::from(key), v)]);
            let mut txn = self.write();
            self.text.format(
                &mut txn,
                range.start as u32,
                (range.end - range.start) as u32,
                attrs,
            );
        }
        fn spans(&self) -> Spans {
            let txn = self.doc.transact();
            normalize(
                self.text
                    .diff(&txn, YChange::identity)
                    .into_iter()
                    .map(|d| {
                        let t = match d.insert {
                            Out::Any(Any::String(s)) => s.to_string(),
                            other => format!("{other:?}"),
                        };
                        let m = d
                            .attributes
                            .map(|a| {
                                a.iter()
                                    .filter_map(|(k, v)| match v {
                                        Any::Null | Any::Undefined => None,
                                        Any::Bool(b) => Some((k.to_string(), b.to_string())),
                                        Any::String(s) => Some((k.to_string(), s.to_string())),
                                        other => Some((k.to_string(), format!("{other:?}"))),
                                    })
                                    .collect()
                            })
                            .unwrap_or_default();
                        (t, m)
                    }),
            )
        }
        fn start_undo(&mut self, _steps: usize) {
            // Yrs's undo manager keeps every step. It joins changes made within 500 ms of each
            // other into one step unless `reset` ends the step: `end_step` does.
            let mut m = UndoManager::with_options(UndoOptions::default());
            m.expand_scope(&self.doc, &self.text);
            m.include_origin(LOCAL);
            self.undo = Some(m);
        }
        fn begin_step(&mut self) {}
        fn end_step(&mut self) {
            self.undo.as_mut().unwrap().reset();
        }
        fn undo(&mut self) -> bool {
            self.undo.as_mut().unwrap().undo_blocking()
        }
        fn redo(&mut self) -> bool {
            self.undo.as_mut().unwrap().redo_blocking()
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Loro

pub mod lo {
    use super::*;
    use loro::{
        ExpandType, ExportMode, LoroDoc, LoroText, LoroValue, StyleConfig, StyleConfigMap,
        Subscription, TextDelta, UndoManager, VersionVector,
    };

    pub struct Lo {
        doc: LoroDoc,
        text: LoroText,
        /// The updates the local-update subscription has handed out and nobody has taken yet.
        sink: Arc<Mutex<Vec<Vec<u8>>>>,
        sub: Option<Subscription>,
        undo: Option<UndoManager>,
    }

    fn configure(doc: &LoroDoc) {
        // The expand rules are a runtime configuration of each LoroDoc (not in its data).
        let mut styles = StyleConfigMap::new();
        for (k, grows) in MARK_KEYS {
            styles.insert(
                k.into(),
                StyleConfig {
                    expand: if grows {
                        ExpandType::After
                    } else {
                        ExpandType::None
                    },
                },
            );
        }
        doc.config_text_style(styles);
    }

    fn wrap(doc: LoroDoc) -> Lo {
        configure(&doc);
        let text = doc.get_text("t");
        Lo {
            doc,
            text,
            sink: Arc::new(Mutex::new(Vec::new())),
            sub: None,
            undo: None,
        }
    }

    fn apply(text: &LoroText, p: &Patch) {
        if p.1 > 0 {
            text.delete(p.0, p.1).unwrap();
        }
        if !p.2.is_empty() {
            text.insert(p.0, &p.2).unwrap();
        }
    }

    fn value_text(v: &LoroValue) -> Option<String> {
        match v {
            LoroValue::Null => None,
            LoroValue::Bool(b) => Some(b.to_string()),
            LoroValue::String(s) => Some(s.to_string()),
            other => Some(format!("{other:?}")),
        }
    }

    impl Engine for Lo {
        const NAME: &'static str = "Loro";
        type Version = VersionVector;

        fn new(peer: u64) -> Self {
            let doc = LoroDoc::new();
            doc.set_peer_id(peer).unwrap();
            wrap(doc)
        }
        fn load(peer: u64, bytes: &[u8]) -> Self {
            let doc = LoroDoc::from_snapshot(bytes).unwrap();
            doc.set_peer_id(peer).unwrap();
            wrap(doc)
        }
        fn len(&self) -> usize {
            self.text.len_unicode()
        }
        fn text(&self) -> String {
            self.text.to_string()
        }
        fn edit(&mut self, patches: &[Patch]) {
            // Loro gathers operations into a transaction until `commit`.
            for p in patches {
                apply(&self.text, p);
            }
            self.doc.commit();
        }
        fn edit_update(&mut self, patches: &[Patch]) -> Vec<u8> {
            // The local-update subscription hands out the update of each commit.
            if self.sub.is_none() {
                let sink = self.sink.clone();
                self.sub = Some(self.doc.subscribe_local_update(Box::new(move |u| {
                    sink.lock().unwrap().push(u.clone());
                    true
                })));
            }
            self.edit(patches);
            let mut s = self.sink.lock().unwrap();
            let out = s.pop().expect("a commit hands out its update");
            assert!(s.is_empty(), "one commit, one update");
            out
        }
        fn edit_all(&mut self, txns: &[Vec<Patch>]) {
            for t in txns {
                for p in t {
                    apply(&self.text, p);
                }
            }
            self.doc.commit();
        }
        fn snapshot(&self) -> Vec<u8> {
            self.doc.export(ExportMode::Snapshot).unwrap()
        }
        fn version(&self) -> VersionVector {
            self.doc.oplog_vv()
        }
        fn export_since(&self, v: &VersionVector) -> Vec<u8> {
            self.doc.export(ExportMode::updates(v)).unwrap()
        }
        fn export_all(&self) -> Vec<u8> {
            self.doc.export(ExportMode::all_updates()).unwrap()
        }
        fn import(&mut self, bytes: &[u8]) {
            let s = self.doc.import(bytes).unwrap();
            assert!(s.pending.is_none(), "an import left operations waiting");
        }
        fn mark(&mut self, range: Range<usize>, key: &str, value: Option<&MarkValue>) {
            match value {
                None => self.text.unmark(range, key).unwrap(),
                Some(MarkValue::Bool(b)) => self.text.mark(range, key, *b).unwrap(),
                Some(MarkValue::Str(s)) => self.text.mark(range, key, s.as_str()).unwrap(),
            }
            self.doc.commit();
        }
        fn spans(&self) -> Spans {
            normalize(self.text.to_delta().into_iter().filter_map(|d| match d {
                TextDelta::Insert { insert, attributes } => {
                    let m = attributes
                        .map(|a| {
                            a.iter()
                                .filter_map(|(k, v)| value_text(v).map(|v| (k.clone(), v)))
                                .collect()
                        })
                        .unwrap_or_default();
                    Some((insert, m))
                }
                _ => None,
            }))
        }
        fn start_undo(&mut self, steps: usize) {
            // Loro's undo manager keeps 100 steps unless told otherwise; its merge interval is
            // 0 by default (each commit a step) and a group joins the commits of a step.
            let mut m = UndoManager::new(&self.doc);
            m.set_max_undo_steps(steps);
            self.undo = Some(m);
        }
        fn begin_step(&mut self) {
            self.undo.as_mut().unwrap().group_start().unwrap();
        }
        fn end_step(&mut self) {
            self.undo.as_mut().unwrap().group_end();
        }
        fn undo(&mut self) -> bool {
            self.undo.as_mut().unwrap().undo().unwrap()
        }
        fn redo(&mut self) -> bool {
            self.undo.as_mut().unwrap().redo().unwrap()
        }
    }
}
