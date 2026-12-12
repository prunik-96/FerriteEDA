//! AIG node indices and complemented-edge literals (ADR-003).
//!
//! A literal packs a node index and a complement bit:
//! `lit = (node << 1) | compl`. This is exactly the AIGER encoding, so
//! literals convert to/from files without translation, `FALSE = 0`,
//! `TRUE = 1`, and negation is a single XOR. Node 0 is the constant-0 node.
//! Node indices are limited to `2^31 - 1` so that every literal fits in
//! `u32`.

use std::fmt;
use std::ops::{BitXor, Not};

/// Index of a node in an [`Aig`](crate::Aig).
#[derive(Copy, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[repr(transparent)]
pub struct AigNode(u32);

/// Largest valid node index (`2^31 - 2`); keeps `2·n + 1 < u32::MAX`.
pub const MAX_NODE: u32 = (1 << 31) - 2;

impl AigNode {
    /// The constant-0 node.
    pub const CONST0: Self = Self(0);
    /// Sentinel that never denotes a node.
    pub const INVALID: Self = Self(u32::MAX);

    /// Wraps a raw index.
    #[must_use]
    #[inline]
    pub const fn from_raw(raw: u32) -> Self {
        Self(raw)
    }

    /// Raw index.
    #[must_use]
    #[inline]
    pub const fn raw(self) -> u32 {
        self.0
    }

    /// Index as `usize`.
    #[must_use]
    #[inline]
    pub const fn index(self) -> usize {
        self.0 as usize
    }

    /// Positive literal of this node.
    #[must_use]
    #[inline]
    pub const fn lit(self) -> AigLit {
        AigLit(self.0 << 1)
    }

    /// Literal of this node with the given complement.
    #[must_use]
    #[inline]
    pub const fn lit_with(self, compl: bool) -> AigLit {
        AigLit((self.0 << 1) | compl as u32)
    }

    /// `false` for [`Self::INVALID`].
    #[must_use]
    #[inline]
    pub const fn is_valid(self) -> bool {
        self.0 != u32::MAX
    }
}

impl fmt::Debug for AigNode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.is_valid() {
            write!(f, "n{}", self.0)
        } else {
            f.write_str("n<invalid>")
        }
    }
}

impl fmt::Display for AigNode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(self, f)
    }
}

/// A complemented-edge literal: `(node << 1) | compl`.
#[derive(Copy, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[repr(transparent)]
pub struct AigLit(u32);

impl AigLit {
    /// Constant false (node 0, positive).
    pub const FALSE: Self = Self(0);
    /// Constant true (node 0, complemented).
    pub const TRUE: Self = Self(1);
    /// Sentinel that never denotes a literal.
    pub const INVALID: Self = Self(u32::MAX);

    /// Builds a literal from a node and a complement flag.
    #[must_use]
    #[inline]
    pub const fn new(node: AigNode, compl: bool) -> Self {
        Self((node.0 << 1) | compl as u32)
    }

    /// Wraps a raw AIGER literal.
    #[must_use]
    #[inline]
    pub const fn from_raw(raw: u32) -> Self {
        Self(raw)
    }

    /// The raw AIGER literal.
    #[must_use]
    #[inline]
    pub const fn raw(self) -> u32 {
        self.0
    }

    /// The referenced node.
    #[must_use]
    #[inline]
    pub const fn node(self) -> AigNode {
        AigNode(self.0 >> 1)
    }

    /// `true` if the edge is complemented.
    #[must_use]
    #[inline]
    pub const fn is_compl(self) -> bool {
        self.0 & 1 == 1
    }

    /// Negation.
    #[must_use]
    #[inline]
    pub const fn not(self) -> Self {
        Self(self.0 ^ 1)
    }

    /// The positive (non-complemented) literal of the same node.
    #[must_use]
    #[inline]
    pub const fn regular(self) -> Self {
        Self(self.0 & !1)
    }

    /// Complements iff `c`.
    #[must_use]
    #[inline]
    pub const fn xor_compl(self, c: bool) -> Self {
        Self(self.0 ^ c as u32)
    }

    /// `true` for [`Self::FALSE`] and [`Self::TRUE`].
    #[must_use]
    #[inline]
    pub const fn is_const(self) -> bool {
        self.0 >> 1 == 0
    }

    /// `false` for [`Self::INVALID`].
    #[must_use]
    #[inline]
    pub const fn is_valid(self) -> bool {
        self.0 != u32::MAX
    }
}

impl Not for AigLit {
    type Output = Self;
    #[inline]
    fn not(self) -> Self {
        Self(self.0 ^ 1)
    }
}

impl BitXor<bool> for AigLit {
    type Output = Self;
    #[inline]
    fn bitxor(self, c: bool) -> Self {
        self.xor_compl(c)
    }
}

impl fmt::Debug for AigLit {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match *self {
            Self::FALSE => f.write_str("0"),
            Self::TRUE => f.write_str("1"),
            Self::INVALID => f.write_str("<invalid>"),
            l => write!(f, "{}n{}", if l.is_compl() { "!" } else { "" }, l.0 >> 1),
        }
    }
}

impl fmt::Display for AigLit {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(self, f)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encoding() {
        let n = AigNode::from_raw(5);
        let l = n.lit();
        assert_eq!(l.raw(), 10);
        assert_eq!((!l).raw(), 11);
        assert_eq!((!l).node(), n);
        assert!((!l).is_compl());
        assert_eq!((!l).regular(), l);
        assert_eq!(l.xor_compl(true), !l);
        assert_eq!(l ^ false, l);
        assert_eq!(!AigLit::FALSE, AigLit::TRUE);
        assert!(AigLit::TRUE.is_const());
        assert!(!l.is_const());
        assert_eq!(AigLit::new(n, true), n.lit_with(true));
        assert_eq!(format!("{:?}", !l), "!n5");
        assert_eq!(size_of::<AigLit>(), 4);
    }
}
