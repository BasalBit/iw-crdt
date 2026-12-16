# Changelog

## 0.2.1, 2026-12-16

No change of the format or of the API; the bytes written are the same. Less memory, the same
costs (`examples/perf.rs`, 0.2.0 and 0.2.1 in turn, twice each, 0.2.0's figures in brackets: a
load of the book 43.2 and 43.1 ms (43.3, 43.9), a keystroke 0.8 µs at the median and 1.8 at the
99th percentile (the same), a merge of 3,000 offline operations 4.2 to 4.4 ms (4.3 to 4.7); the
replay of its 1,254,313 operations 0.5 s (0.4, printed to a tenth)). A document loaded from a
snapshot of 200,000 edits holds 95.7 MiB where 0.2.0 held 130.0
(114.4 with the first four items below, 95.3 with all but the last, whose cache is 2 bytes an
operation).

- The rope's leaves grow by eight pieces at a time and give their room back after a split and a
  removal (a leaf's `Vec` doubled to 128 and was never shrunk).
- The walk forest's sections by left (`walk_kids`, `walk_starts`) keep their heads as sorted pairs
  (element, head), in a `Vec` while there are few and an ordered set past 16; the undone heads by
  their left section and the followers by target are one ordered set of (key, head) each. They
  held a set per element or per key.
- A list of `Labels` (a gap's positions, the list's order of sections) is a sorted `Vec` while it
  holds 16 items or fewer, an ordered map past that.
- The insertions by their neighbours (`deps`) are 16 bytes an entry, in a sorted `Vec` with a
  small ordered set of the newest merged into it, and compacted at the end of a load
  (`check_invariants` holds them against the log).
- Operations are compact: an operation is 104 bytes in the log, where it was 200. A `PeerId` is
  held as the number plus one, so an optional id is 16 bytes and not 24; the rare and large
  operations (a mark, a move) are boxed, an insertion's version, marks and copies are one shared
  allocation (one for all insertions without them, one for a run of insertions with the same
  ones), an embed's fields and head are boxed, a text is a boxed `str` with no room to spare, and
  ranges and undo targets are boxed slices; an operation's length is the text's count of
  characters (in the room after the body's tag), a move's heads or one, and not a field of its own.
  The undo limits count a group's entries at 0.2.0's sizes, so the same steps are kept. `tests/same_bytes.rs` holds the bytes written against
  0.2.0's, on the fuzz corpora and on long sessions.
- A register's list of writes grows by half and not double, and a load ends with none to spare.
- A register keeps the write it was found to show while the undo counts stay as they were (one
  number the document raises at every change of them; a cache, not state, `check_invariants`
  holds it against a scan of every write), and the scan, when the newest write does not stand,
  reads the writes from the newest integrated, passing a write by its stamp before asking whether
  it stands. A command over every block of a book and its undo, where each block's register
  holds many writes undone, no longer read every write of every register several times (Inner
  Word's Release A, C3 follow-up E4: a Heading 2 over 10,000 blocks with a home at 0, in its 21st
  round, 121 ms where it was 134; the undo of a bold there 90 ms where it was 95). Reads through
  `&Doc` on several threads may fill one register's cache at once: the answer is stored before
  the epoch it holds for, the epoch with Release and loaded with Acquire, so no reader takes an
  older epoch's answer for this one (they were Relaxed when the cache was added).
- Tests: `same_bytes::fuzz_corpora` compares a seed set kept in the repository
  (`tests/data/same_bytes/`, 918 KB, picked from the three fuzz corpora by the ignored
  `pick_seeds`) besides the corpora when they are there, imports its updates into the fuzz
  targets' document (it imported them into another, which refused every one at its header) and
  fails when it compared nothing; the walk probes (`tests/format4/walk.rs`) do nothing and say so
  without their variables, so the monthly run of the ignored tests passes through them.

## 0.2.0, 2026-12-12

Format version 4. 0.2.0 writes version 4 and reads 1 to 4; 0.1.0 refuses version 4 whole
(`Error::UnsupportedFormat { version: 4 }`), so every replica of a document must be 0.2.0 before
any writes with it. Version 3 input reads as 0.1.0 reads it.

- **A part joined into a paragraph moves with it** (README guarantee 6, FORMAT.md "Links"). A move
  that names a hidden section right after the section before it links it (tag 16, `MoveLinked`,
  with the causes that hid it and the linked choices it releases); a redo that deletes a head again
  writes a deletion again (tag 17, `DeleteAgain`). Two moves of one paragraph by people who saw it
  as different sections (one saw a join or an undone split the other had not) no longer leave it
  at two places, but in the cases guarantee 6 lists. Moves pin the undone splits and followers they
  would otherwise carry across a paragraph. `Doc::follows(head)` says which section a hidden one
  follows. Nothing changes in the API a caller writes with: `move_sections`, `undo` and `redo`
  write the new operations themselves.
- **Yielding field writes** (`Transaction::set_field_yielding`, tag 15, `FieldYield`): a write that
  gives way to a plain write of the field its writer had not seen, decided by versions and not by
  clocks. A yielding write below its writer's last in the register is void (the Lamport times
  compared strictly).
- **`digest` reads the ids of what is shown** as well as the content, so two replicas that hold
  one operation of an id each and differ only in which of two equal elements is shown are told
  apart, as guarantee 1 says. Digests of 0.2.0 differ from 0.1.0's for the same document.
- **Guarantee 1's words narrowed to what the digest does.** 0.1.0 said that replicas holding one
  operation of an id each are told apart by `digest`; they are when their documents differ. A fork
  that shows nothing different yet (text typed and deleted on both, a value written over since)
  has one digest until something shows the difference, and is refused where its operations meet
  (`Error::Conflict`), as before. The digest reads what is shown, and one document gives one digest.
- **`Stats::section_work`**: a count of the work the order of sections has cost a replica, for
  tests that hold a cost's growth.
- **Known costs** (README, "Limits"): imported one update at a time, moves that leave many
  followers waiting cost each import in proportion to the followers and quadratic in all (40 s at
  8,000 in release); heads made one at a time right before many walks' starts likewise (a paste of
  2,000 paragraphs there: 9 s). An import of a part's move on a book with a paragraph of 1,000
  joined parts: about 4 ms (0.1.0: 0.02 ms).

