//! Dense bitsets over `u64` words.
//!
//! Operations are word-parallel: `union`/`intersect`/`count` cost
//! `O(n/64)`; iteration over set bits uses `trailing_zeros` and costs
//! `O(n/64 + popcount)`.

use crate::index::Idx;
use std::fmt;
use std::marker::PhantomData;

/// A fixed-capacity dense bitset (growable with [`BitSet::grow`]).
#[derive(Clone, PartialEq, Eq, Hash, Default)]
pub struct BitSet {
    words: Vec<u64>,
    len: usize,
}

impl fmt::Debug for BitSet {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_set().entries(self.iter()).finish()
    }
}

#[inline]
const fn word_count(bits: usize) -> usize {
    bits.div_ceil(64)
}

impl BitSet {
    /// Creates an empty set with capacity for `len` bits.
    #[must_use]
    pub fn new(len: usize) -> Self {
        Self {
            words: vec![0; word_count(len)],
            len,
        }
    }

    /// Creates a set with all `len` bits set.
    #[must_use]
    pub fn full(len: usize) -> Self {
        let mut s = Self {
            words: vec![u64::MAX; word_count(len)],
            len,
        };
        s.clear_tail();
        s
    }

    fn clear_tail(&mut self) {
        let rem = self.len % 64;
        if rem != 0
            && let Some(last) = self.words.last_mut()
        {
            *last &= (1u64 << rem) - 1;
        }
    }

    /// Capacity in bits.
    #[must_use]
    #[inline]
    pub fn len(&self) -> usize {
        self.len
    }

    /// `true` if the capacity is zero.
    #[must_use]
    #[inline]
    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// Grows the capacity to at least `len` bits (new bits are clear).
    pub fn grow(&mut self, len: usize) {
        if len > self.len {
            self.len = len;
            self.words.resize(word_count(len), 0);
        }
    }

    /// Sets bit `i`; returns `true` if it was previously clear.
    ///
    /// # Panics
    /// Panics if `i >= len`.
    #[inline]
    pub fn insert(&mut self, i: usize) -> bool {
        assert!(i < self.len, "BitSet index {i} out of range {}", self.len);
        let (w, b) = (i / 64, 1u64 << (i % 64));
        let was = self.words[w] & b;
        self.words[w] |= b;
        was == 0
    }

    /// Clears bit `i`; returns `true` if it was previously set.
    ///
    /// # Panics
    /// Panics if `i >= len`.
    #[inline]
    pub fn remove(&mut self, i: usize) -> bool {
        assert!(i < self.len, "BitSet index {i} out of range {}", self.len);
        let (w, b) = (i / 64, 1u64 << (i % 64));
        let was = self.words[w] & b;
        self.words[w] &= !b;
        was != 0
    }

    /// Sets bit `i` to `value`.
    #[inline]
    pub fn set(&mut self, i: usize, value: bool) {
        if value {
            self.insert(i);
        } else {
            self.remove(i);
        }
    }

    /// Tests bit `i` (out-of-range bits read as clear).
    #[must_use]
    #[inline]
    pub fn contains(&self, i: usize) -> bool {
        i < self.len && self.words[i / 64] & (1u64 << (i % 64)) != 0
    }

    /// Clears all bits (keeps capacity).
    pub fn clear(&mut self) {
        self.words.fill(0);
    }

    /// Number of set bits.
    #[must_use]
    pub fn count(&self) -> usize {
        self.words.iter().map(|w| w.count_ones() as usize).sum()
    }

    /// `self |= other`. Returns `true` if `self` changed.
    ///
    /// # Panics
    /// Panics if capacities differ.
    pub fn union_with(&mut self, other: &Self) -> bool {
        assert_eq!(self.len, other.len);
        let mut changed = 0u64;
        for (a, b) in self.words.iter_mut().zip(&other.words) {
            let n = *a | *b;
            changed |= n ^ *a;
            *a = n;
        }
        changed != 0
    }

    /// `self &= other`.
    ///
    /// # Panics
    /// Panics if capacities differ.
    pub fn intersect_with(&mut self, other: &Self) {
        assert_eq!(self.len, other.len);
        for (a, b) in self.words.iter_mut().zip(&other.words) {
            *a &= *b;
        }
    }

    /// `self &= !other`.
    ///
    /// # Panics
    /// Panics if capacities differ.
    pub fn subtract(&mut self, other: &Self) {
        assert_eq!(self.len, other.len);
        for (a, b) in self.words.iter_mut().zip(&other.words) {
            *a &= !*b;
        }
    }

    /// `true` if `self ⊆ other`.
    #[must_use]
    pub fn is_subset(&self, other: &Self) -> bool {
        self.words
            .iter()
            .zip(&other.words)
            .all(|(a, b)| a & !b == 0)
            && self.words.iter().skip(other.words.len()).all(|&a| a == 0)
    }

