# Memory, 0.2.1 (2026-12-15, again 2026-12-16)

`cargo run --release --manifest-path compare/Cargo.toml -- --runs 1 --only traces,book`, iw-crdt 0.2.1 as prepared on the branch release-a-memory (2022d9c), run again on 16c670d (the code as released) on 2026-12-16 with the same memory in every row. Only the rows of memory are quoted in README.md; the times of this run are not (one run, not a quiet machine). The memory of 0.2.0 is in `results.md` beside this file.

| | iw-crdt | Yrs | Loro |
|---|---:|---:|---:|
| automerge-paper: 259,778 edits, a transaction each | 117 ms | 3.21 s | 128 ms |
| automerge-paper: the same edits in one transaction | 110 ms | 32.33 s | 52.2 ms |
| automerge-paper: memory held after the edits | 19.99 MB | 2.25 MB | 2.06 MB |
| automerge-paper: snapshot size | 1.39 MB | 159.9 KB | 229.4 KB |
| automerge-paper: load the snapshot, to the text | 72.0 ms | 2.65 ms | 0.32 ms |
| automerge-paper: every update imported into a new replica | 69.7 ms | 2.51 ms | 4.89 ms |
| friendsforever (2 writers): each keystroke made and sent, the other's taken | – | – | – |
| friendsforever: a new replica takes those updates one by one | – | – | – |
| friendsforever: the same history as one update, into a new replica | – | – | – |
| friendsforever: the updates sent, their size together | – | – | – |
| Book of 660,000 words: load the snapshot, to the text | 11.5 ms | 5.80 ms | 6.98 ms |
| Book: memory held after a load | 4.45 MB | 4.29 MB | 17.16 MB |
| Book: a keystroke at its end and its update, p50 | 1.7 µs | 0.5 µs | 0.9 µs |
| Book: another replica's keystroke taken, p99 | 3.1 µs | 0.6 µs | 8.0 µs |
| Rich text: 130,081 keystrokes and 8,744 marks, a transaction each | – | – | – |
| Rich text: read the formatted text | – | – | – |
| Two replicas, 5,000 offline edits each: one takes the other's | – | – | – |
| Two replicas: the update of one's 5,000 edits, its size | – | – | – |
| Undo 2,000 steps of one's own among another's typing | – | – | – |

### Editing traces

**automerge-paper**

| | iw-crdt | Yrs | Loro |
|---|---:|---:|---:|
| apply, a transaction per edit | 117 ms | 3.21 s | 128 ms |
| memory held after the edits | 19.99 MB | 2.25 MB | 2.06 MB |
| apply, all in one transaction | 110 ms | 32.33 s | 52.2 ms |
| snapshot: encode | 5.83 ms | 0.55 ms | 2.98 ms |
| snapshot: size | 1.39 MB | 159.9 KB | 229.4 KB |
| snapshot: load, to the text | 72.0 ms | 2.65 ms | 0.32 ms |
| memory held after a load | 20.29 MB | 2.25 MB | 516.9 KB |
| updates: export all | 2.25 ms | 0.28 ms | 0.13 ms |
| updates: size | 1.39 MB | 223.4 KB | 251.5 KB |
| updates: import into a new replica, to the text | 69.7 ms | 2.51 ms | 4.89 ms |
| snapshot: size in Yrs's v1 encoding | – | 223.4 KB | – |

**seph-blog1**

| | iw-crdt | Yrs | Loro |
|---|---:|---:|---:|
| apply, a transaction per edit | 46.8 ms | 2.57 s | 67.0 ms |
| memory held after the edits | 5.78 MB | 2.86 MB | 2.94 MB |
| apply, all in one transaction | 42.9 ms | 16.70 s | 28.3 ms |
| snapshot: encode | 2.08 ms | 0.84 ms | 3.88 ms |
| snapshot: size | 643.1 KB | 135.2 KB | 327.5 KB |
| snapshot: load, to the text | 25.5 ms | 3.84 ms | 0.25 ms |
| memory held after a load | 5.71 MB | 2.85 MB | 493.9 KB |
| updates: export all | 0.87 ms | 0.41 ms | 0.24 ms |
| updates: size | 643.0 KB | 217.7 KB | 345.4 KB |
| updates: import into a new replica, to the text | 24.2 ms | 3.47 ms | 7.95 ms |
| snapshot: size in Yrs's v1 encoding | – | 217.7 KB | – |

**rustcode**

