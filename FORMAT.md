# The binary format, version 2

What `iw-crdt` writes and reads (updates, snapshots, version vectors, cursors), and what the
operations mean: enough for a second implementation to hold the same documents. A reader refuses
a newer version (`Error::UnsupportedFormat`) instead of guessing; a change of what an existing
byte means, or of a rule under "What the operations mean", is a new version, also where no byte
changes (two replicas that read the same bytes differently hold different documents and cannot
tell). Each version says here how it reads the versions before it. What a release promises about
versions is README.md, "Format stability".

**Version 2** (2026-11-26) adds insertions that copy other elements (tags 10 and 11, "Copies"
below: an editor's move); everything else is version 1's. This crate writes version 2 and reads
both: a version 1 input is read as written, and one that holds tag 10 or 11 is refused. (Version 1
was never released; the rule of registers below is the one this crate's 0.1.0 applies to both.)

## Conventions

- **varint**: unsigned LEB128, at most 10 bytes, in its shortest form (a needless `0x80 0x00` is
  refused). **zigzag varint**: a signed integer as a varint (`(n << 1) ^ (n >> 63)`).
- **u64le**, **u32le**: little-endian. **bytes**: a length as a varint, then that many bytes.
- **Counters, Lamport times, peer ids and undo counts are at most 2^53 - 1** (exact integers in
  JavaScript).
- A **count** is checked against the bytes left before anything is reserved for it (every item
  takes at least one byte); nothing is read past the end of the input; the whole input is
  checked before any of it is applied.
- Ids: an operation is `(peer, counter)`; an inserted text of n characters takes n counters, each
  of its characters one, in order; every other operation takes one. Peers are numbered in the
  input by a table; `peer index` is a place in it.

## An update

```
update   := magic "RTCU" | varint version (2) | u64le document id | varint flags (0)
            | strings | peers | varint operation count | operations
snapshot := magic "RTCS" | the same fields as an update | u32le crc32 of every byte before it
```

A snapshot is the whole op log in the order its replica integrated it (a causal order), then the
operations that waited for causes it did not have. Its checksum is CRC-32 (IEEE 802.3) of every byte
before it; `Doc::from_snapshot` checks it, `Doc::import` of a snapshot does not (a crafted snapshot
reaches the decoder as any update does). Any other bytes after the operations are refused.

`strings` is `varint n | n x (varint length | UTF-8)`: mark keys, field keys, map names, map keys
and the strings values hold, each once. `peers` is `varint n | n x varint peer id`, each id once.
`flags` is reserved: it must be 0 in versions 1 and 2.

An operation is

```
op      := u8 tag | varint peer index | varint counter | varint lamport | body
1 Text    body := ref left | ref right | ref rv | vv | pairs marks | bytes text (not empty)
2 Embed   body := ref left | ref right | ref rv | vv | pairs marks | pairs fields
3 Delete  body := ranges
4 Mark    body := varint key | value | u8 rule | [varint stops] | vv | ranges
5 Field   body := ref target (not none) | varint key | value
6 MapSet  body := varint map | varint key | value
7 Undo    body := varint n | n x (varint counter | varint length | varint count)
8 FieldBack  body := ref target (not none) | varint key | value or 7 | ref of
9 MapBack    body := varint map | varint key | value or 7 | ref of
10 TextCopy  body := ref left | ref right | ref rv | vv | pairs marks | copies | bytes text
11 EmbedCopy body := ref left | ref right | ref rv | vv | pairs marks | copies | pairs fields
```

(Tags 10 and 11 are version 2's: a `Text` or an `Embed` some of whose elements are copies.)

- **ref** is an id or none: `varint 0`, or `varint (peer index + 1) | varint counter`.
- **pairs** is `varint n | n x (varint string index | value)`. A repeated key keeps its last value;
  among the explicit marks of a text a `Null` value is no mark.
- **value** is a tag: 0 Null, 1 false, 2 true, 3 zigzag varint, 4 the bits of a float as u64le, 5 a
  string index, 6 bytes.
- **vv** is `varint n | n x (varint peer index | varint counters)`, without the operation's own peer.
  Peers are distinct. In a `Mark` it is the writer's version vector. In a `Text` or an `Embed` it is
  which marks the writer had seen: for each peer that had set any, one past the last of its `Mark`
  operations the writer had integrated (a peer's operations are integrated in order, so all of its
  earlier ones too); nothing else is ever asked of an insertion's past.
- **ranges** is `varint n | n x (varint peer index | varint counter | varint length)`, length at
  least 1. Elements only: a range that names an operation which is no element (a deletion, a mark)
  has no effect on it.
- **Text**: `left` is the element the writer typed it after (its left neighbour when it was made,
  none at the start), `right` the element after that position **in the whole sequence** (tombstones
  included, none at the end: what the order needs), `rv` the next **visible** element (what marks
  are decided by), `vv` the marks its writer had seen, `marks` the marks of every character of the
  insertion. The characters are elements `(peer, counter)`, `(peer, counter + 1)`, ...
- **Embed**: one embedded object, the same way, with its first `fields`.
- **Delete** names the elements it makes invisible.
- **Mark** sets a key over the elements of a range its writer had (`ranges`: from the first to the last
  it saw there, the deleted ones between included, or without them when it reaches only what was seen);
  with `Null` it clears. `rule`, in bits: 0 and 1 how the mark reaches what others inserted at its edges
  (0 none, 1 before, 2 after, 3 both); 2 set: it reaches only through the text its writer saw
  (`Reach::Seen`); 3 set: a string index follows, `stops`, characters it does not reach through. Other
  bits are refused.
- **Field** writes one field of an embedded object; **MapSet** one entry of a named map: what somebody
  chose. **FieldBack** and **MapBack** are the same written by an undo or a redo: the value that the
  write `of` gave the register (none: what it was before any), or 7, no value, as never written.
- **Undo**'s targets are operations **of its own peer**, earlier than itself (`counter + length <=
  the operation's own counter`, else the input is refused), each with an undo count.
- **copies** is `varint n | n x (varint at | varint length | varint peer index | varint counter)`,
  n at least 1: elements `at .. at + length` of the insertion (0 is its first) are copies of the
  elements `(peer, counter) .. (peer, counter + length)`, in order. The runs are sorted by `at`,
  do not overlap, have a length of at least 1 and lie inside the insertion; a run of the
  operation's own peer copies only counters below the operation's own. Else the input is refused.

## What the operations mean

**Readiness.** An operation is integrated when its peer's previous counter is, and: a `Text` or an
`Embed` when `left`, `right` and `rv` are, and the last element of each run it copies; a `Delete` when the last element of each of its ranges is; a
`Mark` too, and when everything in its `vv` is (`(p, n)`: counter n - 1 of p); a `Field` or a
`FieldBack` when its target is. `of` is not waited for. What is not ready waits; it is never part of an
export. Integration in any order that respects this gives the same document.

**One operation an id.** Two operations that take a counter of one peer and differ do not belong to one
document; a reader that has integrated one refuses an input with the other, whole, and an update (or the updates
of one batch) that holds both is refused whole, whichever of the two comes first in it, and whether both are
integrated by it or one of them waits. What waits is not compared with what was integrated before it, nor with
what waits from another input: anybody can make up what waits, and it must not stand in the way of the operation
itself. When one that waited is ready and differs from the operation of its id the reader has integrated
meanwhile, it is dropped whole (taking the part of it the reader does not have would make a text of two writers).
A snapshot's waiting operations are not compared with each other (they came from several inputs). A text may be
cut: a text of
the next counter whose `left` is the last character of the text before it, with the same `right`, `rv`,
`vv` and `marks`, is the same run, written as one operation or in parts, whatever came between (the
Lamport times of its characters are not compared; nothing uses them). A text with copies is cut with its runs
(each part names what its own elements copy, `at` counted from its first) and compared run by run; a writer never
goes on typing into one, nor goes on into a text with copies from one without.

**The sequence.** Every integrated element has a place in one list, for ever, deleted or not. An
insertion is placed by its first element x (the rest follow it, in order), with the left origin L =
`left` and the right origin R = `right`. An element's own left origin is its insertion's `left`, or the
element before it in its run; its right origin is its insertion's `right`. Let index(none) be -1 for a
left origin and the length of the list for a right one. Then, with `l = index(L)`, `r = index(R)`:

```
dest = l + 1; scanning = false
for j in l + 1 ..:                       # every element between, in list order
    if not scanning: dest = j
    if j >= length or j >= r: break
    o = list[j]; ol = index(left origin of o); or = index(right origin of o)
    if ol < l: break
    if ol == l:
        if or < r: scanning = true
        else if or == r:
            if (x.peer, x.counter) < (o.peer, o.counter): break
            scanning = false
        else: scanning = false
insert x at dest
```

This is YjsMod's rule, which gives FugueMax's order: insertions at one place do not interleave.

**An insertion without effect.** Its counters are taken, and it is kept and handed on, but its elements
do not exist (a later operation that names one of them as `left`, `right` or `rv` is without effect
too) when: `left`, `right` or `rv` names a counter that is no element; `index(left) >= index(right)`;
the left origin of the element `right` lies strictly between the two; or the right origin of the element
`left` does. No writer makes one. Other operations: a range that names what is no element has no effect
on it; a `Field` or a `FieldBack` whose target is no embedded object has none; what a `Mark` names
beyond its `vv` (and beyond its own peer's earlier counters) has none.

**Undo counts.** Each counter of a peer has the largest count any `Undo` of that peer gave it (0: none
did). Odd: the operation is off. Even: on.

**Copies.** An element's **root** is itself, or, when its insertion says it copies an element that is
an element (an insertion's, not without effect; anything else gives no copy), that element's root: a
copy of a copy has the original's. A source is integrated before its copy, so this is the same on every
replica.

**Visibility.** An element is visible when its counter is on, no `Delete` that is on names it, and, for
an element whose root is another, the root's counter is on. (A deletion of the root does not hide its
copies: a move deletes it. An undo of the typing hides every copy made of it, and its redo shows them.)

**Which elements a mark covers.** Let M be a `Mark` of peer p at counter c. An element **in M's past**
(of p below c; of another peer below what its `vv` says) is covered exactly when M's ranges name it. An
element whose insertion's writer had M (of p after c; of another peer, the insertion's `vv` says more
than c for p) is not. Any other was inserted concurrently, and is decided by its two neighbours: the
element before it (its insertion's `left`, or the one before it in its run) and its insertion's `rv`.
M **reaches through** a neighbour it covers, except an embedded object when bit 2 is set and a character
of `stops`. A character is covered when M reaches through both (rule none), the one before (after), `rv`
(before), or either (both). An embedded object is covered when M reaches through both and bit 2 is not
set, under every rule.

**What an element reads.** An element reads the `Mark`s that cover it and, when its insertion says it
copies an element that is an element (as for its root, above), those its **source** (that element)
reads that the copy's insertion has in its past (of the copy's own peer below its counter; of another
peer, its `vv` says more than their counter): what its writer saw on the text it moved, not what came
to the old place later or at the same time. Its **own marks** are its insertion's `marks`, or for such a
copy its source's own marks (the copy's `marks` are not read).

**The marks of an element.** For each key: the value of the `Mark` with the largest stamp among those
of that key that the element reads and are on (`Null`: no mark); where there is none, what its own
marks say. A **stamp** is (Lamport time, peer, counter); of two, the first of these that differs
decides. (So an undo of a mark a move's writer saw reaches the moved text, and its redo brings it back
there. Until 2026-11-27, before any release, a copy's marks were its insertion's own and an undo never
reached it; that change of meaning kept the number 2, which no released version may do.)

**Registers.** A field of an embedded object starts with its value among the object's first fields, an
entry of a map with nothing. A write **stands** when it is on and is a choice (`Field`, `MapSet`), or a
back (`FieldBack`, `MapBack`) whose `of` is none or names a choice of the same register that stands. A
register has the value of its write with the largest stamp among those that stand (none standing: its
value before any write). So a choice turned off by its writer's undo shows no more, and neither does a
back of it; when every write that followed a value is off, that value shows again.

**What a writer does.** Its Lamport time is one more than the largest it has seen (an insertion of n
elements takes n of them); an insertion's neighbours are the visible elements at the caret; an undo
raises the counts of the operations of its step by one, in one `Undo`, and writes the registers of it
that show the step's values back; a move of text deletes it and inserts copies of it (tags 10 and 11); a redo raises the counts of its insertions, marks and register writes
again, deletes anew what its undo had brought back (or its writer's own undo alone had hidden) and what is
invisible of what it had deleted, and writes the registers again. Which values those are is the writer's decision (`src/registers.rs`), and
every other replica only sees the writes.

## A version vector and a cursor

`VersionVector::encode`: `varint n | n x (varint peer | varint counters)`, peers ascending.

`Cursor::encode`: `u8 side` (0: the unit before, 1: the unit after) `| u8 anchor` (0: the start for
side 0, the end for side 1; 1: an element `| varint peer | varint counter`).

## An example

Peer 7 types "ab" in bold in document 1, and an update is what another replica lacks:

```
52 54 43 55   "RTCU"
02            format version 2
01 00 00 00 00 00 00 00   document id 1
00            flags
01 04 62 6f 6c 64    one string: "bold"
01 07         one peer: 7
01            one operation
01            Text
   00 00 01      peer index 0, counter 0, Lamport time 1
   00 00 00      left none, right none, rv none
   00            no vv
   01 00 02      one mark: string 0 ("bold") = true
   02 61 62      2 bytes: "ab"
```

(hexadecimal, 32 bytes). A deletion of the first character by the same peer adds
`03 00 02 03 01 00 00 01`: Delete, peer index 0, counter 2, Lamport time 3, one range: peer index
0, counter 0, length 1.
