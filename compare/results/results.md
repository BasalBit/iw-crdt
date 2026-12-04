Apple M4 Pro, 14 cores, 24 GB, macOS 27.0.1; rustc 1.97.1 (8bab26f4f 2026-07-14); loro 1.19.1, loro-internal 1.19.2, yrs 0.28.2; iw-crdt at 2f51237dfe0f; traces at 762fa6c51605; 5 runs (2026-12-04 05:44 UTC), medians with the lowest and highest run in brackets.

### Key numbers

| | iw-crdt | Yrs | Loro |
|---|---:|---:|---:|
| automerge-paper: 259,778 edits, a transaction each | 107 ms | 3.15 s | 123 ms |
| automerge-paper: the same edits in one transaction | 99.9 ms | 31.57 s | 53.3 ms |
| automerge-paper: memory held after the edits | 28.36 MB | 2.25 MB | 2.06 MB |
| automerge-paper: snapshot size | 1.39 MB | 159.9 KB | 229.4 KB |
| automerge-paper: load the snapshot, to the text | 69.5 ms | 2.61 ms | 0.25 ms |
| automerge-paper: every update imported into a new replica | 65.4 ms | 2.59 ms | 4.42 ms |
| friendsforever (2 writers): each keystroke made and sent, the other's taken | 34.8 ms | 93.9 ms | 818 ms |
| friendsforever: a new replica takes those updates one by one | 22.6 ms | 16.0 ms | 680 ms |
| friendsforever: the same history as one update, into a new replica | 3.51 ms | 0.40 ms | 12.5 ms |
| friendsforever: the updates sent, their size together | 946.9 KB | 362.1 KB | 2.28 MB |
| Book of 660,000 words: load the snapshot, to the text | 9.94 ms | 5.58 ms | 5.78 ms |
| Book: memory held after a load | 4.54 MB | 4.29 MB | 17.16 MB |
| Book: a keystroke at its end and its update, p50 | 1.5 µs | 0.5 µs | 0.8 µs |
| Book: another replica's keystroke taken, p99 | 3.0 µs | 0.7 µs | 7.8 µs |
| Rich text: 130,081 keystrokes and 8,744 marks, a transaction each | 38.6 ms | 14.85 s | 128 ms |
| Rich text: read the formatted text | 3.16 ms | 3.44 ms | 12.4 ms |
| Two replicas, 5,000 offline edits each: one takes the other's | 7.87 ms | 15.0 ms | 10.8 ms |
| Two replicas: the update of one's 5,000 edits, its size | 124.0 KB | 62.3 KB | 56.9 KB |
| Undo 2,000 steps of one's own among another's typing | 1.55 ms | 1.42 ms | 705 ms |

### Editing traces

**automerge-paper**

| | iw-crdt | Yrs | Loro |
|---|---:|---:|---:|
| apply, a transaction per edit | 107 ms (104–107) | 3.15 s (3.12–3.19) | 123 ms (122–126) |
| memory held after the edits | 28.36 MB | 2.25 MB | 2.06 MB |
| apply, all in one transaction | 99.9 ms (96.1–100) | 31.57 s (30.09–31.73) | 53.3 ms (52.7–53.6) |
| snapshot: encode | 4.48 ms (4.38–4.53) | 0.62 ms (0.52–1.45) | 2.33 ms (2.31–2.96) |
| snapshot: size | 1.39 MB | 159.9 KB | 229.4 KB |
| snapshot: load, to the text | 69.5 ms (66.5–69.5) | 2.61 ms (2.59–2.66) | 0.25 ms (0.23–0.34) |
| memory held after a load | 29.45 MB | 2.25 MB | 516.9 KB |
| updates: export all | 2.13 ms (1.96–2.17) | 0.28 ms (0.27–0.29) | 0.14 ms (0.13–0.16) |
| updates: size | 1.39 MB | 223.4 KB | 251.5 KB |
| updates: import into a new replica, to the text | 65.4 ms (61.1–66.3) | 2.59 ms (2.38–2.67) | 4.42 ms (4.20–5.18) |
| snapshot: size in Yrs's v1 encoding | – | 223.4 KB | – |

