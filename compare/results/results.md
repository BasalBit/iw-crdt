Apple M4 Pro, 14 cores, 24 GB, macOS 27.0.1; rustc 1.97.1 (8bab26f4f 2026-07-14); loro 1.19.1, loro-internal 1.19.2, yrs 0.28.2; iw-crdt at f75f942abef8; traces at 762fa6c51605; 5 runs (2026-12-04 04:15 UTC), medians with the lowest and highest run in brackets.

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

