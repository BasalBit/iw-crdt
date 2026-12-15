//! Labels that ascend with the order of a list, kept as the list grows (order maintenance).
//!
//! Every item of a list has a label, a `u64`, and the labels ascend in the list's order, so that
//! two items compare by their labels in O(1) and an item is found by its label in O(log n). A new
//! item takes a label between its neighbours'. Where there is none left, the smallest range of
//! labels around the place that is sparse enough is labelled again, evenly: the aligned range of
//! `2^i` labels that holds the place, for the least `i` at which it holds at most `(2 / T)^i`
//! items with the new ones, `T` = 1.5 (Bender, Cole, Demaine, Farach-Colton and Zito, "Two
//! simplified algorithms for maintaining order in a list", ESA 2002). That labels O(log n) items
//! again per insertion, amortized, wherever the insertions go: a run of insertions at one place,
//! each before the last one, costs what a run spread over the list does. A list that grows at one
//! of its ends, the common case, takes labels a fixed step apart there, and is labelled again only
//! after about a billion items.
//!
//! The labels are this replica's own: they are in memory only, never written, and depend on the
//! order in which the items came. Only the order of the items is a function of what the caller
//! inserts where; nothing may read a label but to compare it with another of the same list.

use std::collections::BTreeMap;
use std::ops::Bound::{Excluded, Unbounded};

/// The largest label. Labels are `1 ..= TOP`: 0 is free for "before every item", and every value
/// past `TOP` (`u64::MAX` among them) for "after every item".
pub(crate) const TOP: u64 = (1 << LEVELS) - 1;

/// The labels are the range of `2^LEVELS` values from 0 (0 itself is never given).
const LEVELS: u32 = 62;

/// How many items a range of `2^i` labels may hold once it is labelled again: `(2 / T)^i`, with
/// `T` = 1.5. A range that would hold more is too dense, and a larger one is labelled instead.
fn may_hold(i: u32) -> f64 {
    (4.0f64 / 3.0).powi(i as i32)
}

/// The step between the labels of items put at an end of the list, while there is room.
const STEP: u64 = 1 << 32;

/// The `j`-th (from 0) of `m` labels spread evenly strictly between `lo` and `hi` (`hi - lo > m`).
fn spread(lo: u64, hi: u64, j: u64, m: u64) -> u64 {
    let w = (hi - lo) as u128;
    lo + (w * (j as u128 + 1) / (m as u128 + 1)) as u64
}

/// A list of items in the order of their labels.
#[derive(Clone, Debug)]
pub(crate) struct Labels<T> {
    map: LMap<T>,
}

impl<T> Default for Labels<T> {
    fn default() -> Labels<T> {
        Labels {
            map: LMap::Small(Vec::new()),
        }
    }
}

/// The items by label: a sorted `Vec` while there are few (most lists of a document hold one or
/// two: a gap's positions), an ordered map past [`SMALL`], so a short list costs a few dozen bytes
/// (a map's first node costs hundreds) and a long one is still read and changed in logarithmic
/// time.
#[derive(Clone, Debug)]
enum LMap<T> {
    Small(Vec<(u64, T)>),
    Large(BTreeMap<u64, T>),
}

/// The most items kept in the sorted `Vec`; a map that comes down to half of it is a `Vec` again.
const SMALL: usize = 16;

impl<T: Copy> LMap<T> {
    fn from_sorted(v: Vec<(u64, T)>) -> LMap<T> {
        if v.len() > SMALL {
            LMap::Large(v.into_iter().collect())
        } else {
            LMap::Small(v)
        }
    }

    fn len(&self) -> usize {
        match self {
            LMap::Small(v) => v.len(),
            LMap::Large(m) => m.len(),
        }
    }

    fn get(&self, l: u64) -> Option<T> {
        match self {
            LMap::Small(v) => v.binary_search_by_key(&l, |x| x.0).ok().map(|i| v[i].1),
            LMap::Large(m) => m.get(&l).copied(),
        }
    }

    fn last(&self) -> Option<(u64, T)> {
        match self {
            LMap::Small(v) => v.last().copied(),
            LMap::Large(m) => m.last_key_value().map(|(l, t)| (*l, *t)),
        }
    }

