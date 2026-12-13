//! Arenas: append-only typed storage.
//!
//! * [`Arena<I, T>`] — one `T` per index; allocation is `Vec::push`, so it is
//!   amortised `O(1)` and never invalidates indices.
//! * [`SliceArena<I, T>`] — variable-length slices stored contiguously in a
//!   single buffer with an offset table (compressed sparse row). Used for
//!   clause storage, cut sets, pin lists and fanout tables, where one
//!   `Vec<Vec<T>>` would cost one heap allocation per entity.

use crate::index::{Idx, IndexVec};
use std::fmt;
use std::ops::Index;

/// Append-only arena with typed indices.
#[derive(Clone, PartialEq, Eq)]
pub struct Arena<I: Idx, T> {
    items: IndexVec<I, T>,
}

impl<I: Idx, T> Default for Arena<I, T> {
    fn default() -> Self {
        Self {
            items: IndexVec::new(),
        }
    }
}

impl<I: Idx, T: fmt::Debug> fmt::Debug for Arena<I, T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Arena").field("items", &self.items).finish()
    }
}

impl<I: Idx, T> Arena<I, T> {
    /// Creates an empty arena.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Creates an empty arena with capacity for `n` items.
    #[must_use]
    pub fn with_capacity(n: usize) -> Self {
        Self {
            items: IndexVec::with_capacity(n),
        }
    }

    /// Allocates `value`, returning its stable index.
    #[inline]
    pub fn alloc(&mut self, value: T) -> I {
        self.items.push(value)
    }

    /// Allocates every item of `iter`, returning the index range.
    pub fn alloc_extend(&mut self, iter: impl IntoIterator<Item = T>) -> std::ops::Range<I> {
        let start = self.items.next_index();
        self.items.extend(iter);
        start..self.items.next_index()
    }

    /// Number of allocated items.
    #[must_use]
    #[inline]
    pub fn len(&self) -> usize {
        self.items.len()
    }

    /// `true` if nothing was allocated.
    #[must_use]
    #[inline]
    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    /// Returns the item at `id`.
    #[must_use]
    #[inline]
    pub fn get(&self, id: I) -> Option<&T> {
        self.items.get(id)
    }

    /// Returns the item at `id` mutably.
    #[must_use]
    #[inline]
    pub fn get_mut(&mut self, id: I) -> Option<&mut T> {
        self.items.get_mut(id)
    }

    /// Iterates `(index, &item)`.
    #[must_use]
    pub fn iter(&self) -> impl DoubleEndedIterator<Item = (I, &T)> + ExactSizeIterator {
        self.items.iter_enumerated()
    }

    /// Underlying index vector.
    #[must_use]
    pub fn as_index_vec(&self) -> &IndexVec<I, T> {
        &self.items
    }
}

impl<I: Idx, T> Index<I> for Arena<I, T> {
    type Output = T;
    #[inline]
    fn index(&self, id: I) -> &T {
        &self.items[id]
    }
}

impl<I: Idx, T> std::ops::IndexMut<I> for Arena<I, T> {
    #[inline]
    fn index_mut(&mut self, id: I) -> &mut T {
        &mut self.items[id]
    }
}

/// Variable-length slices stored contiguously (CSR layout).
///
/// `offsets[i]..offsets[i+1]` is the range of slice `i` in `data`.
/// Memory: `len(data)·size_of::<T>() + 4·(n+1)` bytes; no per-slice heap
/// allocation. Slices are immutable in length once pushed (contents may be
/// mutated through [`SliceArena::get_mut`]).
#[derive(Clone, PartialEq, Eq)]
pub struct SliceArena<I: Idx, T> {
    offsets: Vec<u32>,
    data: Vec<T>,
    _marker: std::marker::PhantomData<fn(&I)>,
}

impl<I: Idx, T> Default for SliceArena<I, T> {
    fn default() -> Self {
        Self {
            offsets: vec![0],
            data: Vec::new(),
            _marker: std::marker::PhantomData,
        }
    }
}

impl<I: Idx, T: fmt::Debug> fmt::Debug for SliceArena<I, T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_list()
            .entries((0..self.len()).map(|i| self.get(I::from_usize(i))))
            .finish()
    }
}

impl<I: Idx, T> SliceArena<I, T> {
    /// Creates an empty arena.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Creates an empty arena with the given slice and element capacity.
    #[must_use]
    pub fn with_capacity(slices: usize, elems: usize) -> Self {
        let mut offsets = Vec::with_capacity(slices + 1);
        offsets.push(0);
        Self {
            offsets,
            data: Vec::with_capacity(elems),
            _marker: std::marker::PhantomData,
        }
    }

    /// Appends a slice copied from `items`.
    ///
    /// # Panics
    /// Panics if the total element count exceeds `u32::MAX`.
    pub fn push_slice(&mut self, items: &[T]) -> I
    where
        T: Clone,
    {
        self.data.extend_from_slice(items);
        self.finish_slice()
    }