**seph-blog1**

| | iw-crdt | Yrs | Loro |
|---|---:|---:|---:|
| apply, a transaction per edit | 43.8 ms (41.8–45.0) | 2.48 s (2.47–2.55) | 63.6 ms (63.3–64.5) |
| memory held after the edits | 8.41 MB | 2.86 MB | 2.94 MB |
| apply, all in one transaction | 39.6 ms (38.3–39.7) | 14.95 s (14.67–15.06) | 27.4 ms (26.9–27.9) |
| snapshot: encode | 2.00 ms (1.94–2.04) | 0.68 ms (0.60–0.73) | 3.50 ms (3.46–3.62) |
| snapshot: size | 643.1 KB | 135.2 KB | 327.5 KB |
| snapshot: load, to the text | 25.5 ms (24.3–25.7) | 3.66 ms (3.60–3.74) | 0.21 ms (0.20–0.22) |
| memory held after a load | 8.25 MB | 2.85 MB | 493.9 KB |
| updates: export all | 0.84 ms (0.83–0.91) | 0.35 ms (0.34–0.36) | 0.22 ms (0.21–0.23) |
| updates: size | 643.0 KB | 217.7 KB | 345.4 KB |
| updates: import into a new replica, to the text | 23.7 ms (23.0–23.9) | 3.68 ms (3.64–3.75) | 7.41 ms (7.16–7.47) |
| snapshot: size in Yrs's v1 encoding | – | 217.7 KB | – |

**rustcode**

| | iw-crdt | Yrs | Loro |
|---|---:|---:|---:|
| apply, a transaction per edit | 19.0 ms (18.8–19.3) | 673 ms (668–678) | 23.5 ms (23.0–23.9) |
| memory held after the edits | 6.02 MB | 2.06 MB | 2.57 MB |
| apply, all in one transaction | 18.0 ms (17.8–18.4) | 2.08 s (2.07–2.08) | 13.8 ms (13.7–13.9) |
| snapshot: encode | 2.04 ms (1.99–2.09) | 0.39 ms (0.36–0.42) | 3.34 ms (3.30–3.40) |
| snapshot: size | 825.5 KB | 109.1 KB | 355.1 KB |
| snapshot: load, to the text | 17.9 ms (17.7–18.3) | 2.05 ms (2.02–2.11) | 0.25 ms (0.24–0.27) |
| memory held after a load | 5.88 MB | 2.06 MB | 628.3 KB |
| updates: export all | 0.60 ms (0.59–0.60) | 0.20 ms (0.19–0.20) | 0.38 ms (0.37–0.39) |
| updates: size | 825.5 KB | 168.5 KB | 626.6 KB |
| updates: import into a new replica, to the text | 16.4 ms (16.0–16.5) | 1.95 ms (1.92–2.01) | 6.83 ms (6.65–7.05) |
| snapshot: size in Yrs's v1 encoding | – | 168.5 KB | – |

**sveltecomponent**

