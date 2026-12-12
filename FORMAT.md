# The binary format, version 4

What `iw-crdt` writes and reads (updates, snapshots, version vectors, cursors), and what the
operations mean: enough for a second implementation to hold the same documents. A reader refuses
a newer version (`Error::UnsupportedFormat`) instead of guessing; a change of what an existing
byte means, or of a rule under "What the operations mean", is a new version, also where no byte
changes (two replicas that read the same bytes differently hold different documents and cannot
tell). Each version says here how it reads the versions before it. What a release promises about
versions is README.md, "Format stability".

**Version 4** (2026-12-12, 0.2.0) adds a write of a field that yields to what its writer had not seen (tag 15,
"Registers" below), moves that link a hidden section to the section before it (tag 16, "Links"
below) and deletions again (tag 17). This crate writes version 4 and reads all four. An input of
version 1, 2 or 3 is read as written: it holds no tag 15, 16 or 17, and every rule below reads it
as version 3 did. One of version 1 to 3 that holds tag 15, 16 or 17 is refused. (0.1.0 refuses any
input of version 4, `Error::UnsupportedFormat { version: 4 }`, before reading an operation.)

**Version 3** (2026-11-27) added sections and their moves (tags 12, 13 and 14, "Sections and
moves" below): an embed may be the head of a section, and a move shows sections at another place
without copying anything. **Version 2** (2026-11-26) added insertions that copy other elements
(tags 10 and 11, "Copies"). Version 3 is read with the two before it as 0.1.0 read them: an input of version 1
or 2 is read as written (it has no heads: the whole document is one section, in the order of the
list), one of version 1 that holds tag 10 or 11 is refused, and one of version 1 or 2 that holds
tag 12, 13 or 14 is refused. (Version 3 is the format of this crate's 0.1.0, its first release;
versions 1 and 2 were never released. The rule of registers below is the one 0.1.0 applies to all
three, a `FieldYield` aside, which none of them holds.)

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
update   := magic "RTCU" | varint version (4) | u64le document id | varint flags (0)
            | strings | peers | varint operation count | operations
snapshot := magic "RTCS" | the same fields as an update | u32le crc32 of every byte before it
```

A snapshot is the whole op log in the order its replica integrated it (a causal order), then the
operations that waited for causes it did not have. Its checksum is CRC-32 (IEEE 802.3) of every byte
before it; `Doc::from_snapshot` checks it, `Doc::import` of a snapshot does not (a crafted snapshot
reaches the decoder as any update does). Any other bytes after the operations are refused.

`strings` is `varint n | n x (varint length | UTF-8)`: mark keys, field keys, map names, map keys
and the strings values hold, each once. `peers` is `varint n | n x varint peer id`, each id once.
`flags` is reserved: it must be 0 in versions 1 to 4.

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
12 Head      body := ref left | ref right | ref rv | vv | pairs marks | pairs fields
                     | varint m | m x ref prefix
13 Move      body := varint k | k x ref head | varint m | m x ref prefix | ref gap | ref left
                     | ref right
14 KeyBack   body := ref head | ref of
15 FieldYield  body := ref target (not none) | varint key | value | vv
16 MoveLinked  body := varint k | k x ref head | varint m | m x ref prefix | ref gap | ref left
                       | ref right | varint n | n x (varint place | varint c | c x ref cause)
                       | varint r | r x ref choice
17 DeleteAgain body := ranges | varint n | n x ref repeated
```

(Tags 10 and 11 are version 2's: a `Text` or an `Embed` some of whose elements are copies. Tags
12 to 14 are version 3's: an `Embed` that is the head of a section, a move of sections, and what
an undo or a redo shows of a section's key. Tags 15 to 17 are version 4's: a field write that
yields, a move with links, and a deletion again.)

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
- **Head**: an `Embed` (as tag 2, never a copy) that is the head of a section, with the `prefix`
  of its initial key (refs that are not none: positions, below). `m` may be 0.
- **Move**: `k` heads (refs not none, distinct: an input with a head named twice is refused, `k`
  at least 1), the `prefix` of the keys it gives them (refs not none), its `gap` (a head; none:
  the end of the list) and its two origins in the positions list of that gap (positions or none).
  It takes `k` counters: its positions are `(peer, counter) .. (peer, counter + k - 1)`, the one
  for head `i` being `counter + i`, and `k` Lamport times from its own.
- **KeyBack**: written by an undo or a redo: the key of the section of `head` is the key that the
  choice `of` gave it (none: its initial key).
- **FieldYield**: a `Field` (its `target`, `key`, `value`, any value `Null` too; one counter) with
  its writer's version vector `vv` when it wrote it (as a `Mark`'s: peers distinct, not the
  operation's own peer, counters at most 2^53). It yields to the plain writes its writer had not
  seen ("Registers"). Example: peer 7 (index 0) at counter 5, Lamport time 9, writes `true` into
  field "home" (string 1) of the embed (index 0, counter 2), having integrated four operations of
  peer 8 (index 1): `0f 00 05 09 | 01 02 | 01 | 02 | 01 01 04` (11 bytes; as tag 5, 8).
- **MoveLinked**: a `Move` (tag 13's fields, counters and Lamport times, and its meaning for every
  head except as "Links" says) that names `n` **linked places** and `r` **released choices**.
  Each linked place is a later head of the move (`1 <= place < k`). The places strictly ascend,
  and each has `c >= 1` **causes**: refs that are not none, none named twice. The released
  choices are refs that are not none, none named twice, in any order (a writer writes them
  ascending). `n` and `r` are not both 0: a move with neither is tag 13. Else the input is refused.
- **DeleteAgain**: a `Delete` (its ranges, its counter, and its meaning for every rule except
  "Links") that names `n >= 1` deletions it **repeats**: refs that are not none, none named twice.
  Else the input is refused.

The refusals of version 4 (the input whole): "a linked place that is no later head of the move",
"linked places that do not ascend", "a link without a cause", "a cause that is none", "a cause
named twice", "a released choice that is none", "a choice released twice", "a linked move that
links and releases nothing", "a deletion again that repeats nothing", "a repeated deletion that
is none", "a deletion repeated twice"; and in an input of version 1 to 3, "a field that yields in
format version 1 to 3", "a linked move in format version 1 to 3", "a deletion again in format
version 1 to 3". Every list is checked for repeats in a set.
- **copies** is `varint n | n x (varint at | varint length | varint peer index | varint counter)`,
  n at least 1: elements `at .. at + length` of the insertion (0 is its first) are copies of the
  elements `(peer, counter) .. (peer, counter + length)`, in order. The runs are sorted by `at`,
  do not overlap, have a length of at least 1 and lie inside the insertion; a run of the
  operation's own peer copies only counters below the operation's own. Else the input is refused.

## What the operations mean

**Readiness.** An operation is integrated when its peer's previous counter is, and: a `Text` or an
`Embed` when `left`, `right` and `rv` are, and the last element of each run it copies; a `Head`
too, and when every id of its prefix is; a `Delete` when the last element of each of its ranges is; a
`Mark` too, and when everything in its `vv` is (`(p, n)`: counter n - 1 of p); a `Field` or a
`FieldBack` when its target is; a `Move` when its heads, every id of its prefix, its gap and its two
origins are; a `KeyBack` when its head is. `of` is not waited for. A `FieldYield` when its target
is (its `vv` is not waited for); a `MoveLinked` when a `Move` would be (its causes and released
choices are not waited for); a `DeleteAgain` when a `Delete` would be. What is not ready waits; it is
never part of an export. Integration in any order that respects this gives the same document.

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
Lamport times of its characters are not compared; nothing uses them). **A `Move` is never cut** (nor a
`MoveLinked`, nor a `DeleteAgain`; a `FieldYield` is compared whole, its `vv` included): it
is one operation of `k` counters, exported whole, and an input that holds an operation whose
counters overlap those of a `Move` (a part of one, or another operation of one of its counters) is
refused by the rule above, as any operation that is no text is compared whole. A text with copies is cut with its runs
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
beyond its `vv` (and beyond its own peer's earlier counters) has none. A `Head` whose prefix names
what is no position (below), or holds more than 63 ids, is a plain embed: an element that is no
head. A `Move` has no effect (it makes no position and no choice) when one of its heads is no
head, its gap is no head (and not none), an id of its prefix is no position, its prefix holds more
than 62 ids (its keys would hold more than 64 components), or its origins are without effect in
the positions list of its gap by the rules above (`left` or `right` not a position of that gap,
`index(left) >= index(right)`, or the origins of the two strictly between them). A `KeyBack` whose
head is no head has none. A `FieldYield` whose target is no embedded object has none. A
`MoveLinked` has no effect when a `Move` with its fields would have none. A cause that is neither the
head of its place nor a deletion hides nothing. A repeated id that is not a `Delete` or a
`DeleteAgain` of the same peer at a smaller counter repeats nothing. A released id that names no
linked choice releases nothing. These limits are constants of the format, the same for every reader;
no setting of a replica changes them.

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
entry of a map with nothing. A write **stands** when it is on and is a choice (`Field`, `MapSet`), a
`FieldYield` that is not void and that no firm write **overrides** (version 4), or a back
(`FieldBack`, `MapBack`) whose `of` is none or names a choice of the same register (a `FieldYield`
included) that stands. A `FieldYield` is **void** when the last `FieldYield` of its own peer in the same
register (the same object and key) before it (by counter, on or off) that is not void has a Lamport
time larger than its own, or a `vv` that gives some peer a larger counter than its own `vv` gives that
peer. (A writer's Lamport time and version never go down, so a writer never writes one; at the cap of
Lamport times a writer's own yielding writes tie, and its later one is not void.) A **firm** write is
a `Field`, or a `FieldBack` whose `of` is none or names a `Field` of the same register; it overrides a
`FieldYield` when it stands and the `FieldYield`'s writer had not integrated it: it is of the
`FieldYield`'s own peer at a later counter, or of another peer at or past the counter its `vv` gives
that peer. A register has the value of its write with the largest stamp among those that stand (none
standing: its value before any write). Whether a `FieldYield` is void reads its peer's earlier
`FieldYield`s of the register and nothing else, so it is decided when it is integrated and never
changes. So a choice turned off by its writer's undo shows no more, and neither does a
back of it; when every write that followed a value is off, that value shows again.

**Sections and moves** (version 3). A **head** is the element of a `Head` (not a plain embed by the
rule above). A **section** is a head and its **run**: the elements after it in the list up to the
next head, whatever their states (visible, deleted, undone); the elements before every head are
the **first section**. A **position** is an element of a `Move` with effect; it is never shown and
never anything but a component of keys. Each gap (a head, or the end of the list) has a list of
the positions whose `Move` names it, ordered by the scan of "The sequence" over that list, with
the `Move`'s `left` and `right` as origins of its first position and each next position's left
origin the one before it (a run, as the characters of a text).

A **key** is a sequence of components, positions then a head. Two components compare thus: a
head `h` stands for `(index of h in the list, 1)`; a position of gap `g` for `(index of g in the
list, 0, index of the position in g's list)`, the end gap's index past every element's; tuples
compare left to right. Two keys compare component by component, the first that differs deciding
(no key is a prefix of another, and two sections never have the same key: their last components
are their own heads).

The **place register** of a head is a register (below) whose choices are those of the `Move`s that
name it: the choice of a `Move` for its head `i` is named `(peer, counter + i)`, is on while that
counter is on, has the `Move`'s stamp, and gives the key `prefix`, its position, the head. Its
backs are the `KeyBack`s of the head; a `KeyBack` stands when it is on and `of` is none or names a
choice of this register that is on (the position the `Move` made for this head; any other id
names no choice of it). With no write standing, or a back of none shown, the head shows its
**initial key**: the `Head`'s prefix then itself; but while its insertion is off, for a head **cut
from text** (its `right` is an element that is no head, or its `rv` is a character: its section took
that text and what follows it), the **derived** key: the prefix of the key shown by the section it
was cut from, then itself. The section it was cut from: let F be the section that holds its `left`
(none when `left` is none or in the first section); walking back from the head, section by section
in the order of the list, the first section that is F, or that is cut from F's text (its head is
cut from text and the section holding its `left` is F, or a section cut from F's text in the same
way), is the one; reaching the first section, F. (A section between them that is not cut from text
took nothing of it: one made at the end of the text before it.)

**Links** (version 4). The choice of a `MoveLinked` for its head at a linked place `i` is **linked** to
the head at place `i - 1`, its **predecessor**; it is named as every choice is, `(peer, counter + i)`.
The key it gives, when the register shows it, is the move's prefix, then the position the move made
for the nearest place at or before `i` that is not linked, then the head. (A run of linked heads takes
the position of the head it is linked to. A choice at a place that is not linked gives its key as in
version 3.)

A **root** of a `DeleteAgain` is an id it repeats that is a `Delete` or a `DeleteAgain` of the same peer
at a smaller counter. The **decider** of a deletion `d` is the `DeleteAgain` with the largest counter
among those that repeat `d` as a root, and `d` itself when none does.

A linked choice of head `h` **holds** when `h`'s insertion is off, or when one of its causes **hides**
`h`. A cause that is a deletion hides `h` when its decider is on and names `h`. A cause that is `h`
itself adds nothing to the first clause, and any other hides nothing. A linked choice is **released**
when a `Move` or `MoveLinked` with effect that is on names it among its released choices.

A linked choice of `h` is a **link** of `h` when it is on, it holds, it is not released, and its
predecessor is before `h` in the list. The link with the largest stamp is **in force**. While a link is
in force, `h` shows the **followed key**, whatever its place register shows: the prefix of the key its
**target** shows, then `h`.

The target is found by a walk. Start at the section that holds the `left` of `h`'s `Head` (the first
section when that is none). From each section, go on to the section that holds the `left` of its own
`Head`, for as long as each section walked is a head cut from text that is after the predecessor and
before `h` in the list.
- When the walk reaches the predecessor, the target is the section walked nearest `h` from which on,
  toward the predecessor, every section walked has a `Head` with a larger stamp than the link's move.
  When the last section walked before the predecessor has not, the target is the predecessor.
