//! Truth tables over window leaves, and the e-class analysis that keeps one
//! per e-class.
//!
//! A window has at most [`MAX_LEAVES`] leaves, so the function of every
//! e-class is a truth table of at most 2¹⁶ bits (bit `m` = value under the
//! leaf assignment whose bit `i` is leaf `i`, as in [`eda_ir::tt`]). The
//! analysis serves three purposes:
//!
//! * **Soundness.** Two e-classes may only merge if their tables agree; a
//!   merge of different tables (an unsound rule) marks the e-graph, and the
//!   window is then left unchanged.
//! * **Constants.** Every constant function merges with `true`/`false`.
//! * **Functional merging** (optional): every new e-class is merged with an
//!   existing one of the same function, so equivalences that no rule
//!   derives (redundancies, consensus terms, re-convergent sharing) are
//!   still found — the idea of functional hashing / FRAIGs (Mishchenko et
//!   al., *FRAIGs*, IWLS 2005) applied inside the e-graph. It is exact
//!   because the leaves are free variables.

use crate::lang::{BoolLang, Leaf, Signal};
use eda_core::hash::FxHashMap;
use egg::{Analysis, DidMerge, EGraph, Id};

/// Most leaves a window may have (the size of the truth tables kept per
/// e-class is `2^leaves` bits).
pub const MAX_LEAVES: usize = 16;

/// 64-bit words in a table over `vars` variables.
pub(crate) fn num_words(vars: u32) -> usize {
    if vars <= 6 { 1 } else { 1usize << (vars - 6) }
}

/// Valid bits of each word (all of them from 6 variables up).
pub(crate) fn mask(vars: u32) -> u64 {
    if vars >= 6 {
        u64::MAX
    } else {
        (1u64 << (1u32 << vars)) - 1
    }
}

/// The table of variable `i` among `vars` (`i < vars`).
pub(crate) fn var(vars: u32, i: u32) -> Box<[u64]> {
    let m = mask(vars);
    (0..num_words(vars))
        .map(|w| {
            if i < 6 {
                eda_ir::tt::VAR_MASKS[i as usize] & m
            } else if (w >> (i - 6)) & 1 == 1 {
                u64::MAX
            } else {
                0
            }
        })
        .collect()
}

/// The constant table.
pub(crate) fn constant(vars: u32, value: bool) -> Box<[u64]> {
    let w = if value { mask(vars) } else { 0 };
    vec![w; num_words(vars)].into_boxed_slice()
}

fn map1(a: &[u64], m: u64, f: impl Fn(u64) -> u64) -> Box<[u64]> {
    a.iter().map(|&x| f(x) & m).collect()
}

fn map2(a: &[u64], b: &[u64], f: impl Fn(u64, u64) -> u64) -> Box<[u64]> {
    a.iter().zip(b).map(|(&x, &y)| f(x, y)).collect()
}

fn map3(a: &[u64], b: &[u64], c: &[u64], f: impl Fn(u64, u64, u64) -> u64) -> Box<[u64]> {
    a.iter()
        .zip(b)
        .zip(c)
        .map(|((&x, &y), &z)| f(x, y, z))
        .collect()
}

/// Evaluates one operator on its operands' tables. `None` for a leaf
/// outside `0..vars` (only a custom rule can create one) and for a signal
/// (its table belongs to the window, see [`TtAnalysis::add_signal`]).
pub(crate) fn eval(op: &BoolLang, vars: u32, kid: impl Fn(Id) -> Box<[u64]>) -> Option<Box<[u64]>> {
    let m = mask(vars);
    Some(match op {
        BoolLang::Sig(_) => return None,
        BoolLang::Const(b) => constant(vars, *b),
        BoolLang::Var(Leaf(i)) => {
            if *i >= vars {
                return None;
            }
            var(vars, *i)
        }
        BoolLang::Not(a) => map1(&kid(*a), m, |x| !x),
        BoolLang::And([a, b]) => map2(&kid(*a), &kid(*b), |x, y| x & y),
        BoolLang::Or([a, b]) => map2(&kid(*a), &kid(*b), |x, y| x | y),
        BoolLang::Xor([a, b]) => map2(&kid(*a), &kid(*b), |x, y| x ^ y),
        BoolLang::Maj([a, b, c]) => map3(&kid(*a), &kid(*b), &kid(*c), |x, y, z| {
            (x & y) | (z & (x | y))
        }),
        BoolLang::Mux([s, t, e]) => {
            map3(&kid(*s), &kid(*t), &kid(*e), |x, y, z| (x & y) | (!x & z))
        }
    })
}

