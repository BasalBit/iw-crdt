//! Identity and versions: peers, documents, element and operation ids, version
//! vectors, and the stamps last writer wins compares.

use std::collections::BTreeMap;
use std::fmt;

use crate::codec::{Reader, Writer};
use crate::error::Error;

/// The largest peer id, counter and Lamport time: 2^53 - 1, an exact integer
/// in JavaScript (a web editor can hold every number of this crate).
pub const MAX_ID: u64 = (1u64 << 53) - 1;

/// A writer of a document. Below 2^53. One process writes with one peer id
/// at a time; two writers with one id fork the document (their operations have
/// the same ids). Where two operations of one id meet, the import is refused
/// (`Error::Conflict`); replicas of one version that have not met their
/// difference are told apart by [`Doc::digest`](crate::Doc::digest) once their
/// documents differ (a fork that shows nothing different yet has one digest).
/// A peer that goes on from a state older than what it had sent is two writers.
///
/// Held as the number plus one, so that an `Option<PeerId>` and an `Option<Id>` take no more
/// room than the id (an operation names many optional ids). Order, equality and hashing are those
/// of the number.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct PeerId(std::num::NonZeroU64);

impl std::hash::Hash for PeerId {
    fn hash<H: std::hash::Hasher>(&self, h: &mut H) {
        self.get().hash(h)
    }
}

impl fmt::Debug for PeerId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("PeerId").field(&self.get()).finish()
    }
}

impl PeerId {
    /// A peer id; `Error::InvalidPeer` for 2^53 or more.
    pub fn new(id: u64) -> Result<PeerId, Error> {
        if id > MAX_ID {
            Err(Error::InvalidPeer(id))
        } else {
            Ok(PeerId::from_raw(id))
        }
    }

    /// A random peer id (from the standard library's hasher seeded by the
    /// time and a process counter; no dependency). Use it when nothing binds
    /// peer ids to writers, so that two processes never share one.
    pub fn random() -> PeerId {
        PeerId::from_raw(random_u64() & MAX_ID)
    }

    /// The number.
    pub fn get(self) -> u64 {
        self.0.get() - 1
    }

    /// `id` must be at most [`MAX_ID`] (the callers check it, or hold a constant).
    pub(crate) const fn from_raw(id: u64) -> PeerId {
        match std::num::NonZeroU64::new(id.wrapping_add(1)) {
            Some(n) => PeerId(n),
            None => panic!("a peer id past 2^64 - 2"),
        }
    }
}

impl fmt::Display for PeerId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.get())
    }
}

pub(crate) fn random_u64() -> u64 {
    use std::collections::hash_map::RandomState;
    use std::hash::{BuildHasher, Hasher};
    use std::sync::atomic::{AtomicU64, Ordering};
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let mut h = RandomState::new().build_hasher();
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos() as u64)
        .unwrap_or(0);
    h.write_u64(nanos);
    h.write_u64(COUNTER.fetch_add(1, Ordering::Relaxed));
    h.finish()
}

/// A document's identity, written in every update and snapshot: an update
/// of another document is refused (`Error::WrongDocument`) instead of being
/// integrated as nonsense. Any 64-bit number.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct DocId(u64);

impl DocId {
    /// A document id.
    pub fn new(id: u64) -> DocId {
        DocId(id)
    }

    /// A random document id.
    pub fn random() -> DocId {
        DocId(random_u64())
    }

    /// The number.
    pub fn get(self) -> u64 {
        self.0
    }
}

/// An operation or an element: the peer that made it and the counter it
/// took. An insertion of n characters takes n counters, one per character;
/// every other operation takes one.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
pub struct Id {
    /// The peer that made it.
    pub peer: PeerId,
    /// Its counter, counted per peer from 0.
    pub counter: u64,
}

impl Id {
    /// An id.
    pub fn new(peer: PeerId, counter: u64) -> Id {
        Id { peer, counter }
    }
}