## 0.1.0, 2026-12-04

The first version.

- **A document is one sequence** of characters and embedded objects (`Doc`), positions counted in
  the unit chosen for it (`Unit`: UTF-8 bytes, UTF-16 code units or chars; an embed is one unit).
  The order of concurrent insertions is FugueMax's, with YjsMod's rule: two people typing at one
  place never interleave, forwards or backwards.
- **Transactions** (`Doc::transact`): `insert` (with `InsertMarks`), `insert_embed` with fields,
  `delete`, `mark`, `set_field` / `set_fields`, `map_set` / `map_set_all`; `commit`, or `abort`,
  after which the transaction never was.
- **Marks** with any key and any `Value` (`Value::Null` clears), each key with an expand rule
  (`MarkRules`, `Expand::{None, After, Before, Both}`, `Reach`, `with_stop`) written into its
  operation, so replicas configured otherwise still agree (Peritext).
- **Last-writer-wins registers**: the fields of embeds, and named maps of the document.
- **Undo and redo of one's own changes** (`close_group`, `undo`, `redo`), as new operations that
  never touch another replica's.
- **Sync**: `version`, `export_since`, `import`, `import_batch` (any order, repeated, partial),
  `ImportPolicy`, `Limits`, `update_info` (what a server reads before it takes an update),
  `digest` (tells a fork), `snapshot` and `Doc::from_snapshot`, and jobs that make the bytes off
  the caller's lock (`snapshot_job`, `export_job`, `BytesJob`).
- **Cursors** (`Cursor`, `Assoc`) that survive other people's edits, and **changes**
  (`take_changes`, `ChangeSet`, `Change`): what transactions, undos and imports did, as a
  sequential delta for an editor to apply.
- **The wire format** (FORMAT.md; version 3 since sections, below): updates (`RTCU`), snapshots
  (`RTCS`), version vectors and cursors.
- No dependency; `#![forbid(unsafe_code)]`; edition 2024, `rust-version` 1.88.

Changed before the release (2026-11-26):

- **A register shows its latest write that stands** (a choice not withdrawn, or a back of one): when
  every write that followed a value is undone, the value shows again, also where two undos crossed
  (it showed the value one of them put back, which the other had taken back).