    /// The last item labelled below `l`.
    fn before(&self, l: u64) -> Option<(u64, T)> {
        match self {
            LMap::Small(v) => {
                let i = v.partition_point(|x| x.0 < l);
                i.checked_sub(1).map(|i| v[i])
            }
            LMap::Large(m) => m.range(..l).next_back().map(|(l, t)| (*l, *t)),
        }
    }

    /// The items labelled above `l`, in order.
    fn after(&self, l: u64) -> Box<dyn Iterator<Item = (u64, T)> + '_> {
        match self {
            LMap::Small(v) => {
                let i = v.partition_point(|x| x.0 <= l);
                Box::new(v[i..].iter().copied())
            }
            LMap::Large(m) => Box::new(m.range((Excluded(l), Unbounded)).map(|(l, t)| (*l, *t))),
        }
    }

    /// The items labelled in `a .. b`, in order.
    fn range(&self, a: u64, b: u64) -> Box<dyn Iterator<Item = (u64, T)> + '_> {
        match self {
            LMap::Small(v) => {
                let i = v.partition_point(|x| x.0 < a);
                let j = v.partition_point(|x| x.0 < b).max(i);
                Box::new(v[i..j].iter().copied())
            }
            LMap::Large(m) => Box::new(m.range(a..b).map(|(l, t)| (*l, *t))),
        }
    }

    fn iter(&self) -> Box<dyn Iterator<Item = (u64, T)> + '_> {
        match self {
            LMap::Small(v) => Box::new(v.iter().copied()),
            LMap::Large(m) => Box::new(m.iter().map(|(l, t)| (*l, *t))),
        }
    }

    fn insert(&mut self, l: u64, t: T) {
        match self {
            LMap::Small(v) => {
                match v.binary_search_by_key(&l, |x| x.0) {
                    Ok(i) => v[i].1 = t,
                    Err(i) => {
                        if v.len() == v.capacity() {
                            v.reserve_exact(4);
                        }
                        v.insert(i, (l, t));
                    }
                }
                if v.len() > SMALL {
                    let m = std::mem::take(v).into_iter().collect();
                    *self = LMap::Large(m);
                }
            }
            LMap::Large(m) => {
                m.insert(l, t);
            }
        }
    }

    fn remove(&mut self, l: u64) -> Option<T> {
        match self {
            LMap::Small(v) => {
                let i = v.binary_search_by_key(&l, |x| x.0).ok()?;
                let t = v.remove(i).1;
                if v.capacity() >= v.len() + 8 {
                    v.shrink_to(v.len() + 2);
                }
                Some(t)
            }
            LMap::Large(m) => {
                let t = m.remove(&l)?;
                if m.len() <= SMALL / 2 {
                    let v = std::mem::take(m).into_iter().collect();
                    *self = LMap::Small(v);
                }
                Some(t)
            }
        }
    }

    fn take_all(&mut self) -> Vec<(u64, T)> {
        match std::mem::replace(self, LMap::Small(Vec::new())) {
            LMap::Small(v) => v,
            LMap::Large(m) => m.into_iter().collect(),
        }
    }
}

impl<T: Copy> Labels<T> {
    pub(crate) fn len(&self) -> usize {
        self.map.len()
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.map.len() == 0
    }

    /// The item labelled `l`.
    pub(crate) fn get(&self, l: u64) -> Option<T> {
        self.map.get(l)
    }

    /// The last item, with its label.
    pub(crate) fn last(&self) -> Option<(u64, T)> {
        self.map.last()
    }

    /// The item right before the one labelled `l`, with its label.
    pub(crate) fn before(&self, l: u64) -> Option<(u64, T)> {
        self.map.before(l)
    }