| | iw-crdt | Yrs | Loro |
|---|---:|---:|---:|
| apply, a transaction per edit | 21.4 ms | 816 ms | 25.3 ms |
| memory held after the edits | 4.21 MB | 2.06 MB | 2.57 MB |
| apply, all in one transaction | 20.4 ms | 2.42 s | 15.0 ms |
| snapshot: encode | 2.25 ms | 0.39 ms | 3.60 ms |
| snapshot: size | 825.5 KB | 109.1 KB | 355.1 KB |
| snapshot: load, to the text | 19.6 ms | 2.17 ms | 0.30 ms |
| memory held after a load | 4.16 MB | 2.06 MB | 628.3 KB |
| updates: export all | 0.70 ms | 0.20 ms | 0.42 ms |
| updates: size | 825.5 KB | 168.5 KB | 626.6 KB |
| updates: import into a new replica, to the text | 18.8 ms | 2.04 ms | 7.25 ms |
| snapshot: size in Yrs's v1 encoding | – | 168.5 KB | – |

**sveltecomponent**

| | iw-crdt | Yrs | Loro |
|---|---:|---:|---:|
| apply, a transaction per edit | 10.2 ms | 236 ms | 11.9 ms |
| memory held after the edits | 1.84 MB | 956.8 KB | 1.11 MB |
| apply, all in one transaction | 9.46 ms | 704 ms | 6.52 ms |
| snapshot: encode | 0.75 ms | 0.22 ms | 1.48 ms |
| snapshot: size | 230.6 KB | 36.8 KB | 112.6 KB |
| snapshot: load, to the text | 8.41 ms | 0.94 ms | 0.12 ms |
| memory held after a load | 1.81 MB | 956.2 KB | 179.2 KB |
| updates: export all | 0.30 ms | 0.09 ms | 0.12 ms |
| updates: size | 230.6 KB | 62.1 KB | 145.1 KB |
| updates: import into a new replica, to the text | 8.02 ms | 0.84 ms | 3.47 ms |
| snapshot: size in Yrs's v1 encoding | – | 62.1 KB | – |

**json-crdt-patch**

| | iw-crdt | Yrs | Loro |
|---|---:|---:|---:|
| apply, a transaction per edit | 7.89 ms | 140 ms | 10.1 ms |
| memory held after the edits | 1.50 MB | 770.3 KB | 1.02 MB |
| apply, all in one transaction | 7.13 ms | 488 ms | 4.77 ms |
| snapshot: encode | 0.55 ms | 0.22 ms | 1.12 ms |
| snapshot: size | 180.3 KB | 68.9 KB | 84.5 KB |
| snapshot: load, to the text | 5.95 ms | 0.94 ms | 0.15 ms |
| memory held after a load | 1.47 MB | 768.4 KB | 223.6 KB |
| updates: export all | 0.28 ms | 0.11 ms | 0.09 ms |
| updates: size | 180.3 KB | 89.2 KB | 112.8 KB |
| updates: import into a new replica, to the text | 5.32 ms | 0.86 ms | 2.11 ms |
| snapshot: size in Yrs's v1 encoding | – | 89.2 KB | – |

**json-crdt-blog-post**

| | iw-crdt | Yrs | Loro |
|---|---:|---:|---:|
| apply, a transaction per edit | 6.47 ms | 75.4 ms | 9.92 ms |
| memory held after the edits | 786.8 KB | 509.3 KB | 604.7 KB |
| apply, all in one transaction | 5.52 ms | 486 ms | 3.86 ms |
| snapshot: encode | 0.30 ms | 0.19 ms | 0.67 ms |
| snapshot: size | 91.2 KB | 43.9 KB | 58.0 KB |
| snapshot: load, to the text | 3.04 ms | 0.58 ms | 0.11 ms |
| memory held after a load | 762.1 KB | 507.3 KB | 158.7 KB |
| updates: export all | 0.12 ms | 0.07 ms | 0.04 ms |
| updates: size | 91.2 KB | 54.6 KB | 55.9 KB |
| updates: import into a new replica, to the text | 2.81 ms | 0.52 ms | 0.97 ms |
| snapshot: size in Yrs's v1 encoding | – | 54.6 KB | – |


### A book

**10000 paragraphs**

| | iw-crdt | Yrs | Loro |
|---|---:|---:|---:|
| type it, a word a transaction | 151 ms | 233 ms | 288 ms |
| memory held by the replica that typed it | 4.48 MB | 8.39 MB | 17.19 MB |
| snapshot: encode | 8.66 ms | 4.66 ms | 8.96 ms |
| snapshot: size | 4.29 MB | 4.29 MB | 8.57 MB |
| snapshot: load, to the text | 11.5 ms | 5.80 ms | 6.98 ms |
| memory held after a load | 4.45 MB | 4.29 MB | 17.16 MB |
| a keystroke at the end and its update, p50 | 1.7 µs | 0.5 µs | 0.9 µs |
| a keystroke at the end and its update, p99 | 2.9 µs | 0.5 µs | 1.1 µs |
| another's keystroke taken, p50 | 1.9 µs | 0.5 µs | 4.1 µs |
| another's keystroke taken, p99 | 3.1 µs | 0.6 µs | 8.0 µs |