    /// Appends a slice produced by an iterator.
    ///
    /// # Panics
    /// Panics if the total element count exceeds `u32::MAX`.
    pub fn push_iter(&mut self, items: impl IntoIterator<Item = T>) -> I {
        self.data.extend(items);
        self.finish_slice()
    }

    /// Pushes one element into the slice currently being built; finish it
    /// with [`SliceArena::finish_slice`].
    #[inline]
    pub fn push_elem(&mut self, item: T) {
        self.data.push(item);
    }

    /// Closes the slice built with [`SliceArena::push_elem`].
    ///
    /// # Panics
    /// Panics if the total element count exceeds `u32::MAX`.
    pub fn finish_slice(&mut self) -> I {
        let end = crate::index::len_u32(self.data.len(), "SliceArena elements");
        let id = I::from_usize(self.offsets.len() - 1);
        self.offsets.push(end);
        id
    }

    /// Number of slices.
    #[must_use]
    #[inline]
    pub fn len(&self) -> usize {
        self.offsets.len() - 1
    }

    /// `true` if there are no slices.
    #[must_use]
    #[inline]
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Total number of elements over all slices.
    #[must_use]
    #[inline]
    pub fn total_len(&self) -> usize {
        self.data.len()
    }

    /// Returns slice `id`.
    #[must_use]
    #[inline]
    pub fn get(&self, id: I) -> &[T] {
        let i = id.index();
        &self.data[self.offsets[i] as usize..self.offsets[i + 1] as usize]
    }

    /// Returns slice `id` mutably.
    #[must_use]
    #[inline]
    pub fn get_mut(&mut self, id: I) -> &mut [T] {
        let i = id.index();
        let (a, b) = (self.offsets[i] as usize, self.offsets[i + 1] as usize);
        &mut self.data[a..b]
    }

    /// Iterates over all slices in index order.
    #[must_use]
    pub fn iter(&self) -> impl ExactSizeIterator<Item = (I, &[T])> {
        (0..self.len()).map(|i| {
            let id = I::from_usize(i);
            (id, self.get(id))
        })
    }

    /// Removes all slices.
    pub fn clear(&mut self) {
        self.offsets.truncate(1);
        self.data.clear();
    }

    /// Builds a CSR table by bucketing `(key, value)` pairs, where keys are
    /// in `0..num_keys`. Within a bucket, values keep the input order
    /// (stable counting sort), so the result is deterministic.
    #[must_use]
    pub fn from_pairs(num_keys: usize, pairs: &[(I, T)]) -> Self
    where
        T: Clone + Default,
    {
        let mut counts = vec![0u32; num_keys + 1];
        for (k, _) in pairs {
            counts[k.index() + 1] += 1;
        }
        for i in 1..counts.len() {
            counts[i] += counts[i - 1];
        }
        let offsets = counts.clone();
        let mut cursor = counts;
        let mut data = vec![T::default(); pairs.len()];
        for (k, v) in pairs {
            let slot = &mut cursor[k.index()];
            data[*slot as usize] = v.clone();
            *slot += 1;
        }
        Self {
            offsets,
            data,
            _marker: std::marker::PhantomData,
        }
    }
}

impl<I: Idx, T> Index<I> for SliceArena<I, T> {
    type Output = [T];
    #[inline]
    fn index(&self, id: I) -> &[T] {
        self.get(id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn arena_alloc() {
        let mut a: Arena<u32, String> = Arena::new();
        let x = a.alloc("x".into());
        let r = a.alloc_extend(["y".to_string(), "z".to_string()]);
        assert_eq!(a[x], "x");
        assert_eq!(r, 1..3);
        assert_eq!(a.len(), 3);
    }

    #[test]
    fn slice_arena_roundtrip() {
        let mut s: SliceArena<u32, u8> = SliceArena::new();
        let a = s.push_slice(&[1, 2, 3]);
        let b = s.push_slice(&[]);
        s.push_elem(9);
        s.push_elem(8);
        let c = s.finish_slice();
        assert_eq!(s.get(a), &[1, 2, 3]);
        assert!(s.get(b).is_empty());
        assert_eq!(&s[c], &[9, 8]);
        assert_eq!(s.len(), 3);
        assert_eq!(s.total_len(), 5);
        s.get_mut(a)[0] = 7;
        assert_eq!(s.get(a), &[7, 2, 3]);
    }

    #[test]
    fn from_pairs_is_stable() {
        let pairs = [(2u32, 'a'), (0, 'b'), (2, 'c'), (1, 'd'), (0, 'e')];
        let s: SliceArena<u32, char> = SliceArena::from_pairs(3, &pairs);
        assert_eq!(s.get(0), &['b', 'e']);
        assert_eq!(s.get(1), &['d']);
        assert_eq!(s.get(2), &['a', 'c']);
    }
}
