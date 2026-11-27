# iw-crdt

A collaborative rich-text CRDT in Rust: one sequence of characters and embedded objects per
document, formatting as marks with an expand rule per key, last-writer-wins fields and maps,
undo of one's own changes, sync by version vectors and binary updates.

No dependency, `#![forbid(unsafe_code)]`, MIT (`LICENSE`). Version 0.1.0, not released yet
(`CHANGELOG.md`, "Status" below).

## Using it before a release

Nothing is on crates.io yet. Depend on the repository, pinned to a commit so that a build does not
change under you (the format may still change before 1.0, "Format stability"):

```toml
[dependencies]
iw-crdt = { git = "https://github.com/BasalBit/iw-crdt", rev = "<commit>" }
```

## What it is for

A text editor whose document several people, or several devices of one person, change at the
same time and without a connection for a while. Each replica keeps the whole document; an edit is
made at once and sent when it can be; two replicas that have each other's updates hold the same
document, whatever order the updates arrived in.

```rust
use iw_crdt::{Doc, DocId, DocOptions, InsertMarks, PeerId, Value};

let id = DocId::random();
let mut alice = Doc::new(PeerId::new(1).unwrap(), id, DocOptions::default());
alice.transact().insert(0, "Hello world", InsertMarks::Exact(&[])).unwrap();
let mut bob = Doc::from_snapshot(
    PeerId::new(2).unwrap(), DocOptions::default(), &alice.snapshot(),
).unwrap();

// At the same time: Alice makes "world" bold and types at the start; Bob types
// at its end, not having seen the bold.
alice.transact().mark(6..11, "bold", Value::Bool(true)).unwrap();
alice.transact().insert(0, ">> ", InsertMarks::Exact(&[])).unwrap();
bob.transact().insert(11, "!", InsertMarks::Exact(&[])).unwrap();

let to_bob = alice.export_since(&bob.version());
let to_alice = bob.export_since(&alice.version());
bob.import(&to_bob).unwrap();
alice.import(&to_alice).unwrap();
assert_eq!(alice.text(), bob.text());
assert_eq!(alice.text(), ">> Hello world!");
// Bold grows over what is typed at its end by someone who did not see it.
assert_eq!(alice.marks_at(14).unwrap().get("bold"), Some(&Value::Bool(true)));
```

`examples/two_peers.rs` and `examples/undo_redo.rs` are two small programs; FORMAT.md is the
wire format; DESIGN.md is how it works and why.

## What is in it

- **Text with embedded objects.** Positions count UTF-8 bytes, UTF-16 units or chars
  (`Unit`, chosen per document); an embed is one unit. An embed (an image, a paragraph marker, a
  mention) has fields.
- **Marks** (bold, a link, a comment id, any key with a value). Each key has an expand rule
  (`MarkRules`): what it does with text someone else typed at its edges without having seen the
  mark. `After` grows over text typed at its end (bold), `None` never (a link), `Before`, `Both`.
  What is inserted strictly inside takes the mark under every rule, embeds as characters do, also
  beside a deleted word of the range (`Reach::Inside`; `Reach::Seen` and `with_stop` narrow it). No
  mark grows over an embed somebody inserts at its edge (a paragraph added after a bold one is plain).
  Text typed by someone who saw the mark has the marks its editor gave it, and keeps them.
- **Last-writer-wins registers**: fields of embeds, and named maps (settings, comment threads).
  Registers written together (`set_fields`, `map_set_all`: a kind and its level) are undone together.
  `map_choices` says who chose what of an entry, and whether they have taken it back.
- **Copies**: an insertion that says which elements it copies (`insert_copy`,
  `insert_embed_copy`): an editor's move of a paragraph, as a deletion and an insertion of copies.
  A copy shows only while the typing it comes from is in force, so an undo of the typing reaches
  what a move made of it, and its redo brings it back there; and it reads the marks its source had
  when the move was made, so an undo or a redo of those reaches it too.
