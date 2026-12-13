//! Variables, literals and results.

use std::fmt;
use std::ops::Not;

/// Maximum number of variables of a solver (literal codes must fit the
/// clause arena's 31-bit words with room for flags).
pub const MAX_VARS: usize = 1 << 30;

/// A propositional variable (0-based).
#[derive(Copy, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[repr(transparent)]
pub struct Var(u32);

impl Var {
    /// Wraps a 0-based index.
    #[must_use]
    #[inline]
    pub const fn new(index: u32) -> Self {
        Self(index)
    }

    /// 0-based index.
    #[must_use]
    #[inline]
    pub const fn index(self) -> usize {
        self.0 as usize
    }

    /// Raw index.
    #[must_use]
    #[inline]
    pub const fn raw(self) -> u32 {
        self.0
    }

    /// Positive literal.
    #[must_use]
    #[inline]
    pub const fn pos(self) -> Lit {
        Lit(self.0 << 1)
    }

    /// Negative literal.
    #[must_use]
    #[inline]
    pub const fn neg(self) -> Lit {
        Lit((self.0 << 1) | 1)
    }

    /// Literal with the given polarity (`true` = positive).
    #[must_use]
    #[inline]
    pub const fn lit(self, positive: bool) -> Lit {
        Lit((self.0 << 1) | !positive as u32)
    }
}

impl fmt::Debug for Var {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "x{}", self.0 + 1)
    }
}

/// A literal: `2·var + negated`.
#[derive(Copy, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[repr(transparent)]
pub struct Lit(u32);

impl Lit {
    /// Builds from a variable and a negation flag.
    #[must_use]
    #[inline]
    pub const fn new(var: Var, negated: bool) -> Self {
        Self((var.0 << 1) | negated as u32)
    }

    /// Wraps the raw code `2·var + negated`.
    #[must_use]
    #[inline]
    pub const fn from_code(code: u32) -> Self {
        Self(code)
    }

    /// Raw code.
    #[must_use]
    #[inline]
    pub const fn code(self) -> u32 {
        self.0
    }

    /// Code as index (for literal-indexed tables).
    #[must_use]
    #[inline]
    pub const fn index(self) -> usize {
        self.0 as usize
    }

    /// The variable.
    #[must_use]
    #[inline]
    pub const fn var(self) -> Var {
        Var(self.0 >> 1)
    }

    /// `true` for a negative literal.
    #[must_use]
    #[inline]
    pub const fn is_negated(self) -> bool {
        self.0 & 1 == 1
    }

    /// From a DIMACS integer (`±(var+1)`); `None` for 0 or overflow.
    #[must_use]
    pub fn from_dimacs(d: i64) -> Option<Self> {
        if d == 0 {
            return None;
        }
        let v = u32::try_from(d.unsigned_abs() - 1).ok()?;
        if v >= (1 << 31) {
            return None;
        }
        Some(Self::new(Var(v), d < 0))
    }

    /// To a DIMACS integer.
    #[must_use]
    pub fn to_dimacs(self) -> i64 {
        let v = i64::from(self.var().0) + 1;
        if self.is_negated() { -v } else { v }
    }
}

impl Not for Lit {
    type Output = Self;
    #[inline]
    fn not(self) -> Self {
        Self(self.0 ^ 1)
    }
}

impl fmt::Debug for Lit {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.to_dimacs())
    }
}

impl fmt::Display for Lit {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.to_dimacs())
    }
}

/// Outcome of a `solve` call.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum SolveResult {
    /// Satisfiable; a model is available.
    Sat,
    /// Unsatisfiable (under the given assumptions).
    Unsat,
    /// A resource limit was reached or the solver was interrupted.
    Unknown,
}

/// Errors of the SAT layer.
#[derive(Debug, thiserror::Error)]
pub enum SatError {
    /// A literal refers to a variable that was not created.
    #[error("literal {lit} refers to variable {var} but only {num_vars} variables exist")]
    UnknownVariable {
        /// Offending literal (DIMACS).
        lit: i64,
        /// Variable (1-based).
        var: u64,
        /// Number of variables.
        num_vars: usize,
    },
    /// Malformed DIMACS input.
    #[error("DIMACS parse error at line {line}: {message}")]
    Parse {
        /// 1-based line.
        line: usize,
        /// Description.
        message: String,
    },
    /// Proof output failed.
    #[error("proof I/O error: {0}")]
    Io(#[from] std::io::Error),
    /// Backend-specific failure.
    #[error("backend error: {0}")]
    Backend(String),
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encoding_and_dimacs() {
        let v = Var::new(4);
        assert_eq!(v.pos().code(), 8);
        assert_eq!(v.neg().code(), 9);
        assert_eq!(!v.pos(), v.neg());
        assert_eq!(v.lit(false), v.neg());
        assert_eq!(Lit::from_dimacs(-5), Some(v.neg()));
        assert_eq!(v.neg().to_dimacs(), -5);
        assert_eq!(Lit::from_dimacs(0), None);
        assert_eq!(Lit::from_dimacs(i64::MIN), None);
        assert_eq!(format!("{:?}", v.pos()), "5");
    }
}
