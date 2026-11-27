# iw-crdt: design

How the crate works, as built, and why. What it promises is in README.md, the bytes and the meaning of
every operation in FORMAT.md (a second implementation needs no more than that), the API in the docs of
the code.

## The model

A document is **one sequence** of elements: characters (Unicode scalar values) and embedded objects.
An element is never removed once integrated; it may be invisible. Beside the sequence there are
registers: fields of embedded objects and entries of named maps.

A replica holds a **set of operations** and the document is a function of that set:

| Operation | Elements | What it says |
|---|---|---|
| `Text`, `Embed` | n, 1 | inserted between two elements, with its own marks, maybe as copies of others (a move) |
| `Delete` | | these elements are invisible |
| `Mark` | | this key has this value over these elements, and reaches so far |
| `Field`, `MapSet` | | this register has this value |
| `Undo` | | these operations of mine are off, or on again |

Every operation has an id, (peer, counter), and a Lamport time; (Lamport time, peer, counter) is its
stamp. An insertion of n characters takes n counters, so an element's id is its operation's.

**Why it converges.** The order of the sequence is a function of the elements' origins and ids (below).
Visibility is a function of undo counts (of the element, and of its root for a copy) and deletions, the marks of an element of the mark operations, what
they name and the neighbours each element was inserted between, a register's value of its writes' stamps.
None of them asks in which order operations arrived, and nothing that decides state iterates a hash map,
compares addresses, reads a clock or draws a random number. What is not a function of the set is local
by definition: what can be undone, what has changed since it was last taken, how runs are cut.

## The order of elements

