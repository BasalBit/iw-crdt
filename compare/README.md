# iw-crdt, Yrs and Loro on the same workloads

One program runs every workload below with each of the three libraries and prints the tables at the
end of this file. From the repository's root:

```bash
cargo run --release --manifest-path compare/Cargo.toml                        # everything, five runs
cargo run --release --manifest-path compare/Cargo.toml -- --runs 7 --only traces,book
cargo run --release --manifest-path compare/Cargo.toml -- --quick --runs 1    # small sizes, a check
```

The first run downloads the eight editing traces (3 MB, with `curl`) into `compare/.cache` and
checks each against its SHA-256; it prints Markdown tables and writes them, with every run's
value, to `compare/results/results.md` and `results.json`. `--only` takes `traces`,
`concurrent`, `keystrokes`, `book`, `rich`, `apart` and `undo`. The program is a package of its
own (`compare/Cargo.toml`, its own workspace, `publish = false`); the crate itself keeps no
dependency.

A full run takes about seven minutes on the machine below, most of it Yrs applying the two
longest traces in one transaction and typing the rich text.

## What is measured

Every workload is run five times for each library, **each time in a process of its own** (the
program starts itself for every measurement, so that no library runs on a heap that another
workload or library left behind: Yrs's one transaction for automerge-paper took 31 s in a fresh
process and 41 to 51 s in one that had run the other workloads before). Each table gives the
median and, in brackets, the lowest and the highest run; the order of the three libraries turns
from run to run. Times are wall-clock (`std::time::Instant`) in a release build; memory is what a
counting global allocator (the same for the three, `src/alloc.rs`) sees held. **After every
workload every replica of every library is checked** against the text (and the formatting) the
workload must give; a library that panics or gives another text is shown as `failed` with the
reason under the tables, and the others go on.