- **The undo history is bounded** (`DocOptions::undo`, `UndoLimits`: 1,000 steps and about 32 MiB
  by default, the oldest going first); an undo past it does nothing. A step is smaller: a word
  typed is about 56 bytes of history (it was about 810). `Stats::undo_bytes`, `undo_dropped`.
- **One input that would integrate two operations of one id is refused whole** (`Error::Conflict`,
  whichever comes first in it; FORMAT.md, "One operation an id"): it was taken, the first kept and
  the second dropped without a word. The format's version is still 1. Since then also where one of the two would
  wait (it was taken or refused by what had come before it), and a waiting operation that differs from the one of
  its id integrated meanwhile is dropped whole when it is ready (its other part was taken: a text of two writers).
- `Doc::undo_keeping`: an undo that keeps the entries of named maps the caller names in force
  (its redo leaves them).
- **An undo shows what a register shows without its group**: where another replica chose since
  the group's first write, the latest choice that stands but the group's. It showed the latest of
  the choices integrated since, which could be older than one integrated before (a choice that had
  followed it), and so put an older value back over a later change. Also where another's choice
  integrated before the group stands again since (a redo of it came after): the undo put back what
  was shown before the group ("nothing"), over the redone choice.
- **A redo never shows its group's older value over a later choice of another that stands**: one
  that stood under a third replica's choice when the group was undone, and shows since that choice
  was taken back (A sets 1, B then 2, C then 3; A undoes, C undoes, A redoes: 2, not 1), and two
  redos at the same time of crossing undos (the latest of the two redone, not the older).
- **Copies** (`Transaction::insert_copy`, `insert_embed_copy`): an insertion may say which
  elements it copies (an editor's move); a copy shows only while the insertion of its root (what it
  copies, followed back to the typing) is on, so an undo of the typing hides it, also one made at the
  same time and a copy of a copy, and a redo shows it again. An undo of a move takes back that move's
  copy only. **The format is version 2** (tags 10 and 11, FORMAT.md); version 1 is still read.
  `Error::CopiesDiffer`. A group whose typing shows only in a copy is a step; a step's own insertion
  that it deleted (moved away) is turned again by its redo when copies were made of it.
- **A copy reads its source's marks**: its own marks are its source's, and it reads the mark
  operations its source reads that its writer had, so an undo or a redo of a style the mover saw
  reaches the moved text (it did not: a copy carried the marks its writer gave it). A mark made over
  the old place after the move or at the same time is not read. The format is unchanged; the
  meaning of a copy's `marks` is (FORMAT.md, "What an element reads").
- `Doc::close_group_as_step`: a group made a step whatever net effect the engine sees in it, for
  an editor that decides by content (what it shows may depend on who chose a value). A register's
  change (`Change::Field`, `Change::Map`) is also given when the same value comes to be shown by
  another write (`map_source` answers otherwise).
- `Doc::map_choices` (who chose what of an entry of a named map, and whether it was taken back) and
  `Doc::undo_steps`, `redo_steps`, `undo_dropped`.
- `Doc::can_undo` answers false where no step is kept (`UndoLimits { steps: 0 }`): it answered true
  for an open group with an effect, which the undo then dropped. `Doc::map_writers`: the peers that
  wrote an entry of a named map.

Sections and moves (2026-11-27; **format version 3**):

