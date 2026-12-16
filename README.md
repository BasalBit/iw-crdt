# iw-crdt

A collaborative rich-text CRDT in Rust: one sequence of characters and embedded objects per
document, formatting as marks with an expand rule per key, last-writer-wins fields and maps,
sections that move as themselves, undo of one's own changes, sync by version vectors and binary
updates.

No dependency, `#![forbid(unsafe_code)]`, MIT (`LICENSE`). Version 0.2.1 (less memory, the same
format and API), format version 4, released on crates.io on 2026-12-16; 0.2.0, format version 4,
on 2026-12-12 (`CHANGELOG.md`, "Status" below); 0.1.0, format version 3, on 2026-12-04.

## How it compares with Yrs and Loro

The same workloads, run with iw-crdt, [Yrs](https://github.com/y-crdt/y-crdt) 0.28.2 (the Rust
implementation of Yjs) and [Loro](https://github.com/loro-dev/loro) 1.19.1, each used through its
public API as its documentation shows. After every workload every replica of every library is
checked against the text (and formatting) it must hold; the three pass every check. Medians of
five runs, each measurement in a process of its own, release build, on an otherwise quiet Apple M4
Pro (14 cores, 24 GB), macOS 27.0.1, rustc 1.97.1, iw-crdt as it is now (`2f51237dfe0f`), on
2026-12-04. Lower is better in every row. The two rows of memory are 0.2.1's, measured again on
2026-12-15 and 2026-12-16 (`--only traces,book`; a count of the allocator, the same in every run): 0.2.0 held
28.36 MB after automerge-paper and 4.54 MB after the book's load (`compare/results/memory-0.2.1.md`).

| | iw-crdt | Yrs | Loro |
|---|---:|---:|---:|
| automerge-paper: 259,778 edits, a transaction each | 107 ms | 3.15 s | 123 ms |
| automerge-paper: the same edits in one transaction | 99.9 ms | 31.57 s | 53.3 ms |
| automerge-paper: memory held after the edits | 19.99 MB | 2.25 MB | 2.06 MB |
| automerge-paper: snapshot size | 1.39 MB | 159.9 KB | 229.4 KB |
| automerge-paper: load the snapshot, to the text | 69.5 ms | 2.61 ms | 0.25 ms |
| automerge-paper: every update imported into a new replica | 65.4 ms | 2.59 ms | 4.42 ms |
| friendsforever (2 writers): each keystroke made and sent, the other's taken | 34.8 ms | 93.9 ms | 818 ms |
| friendsforever: a new replica takes those updates one by one | 22.6 ms | 16.0 ms | 680 ms |
| friendsforever: the same history as one update, into a new replica | 3.51 ms | 0.40 ms | 12.5 ms |
| friendsforever: the updates sent, their size together | 946.9 KB | 362.1 KB | 2.28 MB |
| Book of 660,000 words: load the snapshot, to the text | 9.94 ms | 5.58 ms | 5.78 ms |
| Book: memory held after a load | 4.45 MB | 4.29 MB | 17.16 MB |
| Book: a keystroke at its end and its update, p50 | 1.5 µs | 0.5 µs | 0.8 µs |
| Book: another replica's keystroke taken, p99 | 3.0 µs | 0.7 µs | 7.8 µs |
| Rich text: 130,081 keystrokes and 8,744 marks, a transaction each | 38.6 ms | 14.85 s | 128 ms |
| Rich text: read the formatted text | 3.16 ms | 3.44 ms | 12.4 ms |
| Two replicas, 5,000 offline edits each: one takes the other's | 7.87 ms | 15.0 ms | 10.8 ms |
| Two replicas: the update of one's 5,000 edits, its size | 124.0 KB | 62.3 KB | 56.9 KB |
| Undo 2,000 steps of one's own among another's typing | 1.55 ms | 1.42 ms | 705 ms |

Each time is the whole workload on the wall clock, except a "p99", the 99th percentile of one
operation; "memory held" is what a counting allocator sees the replica hold; a load runs from the
snapshot's bytes to the text in hand; Yrs's snapshots are in its v2 encoding (in the default v1,
automerge-paper's is 223 KB). automerge-paper is the editing trace of a 100 KB paper, typed and
corrected a keystroke at a time; friendsforever two people typing one text at the same time; the
rich text bold, italic, links and comments set while typing.

In short: iw-crdt is the fastest of the three at applying edits made a transaction at a time (on
every trace, the book and the rich text) and at taking another replica's offline edits. It is not
the fastest at the smallest steps, and it is the largest. A keystroke at the end of a long
document with its update costs it 1.5 µs where Yrs takes 0.5 and Loro 0.8 (at the end of
automerge-paper 1.6 and 0.8, and Yrs 35), and it takes another replica's keystroke in
three to five times Yrs's time (Loro in about twice iw-crdt's). Its updates are about twice the
size of Yrs's and Loro's for 5,000 offline edits, and 2.6 times Yrs's for friendsforever's
keystrokes sent one by one (Loro's are 2.4 times iw-crdt's there). After a single-writer trace it
holds about 1.3 to 10 times the memory Yrs or Loro holds and writes 1.6 to 9 times their snapshot,
and it is the slowest of the three to load a snapshot and to import a whole single-writer history
(65 ms for automerge-paper, where Yrs takes 2.6 and Loro 4.4). Yrs writes the smallest snapshots,
takes another replica's keystroke and a whole history the fastest, and is the slowest at local
edits in a long text (3.2 s for automerge-paper, 15 s for the rich text). Loro loads the traces'
and the rich text's snapshots the fastest (it decodes what is read when it is read) and applies a
whole trace in one transaction the fastest, and is the slowest to take many small concurrent
updates one by one (680 ms for friendsforever's, where the same history as one update takes it
12.5 ms; its `import_batch` for many updates at once is not timed here) and to undo among another
replica's typing.

Run it yourself with `cargo run --release --manifest-path compare/Cargo.toml` (it downloads the
editing traces of [josephg/editing-traces](https://github.com/josephg/editing-traces), CC BY 4.0,
the first time; about seven minutes here). [`compare/README.md`](compare/README.md) has every
table (six single-writer traces, two concurrent ones, keystrokes, the book, rich text, two
replicas apart, undo and redo), how each workload runs, the choices that could favour one
library, and the traces' attribution; `compare/results/` holds the run quoted here, with every
run's value. What the three can do beyond what is timed, from their own documentation:

| | iw-crdt | Yrs | Loro |
|---|---|---|---|
| A paragraph moves as itself (what others type into it meanwhile goes with it) | yes (sections) | no move operation | no move in a text (list items and tree nodes move) |
| Undo of one's own changes among others' | built in | `UndoManager` | `UndoManager` |
| A rule per mark key for text typed at its edges | yes | no | yes |
| Besides rich text | fields of embeds, named maps | arrays, maps, XML, sub-documents | lists, movable lists, maps, trees, counters |
| Earlier versions of a document | no | snapshots of a version, with garbage collection off | `checkout` of any version |
| Wire format | its own | Yjs's | its own |
| Other crates in its build; `unsafe` in its own sources | none; none | 33; yes | 106; yes |
| Released on crates.io | since 2026 (0.1.0, 0.2.0, 0.2.1) | since 2020 | since 2022 |

## Using it

From crates.io:

```toml
[dependencies]
iw-crdt = "0.2"
```

A minor release before 1.0 may change the format ("Format stability"), so `"0.2"` never takes a
0.3 by itself (and `"0.1"` never took 0.2). For a commit that is not released yet, depend on the repository, pinned to that
commit so that a build does not change under you:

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
  `map_choices` says who chose what of an entry, and whether they have taken it back; `map_source`
  and `field_source` who chose the value shown; `embeds_with_field` which embeds have a field of a
  name written. A field of an embed that is not shown is no effect of a step by itself.
  `plain_embeds` counts the embeds that are no heads of sections, in whatever state (O(1)): a
  function of the operations, the same on every replica that has them. A field can also be written
  **yielding** (`set_field_yielding`, format 4): it gives way to a plain write of the field its
  writer had not seen, whatever the clocks say (a flag that keeps something only while nobody
  removed it meanwhile).
- **Sections that move as themselves**: an embed inserted as a head (`insert_head`, a paragraph's
  marker) starts a section, which runs to the next head; `move_sections` shows sections at another
  place without copying anything. What anybody types into a section while it moves goes with it,
  two people who move it at once leave it at one place, an undo of a move takes it back by the
  rule of a register (a move somebody else moved on is left), and what an undo or a redo brings
  back inside it comes back there. `Change::Move` says what an editor moves. `insert_after` (and
  `insert_head_after`, `insert_embed_after`) writes right after any element, deleted or not, so
  what is written at the start of a section whose head is deleted stays in that section. A part
  joined into a paragraph moves with it (format 4: a move links it, guarantee 6), and
  `Doc::follows` says which section a hidden one follows.
- **Copies**: an insertion that says which elements it copies (`insert_copy`,
  `insert_embed_copy`): a move of text that is no section, or of a paragraph of a document made
  without heads, as a deletion and an insertion of copies.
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
  before it takes an update), `digest` (tells a fork whose documents differ).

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
   that holds both is refused whole (also where one of them would wait), and one that differs from
   what was integrated of its id meanwhile (it waited, or one that waited took its counters first in
   the same import) is dropped whole when it is ready; replicas that hold one each and have not met
   the other's are told apart by `digest` when their documents differ: in content, marks, fields or
   maps, or only in which of two equal elements is shown (the digest reads the ids of what is shown
   too). A fork that shows nothing different yet (the two operations of an id differ only in text
   deleted since, or in a value written over since) has one digest until something shows the
   difference, and is refused where its operations meet.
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
   another replica chose since, or chose after the step's own choice and still stands behind; it
   deletes again all its step deleted, also text another replica had deleted too and has brought
   back itself since (`DocOptions::redo_deletion`: `RedoDeletion::LeaveRestored` leaves that text).
   **An undo of typing reaches its copies** (an insertion that says it copies it, and copies of
   those): they are hidden with it, also a copy made at the same time as the undo, and its redo
   shows them again; an undo of a copy's own insertion (a move taken back) takes back that copy
   only, never what another replica made of it since. **An undo of a mark reaches the copies of
   what it covers** whose writers had it (a move made after the mark), and its redo too.
5. **Bytes that cannot be read, another document's update, or a limit change nothing** (each input
   is checked whole before any of it is applied), and an aborted transaction never was. Operations
   whose causes have not arrived wait, bounded (`Limits`; `Imported::pending` counts those of an
   import), are integrated as soon as those are there (an import brought them, or this replica made
   them), kept by a snapshot, and are never part of what is exported. What needs an operation an
   import drops (guarantee 1) waits as if that operation had never come, within the limits; beyond
   them, and under `ImportPolicy::RejectIfPending`, it is not kept, and an update that holds it
   brings it again. No input makes the decoder or the import panic, or a replica hold memory out of
   proportion to it: at most about 50 bytes a byte of it in the worst shapes known (every other character
   of a text turned off, an operation each of twenty thousand peers, marks over staircases of a run),
   and for a move of many sections about 400 to 650 bytes a section it names (its place register, its key,
   its position; a section is named in two bytes or more, so up to about 300 bytes a byte of such a move),
   beside about a megabyte whatever the input. A move's prefix is kept once, whatever the number of its
   sections. What a replica took it can load again, with the limits it had.
