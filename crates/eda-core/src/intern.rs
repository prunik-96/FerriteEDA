//! String interning.
//!
//! All strings live in one contiguous `String` buffer; a [`Symbol`] is a
//! `u32` index into an offset table. The hash table stores only symbols
//! (via `hashbrown::HashTable`) and compares against the buffer, so there is
//! no per-string allocation and no self-referential borrowing.
//!
//! Complexity: `intern` is expected `O(len)`; `resolve` is `O(1)`.

use crate::hash::FxBuildHasher;
use hashbrown::HashTable;
use std::fmt;
use std::hash::BuildHasher;

crate::define_index! {
    /// An interned string.
    pub struct Symbol;
}

/// A string interner. Symbols are dense, starting at 0, in insertion order.
#[derive(Clone, Default)]
pub struct Interner {
    buf: String,
    ends: Vec<u32>,
    table: HashTable<Symbol>,
}

impl fmt::Debug for Interner {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Interner")
            .field("len", &self.len())
            .field("bytes", &self.buf.len())
            .finish_non_exhaustive()
    }
}

#[inline]
fn hash_str(s: &str) -> u64 {
    FxBuildHasher.hash_one(s)
}

impl Interner {
    /// Creates an empty interner.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    fn span(&self, sym: Symbol) -> (usize, usize) {
        let i = sym.raw() as usize;
        let start = if i == 0 { 0 } else { self.ends[i - 1] as usize };
        (start, self.ends[i] as usize)
    }

    /// Interns `s`, returning its symbol (existing or new).
    ///
    /// # Panics
    /// Panics if the total interned text exceeds 4 GiB.
    pub fn intern(&mut self, s: &str) -> Symbol {
        let hash = hash_str(s);
        let Self { buf, ends, table } = self;
        let eq = |sym: &Symbol| {
            let i = sym.raw() as usize;
            let start = if i == 0 { 0 } else { ends[i - 1] as usize };
            &buf[start..ends[i] as usize] == s
        };
        if let Some(&sym) = table.find(hash, eq) {
            return sym;
        }
        let sym = Symbol::from_raw(crate::index::len_u32(ends.len(), "interner symbols"));
        buf.push_str(s);
        ends.push(crate::index::len_u32(buf.len(), "interner buffer"));
        let (buf_ref, ends_ref) = (&*buf, &*ends);
        table.insert_unique(hash, sym, |sym| {
            let i = sym.raw() as usize;
            let start = if i == 0 { 0 } else { ends_ref[i - 1] as usize };
            hash_str(&buf_ref[start..ends_ref[i] as usize])
        });
        sym
    }

    /// Looks up `s` without inserting.
    #[must_use]
    pub fn get(&self, s: &str) -> Option<Symbol> {
        self.table
            .find(hash_str(s), |&sym| self.resolve(sym) == s)
            .copied()
    }

    /// Returns the string for `sym`.
    ///
    /// # Panics
    /// Panics if `sym` was not produced by this interner.
    #[must_use]
    pub fn resolve(&self, sym: Symbol) -> &str {
        let (a, b) = self.span(sym);
        &self.buf[a..b]
    }

    /// Returns the string for `sym`, or `None` if it is out of range.
    #[must_use]
    pub fn try_resolve(&self, sym: Symbol) -> Option<&str> {
        (sym.is_valid() && (sym.raw() as usize) < self.ends.len()).then(|| self.resolve(sym))
    }

    /// Number of distinct strings.
    #[must_use]
    pub fn len(&self) -> usize {
        self.ends.len()
    }

    /// `true` if nothing was interned.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.ends.is_empty()
    }

    /// Iterates `(symbol, string)` in symbol order.
    pub fn iter(&self) -> impl Iterator<Item = (Symbol, &str)> {
        (0..self.ends.len()).map(|i| {
            let s = Symbol::from_raw(i as u32);
            (s, self.resolve(s))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    #[test]
    fn intern_resolve() {
        let mut i = Interner::new();
        let a = i.intern("clk");
        let b = i.intern("rst_n");
        let a2 = i.intern("clk");
        let e = i.intern("");
        assert_eq!(a, a2);
        assert_ne!(a, b);
        assert_eq!(i.resolve(b), "rst_n");
        assert_eq!(i.resolve(e), "");
        assert_eq!(i.get("clk"), Some(a));
        assert_eq!(i.get("nope"), None);
        assert_eq!(i.len(), 3);
        assert_eq!(i.try_resolve(Symbol::INVALID), None);
    }

    proptest! {
        #[test]
        fn interning_is_a_bijection(words in proptest::collection::vec("[a-z]{0,6}", 0..100)) {
            let mut i = Interner::new();
            let syms: Vec<_> = words.iter().map(|w| i.intern(w)).collect();
            for (w, s) in words.iter().zip(&syms) {
                prop_assert_eq!(i.resolve(*s), w.as_str());
                prop_assert_eq!(i.get(w), Some(*s));
            }
            let distinct: std::collections::BTreeSet<_> = words.iter().collect();
            prop_assert_eq!(i.len(), distinct.len());
        }
    }
}