- **Transactions** that can be taken back whole (`abort`).
- **Undo and redo of one's own changes** (`close_group` ends a step; a group without an effect is
  part of the step before it; an import never ends a step and never touches what can be undone;
  `undo_keeping` keeps entries of named maps the caller names in force; the history is bounded,
  `DocOptions::undo`, and `undo_steps`, `redo_steps`, `undo_dropped` say how deep it is).
- **Cursors** that survive others' edits, and **changes** (`take_changes`): what a set of
  transactions, undos or imports did, as a sequential delta in the document's unit, for an editor
  to apply.
- **Sync**: `version`, `export_since`, `import` (any order, repeated, partial, in batches),
  `snapshot`, jobs that make the bytes off the caller's lock; `update_info` (what a server looks at
  before it takes an update), `digest` (tells a fork).

## Guarantees

Each is tested (the crate's `tests/`, which need no other crate).

1. **Convergence.** Replicas that integrated the same operations hold the same document: the
   same elements in the same order, the same visibility and marks, the same fields and maps. The
   state is a function of the set of operations; how and in what order they arrived does not
   enter it, nor how a replica is configured (a mark's rules are in its operation). This holds for
   operations this crate makes, and for those it does not: an operation with origins no writer of
   this crate makes has no effect (the same on every replica), and what a mark names beyond its own
   version has none either. The tests craft both at random, among honest edits. Of two operations of
   **one id** the second is refused where the first is integrated (`Error::Conflict`), an update
   that holds both is refused whole (also where one of them would wait), and one that waited and
   differs from what was integrated of its id meanwhile is dropped whole when it is ready; replicas
   that hold one each and have not met the other's are told apart by `digest`.
2. **No interleaving** of two people typing at one place, forwards or backwards (YjsMod's rule for
   the order, tested against a naive implementation of it).
3. **Formatting follows its rule and what its writers saw**, never peer ids: which concurrent text
   takes a mark is decided by the two elements it was typed between. A concurrent deletion never
   strips a mark from text beside it, and what an undo brings back inside a range somebody
   formatted meanwhile is formatted. What an undo of a mark puts back is the next value below it.
4. **Undo takes out its own step**, whole, however it was cut up by others; it never touches
   another replica's operations; a deletion it undoes comes back once, as the same elements. Text whose
   every removal is taken back is there. A register it wrote shows the latest choice another replica
   made since and still stands behind, else what it showed before the step. When everybody has
   undone everything, each having seen the others' undos, the document is what it was; a register
   whose every write after a value has been undone shows that value, also where the undos crossed
   (each made without having seen the other); and **a redo
   does its step again**: redone in the reverse order, the document is at every step what it was
   before that step's undo, and redone in any order it is what it was at the end. A redo leaves what
   another replica chose since, or chose after the step's own choice and still stands behind, and
   text that replica had deleted too and has brought back itself.
   **An undo of typing reaches its copies** (an insertion that says it copies it, and copies of
   those): they are hidden with it, also a copy made at the same time as the undo, and its redo
   shows them again; an undo of a copy's own insertion (a move taken back) takes back that copy
   only, never what another replica made of it since. **An undo of a mark reaches the copies of
   what it covers** whose writers had it (a move made after the mark), and its redo too.
5. **Bytes that cannot be read, another document's update, or a limit change nothing** (each input
   is checked whole before any of it is applied), and an aborted transaction never was. Operations
   whose causes have not arrived wait, bounded, are integrated as soon as those are there (an import
   brought them, or this replica made them), kept by a snapshot, and are never part of what is
   exported. No input makes the decoder or the import panic, or a replica hold memory out of
   proportion to it: at most about 50 bytes a byte of it in the worst shapes known (every other character
   of a text turned off, an operation each of twenty thousand peers, marks over staircases of a run),
   beside about a megabyte whatever the input. What a replica took it can load again, with the limits it had.

## Limits

- **History is kept**: tombstones, every operation and every register write, for undo and late
  delivery. Memory grows with the text and the history (a book of a million operations typed from
  start to end: about 16 MB of it, 5 MB on the wire, without undo groups). Typing that goes on is
  one operation, also when others type elsewhere at the same time (two people typing at once, each
  keystroke seen before the next: 1 byte a character in a snapshot, 100 in memory); every insertion
  at another place is one of its own (about 24 bytes on the wire).
- **The undo history is bounded** (`DocOptions::undo`): 1,000 steps and about 32 MiB by default,
  the oldest going first and the newest kept whatever it holds; an undo past them does nothing. A
  word typed is about 56 bytes of history (a book of 1.2 million operations typed with a group
  closed at every word, 636,034 groups: 28.5 MB held by the replica that typed it, the document
  included). A snapshot keeps none of it.
- **No move of a range**: a move is a deletion and an insertion of copies. Text typed into a
  paragraph while another replica moves it stays at the old place; two replicas that move one
  paragraph at once make two copies of it; an undo of a move brings the old text back at its place
  also when another moved the copy on meanwhile, which then shows it twice. Copies only tie an
  undo of the typing, and the marks the mover saw, to them: a mark made over the old place after
  the move or at the same time stays there.
- **Peer ids are the caller's**: two writers with one id fork a document. The engine refuses two
  operations of one id where they meet, and can do no more about it. Take a new one
  (`PeerId::random`) each time a document is opened: a peer that goes on from a snapshot older than
  what it had sent is two writers. A server must bind peer ids to writers (`update_info` says whose
  operations an update holds). New ids cost little: an insertion carries, for each peer that has
  set marks, which of them its writer had seen (2 to 12 bytes a peer, once per run of typing).
- **A writer can push the clock**: an operation with a Lamport time at the end (2^53 - 1) is valid, and
  from then on writes of different peers to one register tie (the larger peer id wins; a peer's own
  follow each other). `Limits::max_lamport_ahead` lets a server refuse it.
- **Time.** An import costs its operations, and one pass over what its deletions and undos name
  however often they name it (2,000 deletions, or 2,000 undo operations, of a whole document of 80,000
  pieces, 28 KB: 20 ms). Two things cost more than an input's size: **each mark operation visits the
  pieces it names** (100 marks of a whole document of 80,000 pieces, 2 KB: 0.5 s; marks over staircases of
  n characters take n times n steps: 50 KB, 0.4 s), and
  **insertions at one place at the same time** are compared with each other: two histories of n and m
  insertions, each before the last one, merge in n times m steps (3,000 and 3,000: 55 ms; 20,000 and
  20,000: 4 s; forwards, as people type, 28 ms), and n writers' first characters in n times n (20,000:
  3 s). A
  document cut into a million separate pieces (a character typed at a random place a million times)
  loads in about 5 s and a keystroke in it takes 0.1 ms at the 99th percentile; a book typed from start
  to end is 40,000 pieces and loads in 35 ms.