6. **A section moves as itself** (`move_sections`): every element is in exactly one section and every section is
   shown once, so a move duplicates and loses nothing, also when several people move overlapping sets of sections
   at once (one place each, the later move's; a move's sections win or lose together). What is typed into a
   section, deleted or undone in it, or styled in it, at the same time as its move or later, is where the section
   is. An undo of a move that is in force shows the section where another's move of it that stands put it, else
   where it was; one that somebody else moved on, or that a concurrent move overrode, changes nothing; a redo shows
   the move again unless another moved the section since. A section whose head's insertion is undone and that was
   cut from the text of another section (an undone split) is shown right after the section it was cut from (the
   later part of it, when the text before it was split again since), wherever that is, unless another's move of it
   stands.

   **A part joined into a paragraph moves with it** (format version 4). A move that names a section hidden by a
   join its writer saw, or by the undo of the split that made it, right after the section it goes on, links it to
   that section. While what hid it still hides it, it is shown right after the text it goes on from, wherever that
   is. So when one person moves a paragraph with a part they saw joined into it, and another, who had not seen the
   join, moves the paragraph or the part alone at the same time, the paragraph stays whole at the first person's
   place, in every order.

   These end otherwise, as they would without links (each held by a named test, `tests/format4/`).

   The paragraph ends at two places:
   - when the part's section was before its paragraph's in the order of the elements (an earlier move put the part
     after its paragraph), and the move of the person who had not seen the join is the later: a link never points
     back;
   - when the join is undone, or the split that made the part is redone, after the two moves, and the move of the
     person who had not seen the join is the later;
   - when the person who moved it whole undoes that move: the link goes with it.

   A move is lost:
   - When the join is redone (or the split undone again), a move of the part by somebody who saw the join undone and
     had not seen the move of the paragraph is lost: the link comes back, and the part goes with its paragraph.
   - A move pins, where they are shown, the undone splits and joined parts of what it moves that stand in another
     paragraph. A move of such a section by somebody who had not seen the pin is lost when the pin is the later.
   - A move of a hidden part alone, made at the same time as a move of its paragraph by another who also saw the
     join, is lost: the part stays with its paragraph, in every order.

   A paragraph is cut when somebody who had not seen its move splits it at the same time: the text after the split
   stays, and the parts joined into the paragraph after the split stay with it or go with the paragraph, by the
   order of the two. (An editor that keeps a page break or a heading after the half that stays sees the joined
   part's text there, and a heading inserted before that break takes it: a session of the editor's random checks,
   481,703,945, ends so, and the owner accepted it as this case.)

   No cycle can arise: a section's place refers to where another is shown only by a link, and only to a section
   before it in the order of the elements.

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
- **Sections, not ranges, move**: a range of text inside a section (a sentence to another
  paragraph) is moved by copies, with their limits (text typed into it meanwhile stays at the old
  place; two concurrent moves make two copies). A document made before sections (format 1 or 2)
  has none and moves by copies.
