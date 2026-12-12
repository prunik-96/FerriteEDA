//! The e-graph language: Boolean operators over the leaves of a window.

use egg::{Id, define_language};
use std::fmt;
use std::str::FromStr;

/// A window input. `Leaf(i)` is the window's `i`-th leaf; it is written
/// `x<i>` in expressions and patterns, e.g. `(& x0 (! x1))`.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Leaf(pub u32);

impl fmt::Display for Leaf {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "x{}", self.0)
    }
}

/// A token that is neither a leaf (`x` and decimal digits) nor a signal
/// (`s` and decimal digits).
#[derive(Copy, Clone, Debug, PartialEq, Eq, thiserror::Error)]
#[error("expected a leaf `x<index>` or a signal `s<index>`")]
pub struct ParseLeafError;

impl FromStr for Leaf {
    type Err = ParseLeafError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let digits = s.strip_prefix('x').ok_or(ParseLeafError)?;
        if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
            return Err(ParseLeafError);
        }
        digits.parse().map(Leaf).map_err(|_| ParseLeafError)
    }
}

/// An existing signal of the graph inside a window's cone: `Signal(j)` is
/// the window's `j`-th shared node, a function of the leaves that stays in
/// the graph whatever the window becomes, so reusing it costs nothing. It is
/// written `s<j>`.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Signal(pub u32);

impl fmt::Display for Signal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "s{}", self.0)
    }
}

impl FromStr for Signal {
    type Err = ParseLeafError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let digits = s.strip_prefix('s').ok_or(ParseLeafError)?;
        if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
            return Err(ParseLeafError);
        }
        digits.parse().map(Signal).map_err(|_| ParseLeafError)
    }
}

define_language! {
    /// Boolean operators over window leaves, the language of the e-graphs.
    ///
    /// | Syntax | Variant | AIG cost (ANDs, levels) |
    /// |---|---|---|
    /// | `(! a)` | `Not(a)` | 0, 0 (a complemented edge) |
    /// | `(& a b)` | `And([a, b])` | 1, 1 |
    /// | `(\| a b)` | `Or([a, b])` | 1, 1 (`¬(¬a ∧ ¬b)`) |
    /// | `(^ a b)` | `Xor([a, b])` | 3, 2 |
    /// | `(mux s t e)` | `Mux([s, t, e])` | 3, 2 (`s ? t : e`) |
    /// | `(maj a b c)` | `Maj([a, b, c])` | 4, 3 (2 from the latest input) |
    /// | `true`, `false` | `Const(bool)` | 0, 0 |
    /// | `x3` | `Var(Leaf(3))` | the leaf (a free variable) |
    /// | `s2` | `Sig(Signal(2))` | an existing signal, free to reuse |
    ///
    /// The costs are those of the [`eda_ir`] builders that rebuild each
    /// operator (`Aig::xor`, `Aig::mux`, `Aig::maj`).
    #[allow(missing_docs)]
    pub enum BoolLang {
        "!" = Not(Id),
        "&" = And([Id; 2]),
        "|" = Or([Id; 2]),
        "^" = Xor([Id; 2]),
        "maj" = Maj([Id; 3]),
        "mux" = Mux([Id; 3]),
        Const(bool),
        Var(Leaf),
        Sig(Signal),
    }
}

impl BoolLang {
    /// ANDs the operator costs when rebuilt as an AIG (see the table above).
    #[must_use]
    pub fn and_cost(&self) -> u32 {
        match self {
            Self::Not(_) | Self::Const(_) | Self::Var(_) | Self::Sig(_) => 0,
            Self::And(_) | Self::Or(_) => 1,
            Self::Xor(_) | Self::Mux(_) => 3,
            Self::Maj(_) => 4,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use egg::RecExpr;

    #[test]
    fn leaves_parse_and_print() {
        assert_eq!("x12".parse::<Leaf>(), Ok(Leaf(12)));
        assert_eq!(Leaf(3).to_string(), "x3");
        for bad in ["", "x", "y1", "x-1", "x1a", "x99999999999"] {
            assert_eq!(bad.parse::<Leaf>(), Err(ParseLeafError), "{bad}");
        }
        assert_eq!("s4".parse::<Signal>(), Ok(Signal(4)));
        assert_eq!(Signal(4).to_string(), "s4");
        assert_eq!("x4".parse::<Signal>(), Err(ParseLeafError));
    }

    #[test]
    fn expressions_round_trip() {
        let text = "(| (& x0 (! s1)) (maj (^ x2 true) (mux x0 x1 s0) false))";
        let e: RecExpr<BoolLang> = text.parse().unwrap();
        assert_eq!(e.to_string(), text);
    }
}