/// The e-class analysis: one truth table per e-class over the window's
/// leaves, with soundness checking and optional functional merging (see
/// the module documentation).
///
/// Each new e-class costs one table (`2^leaves / 8` bytes) and, with
/// functional merging, one hash-map entry.
#[derive(Clone, Debug, Default)]
pub struct TtAnalysis {
    vars: u32,
    functional: bool,
    signals: Vec<Box<[u64]>>,
    by_function: FxHashMap<Box<[u64]>, Id>,
    unsound: bool,
}

impl TtAnalysis {
    /// An analysis for windows with `leaves` leaves (at most
    /// [`MAX_LEAVES`]); `functional` enables functional merging.
    #[must_use]
    pub fn new(leaves: u32, functional: bool) -> Self {
        Self {
            vars: leaves,
            functional,
            signals: Vec::new(),
            by_function: FxHashMap::default(),
            unsound: false,
        }
    }

    /// Declares the next [`Signal`] with the given function of the leaves
    /// (`2^leaves` bits, as the e-class data); returns it.
    pub fn add_signal(&mut self, table: Box<[u64]>) -> Signal {
        self.signals.push(table);
        Signal(self.signals.len() as u32 - 1)
    }

    /// Number of leaves (variables of the tables).
    #[must_use]
    pub fn leaves(&self) -> u32 {
        self.vars
    }

    /// `true` once two e-classes with different functions were merged, or
    /// a leaf or signal outside the window was created: some rule is
    /// unsound and nothing derived from this e-graph may be used.
    #[must_use]
    pub fn is_unsound(&self) -> bool {
        self.unsound
    }
}

impl Analysis<BoolLang> for TtAnalysis {
    type Data = Box<[u64]>;

    fn make(egraph: &mut EGraph<BoolLang, Self>, enode: &BoolLang, _id: Id) -> Self::Data {
        let vars = egraph.analysis.vars;
        let table = match enode {
            BoolLang::Sig(Signal(j)) => egraph.analysis.signals.get(*j as usize).cloned(),
            _ => eval(enode, vars, |c| egraph[c].data.clone()),
        };
        table.unwrap_or_else(|| {
            egraph.analysis.unsound = true;
            constant(vars, false)
        })
    }

    fn merge(&mut self, a: &mut Self::Data, b: Self::Data) -> DidMerge {
        if *a == b {
            DidMerge(false, false)
        } else {
            self.unsound = true;
            DidMerge(false, true)
        }
    }

    fn modify(egraph: &mut EGraph<BoolLang, Self>, id: Id) {
        if !egraph.analysis.functional {
            return;
        }
        let key = egraph[id].data.clone();
        match egraph.analysis.by_function.get(&key).copied() {
            Some(other) => {
                let (a, b) = (egraph.find(id), egraph.find(other));
                if a != b {
                    egraph.union(a, b);
                }
            }
            None => {
                egraph.analysis.by_function.insert(key, id);
            }
        }
    }
}