- **What changes a section's boundaries at the same time as its move** ends somewhere unexpected,
  keeping every character once: a section cut from a moved one by somebody who had not seen the
  move stays at the old place (with the text after the cut); a section whose head is deleted at
  the same time (a join) shows its text with what is shown before its new place; text typed at the
  end of a section at the same moment as a head inserted there may go with the new section. And a
  section that was joined into a moved one keeps its own place when the move is undone.
- **Two moves that name different sets of sections for what one user sees as one unit** are mended
  by links (format 4, guarantee 6), except in the cases guarantee 6 lists. In random races of two or
  three movers against a writer's history (100,000 sessions), 4 and 5 sessions end with a mover's
  paragraph cut that 0.1.0's rule leaves whole, and 31 and 47 with any paragraph cut (the concurrent
  split of guarantee 6).
- **What links cost** (release builds, measured when they were designed). Imported one update at a
  time, the moves of F writers who each moved one paragraph with another of its joined parts re-key
  the paragraph's followers at every import: each import is linear in F, and their total is
  quadratic (40 s for 8,000 followers waiting one by one; in one batch it costs what 0.1.0's does).
  Heads made one at a time right before where many followers' walks start change every follower's
  target, so each costs F (22 ms a head at 8,000 followers; a paste of 2,000 paragraphs there, which
  settles after each, 9 s). An import of another's move of a part on a book of 10,000 paragraphs
  costs about 4 ms with a paragraph of 1,000 joined parts (0.1.0: 0.02 ms), and a chain of 3,000 cuts
  in a moved paragraph 28 ms (0.1.0: 12 ms). Tests hold the growth of each by a count of the work
  (`Stats::section_work`), so none can grow worse unnoticed. A close of a step in a register with many
  yielding writes reads its writes.
- **Keys grow** by one component per move into the run of sections split from one moved section;
  a key has at most 64 components (a constant of the format), past which a move is refused
  (`LimitKind::KeyDepth`). Ordinary editing stays at one to five.
- **Peer ids are the caller's**: two writers with one id fork a document. The engine refuses two
  operations of one id where they meet, and can do no more about it. Take a new one
  (`PeerId::random`) each time a document is opened: a peer that goes on from a snapshot older than
  what it had sent is two writers. A server must bind peer ids to writers (`update_info` says whose
  operations an update holds). New ids cost little: an insertion carries, for each peer that has
  set marks, which of them its writer had seen (2 to 12 bytes a peer, once per run of typing).
- **A writer can push the clock**: an operation with a Lamport time at the end (2^53 - 1) is valid, and
  from then on writes of different peers to one register tie (the larger peer id wins; a peer's own
  follow each other). `Limits::max_lamport_ahead` lets a server refuse it.
- **Time** (release builds on an Apple M4 Pro). An import costs its operations, and one pass over
  the text its deletions and undos name however often they name it (2,000 deletions, or 2,000 undo
  operations, of a whole document of 80,000 pieces, 28 KB: 5 ms). Three things cost more than an
  input's size: **each mark operation visits the pieces it names** (100 marks of a whole document of
  80,000 pieces, 2 KB: 0.8 to 0.9 s; marks over staircases of n characters take n times n steps:
  50 KB, 0.5 s), **each undo operation reads every register it
  turns on or off** (the fields, map entries and sections' places that the choices it names wrote: 50
  undo operations of a move of 16,000 sections, 618 bytes, 0.34 s; a move, its undo and its redo cost
  in proportion to its sections, 16,000 sections: 28, 48 and 45 ms to make, 26, 32 and 36 ms to
  import), and
  **insertions at one place at the same time** are compared with each other: two histories of n and m
  insertions, each before the last one, merge in n times m steps (3,000 and 3,000: 55 ms; 20,000 and
  20,000: 4 s; forwards, as people type, 28 ms), and n writers' first characters in n times n (20,000:
  3 s); **moves into one gap at the same time** likewise (n crafted moves with the same origins, none
  having seen another: n times n steps; 10,000: 0.3 s, 20,000: 1.7 s). One after another, wherever they
  go in the gap, moves cost in proportion to them (20,000 crafted moves into one gap, each before the
  last one, 0.3 MB: 13 ms at its start, 33 ms in its middle; 160,000: 0.11 s and 0.34 s), and so do
  sections made one after another at one place (40,000: 0.17 s). **A move of more than 32 sections** places
  every section of the document again, about what a load of the document costs (a move of every
  section of a document of 16,000 sections, 61 KB: 28 ms; of 128,000 sections, 0.5 MB: 0.6 s, where
  its load takes 0.34 s): the sequence numbers its leaves again at every split of one, which grows as
  the square of the leaves and shows past about 64,000 sections, in a load too, and the leaves such a
  move empties stay until the document is loaded again. A
  document cut into a million separate pieces (a character typed at a random place a million times)
  loads in about 5 s and a keystroke in it takes 0.1 ms at the 99th percentile; a book typed from start
  to end is 40,000 pieces and loads in 35 to 45 ms (`examples/perf.rs`, whose 10,000 paragraphs each
  start with an embed of 13 fields: 43 ms).