- **An undo of a mark lets an older value of the same key show again**, also one older than a
  concurrent one, when the mark that won is taken away.
- The wire is its own, not Yjs's or Automerge's (format version 2; version 1, which has no copies,
  is still read).

## Format stability

What a replica writes (updates, snapshots, version vectors, cursors) is a format of its own,
FORMAT.md, with a version number in every update and snapshot. 0.1.0 writes version 2 and reads 1
and 2.

- **A reader refuses a version newer than its own** (`Error::UnsupportedFormat`) and never guesses.
  How a version reads the ones before it is written in FORMAT.md (version 2 reads version 1 as
  written: nothing of version 1 means otherwise in version 2).
- **A change of meaning is a new version, also where no byte changes.** Two replicas that read the
  same operations differently hold different documents and cannot tell, so a change of a rule
  under "What the operations mean" in FORMAT.md (which value a register shows, which elements a
  mark reaches, what a copy reads, what an undo takes back) takes a new version number exactly as a
  new tag or field does. The version says how every byte of the input is read, not only how it is
  laid out.
- **Until 1.0.0** a minor release (0.1 to 0.2) may move to a new format version; its CHANGELOG
  says what changed and which versions it still reads. Versions 1 and 2 were never released:
  their meaning is the one 0.1.0 gives them (during development the meaning of a copy's marks
  changed without a new number, which this rule forbids from the first release on).