- **A section moves as itself.** `Transaction::insert_head` inserts an embed as the head of a
  section (the head and the elements after it in the list up to the next head, whatever their
  states); `Transaction::move_sections(heads, Destination)` shows sections at another place, one
  operation and one step of undo, writing nothing but their keys. The order shown is the first
  section (before every head), then the sections by their keys; a key is positions (an element of
  a list of its own per gap, ordered as the text is) and the section's head, the value of the
  head's place register, under the rule of every register (a move's choices, an undo's backs).
  An undone head that was cut from a section's text (its insertion's `right` is no head, or its
  `rv` is a character) shows a key derived from the section it was cut from (the one that holds
  its `left`, or the last section cut from that one's text since, before it in the list); one
  that cut nothing keeps its own. Nothing is copied:
  two concurrent moves leave a section at one place, text typed into it meanwhile goes with it,
  and an undo of a move another moved on changes nothing. Keys have at most 64 components (a
  constant of the format).
- **A redo of a deletion repeats its step** (`DocOptions::redo_deletion`, `RedoDeletion::Repeat`,
  the default; `Doc::set_redo_deletion`): it deletes again everything the step deleted, also text
  another replica had deleted too and brought back since its undo. `RedoDeletion::LeaveRestored`
  is the rule before (that text stays).
- **Format version 3**: tags 12 (`Head`), 13 (`Move`, one counter a section), 14 (`KeyBack`);
  versions 1 and 2 are still read (no heads: one section), and one of them that holds tags 12 to
  14 is refused.
- `Change::Move { from, len, to, head }` for every section the order shown moves (a move, its undo
  or redo, an import of one); `Destination`; `Doc::is_head`, `section_of`, `next_section`,
  `sections`; `Error::NotAHead`; `LimitKind::KeyDepth`.
- The rope holds the order shown (no position is translated); the list's order is kept by section
  labels once a section leaves its place, for the scan of insertions. A piece stays 48 bytes.

Fixed after attacks on sections and moves (2026-11-27; the format is unchanged):

- **A move holds memory in proportion to its bytes.** A move of `k` sections with a prefix of `m`
  positions kept, for each section, a copy of its key: `k * m` ids from `k + m` references, made when
  the update was read and before the depth was looked at (a crafted move of 6,000 heads and a prefix of
  6,000, 30 KB, took about 600 MB). A move's choices keep no value now (each is told by its position),
  and the keys of its sections share its prefix: `k + m` ids, whether it waits, has no effect or has.
- **An aborted transaction that split a section and moved the new one** left the second half of the
  split where the move put it, in another section's text (the replica showed what its snapshot did not).
  A head is taken back once its section is where its key sorts again.
- **A new head no longer places every undone split again.** Past 32 undone splits in a document every
  Enter checked the whole order (a document of 10,000 sections with 1,000 undone splits: a split 20 ms in a
  debug build, 0.15 ms now): the undone heads are noted under the section that holds their `left`, and
  only those a change can reach are looked at.
- A gap's list of positions is no longer copied at every move into it.

Writing after an element (2026-11-28; the format is unchanged):

- **Two heads made at one place at the same time**: the one the list orders second cut the
  text of the first (what was typed after the first), but the undone splits whose `left` was in
  that text were still noted under the section that holds the second's `left`, so their keys
  could stay stale (`check_invariants` refused it; found by the property test once it wrote
  heads right after any element). The section a new head cut is the one of the element before
  it in the list.

- **`Transaction::insert_after`, `insert_head_after` and `insert_embed_after`** insert right after
  any element of the list, whatever its state (visible, deleted, its insertion undone), or at the
  start of the list (`None`): origins every replica already integrates, so no operation is new
  (FORMAT.md, "What a writer does", one sentence). Written at the start of a section whose head is
  deleted, the text stays in that section and moves with it. `Error::UnknownElement` for an id that
  is no element.
- **`Placement::inserted`**: whether an element's insertion is in force (`visible` is that and no
  deletion in force). **`Doc::section_end`**: the last element of a section's run in the list.
  **`Doc::derived_from`**: whether an undone head shows a key derived from the section it was cut
  from, and which. **`Doc::field_source`** (who chose a field of an embed, as `map_source` for a
  map) and **`Doc::embeds_with_field`** (the embeds whose field of a name was written).
  **`Doc::plain_embeds`**: how many embeds that are no heads the list holds, whatever their state
  (deleted, their insertion undone), counted in the op log, so O(1) and the same on every replica
  that has the operations (a reader that treats a document of plain embeds otherwise than one of
  heads decides the same way everywhere, whenever it reads).
- README, Limits: two concurrent moves that name different sets of sections for what one user sees
  as one unit can leave those sections at two places (nothing is lost or duplicated).

Made ready for a repository of its own (2026-11-27; no change of behaviour):

- `repository` and `homepage` are https://github.com/BasalBit/iw-crdt; `publish = false` until
  the first release.
- **rust-version 1.88 is tested**: the tests pass on 1.88.0, and CI runs them there and on
  stable (`.github/workflows/ci.yml`: Linux and macOS, clippy, rustdoc and rustfmt at every push
  and pull request, the long runs once a month on fresh seeds).