| | iw-crdt | Yrs | Loro |
|---|---:|---:|---:|
| apply, a transaction per edit | 9.18 ms (8.89–9.21) | 203 ms (200–205) | 11.3 ms (11.2–11.5) |
| memory held after the edits | 2.69 MB | 956.8 KB | 1.11 MB |
| apply, all in one transaction | 8.47 ms (8.28–8.53) | 613 ms (605–643) | 6.32 ms (6.26–6.58) |
| snapshot: encode | 0.68 ms (0.66–0.71) | 0.17 ms (0.14–0.21) | 1.39 ms (1.38–1.45) |
| snapshot: size | 230.6 KB | 36.8 KB | 112.6 KB |
| snapshot: load, to the text | 7.96 ms (7.72–8.16) | 0.88 ms (0.86–0.93) | 0.11 ms (0.10–0.11) |
| memory held after a load | 2.62 MB | 956.2 KB | 179.2 KB |
| updates: export all | 0.27 ms (0.26–0.28) | 0.08 ms (0.08–0.09) | 0.10 ms (0.10–0.11) |
| updates: size | 230.6 KB | 62.1 KB | 145.1 KB |
| updates: import into a new replica, to the text | 7.56 ms (7.28–7.60) | 0.87 ms (0.86–0.96) | 3.32 ms (3.26–3.54) |
| snapshot: size in Yrs's v1 encoding | – | 62.1 KB | – |

**json-crdt-patch**

| | iw-crdt | Yrs | Loro |
|---|---:|---:|---:|
| apply, a transaction per edit | 7.10 ms (6.95–7.14) | 120 ms (117–121) | 9.63 ms (9.58–9.79) |
| memory held after the edits | 2.16 MB | 770.3 KB | 1.02 MB |
| apply, all in one transaction | 6.42 ms (6.38–6.56) | 421 ms (417–435) | 4.57 ms (4.56–4.70) |
| snapshot: encode | 0.51 ms (0.49–0.56) | 0.20 ms (0.19–0.20) | 1.05 ms (1.03–1.05) |
| snapshot: size | 180.3 KB | 68.9 KB | 84.5 KB |
| snapshot: load, to the text | 5.35 ms (5.25–5.95) | 0.89 ms (0.87–0.90) | 0.13 ms (0.11–0.14) |
| memory held after a load | 2.10 MB | 768.4 KB | 223.6 KB |
| updates: export all | 0.19 ms (0.19–0.22) | 0.10 ms (0.10–0.12) | 0.08 ms (0.08–0.09) |
| updates: size | 180.3 KB | 89.2 KB | 112.8 KB |
| updates: import into a new replica, to the text | 4.97 ms (4.94–5.37) | 0.88 ms (0.86–0.90) | 1.74 ms (1.71–1.75) |
| snapshot: size in Yrs's v1 encoding | – | 89.2 KB | – |

**json-crdt-blog-post**

| | iw-crdt | Yrs | Loro |
|---|---:|---:|---:|
| apply, a transaction per edit | 5.52 ms (5.39–5.65) | 68.1 ms (65.1–73.9) | 9.53 ms (9.29–9.70) |
| memory held after the edits | 1.15 MB | 509.3 KB | 604.7 KB |
| apply, all in one transaction | 4.83 ms (4.79–4.88) | 448 ms (442–454) | 3.77 ms (3.70–3.82) |
| snapshot: encode | 0.28 ms (0.25–0.30) | 0.13 ms (0.12–0.15) | 0.63 ms (0.63–0.66) |
| snapshot: size | 91.2 KB | 43.9 KB | 58.0 KB |
| snapshot: load, to the text | 2.84 ms (2.79–2.89) | 0.56 ms (0.55–0.57) | 0.10 ms |
| memory held after a load | 1.12 MB | 507.3 KB | 158.7 KB |
| updates: export all | 0.11 ms (0.10–0.11) | 0.07 ms (0.06–0.07) | 0.04 ms (0.04–0.05) |
| updates: size | 91.2 KB | 54.6 KB | 55.9 KB |
| updates: import into a new replica, to the text | 2.62 ms (2.53–2.63) | 0.53 ms (0.52–0.55) | 0.91 ms (0.89–0.95) |
| snapshot: size in Yrs's v1 encoding | – | 54.6 KB | – |


### Concurrent editing traces

**friendsforever**