- **Editing traces** (`traces`): the six single-writer traces of
  [josephg/editing-traces](https://github.com/josephg/editing-traces) (the `ascii_only` copies, in
  which positions in characters, UTF-8 bytes and UTF-16 units are the same numbers), each applied
  to an empty document **a transaction per trace transaction** (a keystroke, a paste), as an editor
  sends them and as [crdt-benchmarks](https://github.com/dmonad/crdt-benchmarks) applies its trace
  (B4), and **all in one transaction**, as Loro's own
  [`b4_bench`](https://github.com/loro-dev/loro/blob/main/crates/examples/examples/b4_bench.rs)
  applies it. The end text is compared with the trace's. Then: the snapshot (time to encode, size),
  a load of it into a new replica up to the text in hand (Loro decodes part of a snapshot only when
  it is read, so reading the text is part of every load here), the memory the loaded replica
  holds, every update exported, and imported into a new replica up to the text.
- **Concurrent editing traces** (`concurrent`): `friendsforever` (2 writers) and `clownschool` (3
  writers). Each writer is a replica; each trace transaction is made by its writer's replica after
  that replica has imported exactly the earlier transactions the trace names as its parents (and
  what they came after), each transaction's update made the way the library documents for
  sending a local change (Yrs: `TransactionMut::encode_update_v1`; Loro:
  `subscribe_local_update`; iw-crdt: `export_since` the version before). Then a new replica takes
  every update in the trace's order, one by one (the merge), and the measures of the single-writer
  traces follow for it.
- **Keystrokes from another replica** (`keystrokes`): two replicas load the snapshot of
  automerge-paper's document with its whole history; one types 5,000 keystrokes at the end, each
  a transaction whose update the other imports at once. The 50th and 99th percentiles of each.
- **A book** (`book`): 10,000 paragraphs of 30 to 102 generated words (659,940 words, 4.3 MB),
  typed a word a transaction at the end; its snapshot, a load of it, the memory held, and 5,000
  keystrokes at its end from another replica as above.
- **Rich text** (`rich`): one writer types 20,000 words a character a transaction, mostly at the
  end and now and then before an earlier word, deletes a word now and then, and formats as it
  goes: bold over a word, italic over three, a link over a word, a comment (a mark whose value is
  the comment's id) over eight, bold taken off a word. Every insertion is made right after a
  character without marks, so what it gets does not depend on how a library grows marks at their
  edges (that is in the next section). Then a read of the formatted text as runs, compared with
  what the script computed, on the writer's replica, on one loaded from its snapshot and on one
  that imported its updates.
- **Two replicas apart** (`apart`): a document of 1,000 paragraphs; two replicas each make 5,000
  edits without seeing the other's (one in the odd paragraphs, one in the even ones, a word
  inserted or deleted inside a paragraph), then each imports the other's edits as one update.
  The merged text is known and the same for every library.
- **Undo and redo** (`undo`): A types 2,000 words a keystroke at a time and B a word after each of
  A's, each seeing the other's before going on; A's every word is one step of its undo manager.
  Then A undoes its 2,000 steps one after another (B's words must stay, A's go) and redoes them
  (the text must be what it was), and B imports each result.

### Choices that could favour one library

Each library is used through its public API, as its documentation shows, with its defaults where
nothing else is said:

- **iw-crdt**: `Doc` with `record_changes: false` (nothing here reads the change sets an editor
  applies; Yrs and Loro run without observers too), marks with `MarkRules` (bold and italic grow at
  their end, a link and a comment never). Its snapshot is `Doc::snapshot`, its updates
  `export_since`. Undo: `DocOptions::undo` with room for 2,010 steps (its default is 1,000), a
  step per `close_group`.
- **Yrs**: `Doc::with_client_id` and its defaults: deleted content is garbage-collected (Yrs keeps
  the length of deleted text, not its characters; iw-crdt and Loro keep the whole history),
  offsets in UTF-8 bytes. **Snapshots are encoded in Yjs's v2 encoding**
  (`encode_state_as_update_v2`), which the Yjs documentation says compresses better and which
  crdt-benchmarks stores Yjs documents in; the size in the default v1 encoding is a row of its
  own. Updates between replicas are v1, the default. Yrs has one form for a snapshot and for all
  updates (the whole state as an update). Undo: `UndoManager` over the text, local edits made in
  transactions of a tracked origin, `reset` at the end of each step (it otherwise joins changes
  made within 500 ms).
- **Loro**: `LoroDoc` with a fixed peer id, `commit` after every transaction, marks configured with
  `config_text_style` on every replica (bold and italic `After`, link and comment `None`).
  Snapshots are `ExportMode::Snapshot` (what crdt-benchmarks says the Loro team recommends), all
  updates `ExportMode::all_updates`. Undo: `UndoManager` with room for 2,010 steps (its default
  is 100), a step between `group_start` and `group_end`.
- **A merge takes the updates one by one**, each with the library's `import`, as a replica that
  receives them as they come does. Loro documents `LoroDoc::import_batch` for many updates at once
  (and iw-crdt has `Doc::import_batch`); neither is timed here. The same history as one update,
  imported into a new replica, is the row "updates: import into a new replica" of each trace.
- What is timed is only the library's work: the traces are read, the scripts generated and the
  expected texts computed before any timer starts.

## What they can do

Paragraph moves are not timed: the three do different things there. This is what each offers,
from its own documentation (links below the table).

| | iw-crdt | Yrs 0.28.2 | Loro 1.19.1 |
|---|---|---|---|
| A paragraph moves as itself (what others type into it meanwhile goes with it) | yes: sections, `Transaction::move_sections` | no move operation | no move inside a text; `LoroMovableList::mov` and `LoroTree::mov` move list items and tree nodes |
| Undo of one's own changes among others' | built in: `Doc::undo`, `redo`, a step per `close_group` (1,000 steps kept by default) | `UndoManager`, by the origin of transactions (changes within 500 ms are one step unless `reset`) | `UndoManager`, of the local peer's changes (100 steps kept by default) |
| How a mark grows over text typed at its edges | a rule per key (`MarkRules`: before, after, both, none) | no setting: formatting attributes, as in Yjs | a rule per key (`config_text_style`: before, after, both, none), set on each document at run time |
| Other shared types | one sequence of text and embeds, fields of embeds, named maps | text, array, map, XML, sub-documents | text, list, movable list, map, tree, counter |
| Earlier versions of a document | no | snapshots of a version, with garbage collection off | `checkout`, `fork_at` any version |
| Wire format | its own (`FORMAT.md`) | Yjs's: exchanges updates with Yjs in JavaScript | its own |
| Deleted text | kept | collected by default (`skip_gc` keeps it) | kept |
| Other crates in its build (`cargo tree -e normal`, default features, as `compare/Cargo.lock` resolves them) | 0 | 33 | 106 |
| `unsafe` in its own sources (blocks, functions, impls) | none: `#![forbid(unsafe_code)]` | 67 (`src/` of yrs) | 36 (loro-internal 23, loro-common 5, loro-thunderdome 4, loro-delta 3, loro-rle 1) |
| Released on crates.io | no (0.1.0 not released) | yes, since 2020 (84 versions) | yes, since 2022 (51 versions) |
| Licence | MIT | MIT | MIT |

Sources (read for the versions named; counts of dependencies and of `unsafe` taken from the
sources Cargo downloaded for `compare/Cargo.lock`, with `grep -E "unsafe *(\{|fn |impl )"`):

- iw-crdt: this repository's README ("What is in it") and the documentation of `Transaction`,
  `Doc` and `MarkRules`.
- Yrs: [Text](https://docs.rs/yrs/0.28.2/yrs/types/text/trait.Text.html),
  [Array](https://docs.rs/yrs/0.28.2/yrs/types/array/trait.Array.html),
  [UndoManager](https://docs.rs/yrs/0.28.2/yrs/undo/struct.UndoManager.html) and its
  [Options](https://docs.rs/yrs/0.28.2/yrs/undo/struct.Options.html),
  [Doc Options](https://docs.rs/yrs/0.28.2/yrs/doc/struct.Options.html) (`skip_gc`),
  [Snapshot](https://docs.rs/yrs/0.28.2/yrs/struct.Snapshot.html) and
  [ReadTxn](https://docs.rs/yrs/0.28.2/yrs/trait.ReadTxn.html) (`encode_state_from_snapshot`,
  which needs `skip_gc`),
  [the crate's root](https://docs.rs/yrs/0.28.2/yrs/) (its types),
  [Yjs's README on the v2 update format](https://github.com/yjs/yjs#using-v2-update-format),
  [crates.io](https://crates.io/crates/yrs).
- Loro: [LoroText](https://docs.rs/loro/1.19.1/loro/struct.LoroText.html) (`mark`, its expand
  types), [LoroDoc](https://docs.rs/loro/1.19.1/loro/struct.LoroDoc.html) (`config_text_style`,
  `checkout`, `fork_at`, `subscribe_local_update`),
  [LoroMovableList](https://docs.rs/loro/1.19.1/loro/struct.LoroMovableList.html),
  [LoroTree](https://docs.rs/loro/1.19.1/loro/struct.LoroTree.html),
  [UndoManager](https://docs.rs/loro/1.19.1/loro/struct.UndoManager.html),
  [ExportMode](https://docs.rs/loro/1.19.1/loro/enum.ExportMode.html),
  [crates.io](https://crates.io/crates/loro).

## Reading the numbers

- **Where iw-crdt is larger and slower to load.** It keeps every operation and every deleted
  character in memory with the indexes that find them (its README, "Limits"), and a trace that
  jumps from place to place makes an operation of each insertion at another place: after
  automerge-paper it holds 28 MB where Yrs and Loro hold about 2 MB, its snapshot is 1.4 MB
  against their 160 and 229 KB, and a load builds all of it again (71 ms). On text typed from start
  to end (the book) its snapshot is the size of the text.
- **Yrs's local edits** find their position by walking the text's items from its start
  (`find_position` in yrs's `src/types/text.rs`), so an edit costs in proportion to the pieces
  before it: 3.2 s for automerge-paper, 15 s for the rich text, whose marks are items of the text
  too. It collects deleted items and merges adjacent ones when a transaction commits
  (`TransactionMut::commit`), so in one transaction for a whole trace the walk grows longer
  still. Taking another replica's update does not search by position, and is the fastest of the
  three.
- **Loro's loads** decode what is read when it is read (`LoroDoc::from_snapshot_bytes`:
  "Container state is decoded lazily where possible"), here the text, so its loads are the fastest
  and hold the least until more is asked of the document. Its snapshot holds the history and the
  state (`ExportMode::Snapshot`), which is why the book's is twice its text.
- **Updates taken one by one**: friendsforever's 26,000 small updates cost Loro about 26 µs each
  to take in order, where the same history as one update takes 12.4 ms (its `import_batch` is not
  timed); an undo among another replica's typing takes Loro about 0.35 ms, the others about a
  microsecond.
- **Where iw-crdt is behind on small steps and on the wire.** A keystroke at the end of the book
  with its update takes it 1.6 µs, Yrs 0.5 µs and Loro 0.8 µs (at the end of automerge-paper, whose
  text is in pieces: iw-crdt 1.6 µs, Loro 0.8 µs, Yrs 35 µs); another replica's keystroke takes it
  1.8 to 3.2 µs, Yrs 0.5 to 0.7 µs. Its updates are the largest of the three for offline edits (124 KB against 62 and 57 KB)
  and, after Loro's, for keystrokes sent one by one (friendsforever: 947 KB, Yrs 362 KB, Loro
  2.28 MB).

## Results

The run the repository's README quotes, made on 2026-12-04 on an Apple M4 Pro (14 cores, 24 GB),
macOS 27.0.1, with rustc 1.97.1, yrs 0.28.2, loro 1.19.1 (loro-internal 1.19.2) and iw-crdt at
`a367083c07b6`, the traces at `762fa6c51605`: five runs each, medians with the lowest and the
highest run in brackets. The program prints the same tables, and `compare/results/results.json`
(committed with `results.md`, the program's own output) holds every run's value.

### Key numbers

| | iw-crdt | Yrs | Loro |
|---|---:|---:|---:|
| automerge-paper: 259,778 edits, a transaction each | 106 ms | 3.15 s | 121 ms |
| automerge-paper: the same edits in one transaction | 101 ms | 31.26 s | 52.3 ms |
| automerge-paper: memory held after the edits | 28.36 MB | 2.25 MB | 2.06 MB |
| automerge-paper: snapshot size | 1.39 MB | 159.9 KB | 229.4 KB |
| automerge-paper: load the snapshot, to the text | 70.8 ms | 2.60 ms | 0.25 ms |
| automerge-paper: every update imported into a new replica | 66.0 ms | 2.48 ms | 4.44 ms |
| friendsforever (2 writers): each keystroke made and sent, the other's taken | 35.0 ms | 93.2 ms | 823 ms |
| friendsforever: a new replica takes those updates one by one | 22.4 ms | 16.2 ms | 681 ms |
| friendsforever: the same history as one update, into a new replica | 3.50 ms | 0.41 ms | 12.4 ms |
| friendsforever: the updates sent, their size together | 946.9 KB | 362.1 KB | 2.28 MB |
| Book of 660,000 words: load the snapshot, to the text | 9.91 ms | 5.58 ms | 5.89 ms |
| Book: memory held after a load | 4.54 MB | 4.29 MB | 17.16 MB |
| Book: a keystroke at its end and its update, p50 | 1.6 µs | 0.5 µs | 0.8 µs |
| Book: another replica's keystroke taken, p99 | 3.0 µs | 0.6 µs | 7.7 µs |
| Rich text: 130,081 keystrokes and 8,744 marks, a transaction each | 38.6 ms | 14.79 s | 127 ms |
| Rich text: read the formatted text | 3.31 ms | 3.43 ms | 12.0 ms |
| Two replicas, 5,000 offline edits each: one takes the other's | 7.88 ms | 15.1 ms | 10.9 ms |
| Two replicas: the update of one's 5,000 edits, its size | 124.0 KB | 62.3 KB | 56.9 KB |
| Undo 2,000 steps of one's own among another's typing | 1.56 ms | 1.39 ms | 709 ms |

### Editing traces

**automerge-paper**

| | iw-crdt | Yrs | Loro |
|---|---:|---:|---:|
| apply, a transaction per edit | 106 ms (106–110) | 3.15 s (3.13–3.17) | 121 ms (121–128) |
| memory held after the edits | 28.36 MB | 2.25 MB | 2.06 MB |
| apply, all in one transaction | 101 ms (99.4–102) | 31.26 s (30.90–31.98) | 52.3 ms (52.1–54.3) |
| snapshot: encode | 4.61 ms (4.47–4.97) | 0.57 ms (0.55–1.35) | 2.45 ms (2.30–3.19) |
| snapshot: size | 1.39 MB | 159.9 KB | 229.4 KB |
| snapshot: load, to the text | 70.8 ms (69.9–74.0) | 2.60 ms (2.47–2.83) | 0.25 ms (0.22–0.37) |
| memory held after a load | 29.45 MB | 2.25 MB | 516.9 KB |
| updates: export all | 2.14 ms (2.10–2.22) | 0.29 ms (0.28–0.30) | 0.16 ms (0.14–0.17) |
| updates: size | 1.39 MB | 223.4 KB | 251.5 KB |
| updates: import into a new replica, to the text | 66.0 ms (65.3–67.5) | 2.48 ms (2.41–2.56) | 4.44 ms (4.28–5.31) |
| snapshot: size in Yrs's v1 encoding | – | 223.4 KB | – |

**seph-blog1**

| | iw-crdt | Yrs | Loro |
|---|---:|---:|---:|
| apply, a transaction per edit | 43.6 ms (43.2–43.9) | 2.51 s (2.50–2.55) | 63.9 ms (63.2–66.1) |
| memory held after the edits | 8.41 MB | 2.86 MB | 2.94 MB |
| apply, all in one transaction | 39.7 ms (39.0–40.3) | 14.70 s (14.62–15.14) | 26.9 ms (26.7–27.7) |
| snapshot: encode | 1.98 ms (1.93–2.07) | 0.65 ms (0.58–0.84) | 3.47 ms (3.44–3.53) |
| snapshot: size | 643.1 KB | 135.2 KB | 327.5 KB |
| snapshot: load, to the text | 25.1 ms (24.6–25.6) | 3.59 ms (3.55–3.76) | 0.22 ms (0.21–0.23) |
| memory held after a load | 8.25 MB | 2.85 MB | 493.9 KB |
| updates: export all | 0.85 ms (0.83–0.86) | 0.34 ms (0.33–0.35) | 0.22 ms (0.21–0.23) |
| updates: size | 643.0 KB | 217.7 KB | 345.4 KB |
| updates: import into a new replica, to the text | 23.5 ms (23.2–23.6) | 3.45 ms (3.40–3.53) | 7.39 ms (7.33–7.70) |
| snapshot: size in Yrs's v1 encoding | – | 217.7 KB | – |

**rustcode**

| | iw-crdt | Yrs | Loro |
|---|---:|---:|---:|
| apply, a transaction per edit | 19.1 ms (19.0–19.6) | 673 ms (670–681) | 23.5 ms (23.3–23.7) |
| memory held after the edits | 6.02 MB | 2.06 MB | 2.57 MB |
| apply, all in one transaction | 18.0 ms (18.0–18.5) | 2.08 s (2.06–2.08) | 13.6 ms (13.5–13.8) |
| snapshot: encode | 2.02 ms (1.98–2.08) | 0.36 ms (0.35–0.38) | 3.36 ms (3.29–3.44) |
| snapshot: size | 825.5 KB | 109.1 KB | 355.1 KB |
| snapshot: load, to the text | 18.2 ms (17.8–18.4) | 2.05 ms (2.02–2.08) | 0.26 ms (0.24–0.28) |
| memory held after a load | 5.88 MB | 2.06 MB | 628.3 KB |
| updates: export all | 0.59 ms (0.59–0.60) | 0.20 ms (0.18–0.20) | 0.37 ms (0.36–0.40) |
| updates: size | 825.5 KB | 168.5 KB | 626.6 KB |
| updates: import into a new replica, to the text | 16.3 ms (16.1–17.1) | 1.92 ms (1.90–1.96) | 6.87 ms (6.80–6.95) |
| snapshot: size in Yrs's v1 encoding | – | 168.5 KB | – |

**sveltecomponent**

| | iw-crdt | Yrs | Loro |
|---|---:|---:|---:|
| apply, a transaction per edit | 9.17 ms (9.07–9.40) | 202 ms (201–203) | 11.2 ms (11.0–11.8) |
| memory held after the edits | 2.69 MB | 956.8 KB | 1.11 MB |
| apply, all in one transaction | 8.47 ms (8.34–8.71) | 608 ms (604–623) | 6.19 ms (6.04–6.85) |
| snapshot: encode | 0.68 ms (0.66–0.71) | 0.16 ms (0.15–0.18) | 1.37 ms (1.34–1.38) |
| snapshot: size | 230.6 KB | 36.8 KB | 112.6 KB |
| snapshot: load, to the text | 8.10 ms (7.87–8.30) | 0.87 ms (0.86–1.01) | 0.10 ms (0.09–0.11) |
| memory held after a load | 2.62 MB | 956.2 KB | 179.2 KB |
| updates: export all | 0.27 ms (0.27–0.29) | 0.08 ms (0.08–0.11) | 0.11 ms (0.10–0.11) |
| updates: size | 230.6 KB | 62.1 KB | 145.1 KB |
| updates: import into a new replica, to the text | 7.48 ms (7.40–7.70) | 0.81 ms (0.78–0.85) | 3.28 ms (3.23–3.36) |
| snapshot: size in Yrs's v1 encoding | – | 62.1 KB | – |

**json-crdt-patch**

| | iw-crdt | Yrs | Loro |
|---|---:|---:|---:|
| apply, a transaction per edit | 6.96 ms (6.89–7.11) | 120 ms (117–121) | 9.60 ms (9.55–9.73) |
| memory held after the edits | 2.16 MB | 770.3 KB | 1.02 MB |
| apply, all in one transaction | 6.37 ms (6.26–6.45) | 431 ms (420–441) | 4.48 ms (4.43–4.54) |
| snapshot: encode | 0.52 ms (0.49–0.53) | 0.19 ms (0.19–0.20) | 1.05 ms (1.01–1.07) |
| snapshot: size | 180.3 KB | 68.9 KB | 84.5 KB |
| snapshot: load, to the text | 5.32 ms (5.26–5.39) | 0.90 ms (0.88–0.91) | 0.13 ms (0.12–0.13) |
| memory held after a load | 2.10 MB | 768.4 KB | 223.6 KB |
| updates: export all | 0.19 ms (0.18–0.19) | 0.11 ms | 0.09 ms (0.08–0.12) |
| updates: size | 180.3 KB | 89.2 KB | 112.8 KB |
| updates: import into a new replica, to the text | 4.92 ms (4.89–4.95) | 0.82 ms (0.81–0.85) | 1.74 ms (1.67–1.78) |
| snapshot: size in Yrs's v1 encoding | – | 89.2 KB | – |

**json-crdt-blog-post**

| | iw-crdt | Yrs | Loro |
|---|---:|---:|---:|
| apply, a transaction per edit | 5.56 ms (5.46–5.66) | 65.3 ms (63.5–69.3) | 9.47 ms (9.46–9.82) |
| memory held after the edits | 1.15 MB | 509.3 KB | 604.7 KB |
| apply, all in one transaction | 4.84 ms (4.72–4.88) | 447 ms (439–458) | 3.73 ms (3.71–3.78) |
| snapshot: encode | 0.28 ms (0.27–0.29) | 0.14 ms (0.12–0.14) | 0.63 ms (0.62–0.67) |
| snapshot: size | 91.2 KB | 43.9 KB | 58.0 KB |
| snapshot: load, to the text | 2.94 ms (2.78–3.04) | 0.55 ms (0.50–0.57) | 0.10 ms (0.10–0.11) |
| memory held after a load | 1.12 MB | 507.3 KB | 158.7 KB |
| updates: export all | 0.11 ms (0.10–0.11) | 0.07 ms (0.06–0.07) | 0.04 ms |
| updates: size | 91.2 KB | 54.6 KB | 55.9 KB |
| updates: import into a new replica, to the text | 2.60 ms (2.55–2.71) | 0.50 ms (0.47–0.51) | 0.92 ms (0.90–0.93) |
| snapshot: size in Yrs's v1 encoding | – | 54.6 KB | – |


### Concurrent editing traces

**friendsforever**

| | iw-crdt | Yrs | Loro |
|---|---:|---:|---:|
| replay: each agent's edits, the others' updates as the trace says | 35.0 ms (34.3–36.2) | 93.2 ms (90.9–95.3) | 823 ms (818–833) |
| updates sent, together | 946.9 KB | 362.1 KB | 2.28 MB |
| merge: a new replica takes every update, one by one | 22.4 ms (22.0–23.3) | 16.2 ms (15.3–16.4) | 681 ms (676–689) |
| memory held after the merge | 1.43 MB | 432.0 KB | 6.50 MB |
| snapshot: encode | 0.27 ms (0.25–0.27) | 0.12 ms (0.11–0.12) | 2.22 ms (2.19–2.30) |
| snapshot: size | 77.7 KB | 33.0 KB | 72.2 KB |
| snapshot: load, to the text | 3.73 ms (3.67–3.78) | 0.46 ms (0.45–0.48) | 0.11 ms (0.10–0.11) |
| memory held after a load | 1.42 MB | 430.3 KB | 160.5 KB |
| updates: export all | 0.13 ms (0.12–0.14) | 0.06 ms (0.05–0.06) | 0.05 ms (0.05–0.06) |
| updates: size | 77.7 KB | 38.7 KB | 70.7 KB |
| updates: import into a new replica, to the text | 3.50 ms (3.45–3.56) | 0.41 ms (0.40–0.43) | 12.4 ms (12.3–12.8) |
| snapshot: size in Yrs's v1 encoding | – | 38.7 KB | – |

**clownschool**

| | iw-crdt | Yrs | Loro |
|---|---:|---:|---:|
| replay: each agent's edits, the others' updates as the trace says | 48.0 ms (47.5–48.6) | 85.6 ms (84.6–87.8) | 1.28 s (1.27–1.29) |
| updates sent, together | 849.7 KB | 331.4 KB | 2.04 MB |
| merge: a new replica takes every update, one by one | 20.0 ms (19.9–20.1) | 13.3 ms (12.9–13.5) | 548 ms (542–555) |
| memory held after the merge | 734.8 KB | 279.7 KB | 8.14 MB |
| snapshot: encode | 0.16 ms (0.15–0.16) | 0.09 ms | 2.31 ms (2.24–2.34) |
| snapshot: size | 49.4 KB | 28.7 KB | 72.0 KB |
| snapshot: load, to the text | 1.88 ms (1.88–1.92) | 0.32 ms (0.31–0.32) | 0.10 ms (0.10–0.11) |
| memory held after a load | 716.0 KB | 278.7 KB | 153.9 KB |
| updates: export all | 0.08 ms (0.07–0.09) | 0.04 ms | 0.06 ms (0.05–0.06) |
| updates: size | 49.3 KB | 32.9 KB | 72.0 KB |
| updates: import into a new replica, to the text | 1.72 ms (1.70–1.76) | 0.28 ms (0.28–0.29) | 15.5 ms (15.5–15.6) |
| snapshot: size in Yrs's v1 encoding | – | 32.9 KB | – |


### Keystrokes from another replica

**at the end of automerge-paper's document, with its whole history**

| | iw-crdt | Yrs | Loro |
|---|---:|---:|---:|
| a keystroke at the end and its update, p50 | 1.6 µs (1.5–1.6) | 35 µs | 0.8 µs |
| a keystroke at the end and its update, p99 | 2.8 µs (2.8–2.9) | 45 µs (43–45) | 1.0 µs (1.0–1.1) |
| another's keystroke taken, p50 | 2.0 µs | 0.5 µs | 4.0 µs (3.9–4.0) |
| another's keystroke taken, p99 | 3.2 µs (3.2–3.3) | 0.7 µs | 7.8 µs (7.4–7.8) |


### A book

**10000 paragraphs**

| | iw-crdt | Yrs | Loro |
|---|---:|---:|---:|
| type it, a word a transaction | 127 ms (125–130) | 220 ms (218–222) | 281 ms (277–283) |
| memory held by the replica that typed it | 5.95 MB | 8.39 MB | 17.19 MB |
| snapshot: encode | 7.61 ms (7.54–7.66) | 4.31 ms (4.03–4.35) | 7.00 ms (6.85–7.31) |
| snapshot: size | 4.29 MB | 4.29 MB | 8.57 MB |
| snapshot: load, to the text | 9.91 ms (9.80–9.92) | 5.58 ms (5.22–5.65) | 5.89 ms (5.73–5.90) |
| memory held after a load | 4.54 MB | 4.29 MB | 17.16 MB |
| a keystroke at the end and its update, p50 | 1.6 µs (1.5–1.6) | 0.5 µs | 0.8 µs |
| a keystroke at the end and its update, p99 | 2.8 µs (2.5–2.8) | 0.5 µs (0.5–0.6) | 1.0 µs |
| another's keystroke taken, p50 | 1.8 µs (1.7–1.8) | 0.5 µs | 3.9 µs (3.9–4.0) |
| another's keystroke taken, p99 | 3.0 µs (2.8–3.0) | 0.6 µs (0.6–0.7) | 7.7 µs (7.7–7.8) |


### Rich text

| | iw-crdt | Yrs | Loro |
|---|---:|---:|---:|
| type 130081 keystrokes and set 8744 marks, a transaction each | 38.6 ms (38.4–39.6) | 14.79 s (14.75–14.96) | 127 ms (127–129) |
| read the formatted text | 3.31 ms (3.24–3.67) | 3.43 ms (3.37–3.50) | 12.0 ms (11.5–12.5) |
| runs of one formatting | 12301 | 12301 | 12301 |
| snapshot: size | 517.7 KB | 394.5 KB | 488.6 KB |
| snapshot: load, to the formatted text | 26.7 ms (25.8–27.1) | 17.4 ms (17.2–17.5) | 10.7 ms (10.7–10.9) |
| updates: size | 517.6 KB | 626.7 KB | 310.9 KB |
| updates: import into a new replica, to the formatted text | 25.2 ms (24.9–26.0) | 17.5 ms (17.3–17.8) | 25.4 ms (24.5–25.4) |


### Two replicas apart

| | iw-crdt | Yrs | Loro |
|---|---:|---:|---:|
| 5000 edits on replica A, a transaction each | 4.44 ms (4.39–4.58) | 80.8 ms (80.1–82.2) | 4.88 ms (4.84–4.96) |
| A's edits exported | 0.21 ms (0.21–0.23) | 0.11 ms | 0.47 ms (0.45–0.48) |
| A's edits: update size | 124.0 KB | 62.3 KB | 56.9 KB |
| merge: A takes B's edits, to the text | 7.88 ms (7.78–8.02) | 15.1 ms (14.5–15.1) | 10.9 ms (10.7–11.0) |
| merge: B takes A's edits, to the text | 7.59 ms (7.52–7.84) | 13.2 ms (12.6–13.4) | 12.4 ms (12.4–12.5) |


### Undo and redo

| | iw-crdt | Yrs | Loro |
|---|---:|---:|---:|
| undo 2000 steps, one after another | 1.56 ms (1.53–1.56) | 1.39 ms (1.35–1.46) | 709 ms (700–721) |
| an undo, p50 | 0.7 µs | 0.6 µs (0.6–0.7) | 356 µs (350–363) |
| an undo, p99 | 1.7 µs (1.6–1.7) | 0.9 µs (0.8–0.9) | 698 µs (686–705) |
| redo 2000 steps, one after another | 1.73 ms (1.72–1.76) | 1.26 ms (1.21–1.28) | 6.49 ms (6.34–6.56) |
| a redo, p50 | 0.8 µs | 0.6 µs (0.5–0.6) | 3.2 µs (3.1–3.2) |
| a redo, p99 | 1.0 µs | 1.6 µs (1.5–1.7) | 3.8 µs (3.8–4.0) |

## The traces

The editing traces are Joseph Gentle's collection,
[github.com/josephg/editing-traces](https://github.com/josephg/editing-traces), at commit
`762fa6c51605c88a05ebe5c4b9d4540caca30b97`. They are downloaded when the program first runs and
are not part of this repository. Each is licensed
[CC BY 4.0](https://creativecommons.org/licenses/by/4.0/):

- `automerge-paper`: Martin Kleppmann's editing trace of writing the paper "A Conflict-Free
  Replicated JSON Datatype", from
  [automerge/automerge-perf](https://github.com/automerge/automerge-perf).
- `seph-blog1`, `rustcode`, `sveltecomponent`: Joseph Gentle's own editing, recorded by him.
- `friendsforever`, `clownschool`: people typing one document together, from the same
  collection.
- `json-crdt-patch`, `json-crdt-blog-post`: collected by Vadim Dalecky at
  [JSON Joy](https://jsonjoy.com/).

The single-writer traces are the `ascii_only` copies, in which the few characters beyond ASCII are
replaced with `_`.
