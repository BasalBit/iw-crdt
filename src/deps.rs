//! The insertions that name an element as their left neighbour or `rv` (`Doc::deps`), read only
//! when a mark operation is integrated (which insertions typed beside what it covers it reaches).
//!
//! Two entries per insertion, kept for good, so they are kept compact: each entry is one `u128`
//! (peer index, counter, log index, in that order of significance, so the order of the numbers
//! is the order of the triples), most of them in one sorted `Vec` (16 bytes an entry), the newest
//! in a small ordered set that is merged into it when it grows past a share of it. A range is
//! read from both.

use std::collections::BTreeSet;

/// One entry: (peer index, counter, log index).
fn key(q: u32, counter: u64, rec: u32) -> u128 {
    ((q as u128) << 96) | ((counter as u128) << 32) | rec as u128
}

fn rec_of(k: u128) -> u32 {
    k as u32
}

#[derive(Clone, Debug, Default)]
pub(crate) struct Deps {
    /// Sorted, no repeats.
    base: Vec<u128>,
    /// Not in `base`.
    delta: BTreeSet<u128>,
}

impl Deps {
    /// The newest entries are merged into the sorted ones past this many (and a sixteenth of
    /// those): a merge costs what the sorted ones hold, so it comes seldom.
    const DELTA_MIN: usize = 1024;

    pub(crate) fn insert(&mut self, q: u32, counter: u64, rec: u32) {
        let k = key(q, counter, rec);
        if self.base.binary_search(&k).is_ok() {
            return;
        }
        self.delta.insert(k);
        if self.delta.len() > Self::DELTA_MIN + self.base.len() / 16 {
            self.compact();
        }
    }

    pub(crate) fn remove(&mut self, q: u32, counter: u64, rec: u32) {
        let k = key(q, counter, rec);
        if !self.delta.remove(&k)
            && let Ok(i) = self.base.binary_search(&k)
        {
            self.base.remove(i);
        }
    }

    /// The log indices of the entries of peer index `q` with counters `s .. e`.
    pub(crate) fn range(&self, q: u32, s: u64, e: u64) -> impl Iterator<Item = u32> + '_ {
        let (a, b) = (key(q, s, 0), key(q, e, 0));
        let lo = self.base.partition_point(|&k| k < a);
        let hi = self.base.partition_point(|&k| k < b);
        self.base[lo..hi]
            .iter()
            .chain(self.delta.range(a..b))
            .map(|&k| rec_of(k))
    }

    /// Every entry merged into the sorted ones, with no room to spare.
    pub(crate) fn compact(&mut self) {
        if self.delta.is_empty() {
            self.base.shrink_to_fit();
            return;
        }
        let delta = std::mem::take(&mut self.delta);
        let mut out = Vec::with_capacity(self.base.len() + delta.len());
        let mut a = self.base.iter().copied().peekable();
        let mut b = delta.into_iter().peekable();
        loop {
            match (a.peek(), b.peek()) {
                (Some(&x), Some(&y)) => {
                    if x <= y {
                        out.push(x);
                        a.next();
                    } else {
                        out.push(y);
                        b.next();
                    }
                }
                (Some(_), None) => out.extend(a.by_ref()),
                (None, Some(_)) => out.extend(b.by_ref()),
                (None, None) => break,
            }
        }
        self.base = out;
    }

    /// Every entry, in order (for checks).
    pub(crate) fn all(&self) -> Vec<(u32, u64, u32)> {
        let mut v: Vec<u128> = self.base.iter().chain(self.delta.iter()).copied().collect();
        v.sort_unstable();
        v.into_iter()
            .map(|k| ((k >> 96) as u32, (k >> 32) as u64, k as u32))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn entries_are_found_by_range_wherever_they_are_kept() {
        let mut d = Deps::default();
        let mut all = BTreeSet::new();
        let mut x: u64 = 7;
        for i in 0..5000u32 {
            x = x
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            let (q, c) = ((x >> 60) as u32 % 3, (x >> 20) % 2000);
            d.insert(q, c, i);
            all.insert((q, c, i));
            if i % 7 == 0 {
                let (q2, c2, r2) = *all.iter().nth((x % all.len() as u64) as usize).unwrap();
                d.remove(q2, c2, r2);
                all.remove(&(q2, c2, r2));
            }
        }
        assert_eq!(d.all(), all.iter().copied().collect::<Vec<_>>());
        for q in 0..3 {
            for s in (0..2000).step_by(97) {
                let mut got: Vec<u32> = d.range(q, s, s + 50).collect();
                got.sort_unstable();
                let mut want: Vec<u32> =
                    all.range((q, s, 0)..(q, s + 50, 0)).map(|t| t.2).collect();
                want.sort_unstable();
                assert_eq!(got, want);
            }
        }
        d.compact();
        assert_eq!(d.all(), all.iter().copied().collect::<Vec<_>>());
    }
}