impl fmt::Display for Id {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}@{}", self.counter, self.peer.get())
    }
}

/// `len` consecutive ids of one peer from `start`.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct IdRange {
    /// The first id.
    pub start: Id,
    /// How many (at least 1 in what this crate makes).
    pub len: u64,
}

impl IdRange {
    /// A range.
    pub fn new(start: Id, len: u64) -> IdRange {
        IdRange { start, len }
    }

    /// The counter after the last id.
    pub fn end(&self) -> u64 {
        self.start.counter + self.len
    }

    /// Whether `id` is in the range.
    pub fn contains(&self, id: Id) -> bool {
        id.peer == self.start.peer && id.counter >= self.start.counter && id.counter < self.end()
    }
}

/// For each peer, how many of its counters a replica has integrated (its
/// next expected counter). A peer's operations are integrated in counter
/// order, so this is the whole version.
#[derive(Clone, PartialEq, Eq, Default, Debug)]
pub struct VersionVector(pub(crate) BTreeMap<PeerId, u64>);

impl VersionVector {
    /// An empty version (nothing integrated).
    pub fn new() -> VersionVector {
        VersionVector::default()
    }

    /// How many counters of `peer` are integrated.
    pub fn get(&self, peer: PeerId) -> u64 {
        self.0.get(&peer).copied().unwrap_or(0)
    }

    /// Sets the entry of `peer` (0 removes it).
    pub fn set(&mut self, peer: PeerId, counter: u64) {
        if counter == 0 {
            self.0.remove(&peer);
        } else {
            self.0.insert(peer, counter);
        }
    }

    /// The entries with a counter above 0, by peer.
    pub fn iter(&self) -> impl Iterator<Item = (PeerId, u64)> + '_ {
        self.0.iter().map(|(p, c)| (*p, *c))
    }

    /// Whether every entry is at least `other`'s.
    pub fn includes(&self, other: &VersionVector) -> bool {
        other.0.iter().all(|(p, c)| self.get(*p) >= *c)
    }

    /// Whether `id` is integrated by this version.
    pub fn has(&self, id: Id) -> bool {
        id.counter < self.get(id.peer)
    }

    /// As bytes: a varint count, then for each entry the peer and the
    /// counter as varints, peers ascending.
    pub fn encode(&self) -> Vec<u8> {
        let mut w = Writer::new();
        w.varint(self.0.len() as u64);
        for (p, c) in &self.0 {
            w.varint(p.get());
            w.varint(*c);
        }
        w.into_bytes()
    }

    /// Reads [`encode`](VersionVector::encode). Refuses peers that are not
    /// ascending, ids past 2^53 and bytes left over.
    pub fn decode(bytes: &[u8]) -> Result<VersionVector, Error> {
        let mut r = Reader::new(bytes);
        let n = r.count(2)?;
        let mut map = BTreeMap::new();
        let mut last: Option<u64> = None;
        for _ in 0..n {
            let p = r.varint()?;
            let c = r.varint()?;
            if p > MAX_ID || c > MAX_ID + 1 {
                return Err(r.fail("a version entry past 2^53"));
            }
            if last.is_some_and(|l| l >= p) {
                return Err(r.fail("version entries not ascending"));
            }
            last = Some(p);
            if c > 0 {
                map.insert(PeerId::from_raw(p), c);
            }
        }
        if !r.is_empty() {
            return Err(r.fail("bytes after the version"));
        }
        Ok(VersionVector(map))
    }
}

/// The order of last writer wins: the larger Lamport time, then the larger
/// peer id, then the larger counter. An operation made after seeing another
/// always has the larger stamp (but at the Lamport times' cap, where a peer's
/// own operations still follow each other by their counters); two concurrent
/// ones are ordered the same on every replica.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
pub(crate) struct Stamp {
    pub lamport: u64,
    pub peer: PeerId,
    pub counter: u64,
}