- clippy `-D warnings`, rustdoc `-D warnings` and rustfmt are clean.
- **The format's stability rule** (README, "Format stability"; FORMAT.md): a change of meaning
  is a new format version also where no byte changes; what 0.x and 1.0 promise. Versions 1 and 2
  were never released, and their meaning is 0.1.0's.
- Tests renamed for what they check: `tests/undo_bounds_and_crossings.rs`,
  `tests/moves_converge.rs` (its long run `moves_and_undos_converge_long`, sized by
  `CRDT_SESSIONS`, `CRDT_SEED` and `CRDT_STEPS` like the others).

Fixed (2026-11-29; the format is unchanged):

- **A move of many sections is integrated in time in proportion to them.** Each section's choice
  looked its head up by a scan of the move's heads, so a move of every section of a document took
  the square of the sections (32,000 sections, 125 KB: 0.84 s in a release build; 67 ms now), and
  placing every section again cut them from the last, each cut walking over the leaves emptied after
  it. README, Limits, "Time", says what a move of many sections still costs.
- **The timing checks of the tests hold on a slow, shared machine, and catch more**: each takes the
  fastest of several runs and is judged by how the time grows over four sizes, or against a cost
  measured in the same run, never by a time of the machine's (a split's time is held in an ignored
  test, run with the long runs). The checks they replace let a decoding of a move in the square of
  its heads pass, and a write after a deleted head in the square of the writes.

Fixed (2026-12-01; the format is unchanged, and so is every document shown):

- **Moves into one gap, one after another, cost in proportion to them.** A position was an index in
  its gap's list, and a move put before the others there renumbered every position after it: 10,000
  crafted moves into one gap, each before the last one, took 0.58 s in a release build and 20,000
  took 2.4 s (10,000 took 10.8 s in a debug build). Positions now have labels that ascend with the
  list, labelled again a few at a time where there is no room (order maintenance, `labels.rs`):
  0.006 s and 0.013 s (0.08 s in debug), growing in proportion up to 160,000 moves (0.11 s), at the
  start of a gap, in its middle or at its end (moves appended at its end, as fast before, take 1.1 to
  1.25 times as long as they did). Moves into one gap at the same time (with the same
  origins) are still compared with each other, as concurrent insertions at one place are.
- **Sections made one after another at one place cost in proportion to them**, once a section has
  left its place in the list: the list's order of sections labelled every section again whenever a
  new one found no room between two labels, which a run of Enter at one place did every 32 sections
  (40,000 in a document of three sections: 1.25 s in release, now 0.17 s; 20,000 in a document of
  20,000 sections: 0.97 s, now 0.1 s). The same labels as positions.
- `check_invariants` makes every gap's list again from scratch (FORMAT.md's scan over a plain list
  with indices) and holds the labelled lists against it.
- A move of many sections holds about 2 % more than before: 627 bytes a section it names (it was
  616), 623 into a gap that has positions (it was 613).

Fixed (2026-12-03; the format is unchanged, and so is every document shown):

- **A writer's move of many sections, and every undo and redo of one, cost in proportion to the
  sections.** 2026-11-29's fix held for the import of a move only: the writer looked each head up
  among those it had taken already (a scan of a list for each head), and an undo or a redo of a move,
  the writer's and its import alike, looked each register of the move up among those it had listed (a
  scan for each section). A move of 16,000 sections took 102 ms to make and 189 ms to undo in a
  release build, the other replica 169 ms to import the undo (each growing as the sections to the
  power 1.55 to 1.72), and 50 crafted undo operations of 618 bytes of such a move took 6.9 s to import
  (growth 1.89). Sets in both places: 34 ms, 58 ms, 38 ms and 0.38 s (growth 1.1 to 1.3). Two tests
  in release hold it, and one holds 2026-11-29's order of the cuts (a move of every section of 64,000
  sections against the document's load). Each undo operation of a move still reads every register it
  turns on or off (README, Limits, "Time").

Fixed (2026-12-03, found by the fuzz targets; the format is unchanged, and so is every document
a replica writes):