    /// Iterates over set bits in increasing order.
    #[must_use]
    pub fn iter(&self) -> Ones<'_> {
        Ones {
            words: &self.words,
            word_idx: 0,
            cur: self.words.first().copied().unwrap_or(0),
        }
    }

    /// Raw words (little-endian bit order inside each word).
    #[must_use]
    pub fn words(&self) -> &[u64] {
        &self.words
    }
}

impl<'a> IntoIterator for &'a BitSet {
    type Item = usize;
    type IntoIter = Ones<'a>;
    fn into_iter(self) -> Ones<'a> {
        self.iter()
    }
}

/// Iterator over set bits of a [`BitSet`].
#[derive(Debug, Clone)]
pub struct Ones<'a> {
    words: &'a [u64],
    word_idx: usize,
    cur: u64,
}

impl Iterator for Ones<'_> {
    type Item = usize;
    #[inline]
    fn next(&mut self) -> Option<usize> {
        loop {
            if self.cur != 0 {
                let tz = self.cur.trailing_zeros() as usize;
                self.cur &= self.cur - 1;
                return Some(self.word_idx * 64 + tz);
            }
            self.word_idx += 1;
            if self.word_idx >= self.words.len() {
                return None;
            }
            self.cur = self.words[self.word_idx];
        }
    }
}

/// A [`BitSet`] addressed by a typed index.
#[derive(Clone, PartialEq, Eq, Hash)]
pub struct IdxBitSet<I: Idx> {
    bits: BitSet,
    _marker: PhantomData<fn(&I)>,
}

impl<I: Idx> fmt::Debug for IdxBitSet<I> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_set().entries(self.iter()).finish()
    }
}

impl<I: Idx> IdxBitSet<I> {
    /// Creates an empty set for indices `0..len`.
    #[must_use]
    pub fn new(len: usize) -> Self {
        Self {
            bits: BitSet::new(len),
            _marker: PhantomData,
        }
    }

    /// Inserts `i`; returns `true` if newly inserted.
    #[inline]
    pub fn insert(&mut self, i: I) -> bool {
        self.bits.insert(i.index())
    }

    /// Removes `i`; returns `true` if it was present.
    #[inline]
    pub fn remove(&mut self, i: I) -> bool {
        self.bits.remove(i.index())
    }

    /// Membership test.
    #[must_use]
    #[inline]
    pub fn contains(&self, i: I) -> bool {
        self.bits.contains(i.index())
    }

    /// Grows capacity.
    pub fn grow(&mut self, len: usize) {
        self.bits.grow(len);
    }

    /// Clears all members.
    pub fn clear(&mut self) {
        self.bits.clear();
    }

    /// Number of members.
    #[must_use]
    pub fn count(&self) -> usize {
        self.bits.count()
    }

    /// Iterates members in increasing order.
    pub fn iter(&self) -> impl Iterator<Item = I> + '_ {
        self.bits.iter().map(I::from_usize)
    }

    /// Untyped view.
    #[must_use]
    pub fn as_bitset(&self) -> &BitSet {
        &self.bits
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    #[test]
    fn basic_ops() {
        let mut s = BitSet::new(130);
        assert!(s.insert(0));
        assert!(!s.insert(0));
        assert!(s.insert(129));
        assert!(s.insert(64));
        assert_eq!(s.iter().collect::<Vec<_>>(), vec![0, 64, 129]);
        assert_eq!(s.count(), 3);
        assert!(s.remove(64));
        assert!(!s.contains(64));
        assert!(!s.contains(1000));
    }

    #[test]
    fn full_masks_tail() {
        let s = BitSet::full(70);
        assert_eq!(s.count(), 70);
        assert_eq!(s.iter().last(), Some(69));
    }

    proptest! {
        #[test]
        fn matches_btreeset(ops in proptest::collection::vec((0usize..300, any::<bool>()), 0..200)) {
            let mut s = BitSet::new(300);
            let mut r = std::collections::BTreeSet::new();
            for (i, ins) in ops {
                if ins { s.insert(i); r.insert(i); } else { s.remove(i); r.remove(&i); }
            }
            prop_assert_eq!(s.iter().collect::<Vec<_>>(), r.iter().copied().collect::<Vec<_>>());
            prop_assert_eq!(s.count(), r.len());
        }

        #[test]
        fn set_algebra(a in proptest::collection::vec(0usize..200, 0..50),
                       b in proptest::collection::vec(0usize..200, 0..50)) {
            let mut sa = BitSet::new(200);
            let mut sb = BitSet::new(200);
            for &x in &a { sa.insert(x); }
            for &x in &b { sb.insert(x); }
            let mut u = sa.clone(); u.union_with(&sb);
            let mut i = sa.clone(); i.intersect_with(&sb);
            let mut d = sa.clone(); d.subtract(&sb);
            for x in 0..200 {
                prop_assert_eq!(u.contains(x), sa.contains(x) || sb.contains(x));
                prop_assert_eq!(i.contains(x), sa.contains(x) && sb.contains(x));
                prop_assert_eq!(d.contains(x), sa.contains(x) && !sb.contains(x));
            }
            prop_assert!(i.is_subset(&sa));
            prop_assert!(sa.is_subset(&u));
        }
    }
}
