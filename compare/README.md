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
  against their 160 and 229 KB, and a load builds all of it again (70 ms). On text typed from start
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
  to take in order, where the same history as one update takes 12.5 ms (its `import_batch` is not
  timed); an undo among another replica's typing takes Loro about 0.35 ms, the others about a
  microsecond.
- **Where iw-crdt is behind on small steps and on the wire.** A keystroke at the end of the book
  with its update takes it 1.5 µs, Yrs 0.5 µs and Loro 0.9 µs (at the end of automerge-paper, whose
  text is in pieces: iw-crdt 1.6 µs, Loro 0.8 µs, Yrs 35 µs); another replica's keystroke takes it
  1.7 to 3.0 µs, Yrs 0.5 to 0.7 µs. Its updates are the largest of the three for offline edits (124 KB against 62 and 57 KB)
  and, after Loro's, for keystrokes sent one by one (friendsforever: 947 KB, Yrs 362 KB, Loro
  2.28 MB).

## Results

The run the repository's README quotes, made on 2026-12-04 on an Apple M4 Pro (14 cores, 24 GB),
macOS 27.0.1, with rustc 1.97.1, yrs 0.28.2, loro 1.19.1 (loro-internal 1.19.2) and iw-crdt at
`f75f942abef8`, the traces at `762fa6c51605`: five runs each, medians with the lowest and the
highest run in brackets. The program prints the same tables, and `compare/results/results.json`
(committed with `results.md`, the program's own output) holds every run's value.

### Key numbers

| | iw-crdt | Yrs | Loro |
|---|---:|---:|---:|
| automerge-paper: 259,778 edits, a transaction each | 108 ms | 3.16 s | 122 ms |
| automerge-paper: the same edits in one transaction | 101 ms | 31.36 s | 52.8 ms |
| automerge-paper: memory held after the edits | 28.36 MB | 2.25 MB | 2.06 MB |
| automerge-paper: snapshot size | 1.39 MB | 159.9 KB | 229.4 KB |
| automerge-paper: load the snapshot, to the text | 70.2 ms | 2.57 ms | 0.24 ms |
| automerge-paper: every update imported into a new replica | 66.1 ms | 2.47 ms | 4.38 ms |
| friendsforever (2 writers): each keystroke made and sent, the other's taken | 34.9 ms | 91.4 ms | 819 ms |
| friendsforever: a new replica takes those updates one by one | 22.4 ms | 15.7 ms | 681 ms |
| friendsforever: the same history as one update, into a new replica | 3.46 ms | 0.41 ms | 12.5 ms |
| friendsforever: the updates sent, their size together | 946.9 KB | 362.1 KB | 2.28 MB |
| Book of 660,000 words: load the snapshot, to the text | 9.92 ms | 5.46 ms | 5.85 ms |
| Book: memory held after a load | 4.54 MB | 4.29 MB | 17.16 MB |
| Book: a keystroke at its end and its update, p50 | 1.5 µs | 0.5 µs | 0.9 µs |
| Book: another replica's keystroke taken, p99 | 3.0 µs | 0.6 µs | 7.8 µs |
| Rich text: 130,081 keystrokes and 8,744 marks, a transaction each | 38.7 ms | 14.84 s | 128 ms |
| Rich text: read the formatted text | 3.29 ms | 3.43 ms | 12.2 ms |
| Two replicas, 5,000 offline edits each: one takes the other's | 7.80 ms | 15.1 ms | 10.9 ms |
| Two replicas: the update of one's 5,000 edits, its size | 124.0 KB | 62.3 KB | 56.9 KB |
| Undo 2,000 steps of one's own among another's typing | 1.52 ms | 1.40 ms | 707 ms |

### Editing traces

**automerge-paper**

| | iw-crdt | Yrs | Loro |
|---|---:|---:|---:|
| apply, a transaction per edit | 108 ms (106–109) | 3.16 s (3.15–3.17) | 122 ms (122–127) |
| memory held after the edits | 28.36 MB | 2.25 MB | 2.06 MB |
| apply, all in one transaction | 101 ms (98.0–101) | 31.36 s (31.09–31.64) | 52.8 ms (52.3–53.6) |
| snapshot: encode | 4.68 ms (4.48–4.97) | 0.58 ms (0.53–1.50) | 2.29 ms (2.29–3.12) |
| snapshot: size | 1.39 MB | 159.9 KB | 229.4 KB |
| snapshot: load, to the text | 70.2 ms (67.2–70.7) | 2.57 ms (2.53–2.62) | 0.24 ms (0.22–0.38) |
| memory held after a load | 29.45 MB | 2.25 MB | 516.9 KB |
| updates: export all | 2.13 ms (2.08–2.15) | 0.28 ms (0.27–0.29) | 0.14 ms (0.13–0.15) |
| updates: size | 1.39 MB | 223.4 KB | 251.5 KB |
| updates: import into a new replica, to the text | 66.1 ms (64.4–66.5) | 2.47 ms (2.42–2.49) | 4.38 ms (4.27–5.62) |
| snapshot: size in Yrs's v1 encoding | – | 223.4 KB | – |

**seph-blog1**

| | iw-crdt | Yrs | Loro |
|---|---:|---:|---:|
| apply, a transaction per edit | 43.7 ms (43.2–45.8) | 2.52 s (2.50–2.68) | 63.2 ms (63.1–64.1) |
| memory held after the edits | 8.41 MB | 2.86 MB | 2.94 MB |
| apply, all in one transaction | 39.4 ms (39.2–41.4) | 14.85 s (14.71–14.96) | 27.1 ms (26.8–27.2) |
| snapshot: encode | 2.01 ms (1.99–2.19) | 0.63 ms (0.55–0.73) | 3.41 ms (3.36–4.01) |
| snapshot: size | 643.1 KB | 135.2 KB | 327.5 KB |
| snapshot: load, to the text | 25.4 ms (25.0–26.4) | 3.57 ms (3.54–3.73) | 0.22 ms (0.21–0.22) |
| memory held after a load | 8.25 MB | 2.85 MB | 493.9 KB |
| updates: export all | 0.84 ms (0.83–0.89) | 0.35 ms (0.33–0.38) | 0.21 ms (0.20–0.22) |
| updates: size | 643.0 KB | 217.7 KB | 345.4 KB |
| updates: import into a new replica, to the text | 23.8 ms (23.2–24.9) | 3.45 ms (3.39–3.49) | 7.38 ms (7.33–7.51) |
| snapshot: size in Yrs's v1 encoding | – | 217.7 KB | – |

**rustcode**

| | iw-crdt | Yrs | Loro |
|---|---:|---:|---:|
| apply, a transaction per edit | 19.1 ms (18.9–19.2) | 670 ms (668–671) | 23.5 ms (23.4–23.6) |
| memory held after the edits | 6.02 MB | 2.06 MB | 2.57 MB |
| apply, all in one transaction | 18.1 ms (17.8–18.2) | 2.07 s (2.06–2.08) | 13.7 ms (13.5–13.8) |
| snapshot: encode | 2.03 ms (2.01–2.06) | 0.37 ms (0.33–0.39) | 3.27 ms (3.25–3.29) |
| snapshot: size | 825.5 KB | 109.1 KB | 355.1 KB |
| snapshot: load, to the text | 17.9 ms (17.8–18.6) | 2.05 ms (2.03–2.07) | 0.26 ms (0.24–0.26) |
| memory held after a load | 5.88 MB | 2.06 MB | 628.3 KB |
| updates: export all | 0.60 ms (0.59–0.62) | 0.20 ms (0.19–0.20) | 0.37 ms (0.37–0.39) |
| updates: size | 825.5 KB | 168.5 KB | 626.6 KB |
| updates: import into a new replica, to the text | 16.5 ms (16.2–17.1) | 1.94 ms (1.91–1.97) | 6.84 ms (6.81–6.89) |
| snapshot: size in Yrs's v1 encoding | – | 168.5 KB | – |

**sveltecomponent**

| | iw-crdt | Yrs | Loro |
|---|---:|---:|---:|
| apply, a transaction per edit | 9.16 ms (9.09–9.39) | 202 ms (200–204) | 11.3 ms (11.3–14.2) |
| memory held after the edits | 2.69 MB | 956.8 KB | 1.11 MB |
| apply, all in one transaction | 8.46 ms (8.39–8.56) | 611 ms (607–694) | 6.21 ms (6.13–6.46) |
| snapshot: encode | 0.67 ms (0.67–0.68) | 0.16 ms (0.14–0.21) | 1.33 ms (1.32–1.42) |
| snapshot: size | 230.6 KB | 36.8 KB | 112.6 KB |
| snapshot: load, to the text | 7.89 ms (7.83–8.12) | 0.88 ms (0.87–1.07) | 0.10 ms (0.09–0.11) |
| memory held after a load | 2.62 MB | 956.2 KB | 179.2 KB |
| updates: export all | 0.27 ms (0.26–0.28) | 0.08 ms (0.08–0.10) | 0.10 ms (0.10–0.11) |
| updates: size | 230.6 KB | 62.1 KB | 145.1 KB |
| updates: import into a new replica, to the text | 7.42 ms (7.39–7.59) | 0.80 ms (0.79–0.99) | 3.32 ms (3.30–3.36) |
| snapshot: size in Yrs's v1 encoding | – | 62.1 KB | – |

**json-crdt-patch**

| | iw-crdt | Yrs | Loro |
|---|---:|---:|---:|
| apply, a transaction per edit | 7.13 ms (7.09–7.87) | 118 ms (113–129) | 9.70 ms (9.61–9.74) |
| memory held after the edits | 2.16 MB | 770.3 KB | 1.02 MB |
| apply, all in one transaction | 6.41 ms (6.35–6.71) | 425 ms (417–459) | 4.52 ms (4.49–4.56) |
| snapshot: encode | 0.52 ms (0.52–0.59) | 0.19 ms (0.18–0.23) | 0.99 ms (0.98–1.01) |
| snapshot: size | 180.3 KB | 68.9 KB | 84.5 KB |
| snapshot: load, to the text | 5.28 ms (5.19–5.40) | 0.89 ms (0.87–0.92) | 0.12 ms (0.12–0.13) |
| memory held after a load | 2.10 MB | 768.4 KB | 223.6 KB |
| updates: export all | 0.19 ms (0.18–0.21) | 0.11 ms (0.10–0.11) | 0.08 ms (0.08–0.09) |
| updates: size | 180.3 KB | 89.2 KB | 112.8 KB |
| updates: import into a new replica, to the text | 4.99 ms (4.90–5.06) | 0.83 ms (0.81–0.97) | 1.75 ms (1.74–1.76) |
| snapshot: size in Yrs's v1 encoding | – | 89.2 KB | – |

**json-crdt-blog-post**

| | iw-crdt | Yrs | Loro |
|---|---:|---:|---:|
| apply, a transaction per edit | 5.60 ms (5.41–5.77) | 69.9 ms (67.6–76.8) | 9.67 ms (9.50–9.80) |
| memory held after the edits | 1.15 MB | 509.3 KB | 604.7 KB |
| apply, all in one transaction | 4.83 ms (4.82–4.92) | 444 ms (436–450) | 3.73 ms (3.70–3.77) |
| snapshot: encode | 0.29 ms (0.28–0.29) | 0.13 ms (0.12–0.15) | 0.58 ms (0.58–0.63) |
| snapshot: size | 91.2 KB | 43.9 KB | 58.0 KB |
| snapshot: load, to the text | 2.90 ms (2.82–2.91) | 0.56 ms (0.54–0.60) | 0.10 ms (0.09–0.11) |
| memory held after a load | 1.12 MB | 507.3 KB | 158.7 KB |
| updates: export all | 0.11 ms (0.10–0.11) | 0.07 ms (0.06–0.07) | 0.04 ms (0.04–0.05) |
| updates: size | 91.2 KB | 54.6 KB | 55.9 KB |
| updates: import into a new replica, to the text | 2.64 ms (2.57–2.69) | 0.51 ms (0.50–0.56) | 0.91 ms (0.90–0.94) |
| snapshot: size in Yrs's v1 encoding | – | 54.6 KB | – |


### Concurrent editing traces

**friendsforever**

| | iw-crdt | Yrs | Loro |
|---|---:|---:|---:|
| replay: each agent's edits, the others' updates as the trace says | 34.9 ms (33.9–37.0) | 91.4 ms (90.6–92.5) | 819 ms (815–861) |
| updates sent, together | 946.9 KB | 362.1 KB | 2.28 MB |
| merge: a new replica takes every update, one by one | 22.4 ms (22.1–23.3) | 15.7 ms (15.3–16.4) | 681 ms (674–712) |
| memory held after the merge | 1.43 MB | 432.0 KB | 6.50 MB |
| snapshot: encode | 0.27 ms (0.26–0.27) | 0.11 ms (0.11–0.12) | 2.24 ms (2.18–2.33) |
| snapshot: size | 77.7 KB | 33.0 KB | 72.2 KB |
| snapshot: load, to the text | 3.71 ms (3.64–3.77) | 0.45 ms (0.45–0.47) | 0.11 ms (0.10–0.12) |
| memory held after a load | 1.42 MB | 430.3 KB | 160.5 KB |
| updates: export all | 0.12 ms (0.12–0.13) | 0.05 ms (0.05–0.06) | 0.05 ms (0.05–0.06) |
| updates: size | 77.7 KB | 38.7 KB | 70.7 KB |
| updates: import into a new replica, to the text | 3.46 ms (3.39–3.50) | 0.41 ms (0.39–0.43) | 12.5 ms (12.3–13.2) |
| snapshot: size in Yrs's v1 encoding | – | 38.7 KB | – |

**clownschool**

| | iw-crdt | Yrs | Loro |
|---|---:|---:|---:|
| replay: each agent's edits, the others' updates as the trace says | 47.4 ms (47.2–47.9) | 84.8 ms (83.4–90.9) | 1.27 s (1.27–1.35) |
| updates sent, together | 849.7 KB | 331.4 KB | 2.04 MB |
| merge: a new replica takes every update, one by one | 19.9 ms (19.7–19.9) | 13.3 ms (12.8–14.8) | 546 ms (545–555) |
| memory held after the merge | 734.8 KB | 279.7 KB | 8.14 MB |
| snapshot: encode | 0.16 ms (0.15–0.16) | 0.09 ms (0.09–0.10) | 2.29 ms (2.25–2.36) |
| snapshot: size | 49.4 KB | 28.7 KB | 72.0 KB |
| snapshot: load, to the text | 1.90 ms (1.87–1.92) | 0.31 ms (0.30–0.35) | 0.10 ms (0.09–0.10) |
| memory held after a load | 716.0 KB | 278.7 KB | 153.9 KB |
| updates: export all | 0.08 ms (0.07–0.08) | 0.04 ms | 0.06 ms (0.05–0.06) |
| updates: size | 49.3 KB | 32.9 KB | 72.0 KB |
| updates: import into a new replica, to the text | 1.71 ms (1.70–1.74) | 0.28 ms (0.27–0.29) | 15.6 ms (15.3–15.8) |
| snapshot: size in Yrs's v1 encoding | – | 32.9 KB | – |


### Keystrokes from another replica

**at the end of automerge-paper's document, with its whole history**

| | iw-crdt | Yrs | Loro |
|---|---:|---:|---:|
| a keystroke at the end and its update, p50 | 1.6 µs (1.5–1.6) | 35 µs | 0.8 µs (0.8–0.9) |
| a keystroke at the end and its update, p99 | 2.8 µs (2.5–2.9) | 44 µs (38–49) | 1.0 µs |
| another's keystroke taken, p50 | 2.0 µs | 0.5 µs | 3.9 µs (3.9–4.0) |
| another's keystroke taken, p99 | 3.2 µs (3.0–3.3) | 0.7 µs (0.6–0.8) | 7.8 µs (7.8–7.9) |


### A book

**10000 paragraphs**

| | iw-crdt | Yrs | Loro |
|---|---:|---:|---:|
| type it, a word a transaction | 126 ms (126–129) | 222 ms (219–226) | 280 ms (279–283) |
| memory held by the replica that typed it | 5.95 MB | 8.39 MB | 17.19 MB |
| snapshot: encode | 7.59 ms (7.54–7.62) | 4.31 ms (4.12–4.37) | 7.36 ms (7.23–7.54) |
| snapshot: size | 4.29 MB | 4.29 MB | 8.57 MB |
| snapshot: load, to the text | 9.92 ms (9.82–10.0) | 5.46 ms (5.33–5.58) | 5.85 ms (5.76–5.87) |
| memory held after a load | 4.54 MB | 4.29 MB | 17.16 MB |
| a keystroke at the end and its update, p50 | 1.5 µs (1.5–1.6) | 0.5 µs (0.4–0.5) | 0.9 µs (0.8–0.9) |
| a keystroke at the end and its update, p99 | 2.8 µs | 0.5 µs | 1.0 µs |
| another's keystroke taken, p50 | 1.7 µs (1.7–1.8) | 0.5 µs (0.5–0.6) | 3.9 µs (3.9–4.0) |
| another's keystroke taken, p99 | 3.0 µs (2.9–3.1) | 0.6 µs (0.6–0.7) | 7.8 µs (7.8–7.9) |


### Rich text

| | iw-crdt | Yrs | Loro |
|---|---:|---:|---:|
| type 130081 keystrokes and set 8744 marks, a transaction each | 38.7 ms (38.2–39.1) | 14.84 s (14.77–14.91) | 128 ms (127–132) |
| read the formatted text | 3.29 ms (3.17–3.31) | 3.43 ms (3.28–3.50) | 12.2 ms (11.7–12.3) |
| runs of one formatting | 12301 | 12301 | 12301 |
| snapshot: size | 517.7 KB | 394.5 KB | 488.6 KB |
| snapshot: load, to the formatted text | 26.2 ms (26.1–26.5) | 17.5 ms (17.3–17.6) | 10.6 ms (10.5–10.7) |
| updates: size | 517.6 KB | 626.7 KB | 310.9 KB |
| updates: import into a new replica, to the formatted text | 25.3 ms (24.7–25.7) | 17.6 ms (17.3–17.8) | 25.3 ms (25.0–25.7) |


### Two replicas apart

| | iw-crdt | Yrs | Loro |
|---|---:|---:|---:|
| 5000 edits on replica A, a transaction each | 4.45 ms (4.40–4.66) | 80.4 ms (79.2–81.4) | 4.94 ms (4.83–5.22) |
| A's edits exported | 0.21 ms (0.20–0.22) | 0.11 ms (0.10–0.15) | 0.45 ms (0.45–0.49) |
| A's edits: update size | 124.0 KB | 62.3 KB | 56.9 KB |
| merge: A takes B's edits, to the text | 7.80 ms (7.72–7.99) | 15.1 ms (14.8–15.5) | 10.9 ms (10.8–11.3) |
| merge: B takes A's edits, to the text | 7.59 ms (7.43–7.85) | 13.3 ms (13.1–13.4) | 12.5 ms (12.3–12.6) |


### Undo and redo

| | iw-crdt | Yrs | Loro |
|---|---:|---:|---:|
| undo 2000 steps, one after another | 1.52 ms (1.48–1.71) | 1.40 ms (1.36–1.43) | 707 ms (704–715) |
| an undo, p50 | 0.7 µs | 0.7 µs (0.6–0.7) | 353 µs (346–358) |
| an undo, p99 | 1.7 µs (1.7–1.8) | 0.9 µs (0.8–0.9) | 694 µs (685–702) |
| redo 2000 steps, one after another | 1.73 ms (1.71–1.74) | 1.25 ms (1.20–1.30) | 6.56 ms (6.48–6.76) |
| a redo, p50 | 0.8 µs | 0.6 µs (0.5–0.6) | 3.2 µs |
| a redo, p99 | 1.0 µs | 1.7 µs (1.5–2.0) | 3.9 µs (3.9–6.7) |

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