- **An operation of an input that the input itself makes ready is compared before it is
  integrated.** A crafted snapshot that held a `Move` naming, as its gap or as one of the heads it
  moves, the `Head` of one of the move's own counters, that head before it, and something else
  that waited, was loaded with both: the move, planned as waiting (it waits for an id it takes
  itself) and so compared with nothing, was integrated over the head's counter once the head made
  it ready, and the replica held two operations of one id (a `debug_assert` in a debug build).
  It is now compared as an operation that waited is, and dropped whole when it differs from the
  one of its id (FORMAT.md, "One operation an id"), as it is when the two come one by one. `import` of a crafted snapshot, and
  `import_batch` with one, reached it too; a snapshot a replica writes never holds it.
- **An operation that waited, woken by an import, no longer lets a later operation of that
  input be integrated over its counters.** An update whose operations were all ready in order
  was integrated as it came, without the plan of what waits: an operation that had waited, woken
  by one of them, could take counters a later one of the update had too (a move of the peer over
  the counters of its text), and that one was integrated over them (a `debug_assert` in a debug
  build; in a release build a replica whose labels of positions were stale). Such an update now
  goes the way the others go, and the later operation is compared and dropped whole when it
  differs, as it is refused when the woken one came before the update.
- **An update given to `Doc::from_snapshot` is compared as `import` compares it.** It was read
  as a snapshot is, its waiting operations compared with nothing, so an update with two
  operations of one id that both wait was loaded where `import` refuses it whole (FORMAT.md, "One
  operation an id": only a snapshot's waiting operations, which came from several inputs, are not
  compared).