FugueMax (Weidner and Kleppmann, "The Art of the Fugue", arXiv 2305.00583) never interleaves two people's
concurrent typing at one place, forwards or backwards. It is defined on a tree; **YjsMod** (Joseph Gentle's
modification of Yjs's integration, in reference-crdts) works on the flat list with two origins an
element and gives the same order. The scan is in FORMAT.md. An insertion is made between two visible
elements: right after the one before it, before any tombstone that follows; its left origin is that
element, its right origin the next element of the whole list.

Everything between the two origins at integration was inserted concurrently, so the scan visits
concurrent elements only, normally none, a piece at a time; an origin is compared by its id first and by its
place only when the ids differ. Two histories of n and m insertions at one place, each before the last
one, take n times m steps (README, Limits).

The tests hold the order against a literal implementation of the list rule and against a direct
tree built from FugueMax's definition (`tests/suite/reference.rs`), and against operations crafted
with origins no writer makes: the rules under "An insertion without effect" in FORMAT.md are checked against
the list, whose relative order never changes, so every replica decides alike.

## Marks

Peritext's expand rules, set per key (`MarkRules`) and written into each operation, so that replicas configured
differently still agree. The ends of a mark are not places in the merged list, where the tie between two peers'
insertions would decide whether a link takes a collaborator's character. A mark operation names **the elements its
writer saw in the range** and its writer's version; text its writer had not seen is decided by **the two elements
that text was typed between** (FORMAT.md, "Which elements a mark covers"). So bold grows over what is
typed at its end and a link never takes a character typed at its edge, in either peer order and whatever
arrives first.

- **An insertion carries its own marks**, all of them (what its editor gave it), and which mark operations its
  writer had seen. A mark its writer had seen never covers it: what somebody typed plain beside bold stays plain when
  the bold is undone and redone. A keystroke that goes on in a run needs no mark operation.
- **A mark names the deleted elements of its range** (`Reach::Inside`): what is typed beside a deleted word inside
  a range takes the mark, and what an undo brings back inside it is marked.
- **Embedded objects** take and carry a mark strictly inside a range; no mark grows over one at its edge.
- **A value** of a key is that of the latest enabled mark operation that covers the element, else the insertion's.
  An undone mark lets the one below show.

A mark operation that arrives after text it reaches concurrently finds it by `deps` (which insertions name an element
as a neighbour), walking from the elements it names in the log's order; text that arrives after it asks the marks of
its two neighbours. Both come out alike; `check_marks_naively` computes the definition from the log for the tests.

Covering operations are kept a piece as **a set: a trie over slots whose nodes are interned by content**
(`sets.rs`), so that sets which differ in one member share all but a path. A document's sets take memory by the
places where the covering changes, not by pieces times operations. A peer's operations take slots in blocks of
their own. Nodes nothing needs are swept; `MarkSetId` holds the generation and an epoch that changes when a
mark is turned on or off, so an id is never given to other marks.

## Registers

A write is a **choice** or a **back** (an undo's or a redo's, which names the choice its value comes from). A choice
is **withdrawn** while its count is odd. A register shows **its latest write that stands**: a choice that is not
withdrawn, or a back of such a choice of the same register (or of what the register was before any write); with none,
what it was before any write. So when every write that followed a value has been undone, the value shows again, also
where two undos crossed (one person makes a paragraph a heading, another then a quote, both undo at the same moment: a
paragraph). Whether a write stands depends on the undo counts alone, which converge, so the state is still a function of
the set of operations. An undo withdraws its group's choices and writes a back where what is to be shown is not what
shows by then anyway; an undo operation that turns choices off or on tells of the registers whose values change.

What an undo shows of a register (`Doc::put_back`), when what is shown is the group's: where another replica made a
choice after the group's first write that stands (since its last, or between its writes, which wrote over it), what
the register shows without the group, the latest choice that stands but the group's (which may be one integrated before
the group's first write: a choice the undoer had seen that followed one integrated since, so an older value is never
put back over a later change nobody took back); else what was shown before the group's first; and when the
choice that came from has been withdrawn since, the latest one before the group that stands. A choice of another
replica integrated before the group's first write that stands now and is later than the write that showed then did
not stand then (it would have shown): it was redone since, and counts as a choice made since (`old_at`). Otherwise what is shown
stays. Registers written together (`set_fields`, `map_set_all`: a kind and its level) go together: where another
replica's choice stands in the first, an undo leaves the others too (unless that change wrote them as well), and whoever
puts the first back later puts back with it what was left (`Doc::left_behind`), so a kind never shows with a level its
writer took back. A redo (`Doc::redo_shows`) withdraws nothing any more and shows the group's value again where the undo
had hidden it, unless another replica chose since, or a choice of another later than the group's stands (one that stood
under a third replica's choice that has been taken back since counts: a redo never puts its older value over it).

Plain "the largest enabled write" without backs was not enough: an old value with a large stamp would come back over a
concurrent change with a small one when the write between them is undone; the backs say what each undo decided. Until
0.1.0 was released a register showed its write with the largest stamp, whether undone or not, and two undos that crossed
left the value one of them put back, which the other had taken back (a heading where both had undone).

## Undo

