//! Rewrite rules: Boolean and majority identities as egg rewrites.
//!
//! The rules only have to *generate* alternative structures: equivalence
//! of whatever they generate is recognised by the truth-table analysis
//! ([`crate::tt`]), which also merges constant and redundant terms. So the
//! sets below contain the structural identities — commutativity,
//! associativity, distributivity (both directions: expansion and
//! factoring), De Morgan, XOR/MUX/MAJ decompositions — and no
//! simplifications such as `a ∧ ¬a = 0` or absorption.
//!
//! Every built-in rule is checked to be a tautology by the unit tests
//! (both sides evaluated on truth tables).
//!
//! Sources: the Boolean identities are textbook; the majority axioms Ω.C,
//! Ω.M, Ω.A, Ω.D and Ω.I are those of Amarù, Gaillardon and De Micheli,
//! *Majority-Inverter Graph*, DAC 2014.

use crate::EgraphError;
use crate::lang::BoolLang;
use crate::tt::TtAnalysis;
use egg::{Pattern, Rewrite};

/// A rewrite over [`BoolLang`] with the truth-table analysis.
pub type BoolRewrite = Rewrite<BoolLang, TtAnalysis>;

/// One rule as text: `lhs => rhs`, and `rhs => lhs` too if `both_ways`.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct RuleSpec {
    /// Rule name (the reverse direction gets the suffix `-rev`).
    pub name: &'static str,
    /// Left-hand pattern, e.g. `(& ?a ?b)`.
    pub lhs: &'static str,
    /// Right-hand pattern.
    pub rhs: &'static str,
    /// Whether the reverse rewrite is added as well.
    pub both_ways: bool,
}

const fn rule(name: &'static str, lhs: &'static str, rhs: &'static str) -> RuleSpec {
    RuleSpec {
        name,
        lhs,
        rhs,
        both_ways: false,
    }
}

const fn both(name: &'static str, lhs: &'static str, rhs: &'static str) -> RuleSpec {
    RuleSpec {
        name,
        lhs,
        rhs,
        both_ways: true,
    }
}

/// AND/OR/NOT/XOR/MUX identities.
pub const BOOLEAN_RULES: &[RuleSpec] = &[
    rule("and-comm", "(& ?a ?b)", "(& ?b ?a)"),
    rule("or-comm", "(| ?a ?b)", "(| ?b ?a)"),
    rule("xor-comm", "(^ ?a ?b)", "(^ ?b ?a)"),
    both("and-assoc", "(& ?a (& ?b ?c))", "(& (& ?a ?b) ?c)"),
    both("or-assoc", "(| ?a (| ?b ?c))", "(| (| ?a ?b) ?c)"),
    both("xor-assoc", "(^ ?a (^ ?b ?c))", "(^ (^ ?a ?b) ?c)"),
    both("and-demorgan", "(! (& ?a ?b))", "(| (! ?a) (! ?b))"),
    both("or-demorgan", "(! (| ?a ?b))", "(& (! ?a) (! ?b))"),
    rule("not-not", "(! (! ?a))", "?a"),
    both(
        "and-or-distrib",
        "(& ?a (| ?b ?c))",
        "(| (& ?a ?b) (& ?a ?c))",
    ),
    both(
        "or-and-distrib",
        "(| ?a (& ?b ?c))",
        "(& (| ?a ?b) (| ?a ?c))",
    ),
    both(
        "and-xor-distrib",
        "(& ?a (^ ?b ?c))",
        "(^ (& ?a ?b) (& ?a ?c))",
    ),
    both("xor-sop", "(^ ?a ?b)", "(| (& ?a (! ?b)) (& (! ?a) ?b))"),
    both("xor-pos", "(^ ?a ?b)", "(& (| ?a ?b) (! (& ?a ?b)))"),
    both("xor-not", "(! (^ ?a ?b))", "(^ (! ?a) ?b)"),
    both("mux-sop", "(mux ?s ?t ?e)", "(| (& ?s ?t) (& (! ?s) ?e))"),
    rule("mux-not-sel", "(mux (! ?s) ?t ?e)", "(mux ?s ?e ?t)"),
    both("mux-not", "(! (mux ?s ?t ?e))", "(mux ?s (! ?t) (! ?e))"),
];

/// Majority algebra (Ω axioms) and the adder identities linking MAJ, XOR
/// and AND/OR; used together with [`BOOLEAN_RULES`].
pub const MAJORITY_RULES: &[RuleSpec] = &[
    rule("maj-comm-ab", "(maj ?a ?b ?c)", "(maj ?b ?a ?c)"),
    rule("maj-comm-bc", "(maj ?a ?b ?c)", "(maj ?a ?c ?b)"),
    both(
        "maj-sop",
        "(maj ?a ?b ?c)",
        "(| (& ?a ?b) (& ?c (| ?a ?b)))",
    ),
    rule(
        "maj-carry",
        "(| (& ?a ?b) (& ?c (^ ?a ?b)))",
        "(maj ?a ?b ?c)",
    ),
    both(
        "maj-not",
        "(! (maj ?a ?b ?c))",
        "(maj (! ?a) (! ?b) (! ?c))",
    ),
    rule(
        "maj-assoc",
        "(maj ?x ?u (maj ?y ?u ?z))",
        "(maj ?z ?u (maj ?y ?u ?x))",
    ),
    both(
        "maj-distrib",
        "(maj ?x ?y (maj ?u ?v ?z))",
        "(maj (maj ?x ?y ?u) (maj ?x ?y ?v) ?z)",
    ),
    rule("maj-and", "(maj ?a ?b false)", "(& ?a ?b)"),
    rule("maj-or", "(maj ?a ?b true)", "(| ?a ?b)"),
];