- **An undo of a mark lets an older value of the same key show again**, also one older than a
  concurrent one, when the mark that won is taken away.
- The wire is its own, not Yjs's or Automerge's (format version 4; versions 1 to 3 are still read:
  version 3 is 0.1.0's, versions 1 and 2, which have no sections, and version 1 no copies).

## Format stability

What a replica writes (updates, snapshots, version vectors, cursors) is a format of its own,
FORMAT.md, with a version number in every update and snapshot. 0.2.0 writes version 4 and reads 1
to 4; 0.1.0 wrote version 3 and reads 1 to 3, and refuses version 4 whole.

- **A reader refuses a version newer than its own** (`Error::UnsupportedFormat`) and never guesses.
  How a version reads the ones before it is written in FORMAT.md (version 3 reads versions 1 and 2
  as written: nothing of them means otherwise in version 3).
- **A change of meaning is a new version, also where no byte changes.** Two replicas that read the
  same operations differently hold different documents and cannot tell, so a change of a rule
  under "What the operations mean" in FORMAT.md (which value a register shows, which elements a
  mark reaches, what a copy reads, what an undo takes back) takes a new version number exactly as a
  new tag or field does. The version says how every byte of the input is read, not only how it is
  laid out.
- **Until 1.0.0** a minor release (0.1 to 0.2) may move to a new format version; its CHANGELOG
  says what changed and which versions it still reads.
- **Version 4 is the format of 0.2.0**: it adds a yielding field write, moves with links and
  deletions again (tags 15, 16 and 17). An input of version 1 to 3 holds none of them and reads as
  0.1.0 reads it; a document that mixes operations of both versions reads alike on every replica of
  0.2.0 (a 0.1.0 replica refuses the version 4 updates, so it cannot read it otherwise).
- **Version 3 is the format of 0.1.0**, the first release; versions 1 and 2 were never released.
  What the three mean is what 0.1.0 does with them. Before the release their meaning changed
  without a new number (the rule of registers, which 0.1.0 applies to all three; a copy's marks),
  which this rule forbids from 0.1.0 on: a later release that reads version 3 reads it as 0.1.0
  does.
- **What 1.0.0 is to promise**: every 1.x reads what every earlier 1.x wrote, with the meaning
  that release gave it, and a document written by a 1.x can always be loaded by a later 1.x; a new
  format version in 1.x only adds what an older 1.x cannot express. A change that would make two
  1.x replicas of one document read it differently is 2.0. (Not in force before 1.0.0.)

## Status

0.2.1 (format 4, as 0.2.0; less memory, the same bytes written and the same API), released on
crates.io on 2026-12-16. 0.2.0 (format 4: links, yielding field writes, a digest that reads the
ids shown) was released on 2026-12-12, 0.1.0 on 2026-12-04, the first release. Written and tested in 2026 as the
engine of a writing app's sync, alone and behind that app's editor; nothing in it is about the app.

What was tested, and how:

- **The crate's own tests** (`cargo test`, under two minutes in debug): each part against a model
  (the sequence against a `Vec` in three units, the order against two references, marks against
  their definition after every step, change sets applied to a mirror), random sessions of every
  kind of operation among replicas with different rules delivered in random orders and in parts,
  with undo, redo, aborted transactions and reloads, crafted operations among honest ones, the
  decoder on mutated input, and the cases of undo, marks, copies and moves one by one; random
  sessions with moves of sections (one to three at a time, to random places, aborted, undone and
  redone) whose every step is held against keys and an order computed from scratch and against
  the change sets applied to a mirror (`tests/sections.rs`; 20,000 sessions of 120 steps pass in
  release). The longer runs (`--ignored`, in release) are the same sessions by the tens of
  thousands, and measurements.
- **Behind an editor**: an editor's document model (paragraphs, headings, lists, images,
  comment threads, settings) kept in one document of this crate, every paragraph a section that
  moves as itself, with splits and joins, judged by random sessions of three replicas (50 actions
  each, late, repeated and partial delivery, reloads from snapshots, relays) against what the writers
  did and what undo is to do. The last runs, in release on fresh seeds, were 100,000 sessions on the
  crate of 2026-12-03, 40,000 on the crate as it is now, and two sessions of 100,000 actions each. In
  none of them did the replicas diverge, a character, a paragraph or their order get lost or doubled,
  or an undo or a redo miss its place. 13 of the 140,000 sessions failed a check of the editor's (each
  fails the same way on the crate before the fuzzing's fixes), each where two writers' changes met at
  one place at the same moment. Ten are of kinds that are understood, in which the crate did what its
  rules say: 8 a mark the check expected on text typed beside or inside a formatted range at the same
  time as the formatting (in 7 a deleted character or paragraph marker lay between the text and the
  range); 1 where words typed into a paragraph that another writer removed or joined at the same time
  show as a paragraph of their own, which the check reads as an effect of an undo; 1 text typed at the
  end of a paragraph at the same moment as an image was put after it, which belongs to the image's
  section and stays with the image when the paragraph is moved and the move undone. Three are of
  kinds not yet understood, and are still being looked into: 1 where words typed into a paragraph
  that another writer removed or joined at the same time show as a paragraph of their own, which the
  check reads as a paragraph a move should have taken along; 2 the style of a paragraph that is not
  shown (a redo removed it again; an undo took out the only words it showed), which the check reads
  as if it were shown. On a document of
  10,000 paragraphs a move takes about 0.015 ms in the crate (the move, its update and the close of its
  undo group; 0.07 ms with the editor's own work around it) and adds about 20 bytes to a snapshot.
- **Hostile input**: an hour of crafted and mutated updates imported as a server receives them,
  behind the editor, on the crate of 2026-12-03 (271 million inputs, the machine shared with other
  runs): no panic, at most 1.2 MB held for one input.
- **Coverage-guided fuzzing** (`fuzz/`: cargo-fuzz and libFuzzer on nightly, debug assertions and
  overflow checks on). Six targets: bytes imported as an update (into an empty replica, one with
  history, and a server's with tight limits); several updates as one batch, in two orders; bytes
  loaded as a snapshot, also with its checksum made right; what a server reads first
  (`update_info`, version vectors, cursors); whole sessions of three replicas read from the fuzzer's
  bytes (every operation of the API, delivery late, repeated, partial and in batches, reloads,
  cursors, the read API); and honest updates mutated on their way to the replica they were meant
  for. Behind every input: what is refused changes nothing; what is taken keeps the invariants, stays
  within the replica's limits, says truly how much of it waits (and under
  `ImportPolicy::RejectIfPending` nothing of it waits), gives the text through its change sets, loads
  back from its snapshot to the same bytes, and changes nothing when it comes again; replicas that
  have everything show the same; memory is held in proportion to the input (memory is coverage too:
  the fuzzer looks for inputs that hold more for their size), and nothing leaks. On 2026-12-03, 6.9
  hours on 12 cores (83 core-hours), 1.29 billion executions: `small_decoders` 552 million,
  `snapshot` 452 million, `import_update` 168 million, `mutated_session` 71 million, `import_batch`
  38 million, `session` 7.8 million. Line coverage of `src/` by all targets: 93.4 % (84.3 % from the
  seed corpora alone; `codec.rs` 97.8 %, `sync.rs` 98.0 %, `integrate.rs` 95.6 %, `sections.rs`
  93.4 %, `labels.rs` 98.5 %, `undo.rs` 95.1 %, `oplog.rs` 98.3 %, `pending.rs` 93.4 %, `cursor.rs`
  91.3 %, `registers.rs` 84.9 %). It found three faults, all with crafted input, fixed that day
  (CHANGELOG): an operation integrated over the counters of another of its id, two ways (a snapshot
  whose move waited for an id it takes itself; an update after an operation it woke), and an update
  given to `Doc::from_snapshot` read as a snapshot; and that `Change::Reset` did not say it stands for
  the changes after it. No other panic, no timeout (those it reported came while the machine slept or
  stalled; each such input takes under 0.2 s), no leak. The five targets that import ran 30 minutes
  more each on the last change of that day, which made an import ready in order as cheap as before
  those fixes (36 million executions): nothing found. Of the inputs the byte targets kept (their
  corpora), imported or loaded in a release build: beyond the 95 KB of tables a replica makes at its
  first operation, at most 33 bytes held a byte of input (inputs of 1 KB or more; change sets not
  taken yet are bounded by `Limits::max_change_bytes`), and at most 1.5 ms. Not reached, by the
  fuzzer or by the crate's own tests: an undo's repair of the registers another undo left
  (`left_behind` in `src/registers.rs`).
- **A review of the fuzzing** (2026-12-04) planted ten faults in the decoder and the import: three
  escaped the targets in 15 minutes each, and five the crate's tests, because nothing looked at what
  a replica keeps within its limits or at what an import says waits. It found, by reading, that what
  an import drops (a forked writer's operation) left operations waiting past the limits and
  uncounted; checking the fix with random sessions of a forked writer found that such a replica's own
  snapshot could be refused with its limits. Both were fixed that day (CHANGELOG); the targets now
  hold every import to the limits and to its counts, a test holds each check of the decoder at its
  edge (the crate's tests now fail with every planted fault), and the six targets ran 30 minutes each
  on the fixed code (100 million executions): nothing found. On the fuzz corpora and on 50,000 random
  sessions with a forked writer, the fixed crate holds and writes what the crate before the fixes did;
  only what an import says waits, and the reason for 21 refusals, differ.
- **Where**: macOS (arm64) by its author, on rustc 1.88.0 (`rust-version`), 1.89.0 and 1.97.1, clippy
  on 1.97.1 and 1.99.1; and CI (`.github/workflows/ci.yml`): the tests on stable and 1.88.0, clippy,
  rustdoc and rustfmt, on Linux and macOS at every push, and once a month the long runs and
  measurements in release on fresh seeds (its first scheduled run, 2026-11-30, failed on the one
  long test known to fail then, moves into one gap, which the change of 2026-12-01 fixed) and each
  fuzz target for five minutes (first run on CI by hand on 2026-12-04: nothing found).
- **Not done**: a second implementation of FORMAT.md, use by anyone but its author, an audit by
  someone outside.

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

The fuzz targets (`fuzz/`, a workspace of its own and not part of the crate) need nightly and
cargo-fuzz (`cargo install cargo-fuzz`). `-s none`: no sanitizer (the crate has no unsafe code);
`-a`: debug assertions and overflow checks.

```bash
cargo run --release --manifest-path fuzz/Cargo.toml --example seeds -- fuzz/corpus  # seed corpora
cargo +nightly fuzz list                                         # the six targets
cargo +nightly fuzz run -s none -a session -- -max_len=8192      # one target, until stopped
cargo +nightly fuzz run -s none -a import_update -- -max_len=16384 -dict=fuzz/dict/format.dict
cargo +nightly fuzz run -s none -a snapshot -- -fork=4 -max_len=16384 -dict=fuzz/dict/format.dict
cargo +nightly fuzz coverage -s none session fuzz/corpus/session # what a corpus reaches
cargo run --release --manifest-path fuzz/Cargo.toml --example replay -- session fuzz/artifacts/session
```

`examples/replay.rs` runs inputs through a target without libFuzzer, `minimize_session.rs` cuts a
failing `session` input down to the steps that fail, `measure.rs` reports what the inputs of a
corpus cost in memory and time. A failure prints the input's file; `IW_FUZZ_TRACE=1` replays a
session step by step.

The long runs take their sizes and first seed from the environment (`CRDT_SESSIONS`, `CRDT_SEED`,
`CRDT_STEPS`, and the others named at each test); a failure prints the seed that replays it. CI
(`.github/workflows/ci.yml`) runs the tests on stable and on 1.88.0, clippy, rustdoc and rustfmt on
Linux and macOS at every push and pull request, and once a month the long runs on fresh seeds and each
fuzz target for five minutes from its seed corpus (both can also be started by hand, with a seed).

The comparison with Yrs and Loro ("How it compares with Yrs and Loro" above) is `compare/`, a
package and workspace of its own that depends on the two libraries (the crate does not):
`cargo run --release --manifest-path compare/Cargo.toml`, and `-- --quick --runs 1` for a short
check that every library passes every workload.
