# Changelog

## 0.1.0, unreleased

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
- **The wire format**, version 1 (FORMAT.md): updates (`RTCU`), snapshots (`RTCS`), version
  vectors and cursors.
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

Made ready for a repository of its own (2026-11-27; no change of behaviour):

- `repository` and `homepage` are https://github.com/BasalBit/iw-crdt; `publish = false` until
  the first release.
- **rust-version 1.88 is tested**: the tests pass on 1.88.0, and CI runs them there and on
  stable (`.github/workflows/ci.yml`: Linux and macOS, clippy, rustdoc and rustfmt at every push
  and pull request, the long runs once a week on fresh seeds).
- clippy `-D warnings`, rustdoc `-D warnings` and rustfmt are clean.
- **The format's stability rule** (README, "Format stability"; FORMAT.md): a change of meaning
  is a new format version also where no byte changes; what 0.x and 1.0 promise. Versions 1 and 2
  were never released, and their meaning is 0.1.0's.
- Tests renamed for what they check: `tests/undo_bounds_and_crossings.rs`,
  `tests/moves_converge.rs` (its long run `moves_and_undos_converge_long`, sized by
  `CRDT_SESSIONS`, `CRDT_SEED` and `CRDT_STEPS` like the others).

Known limits are in the README ("Limits").