- When the walk does not reach the predecessor, the target is the predecessor.

A followed key reads only the target's key, which comes earlier in the list. Whether a link holds
reads deletions, deletions again and insertions, never a key or a register, so no cycle can be
written. A followed key, and the key a linked choice gives, are as long as a version 3 choice's key.

**The order shown** is the first section, then every other section in the order of the keys their
heads show, each section's elements in the order of the list. Every position given and taken is
one of the order shown (a document with no heads shows the list's order).

**What a writer does.** Its Lamport time is one more than the largest it has seen (an insertion of n
elements takes n of them); an insertion's neighbours are the visible elements at the caret (in the
order shown: `left` is the visible element before the caret, `right` the element after it in the
list, `rv` the visible element after the caret); a head takes as prefix the prefix of the key of
the section of the element before it (none when there is none), so it is shown right after the
part it is cut from. A writer may also insert right after any element, visible or not: `left` is
that element, `right` the element after it in the list, `rv` the visible element after the place in
the order shown (what every replica already integrates when `left` was deleted meanwhile; no new
operation). A move of sections `s1 .. sk` to before the section of `to` (or the end): let
`beta` be `to`'s key (none for the end) and `alpha` the key of the section shown last before it
among the rest (empty for the first section); `j` the first index where they differ (0 for the
end); its gap is `beta[j]` when that is a head, its gap when it is a position (the end for the
end); its positions go right before `beta[j]` when that is a position, else after the last
position of the gap; its prefix is `beta[0 .. j]`. A writer refuses a move whose keys would hold
more than 64 components. An undo
raises the counts of the operations of its step by one, in one `Undo`, and writes the registers of it
that show the step's values back (a `KeyBack` for a key); a move of a section is a `Move`, and a move
of text that is no section deletes it and inserts copies of it (tags 10 and 11); a redo raises the counts of its insertions, marks and register writes
again, deletes anew what its undo had brought back (or its writer's own undo alone had hidden) and what is
invisible of what it had deleted, and writes the registers again. Which values those are is the writer's decision (`src/registers.rs`), and
every other replica only sees the writes.

A **yielding** write of a field (`set_field_yielding`) is a `FieldYield` with the writer's version and
its next Lamport time.

A move **links** the head at place `i >= 1` when three things hold: that head is hidden (its insertion
off, or a `Delete` or a `DeleteAgain` that is on names it); it is after the head at place `i - 1` in the
list; and it is shown after that head with no visible head between. Its causes are its own id when its
insertion is off, and for every deletion that is on and names it, that deletion, or the roots that
deletion repeats when it is a `DeleteAgain`.

The sections a move **takes** are the heads it names, and every undone split that is derived from a
section it takes (no write of its key stands and it follows nothing) and is shown in the paragraph of
the section it was cut from.

It **releases** linked choices of two kinds of section: every head it names and does not link, and
every section that follows a section it takes (a link in force, that section its target) that it does
not name. Of each, it releases every linked choice its writer has integrated, also one another
writer's move releases already, but not one that a move of its own writer that is on releases.

Before the move it **pins**, each where it is shown:
- every undone split derived from a section the move takes and shown in another paragraph than the
  section it was cut from;
- every section that follows a section the move takes, that the move does not name, and that is shown
  in another paragraph than that section;
- with each of these, every section whose key it decides (the sections that follow it, the undone
  splits derived from it), and so on.

Each pin is a move of the section alone, to right before the section shown after it, or to the end,
the last shown first. The pin of a section that follows releases its links (a `MoveLinked`); any other
is a `Move`. The pins and the move are one step. A move that would be refused writes nothing, and a pin
that cannot be made refuses the whole move and takes back the pins before it. A move with no link and
no release is a `Move`.

A redo that deletes anew what its step's deletions deleted writes a `DeleteAgain` naming the roots of
those of the step's deletions that named a head (a `Delete` is its own root; a `DeleteAgain` names the
roots it repeats). A redo that deletes text only writes a `Delete`, as in version 3.

A head made in the text of a section that follows takes, as every head does, the prefix of the key that
section shows: the followed key's, which is its target's. So it is shown right after that section's
text and follows nothing. When the link stops holding, it keeps that prefix.

## A version vector and a cursor

`VersionVector::encode`: `varint n | n x (varint peer | varint counters)`, peers ascending.

`Cursor::encode`: `u8 side` (0: the unit before, 1: the unit after) `| u8 anchor` (0: the start for
side 0, the end for side 1; 1: an element `| varint peer | varint counter`).

## An example

Peer 7 types "ab" in bold in document 1, and an update is what another replica lacks:

```
52 54 43 55   "RTCU"
04            format version 4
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