    /// The items after label `l` (0: every item), in order, with their labels.
    pub(crate) fn after(&self, l: u64) -> impl Iterator<Item = (u64, T)> + '_ {
        self.map.after(l)
    }

    /// Every item, in order, with its label.
    pub(crate) fn iter(&self) -> impl Iterator<Item = (u64, T)> + '_ {
        self.map.iter()
    }

    /// Takes the item labelled `l` out.
    pub(crate) fn remove(&mut self, l: u64) -> Option<T> {
        self.map.remove(l)
    }

    /// Puts `items`, in order, right after the item labelled `prev` (`None`: before every item).
    /// `placed` is told the label of every new item, and the new label of every item labelled
    /// again (a label it was told before is then no more).
    pub(crate) fn insert_after(
        &mut self,
        prev: Option<u64>,
        items: &[T],
        mut placed: impl FnMut(T, u64),
    ) {
        let k = items.len() as u64;
        if k == 0 {
            return;
        }
        let middle = 1u64 << (LEVELS - 1);
        if items.len() >= self.map.len() {
            // As many new items as there are, or more: the whole list labelled anew, from the
            // middle of the labels a step apart where they fit, and built whole (its nodes full,
            // where items put one at a time leave them half full).
            let mut all: Vec<T> = Vec::with_capacity(self.map.len() + items.len());
            let mut old = self.map.take_all().into_iter().peekable();
            while let Some((_, t)) = old.next_if(|(l, _)| prev.is_some_and(|p| *l <= p)) {
                all.push(t);
            }
            all.extend_from_slice(items);
            all.extend(old.map(|(_, t)| t));
            let m = all.len() as u64;
            let stepped = middle as u128 + STEP as u128 * m as u128 <= TOP as u128;
            self.map = LMap::from_sorted(
                all.into_iter()
                    .enumerate()
                    .map(|(j, t)| {
                        let j = j as u64;
                        let l = if stepped {
                            middle + STEP * j
                        } else {
                            spread(0, TOP + 1, j, m)
                        };
                        (l, t)
                    })
                    .collect(),
            );
            for (l, t) in self.map.iter() {
                placed(t, l);
            }
            return;
        }
        let lo = prev.unwrap_or(0);
        let hi = self.map.after(lo).next().map_or(TOP + 1, |(l, _)| l);
        if hi - lo > k {
            // At an end, a step from the item there; elsewhere, evenly between the two.
            let steps = STEP as u128 * k as u128;
            let label = |j: u64| -> u64 {
                if hi > TOP && lo as u128 + steps <= TOP as u128 {
                    lo + STEP * (j + 1)
                } else if prev.is_none() && steps < hi as u128 {
                    hi - STEP * (k - j)
                } else {
                    spread(lo, hi, j, k)
                }
            };
            for (j, t) in items.iter().enumerate() {
                let l = label(j as u64);
                self.map.insert(l, *t);
                placed(*t, l);
            }
            return;
        }
        // No room: the aligned range of `2^i` labels that holds `lo`, for the least `i` at which
        // it is sparse enough with the new items (the whole range of labels at worst), counted a
        // half at a time.
        let mut count = u64::from(prev.is_some());
        let mut i = 0u32;
        let (base, end) = loop {
            i += 1;
            let size = 1u64 << i;
            let base = lo & !(size - 1);
            let half = size / 2;
            let other = if lo & half == 0 { base + half } else { base };
            count += self.map.range(other, other + half).count() as u64;
            // (The labels it can give: 0 and past `TOP` are not labels.)
            let (a, b) = (base.max(1) - 1, (base + size).min(TOP + 1));
            let m = count + k;
            if b - a > m && (m as f64 <= may_hold(i) || i == LEVELS) {
                break (a, b);
            }
            // (Past the whole range nothing is sparse enough: it is labelled again anyway, with
            // room for as many items as memory can hold.)
            assert!(i < LEVELS, "more items than labels");
        };
        let old: Vec<u64> = self.map.range(base + 1, end).map(|(l, _)| l).collect();
        let at = old.partition_point(|l| *l <= lo);
        let mut all: Vec<T> = Vec::with_capacity(old.len() + items.len());
        for l in &old {
            all.push(self.map.remove(*l).expect("listed"));
        }
        let tail = all.split_off(at);
        all.extend_from_slice(items);
        all.extend(tail);
        let m = all.len() as u64;
        for (j, t) in all.into_iter().enumerate() {
            let l = spread(base, end, j as u64, m);
            self.map.insert(l, t);
            placed(t, l);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A list of numbers, with the labels told: checks that the labels ascend in the order of a
    /// plain list built beside it and that every label told is the item's, and counts how often
    /// an item was labelled again.
    struct Checked {
        labels: Labels<u64>,
        plain: Vec<u64>,
        told: std::collections::HashMap<u64, u64>,
        again: u64,
        next: u64,
    }

    impl Checked {
        fn new() -> Checked {
            Checked {
                labels: Labels::default(),
                plain: Vec::new(),
                told: Default::default(),
                again: 0,
                next: 0,
            }
        }

        /// Puts `k` new items after the `at`-th item of the list (`None`: first).
        fn put(&mut self, at: Option<usize>, k: usize) {
            let prev = at.map(|i| self.told[&self.plain[i]]);
            let items: Vec<u64> = (self.next..self.next + k as u64).collect();
            self.next += k as u64;
            let (told, again) = (&mut self.told, &mut self.again);
            self.labels.insert_after(prev, &items, |t, l| {
                if told.insert(t, l).is_some() {
                    *again += 1;
                }
            });
            let i = at.map_or(0, |i| i + 1);
            self.plain.splice(i..i, items);
        }

        fn check(&self) {
            let listed: Vec<u64> = self.labels.iter().map(|(_, t)| t).collect();
            assert_eq!(listed, self.plain);
            for (l, t) in self.labels.iter() {
                assert_eq!(self.told[&t], l);
                assert!((1..=TOP).contains(&l));
            }
        }
    }

    #[test]
    fn insertions_anywhere_keep_the_order() {
        let mut x = Checked::new();
        let mut s = 7u64;
        for step in 0..20_000u64 {
            s = s
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            let n = x.plain.len();
            let at = match step % 5 {
                0 => None,
                1 => n.checked_sub(1),
                2 => (n > 0).then(|| (s >> 33) as usize % n),
                3 => (n > 1).then_some(0),
                _ => (n > 2).then_some(n / 2),
            };
            // (Now and then many at once: as many as there are, which labels the whole list
            // anew, or fewer, which finds room among them.)
            let k = match step % 1013 {
                0 if n < 1000 => n + 1,
                500 if n < 5000 => n / 3 + 1,
                _ => 1 + (s >> 60) as usize % 3,
            };
            x.put(at, k);
            if step % 997 == 0 {
                x.check();
            }
        }
        x.check();
    }

    /// Many items at once, into the middle of a list as long as them and longer, and between
    /// two items with no room between them.
    #[test]
    fn many_items_at_once() {
        let mut x = Checked::new();
        x.put(None, 5);
        x.put(Some(2), 7);
        x.put(None, 3);
        x.put(Some(14), 12);
        x.check();
        // (Items one after another at one place until there is no room there, then many.)
        for i in 0..200 {
            x.put(Some(10 + i), 1);
        }
        x.put(Some(100), 150);
        x.put(Some(0), x.plain.len() + 2);
        x.check();
        assert_eq!(x.plain.len(), 2 * (5 + 7 + 3 + 12 + 200 + 150) + 2);
    }

    /// Insertions at one place, each before or after the last one, at the start, at the end and
    /// in the middle of a list of a thousand: at an end none is labelled again (a step apart,
    /// there is room for about half a billion), and in the middle the items labelled again stay
    /// few per insertion (the amortized bound; a count, the same on every machine), where
    /// labelling the whole list again whenever there is no room labels it again every few dozen
    /// insertions. Measured in the middle: 8 to 9 an insertion for 10,000 insertions, 9.5 to 10
    /// for 40,000, 11 to 12 for 160,000, 13 for 640,000 (it grows as the logarithm of the list).
    #[test]
    fn insertions_at_one_place_label_few_again() {
        let n = 20_000usize;
        for place in ["start", "end", "middle", "after the first"] {
            let mut x = Checked::new();
            for _ in 0..1000 {
                let len = x.plain.len();
                x.put(len.checked_sub(1), 1);
            }
            let base = x.again;
            for i in 0..n {
                let len = x.plain.len();
                let at = match place {
                    "start" => None,
                    "end" => Some(len - 1),
                    "middle" => Some(500 + i),
                    _ => Some(0),
                };
                x.put(at, 1);
            }
            x.check();
            let per = (x.again - base) as f64 / n as f64;
            if place == "start" || place == "end" {
                assert_eq!(x.again, base, "{place}: items were labelled again");
            }
            assert!(
                per < 24.0,
                "{place}: {per:.1} items labelled again per insertion"
            );
        }
    }
}
