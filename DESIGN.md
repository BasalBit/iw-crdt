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
| `Head` | 1 | an embed that is the head of a section, with the positions of its first key |
| `Move` | k positions | these k sections are shown at this place: a choice of each one's key |
| `KeyBack` | | what an undo or a redo shows of a section's key |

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

**Yielding writes** (format 4, `set_field_yielding`, tag 15 `FieldYield`): a write that carries its writer's version
vector and stands only while no **firm** write (a plain `Field`, or a back of one) it had not seen stands, whatever the
stamps say. It is for a flag that keeps something only while nobody removed it meanwhile (an editor's "keep this
paragraph a heading" against a concurrent removal): decided without the clocks, which a writer can push. A yielding
write below its writer's last one in the same register (an earlier write of its peer that is not void with a larger
Lamport time, or a version that gives a peer more) is **void**, the same everywhere: no writer makes one, it keeps a
register's reading linear in its writers (each writer's last yielding write that is on decides for it), and the
comparison of Lamport times is strict, so a writer's own writes at the cap of the clock still follow each other. Undo
and redo read a yielding write through the same rule: a void one is never in force, never a rival and never what a
redo puts back; one is never firm, so it holds nothing down.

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
anew, by what `DocOptions::redo_deletion` chooses (the redo alone reads it: the new deletion names its elements, so
replicas with different choices converge). `RedoDeletion::Repeat` (the default) repeats the step: the new one names
everything the old one did, also what another replica, which had deleted it too, brought back meanwhile, and what is
hidden now stays hidden when what hides it is taken back. `RedoDeletion::LeaveRestored` names what its undo brought back
(or would have, had its writer's own undo not hidden it), and what of the old one's is not visible at that moment: what
another replica brought back meanwhile stays. Imports
touch neither stack and never end a group; a local edit clears what can be redone.

**An undo can keep some of its step in force** (`Doc::undo_keeping`): the entries of named maps the caller names are
not withdrawn and nothing is put back in them (an editor that keeps a container while another person's content is in
it); the redo of the step leaves them as they are, and an undo of the step redone asks again.

**The history is bounded** (`DocOptions::undo`, `UndoLimits`: 1,000 steps and about 32 MiB by default): past them the
oldest step goes, the newest is kept whatever it holds, and an undo past what is kept does nothing. A step holds what it
did by counters (the operations themselves are in the log for good): a word typed is one entry, about 56 bytes with its
place in the stack; a register it wrote is about 200 bytes, boxed, with what that showed before.

## Sections and moves

An editor that keeps its document as one sequence with a marker before every paragraph wants to move a paragraph as
itself: what somebody types into it while another moves it goes with it, two people who move it at once leave it at
one place, an undo of the move puts it back, and nothing is copied. So **a move moves a section**, and a section is a
head and the elements after it in the list up to the next head.

- **Heads.** An embed may be inserted as a head (`Transaction::insert_head`); it is an embed in every other respect.
  Every head delimits its section whatever its state (visible, deleted, its insertion undone), so sections change only
  when a head is integrated, and every element is in exactly one section. The elements before every head are the
  first section, shown first, which no move takes.
- **Keys.** The document shows the first section, then the sections in the order of their keys, each in the list's
  order. A key is a few **positions** then the section's own head; positions are elements of a list of their own per
  gap (a head, or the end of the list), ordered by the same rule as the text (FugueMax), made only by moves, never
  shown. A position of gap `g` compares as `g`'s place in the list, then before `g` itself, then by its place in
  `g`'s list; a head as its own place. So a key never refers to where another section is shown: there is no tree,
  and no cycle can be written (Kleppmann, Mulligan, Gomes and Beresford's tree rule is not needed).
- **The place register.** The key of a section is the value of its head's place register, with the rule of every
  register: a `Move` writes a choice for each section it names (all with the `Move`'s stamp, so two moves of the same
  sections win or lose them together), an undo withdraws them and writes a `KeyBack` where its rule says (`put_back`,
  `redo_shows`), so an undo of a move that somebody else moved on, or that a concurrent move overrode, changes
  nothing, and one that is in force takes the section back to another's choice that stands, else to where it was.
- **A new head** takes the positions of the key of the section it is made in: it is shown right after the part it is
  cut from wherever that is, and two people who split one paragraph at once get the same prefix, ordered by the list.
  A document nobody moved anything in has keys of one component, and the order shown is the list's.
- **An undone head** (its maker's undo of making it) that was cut from a section's text (inserted right before an
  element that is no head, its `right`, or right before a character its writer saw, its `rv`: its section took that
  text and the rest of the run) shows, while no other's choice of its key stands, a key **derived** from the section
  it was cut from: the one that holds its `left`, or the last section cut since from that one's text that stands
  before it in the list. The second half of an undone split goes with the text before it wherever that is shown and
  moves with it, also past sections put between the two halves in the list since (somebody's new section at the end
  of the first half, moved away or undone too, takes nothing with it), and with the later of two blocks when that text
  was split again before it (a split of "abxy|cd" undone, "abx|ycd" split since: "cd" stays with "ycd" when "abx"
  moves); another's move of it always wins; a redo shows its own key again. A head made right before another head
  that its writer saw shown (a section added at the end of another, after an empty or void one) cut nothing, and keeps
  its own key: what others wrote in it stays at its place, not after a section that moved away; one made right before
  an undone or deleted head, where its writer saw that head's text, cut that text. Nothing is written at the undo or
  the redo (a key written then, a stamped choice, would override another's concurrent move, and stay where the first
  half was when the first half's move was undone).
- **The move rule** (`Doc::plan_move`): to show sections before the section of `to` (or at the end), take `beta` its
  key and `alpha` the key of the section shown last before it among the rest; at the first component where they
  differ, put new positions right before `beta`'s (when it is a position) or after the last position of its gap (when
  it is a head); each moved section gets `beta`'s components before that one, its position and its head. Then
  `alpha < key < beta` for ever, whatever arrives later, because the components compare by places that never change.
  A key grows by one component per move into the run of sections split from one moved section; keys of more than 64
  components are refused by writers and without effect for readers (a constant of the format, so that no setting of a
  replica decides what an operation does).
- **What goes with a section**: everything that is, now or later, between its head and the next head: text typed into
  it at the same time, its tombstones (what an undo or a redo brings back comes back in it, between its neighbours), a
  style made on it at the same time (a mark names elements), embeds that are no heads. What does not: a section cut
  from it by somebody who had not seen the move stays where they saw it (its key is the old one's); the text of a
  section whose head was deleted at the same time (a join) shows with what is shown before the section; text typed at
  the end of a section at the same moment as a head inserted there may land in the new section (the list's tie).
- **Writing after an element** (`Transaction::insert_after`, `insert_head_after`, `insert_embed_after`): an insertion
  right after any element of the list, whatever its state (visible, deleted, its insertion undone), or at the start of
  the list. It is a choice of origins a writer can always make (`left` that element, `right` the element after it in
  the list, `rv` the first visible element after the place), integrated as an insertion whose `left` was deleted
  meanwhile is, so no operation and no reader is new. It is for writing at the start of a section whose head is
  deleted: what is written stays in that section and moves with it, where an insertion at the visible place would go
  right after the visible element before it, into another section. A head made so right after a deleted head takes its
  whole run; one made after a section's last element (`Doc::section_end`) takes nothing of it. Two reads go with it:
  `Placement::inserted` (whether an element's insertion is in force) and `Doc::derived_from` (whether an undone head
  shows a key derived from the section it was cut from, and which).
- **Undo** is the registers': a step that moved and moved back has a net effect by the register (its key's value
  differs) unless an editor decides by content (`join_group`); a place register counts while any element of its
  section is visible; reading without the open group shows the sections where they would be without it.
- **Changes**: `Change::Move { from, len, to, head }` for every section the order shown moves (a move, its undo or
  redo, an import of one, a section whose key changed with what it follows), or a `Reset` when many move at once.

**Links** (format 4). Two people can see one unit as different sections: one saw a part joined into a paragraph (its
head deleted) or a split undone, the other had not, so one moves the paragraph with the part and the other the
paragraph alone, or the part alone. By the register rule alone the later move wins each section it names, and the
paragraph ends at two places. So a move that names a hidden section right after the section before it **links** it
(tag 16 `MoveLinked`): with the link it names what hid the section (its **causes**: the head itself when its making was
undone, the deletions that named it when it was joined; a redo that deletes again writes a `DeleteAgain`, tag 17,
naming the first deletion of its chain, so a cause is always a root). A link holds only while one of its causes still
hides the section, and while it holds, is on, is not released and the earlier section is before it in the list, the
section shows the **followed key**: right after the part of the earlier section's text it goes on from (the
**target**, found by a walk over the sections cut from that text since), whatever its place register shows. The newest
such link decides. A shown section never follows. A linked choice takes the position of the head it is linked to, so
when a link stops holding nothing moves that did not move since. Writers keep links honest: a move that names a
section and does not link it releases every linked choice of it its writer has (one another writer's release takes
too, since that release may be undone; not one its own release takes), a move takes only the sections it names (with
the undone splits derived from them) and releases the links of a section that follows one it takes and that it does
not name, and pins, where they are shown, the undone splits and followers of what it takes that stand in another
paragraph. A head made after a follower's text is cut from it and carries the followed key's positions, so it is shown
right after the follower and follows nothing. What still ends at two places, or loses a move, is listed in README
guarantee 6 and held by `tests/format4/`.

**How a replica computes the targets.** Every follower's walk is read in a **walk forest**: each section a walk passes
is stored once, with a jump pointer (Myers's skew-binary rule), so a target is found in O(log² d). Under each section
the forest's nodes and the followers whose walks start there are kept by the element their own `left` names (an
ordered map), so a head made reads only what it takes: when the part of the section before the new head is smaller
than the new head's section, the map is taken whole and that part's groups are given back (the two sides read in
turns, so a head costs the smaller side); otherwise the pieces of the new head's section each read a range of the map.
The followers it took start at the new head at once, as groups, and are walked again at the settle only where their
target can have changed (all of them when a second head is made before the settle, or when the head was not cut from
text). A full reorder builds the rope anew. `check_invariants` holds the forest against the rule's own walk.
`Stats::section_work` counts the work, for tests that hold its growth: an import of many heads before many walks is
linear; the same one update at a time is linear an import and quadratic in all, the accepted cost (README, "Limits").

**Why it converges.** The list and each gap's list are each a function of their insertions (FugueMax, as for text;
the labels that keep their orders in memory are a replica's own and are only compared, never written or read as
values).
Which elements are heads is in their operations, and every head delimits, so each section's run is a function of the
list and the heads. A key is the value of a register, a function of the set by the register rule, or the initial or
derived key, a function of the list, the undo counts and the key of the section it was cut from (the section that
holds its head's `left`, or one cut from that section's text since; either comes before it in the list, and the
chain ends at the first section). Components compare by places in lists whose relative orders never change, so the order
of keys, and with it the order shown, is a function of the set of operations; nothing in it asks in which order
operations arrived. An operation waits for every id it names (`pending.rs`), so every key's components exist where it
is compared; one whose components are not what they must be has no effect, the same everywhere.

## Copies

Copies are the move of a document made before sections, or of a range of text that is no section (a section is the
unit of a true move). An editor that moves text by copies does it as a deletion and an insertion: the moved text is
new elements with the same characters. Left at that, an undo of the typing would not reach the moved text (A types a word, B moves the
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
  its writer and wherever it arrives a keystroke at a time, as long as no mark came between. It counts the
  insertions of embeds that are no heads (`Doc::plain_embeds`: up when one is integrated, down only when a
  transaction is taken back), so whether a document holds one, in whatever state, is read in O(1).
- **The sequence** (`rope.rs`): pieces (runs of elements of one operation with one state) in leaves of up to 64, the leaves in
  **the order shown** under a Fenwick tree over six measures (elements, visible UTF-8 bytes, UTF-16 units, characters,
  embeds, and heads whatever their state). A position in any unit, an element's place, an embed's rank and the section
  an element is in are each found in O(log n); a piece holds at most 4,096 elements (and stays 48 bytes: a head's
  piece is marked in its `byte_start`, which an embed has no use for). An id is found by a map per peer from a piece's
  first counter to its leaf.
- **Sections** (`sections.rs`): since the rope holds the order shown, every position the crate takes and gives needs no
  translation. The list's own order is needed only where the scan of an insertion compares its origins: while no section
  has left its place in the list the rope is the list; when one first does, every section gets an order-maintenance
  label in the list's order (`ListOrder`), and a place in the list is a section's label and an element's offset in its
  section. Each gap's positions are a list in its order with a label each, so two positions compare in O(1) and a
  move's scan starts right after its left origin. Both kinds of labels are kept the same way (`labels.rs`): a new item
  takes a label between its neighbours'; where there is no room, the smallest aligned range of labels around it that
  is sparse enough is labelled again evenly (Bender, Cole, Demaine, Farach-Colton and Zito, "Two simplified algorithms
  for maintaining order in a list", 2002: O(log n) items labelled again per insertion, amortized; 8 to 13 for runs of
  10,000 to 640,000 insertions at one place), a list that grows at one end takes labels a fixed step apart there, and
  an insertion of as many items as the list holds, or more, labels the whole list anew. So moves into one gap, each
  before the last one, and sections made one after another at one place cost in proportion to them (with an index per
  position, a move put before the others renumbered every one after it, and a section labelled when there was no room
  labelled every section again: both the square of their number). The key of every head that has positions is kept
  (`Sections::keys`), recomputed at every settle for the sections whose keys may have changed (a write of their place
  registers, an undo that turns a choice, a back or a head's insertion, a new head, an aborted transaction), with the
  undone heads cut from text whose keys may be derived from one of them, and so on (`Sections::off_cut`, the heads
  that are off and were cut from text, kept for good: each is noted under the section that holds its `left`,
  `off_cut_by_left`, where its way back starts, so the closure looks at the undone heads noted under a changed section
  and under the sections it was cut from, and a new head at those noted under the section it cuts and its way back,
  never at every undone head of the document; 1,000 undone splits in a document of 10,000 sections: a split 0.15 ms
  in a debug build, it was 20 ms). A key's positions are a run kept once and shared (`KeyPrefix`: a `Head`'s, a
  `Move`'s or the key of the section a derived key comes from, and for a move's choice the position after it), and a
  move's choices keep no value (each is told by its position, `op::position_value`): a move of `k` sections with a
  prefix of `m` positions holds `k + m` ids, whatever is crafted. A section that is not where its key sorts is cut
  out of the rope and put in by a binary search over the sections by key (O(log S) comparisons of O(depth) each),
  so a move costs its sections' pieces and a few searches, not a pass over the document; past 32 sections at once
  (a snapshot loaded) the whole order is checked and made anew. `check_invariants` computes every key from the
  registers and the list again and holds the order shown against it, and makes every gap's list again from the moves
  that have positions, in the order they were integrated, by FORMAT.md's scan written literally over a plain list with
  indices, and holds the labelled lists against it.
- **Undo counts** are ranges per peer. **Deletions** are a count a piece. An import notes both and settles
  them once at its end (`Doc::settle`): nothing of an integration reads visibility, so an import costs its
  operations and one pass over the text they name, however often. An undo of registers' choices reads each
  register it turns on or off when it is integrated (its value before and after, to tell what changed), so
  each undo operation costs the registers it names (a set keeps the list of them in proportion to them).
- **What waits** (`pending.rs`) is kept by the id each lacks first, and woken when that is integrated, by an import or
  a local edit. What may wait is weighed by the memory it takes. An import first plans what of it would wait (`plan`:
  what it makes ready, of itself and of what waited, by the version it would reach), and is refused when that passes
  the limits; an operation it then drops (one of a forked writer that another of its id beat) can leave more waiting
  than planned, which is kept only within the limits (`after_drops`).
- **Changes** (`changes.rs`) are a sequential delta, one set a transaction, undo, redo or import; past
  `Limits::max_change_bytes` one `Reset` stands for them.
- **A transaction** (`txn.rs`) notes what it makes and can take it all back, last first: nothing of it was exported.
  Before a head it made is taken out, its section is put back where its key sorts then (a move of it later in the
  transaction was taken back already, and the rope may still show it at the move's place): the text after the head
  is then the text of the section it was cut from, and goes with it.

## Hostile input

The decoder (`codec.rs`) checks every read, reserves nothing a count cannot justify by the bytes left, and does not
recurse; the whole input is decoded, and what is known compared, before anything is applied. Ids, Lamport times and undo
counts are below 2^53, and a local Lamport time stays in that range however far another writer pushed it. An
operation whose references are of the wrong kind has no effect, the same everywhere. A yielding field write below its
writer's last one in the same register (an older version or clock than the writer had) is void, the same everywhere:
no writer makes one, and it keeps a register's reading linear in its writers. A link's cause that hides nothing, a
repeated deletion that is no root and a release of what is no linked choice have no effect; every list of tags 16 and
17 is checked for repeats in a set when it is decoded. What a server adds:
`ImportPolicy::RejectIfPending` (a client sends causes with effects), `update_info` (whose operations these
are), `Limits::max_lamport_ahead`, its own bound on the rate of updates.

## Tests

`tests/suite`: each part against a model (the sequence against a `Vec` in three units, the order against two
references, marks against their definition after every step, changes applied to a mirror), random sessions of every kind of
operation among replicas with different rules, delivered in random order and in parts, with undo, redo, aborted
transactions and reloads; cases of undo; the decoder on mutated input. `tests/adversarial.rs`: cases written
to break the promises, crafted operations among honest ones (`crafted_...`), memory and time of small updates.
`tests/undo_bounds_and_crossings.rs`: undo at its edges (the bounded history, crossing undos of three replicas in
every order, one operation an id). `tests/moves_converge.rs`: random sessions with moves by copies, undo and redo in
force at the end, and what an undo of typing reaches. `tests/sections.rs`: sections and moves, case by case (two
moves at once, typing, splits and joins with a move, undos of moves by the register rule, what an undo brings back in a
moved section, a style at the same time as a move, a section moved while its maker undoes making it, the depth, the
first section, changes and cursors, crafted operations) in both peer orders, and random sessions of every operation
with moves of one to three sections, delivered in random orders and reloaded, each step checked against the
invariants and the change sets applied to a mirror. `Doc::check_invariants` recounts what the structures cache.
`tests/format4.rs`: links (the worked cases, the accepted cases held as they end, the refusals and the rules without
effect, version 3 input, `Doc::follows`, tags 15 to 17 in one update, the judge's named races, and the work of the
hostile shapes held by `Stats::section_work`; the long races and timings ignored). `tests/yielding.rs`: yielding
writes (the void rule's crafted cases, the clock at its cap, an abandoned transaction, random crafted sessions).
`tests/suite/fuzzed.rs` keeps what the fuzz targets found, and `tests/suite/hostile.rs` each check of the decoder at
its edge and what an import that drops an operation leaves waiting. `fuzz/` (not part of the crate) holds six
coverage-guided targets (cargo-fuzz): bytes as an update, as a batch, as a snapshot and as what a server reads first,
whole sessions read from the fuzzer's bytes, and honest updates mutated; every input is held to the invariants, the
limits, what an import says waits, its snapshot loaded back, and memory in proportion to it (README, "Status").

## Not in it

Trimming history, nested types, Yjs's or Automerge's wire, authentication, loading a document in parts. **A move of a
range of text inside a section** (a sentence to another paragraph): only whole sections move; a range needs moves of
arbitrary runs, their overlaps and nesting, and the tree rule for cycles. **A document made before sections**
(format 1 or 2, no heads) is one section: an editor moves its paragraphs by copies as before, or converts it whole.