- `Change::Reset` says that it also comes of a move of many sections, and that it stands for
  every change taken with it, those after it too (documentation only: a move of more than 32
  sections records a `Reset` and the changes after it go on being recorded, so an editor that
  read the document again at the `Reset` and then applied what follows it applied that twice;
  found by the `session` target's check of the change sets).
- `fuzz/` (not part of the crate): six coverage-guided fuzz targets (cargo-fuzz), the seed corpora
  they start from, tools to replay, cut down and measure their inputs, and a CI job that runs each
  target for five minutes once a month (README, "Status" and "Building and testing").

Fixed (2026-12-03; the format is unchanged, and so is everything a replica holds and writes):

- **An input whose operations are all ready in order is integrated without a second look at each
  one's dependencies.** The second fix above sent every such input, a snapshot's load among them,
  through the loop that asks of each operation whether it is ready, which looks again at every
  element the operation names, after the input's check had: in a release build the load of a book
  of 10,000 paragraphs typed from start to end took 3 % longer (35.8 against 34.7 ms; 40,000
  paragraphs 174.8 against 170.1 ms), and a small document loaded with an update imported into it
  4 to 5 % longer. Such an input is integrated as it was before that fix again, its operations
  compared as they come, until one is dropped: that one can leave a later one without an element
  it names, and the rest go through the loop, where it waits. The same instructions as before the
  fix (35.2 and 172.0 ms). A test holds the operation that waits after a drop.

Added (2026-12-04; nothing of the crate changed):

- `compare/` (not part of the crate): one program that runs the same workloads with iw-crdt, Yrs
  and Loro (the editing traces of josephg/editing-traces, keystrokes from another replica, a book
  of 10,000 paragraphs, rich text, two replicas apart, undo and redo), checks every replica's text
  after each, and prints the tables the README's "How it compares with Yrs and Loro" takes its
  numbers from. Its key numbers show where iw-crdt is behind too (a keystroke at the end of a long
  document with its update, the size of updates, a whole history as one update), and the run the
  README quotes is committed (`compare/results/`, every run's value).

Fixed (2026-12-04; the format is unchanged, and so is every document shown):

- **What an import drops leaves waiting only what the limits allow, and is counted.** An operation an
  import drops (it differs from what was integrated of its id meanwhile: one of a forked writer that
  waited, woken by the same input, took its counters first) left the operations of the input that need
  its counters waiting without the plan of what may wait, and `Imported::pending` said that none
  waited: a replica that allowed two waiting operations held ten after one import, a crafted input
  could add as many again at each import, and an import with `ImportPolicy::RejectIfPending` left
  operations waiting. They wait as if the dropped operation had never come, counted in
  `Imported::pending`, unless the replica would then hold more than its limits allow, or the policy is
  `RejectIfPending`: then they are not kept, nor what waits for their own counters in turn (an update
  that holds them brings them again). Only an input with two operations of one id reaches it.
- **An operation that waits and goes further than one of the same first id that an update brings**
  is counted as waiting by the plan of an import: it was counted as gone, and stayed waiting for the
  rest of its counters, so one more operation (and its bytes) could wait than the limits allow. Of two
  such operations the plan also weighs the one that is kept, the longer.
- **A snapshot with two operations of one id, one integrated and the other, longer, waiting** (a
  forked writer's two, as a replica that took both writes them) loads again with the limits its
  replica had. The plan of what waits took the longer for both, so everything that needs the
  integrated one was counted as waiting: the replica's own snapshot was refused
  (`Error::Limit(PendingOps)`) where its waiting operations were within the limits, and an import
  of it said more of it waited than did. The plan keeps the others of an id apart, and one that is
  ready is integrated where the longest waits; the longest, made ready by it, is compared with
  nothing, as an operation that waits (FORMAT.md, "One operation an id"). On the inputs of the fuzz
  corpora the engine before these fixes answers the same but for the counts: 34 imports said more
  of them waited than did, and 21 inputs refused for a limit are refused for two operations of one
  id.
- Tests hold each check of the decoder at its edge (a count of operations past what the bytes can
  hold, a varint with bits past 64, a key one byte past `max_key_bytes`, a copy of its own insertion's
  counters, a range past 2^53): a decoder without any one of them passed every test before.
- `fuzz/`: the targets hold what an accepted import leaves to the limits (waiting operations and
  bytes, keys and strings), to `Imported::pending`, and to `RejectIfPending` (nothing of it waits);
  `import_update` and `import_batch` also import into a replica with tight limits that keeps what
  waits. The memory a replica may hold beside what is in proportion to the input is 256 KB, its
  change sets not counted, where it starts empty or from the small document with history (every
  input of those corpora is within it); 2 MB, as before, with its change sets and where it grew in a
  session. On the code before the fix above,
  `import_batch` fails on an input of three updates: "an import that says 0 of it wait left 10
  waiting where 1 waited".

Made ready to be public (2026-12-04; nothing of the crate changed):

- README, "How it compares with Yrs and Loro", and `compare/README.md`: the comparison run once more
  on the crate as it is, on a quiet machine (five runs; the same code as the run before, and every
  time of iw-crdt of a millisecond or more within 5 % of it; every size the same), and
  `compare/results/` holds that run.
- README, "Limits", "Time": the times as the crate takes them now, measured again on a quiet machine
  (medians of three runs). Marks, set right on 2026-12-03: 100 marks of a whole document of 80,000
  pieces 0.8 to 0.9 s (it said 0.5 s; in the runs of the long tests logged since 2026-11-27 they took
  0.89 to 1.28 s), marks over staircases of 50 KB 0.5 s (it said 0.4 s). Lower than it said: 2,000 deletions
  or undo operations of that document 5 ms (it said 20 ms), 50 undo operations of a move of 16,000
  sections 0.34 s (0.38 s), such a move, its undo and its redo 28, 48 and 45 ms to make and 26, 32
  and 36 ms to import (34, 58, 56 and 31, 38, 43 ms). A move of every section of 16,000 sections
  28 ms (it said 26 ms); a book of 40,000 pieces loads in 35 to 45 ms (`examples/perf.rs`: 43 ms; it
  said 35 ms). The test that measures the deletions and undo operations prints milliseconds.
- README, "Status": what was tested last, in plain words (the sessions behind an editor and the
  checks of the editor's that failed, the hour of hostile input, the fuzzing and its review); "Not
  done" says the audit would be by someone outside. DESIGN.md, "Tests", names the fuzz targets and the
  tests that keep what they found. The package's description names sections.

Released on crates.io (2026-12-04; nothing of the crate changed):

- `publish = false` is gone from `Cargo.toml`. README, "Using it": `iw-crdt = "0.1"`, and a git
  dependency pinned to a commit for one after the release. "Format stability" and FORMAT.md: version
  3 is the format of 0.1.0, and from it on a change of meaning is a new version. README, "Limits":
  two concurrent moves that name different sets of sections are to be fixed with a new format
  version.
- FORMAT.md: an update's grammar named version 2 where the crate writes 3.

Known limits are in the README ("Limits").