A **group** is the local operations between two closes, and a step when it has a net effect at its close
(something of it shows, or a register its undo would show otherwise: a value written back over another replica's
choice that came meanwhile is an effect, the choice would show without it); a group without one joins the step
before it, so that an undo is never stuck above its operations. An editor that decides by content
(`read_without_open_group`, which shows the open group's registers as its undo would) can make a step of a group the
engine sees no effect in (`close_group_as_step`: what it shows may depend on who chose a value) or join one it does
(`join_group`). An undo is one `Undo` operation that raises the counts of everything the group did (odd: off); the count of
an operation is the largest anybody heard of, so it converges. Nothing of another replica is touched, however the
group's text was cut, and text a step deleted comes back as the same elements, once.

A redo raises the counts again, for insertions, marks and choices. **A deletion is not turned on again** but made
anew: it would take away what another replica, which had deleted it too, brought back meanwhile. The new one
names what its undo brought back (or would have, had its writer's own undo not hidden it), and what of the old one's is
not visible at that moment: that shows nothing now, and keeps it hidden when what hides it now is taken back. Imports
touch neither stack and never end a group; a local edit clears what can be redone.

**An undo can keep some of its step in force** (`Doc::undo_keeping`): the entries of named maps the caller names are
not withdrawn and nothing is put back in them (an editor that keeps a container while another person's content is in
it); the redo of the step leaves them as they are, and an undo of the step redone asks again.

**The history is bounded** (`DocOptions::undo`, `UndoLimits`: 1,000 steps and about 32 MiB by default): past them the
oldest step goes, the newest is kept whatever it holds, and an undo past what is kept does nothing. A step holds what it
did by counters (the operations themselves are in the log for good): a word typed is one entry, about 56 bytes with its
place in the stack; a register it wrote is about 200 bytes, boxed, with what that showed before.

## Copies

An editor that moves a paragraph does it here as a deletion and an insertion: the moved text is new elements with
the same characters. Left at that, an undo of the typing would not reach the moved text (A types a word, B moves the
paragraph, A undoes: the word stays, in B's copy), and its redo would not bring it back there. So **an insertion may
say which elements it copies** (`Transaction::insert_copy`, `insert_embed_copy`): its elements, in order, are copies of
those, run by run (`copies` of a `Text` or an `Embed`, FORMAT.md).

- Every element has a **root**: itself, or for a copy its source's root (a copy of a copy has the original's).
- **A copy is visible only while its root's insertion is on**, besides its own insertion being on and no deletion in
  force naming it. An undo of the typing (its writer's) hides every copy made of it, also one made at the same time
  as the undo and one of a copy; its redo shows them again. A deletion of the root does not reach a copy (a move deletes
  the root), nor does a deletion of a copy reach the root.
- **An undo of a move takes back that move's copy only.** Its copy's own insertion is turned off, and what another
  replica moved on from that copy keeps its root, the typing: B moves a paragraph, C moves it again, B undoes its move:
  C's copy stays (it is C's step; an undo never takes back another's). That is why a copy follows its root, not its
  source: with the source, B's undo would take C's move away.
- **A copy reads its source's marks**: its own marks are its source's own, and it reads the mark operations its source
  reads that its writer had (the mover saw them on the text). So B makes a word bold, A moves the paragraph, B undoes
  its bold: the moved word is plain, and B's redo makes it bold again there; a copy of a copy reads through the first.
  A mark the mover had not seen is not read: a mark names the deleted elements inside its range too, and nothing in
  the operation says whether its writer saw the text or a place it had deleted, so a mark made after or at the same
  time as a move over the old place stays there (a comment whose writer had deleted that text would otherwise have
  shown on the moved text, and a style over the place a paragraph was moved away from on the paragraph). A mark made
  on the copy is the copy's, and never reaches its source. Which operations cover an element (`overlay`, which decides
  what is typed beside it) is not changed by what it reads: what is read is used for values only, so the coverage of
  concurrent typing stays a function of the neighbours' own coverage.
- A source that is not an element (a counter of a deletion or of a mark, an insertion without effect) gives no copy:
  that element is its own root. A source is a cause of the copy (it must be integrated first, as `left` must), so
  every replica decides this alike.

**Why it converges.** The copy relation is in the operations, and each copy names only what is integrated before it,
so it is acyclic and the same on every replica: the root of every element is a function of the set of operations.
Visibility is then a function of the undo counts (of the element and of its root), of the deletions in force and of
that relation, none of which depends on the order of arrival. A copy that arrives after its root was undone is hidden
when it is integrated; an undo that arrives after the copy hides it when it is settled; either way the same state.
What a copy reads is its own coverage and the part of its source's reading that is in its own past, by induction over
the copy relation a function of the operations too: a copy integrated after such a mark takes it from its source then
(`add_made`), and a mark in the copy's past that arrives after the copy (an insertion waits for what it names, not for
every operation its writer had) reaches it when it comes to cover the source (`made_of`, `copies_reading`).

**In memory.** `copied`: a run of copy elements to the run of roots it stands for (one entry a run, and its reverse,
`copies`, a run of roots to the copies made of it); each piece has a flag `src_on` (its root's insertion is on), so a
piece stays one state (`Piece::visible`). `made_of`: a run of sources to the copies made of it directly (for the marks
they read); a copy piece that reads more than covers it has the flag `reads_more` and its set in `vsets` (so a piece
stays 48 bytes). An undo count that changes for a root's insertion is settled with the others
(`Doc::settle`) and reaches the copies of that root through the reverse map. A text with copies is never one run with
the typing before or after it. Costs: a moved paragraph is one run per piece of its text; an undo or a redo of typing
visits the copies made of it.

## In memory

- **The log** (`oplog.rs`): every operation in the order it was integrated (a causal order), in chunks of 512
  sealed behind an `Arc`, with each peer's operations by counter. A job (a snapshot, an export) takes `Arc`s under
  the caller's lock and encodes on any thread. **Typing that goes on is one operation**, also across others' operations, at
  its writer and wherever it arrives a keystroke at a time, as long as no mark came between.
- **The sequence** (`rope.rs`): pieces (runs of elements of one operation with one state) in leaves of up to 64, the leaves in
  order under a Fenwick tree over five measures (elements, visible UTF-8 bytes, UTF-16 units, characters, embeds). A
  position in any unit, an element's place and an embed's rank are each found in O(log n); a piece holds at most 4,096
  elements. An id is found by a map per peer from a piece's first counter to its leaf.
- **Undo counts** are ranges per peer. **Deletions** are a count a piece. An import notes both and settles
  them once at its end (`Doc::settle`): nothing of an integration reads visibility, so an import costs its
  operations and one pass over what they name, however often.
- **What waits** (`pending.rs`) is kept by the id each lacks first, and woken when that is integrated, by an import or
  a local edit. What may wait is weighed by the memory it takes.
- **Changes** (`changes.rs`) are a sequential delta, one set a transaction, undo, redo or import; past
  `Limits::max_change_bytes` one `Reset` stands for them.
- **A transaction** (`txn.rs`) notes what it makes and can take it all back, last first: nothing of it was exported.

## Hostile input

The decoder (`codec.rs`) checks every read, reserves nothing a count cannot justify by the bytes left, and does not
recurse; the whole input is decoded, and what is known compared, before anything is applied. Ids, Lamport times and undo
counts are below 2^53, and a local Lamport time stays in that range however far another writer pushed it. An
operation whose references are of the wrong kind has no effect, the same everywhere. What a server adds:
`ImportPolicy::RejectIfPending` (a client sends causes with effects), `update_info` (whose operations these
are), `Limits::max_lamport_ahead`, its own bound on the rate of updates.

## Tests

`tests/suite`: each part against a model (the sequence against a `Vec` in three units, the order against two
references, marks against their definition after every step, changes applied to a mirror), random sessions of every kind of
operation among replicas with different rules, delivered in random order and in parts, with undo, redo, aborted
transactions and reloads; cases of undo; the decoder on mutated input. `tests/adversarial.rs`: cases written
to break the promises, crafted operations among honest ones (`crafted_...`), memory and time of small updates.
`tests/undo_bounds_and_crossings.rs`: undo at its edges (the bounded history, crossing undos of three replicas in
every order, one operation an id). `tests/moves_converge.rs`: random sessions with moves, undo and redo in force at
the end, and what an undo of typing reaches. `Doc::check_invariants` recounts what the structures cache.

## Not in it

Trimming history, nested types, Yjs's or Automerge's wire, authentication, loading a document in parts. **A move** is a
deletion and an insertion of copies (above): text typed into a paragraph while another replica moves it stays at the old
place, two replicas that move one paragraph at once make two copies of it, and an undo of a move brings the old text back
where it was also when another moved the copy on (then it is there twice). A real one
would give the moved range an identity and a place that is a register: an embed that owns the elements up to the next, in the
order as it is here, shown at its register's place. Concurrent moves of one would then have one winner and
no duplicate; the costs are a sequence that is not one pass over the list any more, rules for cursors and marks across
its ends, and cycles if ranges nest.