| | iw-crdt | Yrs | Loro |
|---|---:|---:|---:|
| replay: each agent's edits, the others' updates as the trace says | 34.8 ms (33.6–35.8) | 93.9 ms (90.9–94.9) | 818 ms (806–823) |
| updates sent, together | 946.9 KB | 362.1 KB | 2.28 MB |
| merge: a new replica takes every update, one by one | 22.6 ms (22.0–23.1) | 16.0 ms (15.6–16.2) | 680 ms (669–683) |
| memory held after the merge | 1.43 MB | 432.0 KB | 6.50 MB |
| snapshot: encode | 0.27 ms (0.26–0.27) | 0.12 ms (0.11–0.12) | 2.19 ms (2.16–2.25) |
| snapshot: size | 77.7 KB | 33.0 KB | 72.2 KB |
| snapshot: load, to the text | 3.72 ms (3.62–3.75) | 0.44 ms (0.44–0.46) | 0.11 ms (0.09–0.12) |
| memory held after a load | 1.42 MB | 430.3 KB | 160.5 KB |
| updates: export all | 0.12 ms (0.11–0.13) | 0.06 ms (0.05–0.06) | 0.05 ms |
| updates: size | 77.7 KB | 38.7 KB | 70.7 KB |
| updates: import into a new replica, to the text | 3.51 ms (3.43–3.56) | 0.40 ms (0.39–0.42) | 12.5 ms (12.0–12.6) |
| snapshot: size in Yrs's v1 encoding | – | 38.7 KB | – |

**clownschool**

| | iw-crdt | Yrs | Loro |
|---|---:|---:|---:|
| replay: each agent's edits, the others' updates as the trace says | 48.2 ms (46.7–48.8) | 86.3 ms (85.7–87.5) | 1.28 s (1.27–1.28) |
| updates sent, together | 849.7 KB | 331.4 KB | 2.04 MB |
| merge: a new replica takes every update, one by one | 20.0 ms (19.8–20.6) | 13.6 ms (13.1–13.7) | 548 ms (543–551) |
| memory held after the merge | 734.8 KB | 279.7 KB | 8.14 MB |
| snapshot: encode | 0.16 ms (0.16–0.18) | 0.09 ms (0.08–0.10) | 2.30 ms (2.21–2.39) |
| snapshot: size | 49.4 KB | 28.7 KB | 72.0 KB |
| snapshot: load, to the text | 1.90 ms (1.84–1.94) | 0.31 ms (0.30–0.32) | 0.10 ms (0.09–0.11) |
| memory held after a load | 716.0 KB | 278.7 KB | 153.9 KB |
| updates: export all | 0.08 ms | 0.04 ms | 0.05 ms (0.05–0.06) |
| updates: size | 49.3 KB | 32.9 KB | 72.0 KB |
| updates: import into a new replica, to the text | 1.72 ms (1.70–1.76) | 0.28 ms (0.28–0.29) | 15.6 ms (15.5–15.7) |
| snapshot: size in Yrs's v1 encoding | – | 32.9 KB | – |


### Keystrokes from another replica

**at the end of automerge-paper's document, with its whole history**

| | iw-crdt | Yrs | Loro |
|---|---:|---:|---:|
| a keystroke at the end and its update, p50 | 1.6 µs (1.5–1.6) | 35 µs | 0.8 µs (0.8–0.9) |
| a keystroke at the end and its update, p99 | 2.8 µs (2.8–2.9) | 46 µs (44–46) | 1.0 µs (1.0–1.1) |
| another's keystroke taken, p50 | 2.0 µs | 0.5 µs | 3.9 µs (3.8–4.2) |
| another's keystroke taken, p99 | 3.2 µs (3.2–3.3) | 0.8 µs (0.7–0.8) | 7.8 µs (7.8–8.9) |


### A book

**10000 paragraphs**