/// Table of a whole expression, evaluated node by node (test helper).
#[cfg(test)]
#[allow(clippy::expect_used)]
pub(crate) fn expr_table(e: &egg::RecExpr<BoolLang>, vars: u32) -> Box<[u64]> {
    let mut t: Vec<Box<[u64]>> = Vec::new();
    for n in e {
        let v = eval(n, vars, |c| t[usize::from(c)].clone()).expect("leaf in range");
        t.push(v);
    }
    t.pop().expect("non-empty expression")
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use eda_ir::Aig;
    use egg::RecExpr;

    #[test]
    fn variable_tables_match_the_ir_convention() {
        for vars in 0..=9u32 {
            for i in 0..vars {
                let ours = var(vars, i);
                let ir = eda_ir::tt::TruthTable::var(vars, i);
                assert_eq!(&*ours, ir.words(), "vars {vars} var {i}");
            }
            assert_eq!(constant(vars, true).len(), num_words(vars));
        }
    }

    #[test]
    fn operators_match_aig_simulation() {
        // Every operator on 3 leaves vs the eda-ir builders, exhaustively.
        let cases = [
            "(! x0)",
            "(& x0 x1)",
            "(| x0 (! x2))",
            "(^ x1 x2)",
            "(maj x0 (! x1) x2)",
            "(mux x2 x0 x1)",
            "(& true (| false x1))",
        ];
        for text in cases {
            let e: RecExpr<BoolLang> = text.parse().unwrap();
            let ours = expr_table(&e, 3);
            let mut g = Aig::new();
            let x: Vec<_> = (0..3).map(|_| g.add_input()).collect();
            let mut lits: Vec<eda_ir::AigLit> = Vec::new();
            for n in &e {
                let k = |c: &Id| lits[usize::from(*c)];
                let l = match n {
                    BoolLang::Const(b) => {
                        if *b {
                            eda_ir::AigLit::TRUE
                        } else {
                            eda_ir::AigLit::FALSE
                        }
                    }
                    BoolLang::Var(Leaf(i)) => x[*i as usize],
                    BoolLang::Not(a) => !k(a),
                    BoolLang::And([a, b]) => g.and(k(a), k(b)),
                    BoolLang::Or([a, b]) => g.or(k(a), k(b)),
                    BoolLang::Xor([a, b]) => g.xor(k(a), k(b)),
                    BoolLang::Maj([a, b, c]) => g.maj(k(a), k(b), k(c)),
                    BoolLang::Mux([s, t, e]) => g.mux(k(s), k(t), k(e)),
                    BoolLang::Sig(_) => unreachable!("the cases have no signals"),
                };
                lits.push(l);
            }
            g.add_output(*lits.last().unwrap());
            let tt = eda_ir::sim::exhaustive(&g).unwrap();
            assert_eq!(&*ours, tt[0].words(), "{text}");
        }
    }

    #[test]
    fn functional_merging_finds_redundancy() {
        // (x0 & x1) | (x0 & !x1) is x0: the classes merge without any rule.
        let mut eg: EGraph<BoolLang, TtAnalysis> = EGraph::new(TtAnalysis::new(2, true));
        let e: RecExpr<BoolLang> = "(| (& x0 x1) (& x0 (! x1)))".parse().unwrap();
        let root = eg.add_expr(&e);
        let x0 = eg.add(BoolLang::Var(Leaf(0)));
        eg.rebuild();
        assert_eq!(eg.find(root), eg.find(x0));
        assert!(!eg.analysis.is_unsound());
        // Without functional merging they stay apart.
        let mut eg: EGraph<BoolLang, TtAnalysis> = EGraph::new(TtAnalysis::new(2, false));
        let root = eg.add_expr(&e);
        let x0 = eg.add(BoolLang::Var(Leaf(0)));
        eg.rebuild();
        assert_ne!(eg.find(root), eg.find(x0));
    }

    #[test]
    fn unsound_merges_and_bad_leaves_are_flagged() {
        let mut eg: EGraph<BoolLang, TtAnalysis> = EGraph::new(TtAnalysis::new(2, false));
        let a = eg.add(BoolLang::Var(Leaf(0)));
        let b = eg.add(BoolLang::Var(Leaf(1)));
        eg.union(a, b);
        eg.rebuild();
        assert!(eg.analysis.is_unsound());
        let mut eg: EGraph<BoolLang, TtAnalysis> = EGraph::new(TtAnalysis::new(2, false));
        eg.add(BoolLang::Var(Leaf(2)));
        assert!(eg.analysis.is_unsound());
        let mut eg: EGraph<BoolLang, TtAnalysis> = EGraph::new(TtAnalysis::new(2, false));
        eg.add(BoolLang::Sig(Signal(0)));
        assert!(eg.analysis.is_unsound());
    }

    #[test]
    fn signals_carry_their_function() {
        // s0 = x0 & x1 merges with the structural term.
        let mut eg: EGraph<BoolLang, TtAnalysis> = EGraph::new(TtAnalysis::new(2, true));
        let t = map2(&var(2, 0), &var(2, 1), |x, y| x & y);
        let s = eg.analysis.add_signal(t);
        let sig = eg.add(BoolLang::Sig(s));
        let e: RecExpr<BoolLang> = "(& x1 x0)".parse().unwrap();
        let and = eg.add_expr(&e);
        eg.rebuild();
        assert_eq!(eg.find(sig), eg.find(and));
        assert!(!eg.analysis.is_unsound());
    }
}