/// Which rules saturate each window.
#[derive(Clone, Debug)]
pub enum RuleSet {
    /// [`BOOLEAN_RULES`].
    Boolean,
    /// [`BOOLEAN_RULES`] and [`MAJORITY_RULES`]: richer (arithmetic
    /// circuits), and the e-graphs grow faster.
    BooleanMajority,
    /// Caller-supplied rules. They need not be sound: an unsound merge is
    /// detected by the truth-table analysis and the window is left
    /// unchanged (counted in [`crate::EgraphReport::rejected`]).
    Custom(Vec<BoolRewrite>),
}

impl RuleSet {
    /// The rewrites of this set.
    ///
    /// # Errors
    /// [`EgraphError::Rule`] if a built-in pattern does not parse (a bug,
    /// caught by the unit tests).
    pub fn rewrites(&self) -> Result<Vec<BoolRewrite>, EgraphError> {
        match self {
            Self::Boolean => build(BOOLEAN_RULES),
            Self::BooleanMajority => {
                let mut r = build(BOOLEAN_RULES)?;
                r.extend(build(MAJORITY_RULES)?);
                Ok(r)
            }
            Self::Custom(r) => Ok(r.clone()),
        }
    }
}

/// Builds egg rewrites from rule texts.
///
/// # Errors
/// [`EgraphError::Rule`] if a pattern does not parse or the right-hand
/// side uses a variable the left-hand side does not bind.
pub fn build(specs: &[RuleSpec]) -> Result<Vec<BoolRewrite>, EgraphError> {
    let mut out = Vec::with_capacity(2 * specs.len());
    for s in specs {
        out.push(one(s.name, s.lhs, s.rhs)?);
        if s.both_ways {
            out.push(one(&format!("{}-rev", s.name), s.rhs, s.lhs)?);
        }
    }
    Ok(out)
}

fn one(name: &str, lhs: &str, rhs: &str) -> Result<BoolRewrite, EgraphError> {
    let err = |message: String| EgraphError::Rule {
        name: name.to_string(),
        message,
    };
    let l: Pattern<BoolLang> = lhs.parse().map_err(|e| err(format!("{e}")))?;
    let r: Pattern<BoolLang> = rhs.parse().map_err(|e| err(format!("{e}")))?;
    Rewrite::new(name, l, r).map_err(err)
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use crate::tt::expr_table;
    use egg::RecExpr;

    /// Instantiates a pattern with distinct leaves for its variables.
    fn instantiate(p: &str, vars: &mut Vec<String>) -> RecExpr<BoolLang> {
        let mut out = String::new();
        for tok in p.replace('(', " ( ").replace(')', " ) ").split_whitespace() {
            if let Some(v) = tok.strip_prefix('?') {
                let i = vars.iter().position(|x| x == v).unwrap_or_else(|| {
                    vars.push(v.to_string());
                    vars.len() - 1
                });
                out.push('x');
                out.push_str(&i.to_string());
                out.push(' ');
            } else {
                out.push_str(tok);
                out.push(' ');
            }
        }
        out.parse().unwrap()
    }

    #[test]
    fn every_builtin_rule_is_a_tautology() {
        for s in BOOLEAN_RULES.iter().chain(MAJORITY_RULES) {
            let mut vars = Vec::new();
            let l = instantiate(s.lhs, &mut vars);
            let r = instantiate(s.rhs, &mut vars);
            let n = vars.len() as u32;
            assert_eq!(expr_table(&l, n), expr_table(&r, n), "rule {}", s.name);
        }
    }

    #[test]
    fn rule_sets_build() {
        let b = RuleSet::Boolean.rewrites().unwrap();
        let both_ways = BOOLEAN_RULES.iter().filter(|s| s.both_ways).count();
        assert_eq!(b.len(), BOOLEAN_RULES.len() + both_ways);
        let m = RuleSet::BooleanMajority.rewrites().unwrap();
        assert!(m.len() > b.len());
        let c = RuleSet::Custom(b.clone()).rewrites().unwrap();
        assert_eq!(c.len(), b.len());
    }

    #[test]
    fn bad_rules_are_reported() {
        let bad = [
            rule("unparsable", "(& ?a", "?a"),
            rule("unbound", "(& ?a ?b)", "?c"),
        ];
        for s in bad {
            match build(&[s]) {
                Err(EgraphError::Rule { name, .. }) => assert_eq!(name, s.name),
                other => panic!("expected a rule error, got {other:?}"),
            }
        }
    }
}