| | iw-crdt | Yrs | Loro |
|---|---:|---:|---:|
| type it, a word a transaction | 127 ms (125–127) | 224 ms (222–238) | 280 ms (276–285) |
| memory held by the replica that typed it | 5.95 MB | 8.39 MB | 17.19 MB |
| snapshot: encode | 7.57 ms (7.54–7.65) | 4.28 ms (4.25–4.34) | 7.23 ms (6.86–7.28) |
| snapshot: size | 4.29 MB | 4.29 MB | 8.57 MB |
| snapshot: load, to the text | 9.94 ms (9.84–11.1) | 5.58 ms (5.39–5.64) | 5.78 ms (5.63–5.93) |
| memory held after a load | 4.54 MB | 4.29 MB | 17.16 MB |
| a keystroke at the end and its update, p50 | 1.5 µs (1.5–1.6) | 0.5 µs | 0.8 µs |
| a keystroke at the end and its update, p99 | 2.8 µs | 0.5 µs | 1.0 µs |
| another's keystroke taken, p50 | 1.8 µs (1.7–1.8) | 0.5 µs | 3.9 µs (3.9–4.0) |
| another's keystroke taken, p99 | 3.0 µs (2.9–3.0) | 0.7 µs (0.7–0.8) | 7.8 µs (7.7–7.8) |


### Rich text

| | iw-crdt | Yrs | Loro |
|---|---:|---:|---:|
| type 130081 keystrokes and set 8744 marks, a transaction each | 38.6 ms (38.2–38.9) | 14.85 s (14.74–14.90) | 128 ms (127–129) |
| read the formatted text | 3.16 ms (3.14–3.20) | 3.44 ms (3.28–3.64) | 12.4 ms (12.1–12.6) |
| runs of one formatting | 12301 | 12301 | 12301 |
| snapshot: size | 517.7 KB | 394.5 KB | 488.6 KB |
| snapshot: load, to the formatted text | 26.2 ms (26.0–26.5) | 17.4 ms (17.1–17.7) | 10.8 ms (10.6–11.0) |
| updates: size | 517.6 KB | 626.7 KB | 310.9 KB |
| updates: import into a new replica, to the formatted text | 25.1 ms (24.7–25.7) | 17.7 ms (17.3–17.9) | 25.3 ms (24.8–25.4) |


### Two replicas apart

| | iw-crdt | Yrs | Loro |
|---|---:|---:|---:|
| 5000 edits on replica A, a transaction each | 4.53 ms (4.39–4.58) | 80.8 ms (79.7–81.2) | 4.88 ms (4.85–4.94) |
| A's edits exported | 0.21 ms (0.21–0.22) | 0.11 ms (0.11–0.12) | 0.46 ms (0.46–0.48) |
| A's edits: update size | 124.0 KB | 62.3 KB | 56.9 KB |
| merge: A takes B's edits, to the text | 7.87 ms (7.82–7.98) | 15.0 ms (14.6–15.4) | 10.8 ms (10.7–11.0) |
| merge: B takes A's edits, to the text | 7.57 ms (7.53–7.77) | 13.2 ms (13.0–13.4) | 12.4 ms (12.3–12.5) |


### Undo and redo

| | iw-crdt | Yrs | Loro |
|---|---:|---:|---:|
| undo 2000 steps, one after another | 1.55 ms (1.53–1.59) | 1.42 ms (1.38–1.44) | 705 ms (702–711) |
| an undo, p50 | 0.7 µs (0.7–0.8) | 0.7 µs (0.6–0.7) | 353 µs (350–357) |
| an undo, p99 | 1.7 µs (1.7–1.8) | 0.9 µs | 690 µs (684–692) |
| redo 2000 steps, one after another | 1.72 ms (1.71–1.77) | 1.27 ms (1.23–1.31) | 6.50 ms (6.36–6.70) |
| a redo, p50 | 0.8 µs (0.8–0.9) | 0.6 µs | 3.2 µs (3.1–3.3) |
| a redo, p99 | 1.0 µs (1.0–1.1) | 1.6 µs (1.5–1.8) | 4.1 µs (3.8–4.5) |

