//! Cursors: positions that survive other people's edits.

use crate::codec::{Reader, Writer};
use crate::doc::Doc;
use crate::error::Error;
use crate::id::{Id, MAX_ID, PeerId};
use crate::op::Body;
use crate::rope::M;

/// Which unit a cursor holds on to. What is inserted exactly at the position
/// goes to the other side, also once the unit is deleted.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Assoc {
    /// The unit before the position: what is inserted exactly at the position
    /// goes after the cursor (the end of a selection).
    Before,
    /// The unit after the position: what is inserted exactly at the position
    /// goes before the cursor (the start of a selection).
    After,
}

/// A position that survives other people's edits: the element it holds on to
/// (or the start or the end) and on which side of it the cursor is. Stays
/// valid for the life of the document: an element that is deleted keeps its
/// place.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Cursor {
    anchor: Option<Id>,
    assoc: Assoc,
}

impl Cursor {
    /// The element the cursor holds on to (`None`: the start for
    /// [`Assoc::Before`], the end for [`Assoc::After`]).
    pub fn anchor(&self) -> Option<Id> {
        self.anchor
    }

    /// Its side.
    pub fn assoc(&self) -> Assoc {
        self.assoc
    }

    /// As bytes (FORMAT.md, "Cursors").
    pub fn encode(&self) -> Vec<u8> {
        let mut w = Writer::new();
        w.u8(match self.assoc {
            Assoc::Before => 0,
            Assoc::After => 1,
        });
        match self.anchor {
            None => w.u8(0),
            Some(id) => {
                w.u8(1);
                w.varint(id.peer.get());
                w.varint(id.counter);
            }
        }
        w.into_bytes()
    }

    /// Reads [`encode`](Cursor::encode).
    pub fn decode(bytes: &[u8]) -> Result<Cursor, Error> {
        let mut r = Reader::new(bytes);
        let assoc = match r.u8()? {
            0 => Assoc::Before,
            1 => Assoc::After,
            _ => return Err(r.fail("an unknown side")),
        };
        let anchor = match r.u8()? {
            0 => None,
            1 => {
                let p = r.varint()?;
                let c = r.varint()?;
                if p > MAX_ID || c > MAX_ID {
                    return Err(r.fail("an id past 2^53"));
                }
                Some(Id::new(PeerId::from_raw(p), c))
            }
            _ => return Err(r.fail("an unknown anchor")),
        };
        if !r.is_empty() {
            return Err(r.fail("bytes after the cursor"));
        }
        Ok(Cursor { anchor, assoc })
    }
}

impl Doc {
    /// A cursor at visible position `pos`, holding on to the unit before it or
    /// after it.
    pub fn cursor(&self, pos: usize, assoc: Assoc) -> Result<Cursor, Error> {
        let len = self.len();
        if pos > len {
            return Err(Error::OutOfRange { pos, len });
        }
        let m = self.unit_m();
        let anchor = match assoc {
            Assoc::Before => {
                if pos == 0 {
                    None
                } else {
                    let inside = pos < len && !self.find_unit(m, pos as u64).is_some_and(|x| x.2);
                    if inside {
                        return Err(Error::NotABoundary { pos });
                    }
                    let (at, k, _) = self
                        .find_unit(m, pos as u64 - 1)
                        .ok_or(Error::OutOfRange { pos, len })?;
                    Some(self.elem_id(at, k))
                }
            }
            Assoc::After => {
                if pos == len {
                    None
                } else {
                    let (at, k, exact) = self
                        .find_unit(m, pos as u64)
                        .ok_or(Error::OutOfRange { pos, len })?;
                    if !exact {
                        return Err(Error::NotABoundary { pos });
                    }
                    Some(self.elem_id(at, k))
                }
            }
        };
        Ok(Cursor { anchor, assoc })
    }

    /// Where a cursor is now (an anchor that was deleted is where it would
    /// be). `None` when this replica does not have the anchor yet. O(log n),
    /// and with a deleted anchor before the cursor what was typed in its place.
    pub fn resolve(&self, cursor: &Cursor) -> Option<usize> {
        let m = self.unit_m();
        match cursor.anchor {
            None => Some(match cursor.assoc {
                Assoc::Before => 0,
                Assoc::After => self.len(),
            }),
            Some(id) => {
                let at = self.locate_id(id)?;
                let p = *self.piece(at);
                let k = (id.counter - p.counter) as u32;
                let before = self.before_piece(at).get(m);
                let within = if p.visible() {
                    self.units_of_first(&p, k, m)
                } else {
                    0
                };
                let pos = before + within;
                let pos = match cursor.assoc {
                    Assoc::After => pos,
                    Assoc::Before => {
                        if p.visible() {
                            let size =
                                self.units_of_first(&p, k + 1, m) - self.units_of_first(&p, k, m);
                            pos + if m == M::Embeds { 0 } else { size }
                        } else {
                            pos - self.typed_in_place_of(at, m)
                        }
                    }
                };
                Some(pos as usize)
            }
        }
    }

    /// The units of what was typed right before the deleted element of the piece
    /// at `at` by writers for whom it was deleted: for a cursor that held on to
    /// it from behind they were typed at the cursor. An insertion says what its
    /// writer saw: the element that stood after its place in the whole list
    /// (`right`, the deleted ones counted), and the visible one (`rv`).
    fn typed_in_place_of(&self, at: (u32, usize), m: M) -> u64 {
        let p = self.piece(at);
        let mut gone: Vec<(u32, u64, u64)> = vec![(p.peer, p.counter, p.end())];
        let mut typed: Vec<(u32, u64, u64)> = Vec::new();
        let within = |list: &[(u32, u64, u64)], id: Option<Id>| {
            id.and_then(|id| Some((self.known_peer(id.peer)?, id.counter)))
                .is_some_and(|(q, c)| list.iter().any(|x| x.0 == q && x.1 <= c && c < x.2))
        };
        let mut units = 0;
        let mut here = at;
        // (Not past the head of its section: what is before it in the rope is another section,
        // shown there but not before it in the list.)
        while !self.piece(here).head()
            && let Some(prev) = self.prev_piece(here)
        {
            let p = self.piece(prev);
            let whole = (p.peer, p.counter, p.end());
            if !p.visible() {
                gone.push(whole);
            } else {
                let (right, rv) = match &self.log.get(p.rec).body {
                    Body::Text { right, rv, .. } | Body::Embed { right, rv, .. } => (*right, *rv),
                    _ => (None, None),
                };
                let there = within(&gone, right) || within(&typed, right);
                if !there || within(&gone, rv) {
                    break;
                }
                units += p.sums().get(m);
                typed.push(whole);
            }
            here = prev;
        }
        units
    }

    /// The piece before the one at `at` in the list.
    fn prev_piece(&self, at: (u32, usize)) -> Option<(u32, usize)> {
        if at.1 > 0 {
            return Some((at.0, at.1 - 1));
        }
        let mut l = self.rope.prev(at.0);
        while let Some(li) = l {
            let n = self.rope.leaves[li as usize].pieces.len();
            if n > 0 {
                return Some((li, n - 1));
            }
            l = self.rope.prev(li);
        }
        None
    }
}