- **What 1.0.0 is to promise**: every 1.x reads what every earlier 1.x wrote, with the meaning
  that release gave it, and a document written by a 1.x can always be loaded by a later 1.x; a new
  format version in 1.x only adds what an older 1.x cannot express. A change that would make two
  1.x replicas of one document read it differently is 2.0. (Not in force before 1.0.0.)

## Status

0.1.0, not released, not on crates.io (`publish = false`). Written and tested in 2026 as the
engine of a writing app's sync, alone and behind that app's editor; nothing in it is about the app.

What was tested, and how:

- **The crate's own tests** (`cargo test`, under two minutes in debug): each part against a model
  (the sequence against a `Vec` in three units, the order against two references, marks against
  their definition after every step, change sets applied to a mirror), random sessions of every
  kind of operation among replicas with different rules delivered in random orders and in parts,
  with undo, redo, aborted transactions and reloads, crafted operations among honest ones, the
  decoder on mutated input, and the cases of undo, marks and copies one by one. The longer runs
  (`--ignored`, in release) are the same sessions by the tens of thousands, and measurements.
- **Behind an editor**: an editor's document model (paragraphs, headings, lists, images,
  comment threads, settings) kept in one document of this crate, with moves, splits and joins,
  judged by random sessions of three replicas (50 actions each, late, repeated and partial
  delivery, reloads from snapshots, relays) against what the writers did and what undo is to do.
  In the last run of 100,000 sessions no replicas diverged and no character, block or order was
  lost; 14 sessions failed a check, 13 of them a mark the check expected on text typed concurrently
  beside a marked range (next to a line break, an embed or a deleted character of it), 1 a redo
  that deleted again text another writer had brought back.
  Whether those are the engine's or the checks' is not settled.
- **Hostile input**: an hour of crafted and mutated updates imported as a server receives them
  (311 million inputs): no panic, memory bounded.
- **Where**: macOS (arm64) only; the tests on rustc 1.88.0 (`rust-version`), 1.89.0 and 1.97.1,
  clippy on 1.97.1 and 1.99.1. `.github/workflows/ci.yml` adds Linux; it has not run yet.
- **Not done**: a fuzzer with coverage guidance (the mutated-input tests are random), a second
  implementation of FORMAT.md, use by anyone but its author, an audit.

## Where it comes from

Written in 2026 by BasalBit for a macOS writing app; nothing in it is about that app. It draws on
published work, named in DESIGN.md: FugueMax and YjsMod (Gentle, Weidner,
Kleppmann), Peritext (Litt, Lim, Kleppmann, van Hardenberg), and undo by flags on operations. No
code of another project is in it.

## Building and testing

Edition 2024, `rust-version` 1.88 (the first with the let chains it uses; no API of the standard
library later than 1.85); the tests pass on 1.88.0.

```bash
cargo test                                        # the crate's own tests (under two minutes)
cargo test --release -- --ignored --nocapture --test-threads=1   # longer runs and measurements
CRDT_SESSIONS=20000 CRDT_SEED=1 cargo test --release --test moves_converge -- --ignored --nocapture
cargo run --example perf --release                # rough timings on a book-sized document
cargo clippy --all-targets -- -D warnings && cargo fmt --check
```

The long runs take their sizes and first seed from the environment (`CRDT_SESSIONS`, `CRDT_SEED`,
`CRDT_STEPS`, and the others named at each test); a failure prints the seed that replays it. CI
(`.github/workflows/ci.yml`) runs the tests on stable and on 1.88.0, clippy, rustdoc and rustfmt on
Linux and macOS at every push and pull request, and the long runs once a week on fresh seeds.
