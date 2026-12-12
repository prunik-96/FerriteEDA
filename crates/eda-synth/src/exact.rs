//! SAT-based exact synthesis of minimum AIGs for functions of up to six
//! inputs.
//!
//! For `k = 0, 1, 2, …` gates the question "is there an AIG of `k` AND
//! gates computing `f`?" is encoded in CNF and solved with [`eda_sat`]; the
//! first satisfiable `k` is the optimum (provided no smaller `k` hit the
//! conflict limit), and further models at that size give alternative
//! structures.
//!
//! Encoding (single-selection-variable form): per gate `g` and fanin pair
//! `(a, b)` with `a < b < g` a selection variable; per gate a one-hot
//! 2-input truth table (an AND with optional input complements); per gate
//! and truth-table row a simulation variable; one output-polarity
//! variable. Symmetry breaking: every gate but the last feeds a later gate;
//! consecutive gates that do not depend on each other take their fanin
//! pairs in colexicographic order; a gate does not combine a fanin with a
//! gate that already uses it (no reapplication); of two symmetric inputs
//! the first is used first. The function is first reduced to its support.
//! An optional depth bound adds order-encoded gate levels.
//!
//! Sources: Kojevnikov, Kulikov, Yaroslavtsev, *Finding efficient circuits
//! using SAT-solvers*, SAT 2009; Haaswijk, Soeken, Mishchenko, De Micheli,
//! *SAT-based exact synthesis: encodings, topology families, and
//! parallelism*, IEEE TCAD 2020.
//!
//! Complexity: per size `k` with `m` support inputs, `O(k · (m + k)² · 2^m)`
//! clauses; the SAT calls are exponential in the worst case, so callers set
//! [`ExactOptions::conflicts`]. Most four-input functions take well
//! under a second; proving the optimum of the hardest (9 and 10 gates)
//! takes minutes.

use crate::SynthError;
use eda_sat::{Lit, SolveResult, Solver, Var};

/// An AIG over a few inputs, as produced by exact synthesis.
///
/// Literals are `2 · node + complement`, where node 0 is constant false,
/// nodes `1..=inputs` are the inputs and node `inputs + 1 + g` is AND gate
/// `g`; gates are in topological order.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct SmallAig {
    /// Number of inputs.
    pub inputs: u8,
    /// AND gates: their two fanin literals.
    pub ands: Vec<[u8; 2]>,
    /// The output literal.
    pub output: u8,
}

impl SmallAig {
    /// Number of AND gates.
    #[must_use]
    pub fn num_ands(&self) -> usize {
        self.ands.len()
    }

    /// Levels of the output (inputs and constants have level 0). `O(k)`.
    #[must_use]
    pub fn depth(&self) -> u32 {
        let base = usize::from(self.inputs) + 1;
        let mut level = vec![0u32; base + self.ands.len()];
        for (g, f) in self.ands.iter().enumerate() {
            let l = |x: u8| level[usize::from(x >> 1)];
            level[base + g] = 1 + l(f[0]).max(l(f[1]));
        }
        level[usize::from(self.output >> 1)]
    }

    /// The truth table of the output over `inputs ≤ 6` variables (bit `t`
    /// is the value under input assignment `t`, input `i` = bit `i` of
    /// `t`), replicated to 64 bits. `O(k)`.
    #[must_use]
    pub fn truth(&self) -> u64 {
        let n = usize::from(self.inputs).min(6);
        let mut val = Vec::with_capacity(1 + n + self.ands.len());
        val.push(0u64);
        for i in 0..n {
            val.push(eda_ir::tt::VAR_MASKS[i]);
        }
        let lit = |val: &[u64], x: u8| {
            let v = val[usize::from(x >> 1)];
            if x & 1 == 1 { !v } else { v }
        };
        for f in &self.ands {
            let v = lit(&val, f[0]) & lit(&val, f[1]);
            val.push(v);
        }
        lit(&val, self.output)
    }
}

/// Options of [`exact_aig`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExactOptions {
    /// Largest gate count tried.
    pub max_gates: usize,
    /// Smallest gate count tried (sizes below it are not checked, so the
    /// result is optimal only relative to it).
    pub min_gates: usize,
    /// Upper bound on the depth of the structures (`None`: unbounded).
    /// With a bound, the result is the smallest AIG of at most that depth.
    pub max_depth: Option<u32>,
    /// Conflict limit per SAT call (`None`: unlimited).
    pub conflicts: Option<u64>,
    /// Structures to collect at the optimum size (at least one).
    pub solutions: usize,
    /// Conflict limit for each SAT call after the first solution
    /// (alternatives only; `None`: unlimited). Hitting it ends the
    /// enumeration without affecting optimality.
    pub enumeration_conflicts: Option<u64>,
}

impl Default for ExactOptions {
    fn default() -> Self {
        Self {
            max_gates: 12,
            min_gates: 0,
            max_depth: None,
            conflicts: Some(1_000_000),
            solutions: 1,
            enumeration_conflicts: Some(100_000),
        }
    }
}

/// Result of [`exact_aig`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExactResult {
    /// Gate count of the structures found.
    pub gates: usize,
    /// `true` if every smaller size was proven impossible (otherwise
    /// `gates` is an upper bound only).
    pub optimal: bool,
    /// Distinct structures of `gates` gates, in the order found.
    pub structures: Vec<SmallAig>,
}

/// Synthesises minimum AIGs for the `inputs`-variable function `tt` (bit
/// `t` = value under assignment `t`; bits above `2^inputs` are ignored).
/// Returns `None` if no AIG of at most `opts.max_gates` gates was found
/// within the conflict limits.
///
/// # Errors
/// [`SynthError::InvalidArgument`] if `inputs > 6`.
pub fn exact_aig(
    tt: u64,
    inputs: usize,
    opts: &ExactOptions,
) -> Result<Option<ExactResult>, SynthError> {
    if inputs > 6 {
        return Err(SynthError::InvalidArgument(format!(
            "exact synthesis takes at most 6 inputs, got {inputs}"
        )));
    }
    let n = inputs;
    let rows = 1usize << n;
    let mask = if rows == 64 {
        u64::MAX
    } else {
        (1u64 << rows) - 1
    };
    let tt = tt & mask;
    let n8 = u8::try_from(n).unwrap_or(6);
    // Constants and literals.
    if tt == 0 || tt == mask {
        let s = SmallAig {
            inputs: n8,
            ands: Vec::new(),
            output: u8::from(tt != 0),
        };
        return Ok(Some(ExactResult {
            gates: 0,
            optimal: true,
            structures: vec![s],
        }));
    }
    let support: Vec<usize> = (0..n).filter(|&i| depends_on(tt, n, i)).collect();
    let small = compress(tt, n, &support);
    let m = support.len();
    if m == 1 && opts.min_gates == 0 {
        let compl = small & 1 == 1; // f(0) = 1: the complemented input
        let node = u8::try_from(1 + support[0]).unwrap_or(0);
        let s = SmallAig {
            inputs: n8,
            ands: Vec::new(),
            output: 2 * node + u8::from(compl),
        };
        return Ok(Some(ExactResult {
            gates: 0,
            optimal: true,
            structures: vec![s],
        }));
    }
    let mut optimal = true;
    for k in opts.min_gates.max(1)..=opts.max_gates {
        if opts
            .max_depth
            .is_some_and(|d| d == 0 || (1u64 << d) < m as u64)
        {
            break; // too shallow for the support
        }
        let mut enc = Encoding::new(small, m, k, opts.conflicts, opts.max_depth);
        let mut found = Vec::new();
        loop {
            match enc.solver.solve() {
                SolveResult::Sat => {
                    let s = enc.decode(n8, &support);
                    enc.block();
                    found.push(s);
                    enc.solver.set_conflict_limit(opts.enumeration_conflicts);
                    if found.len() >= opts.solutions.max(1) {
                        break;
                    }
                }
                SolveResult::Unsat => break,
                SolveResult::Unknown => {
                    if found.is_empty() {
                        optimal = false;
                    }
                    break;
                }
            }
        }
        if !found.is_empty() {
            return Ok(Some(ExactResult {
                gates: k,
                optimal,
                structures: found,
            }));
        }
    }
    Ok(None)
}

fn depends_on(tt: u64, n: usize, i: usize) -> bool {
    (0..1usize << n).any(|t| t & (1 << i) == 0 && ((tt >> t) & 1) != ((tt >> (t | 1 << i)) & 1))
}

/// The truth table over the support variables only.
fn compress(tt: u64, n: usize, support: &[usize]) -> u64 {
    let mut out = 0u64;
    for t in 0..1usize << support.len() {
        let mut full = 0usize;
        for (j, &i) in support.iter().enumerate() {
            if t >> j & 1 == 1 {
                full |= 1 << i;
            }
        }
        debug_assert!(full < 1 << n);
        out |= ((tt >> full) & 1) << t;
    }
    out
}

/// `f` over `m` inputs is invariant under swapping inputs `p` and `q`.
fn symmetric(f: u64, m: usize, p: usize, q: usize) -> bool {
    (0..1usize << m).all(|t| {
        let (bp, bq) = (t >> p & 1, t >> q & 1);
        let u = (t & !(1 << p | 1 << q)) | bp << q | bq << p;
        (f >> t) & 1 == (f >> u) & 1
    })
}

/// The CNF of "an AIG of `k` gates computes `f`" over `m` inputs.
struct Encoding {
    solver: Solver,
    m: usize,
    k: usize,
    /// Per gate: fanin pairs (signal indices: inputs `0..m`, gates
    /// `m..m+k`) and their selection variables.
    pairs: Vec<Vec<(usize, usize, Var)>>,
    /// Per gate: the one-hot function variables, index `va | vb << 1`.
    func: Vec<[Var; 4]>,
    polarity: Var,
}

impl Encoding {
    fn new(f: u64, m: usize, k: usize, conflicts: Option<u64>, max_depth: Option<u32>) -> Self {
        let rows = 1usize << m;
        let mut solver = Solver::new();
        solver.set_conflict_limit(conflicts);
        let mut pairs = Vec::with_capacity(k);
        let mut func = Vec::with_capacity(k);
        let mut sim = Vec::with_capacity(k);
        for g in 0..k {
            let mut p = Vec::new();
            for b in 1..m + g {
                for a in 0..b {
                    let v = solver.new_var();
                    solver.freeze(v);
                    p.push((a, b, v));
                }
            }
            pairs.push(p);
            let fv = [(); 4].map(|()| {
                let v = solver.new_var();
                solver.freeze(v);
                v
            });
            func.push(fv);
            sim.push((0..rows).map(|_| solver.new_var()).collect::<Vec<_>>());
        }
        let polarity = solver.new_var();
        solver.freeze(polarity);
        let mut e = Self {
            solver,
            m,
            k,
            pairs,
            func,
            polarity,
        };
        e.clauses(f, &sim);
        if let Some(d) = max_depth {
            e.depth_bound(d as usize);
        }
        e
    }

    fn clauses(&mut self, f: u64, sim: &[Vec<Var>]) {
        let (m, k) = (self.m, self.k);
        let rows = 1usize << m;
        let s = &mut self.solver;
        for g in 0..k {
            let fv = self.func[g];
            // One-hot gate function.
            s.add_clause(&fv.map(Var::pos));
            for i in 0..4 {
                for j in i + 1..4 {
                    s.add_clause(&[fv[i].neg(), fv[j].neg()]);
                }
            }
            // A fanin pair is selected.
            let any: Vec<Lit> = self.pairs[g].iter().map(|p| p.2.pos()).collect();
            s.add_clause(&any);
            for &(a, b, sel) in &self.pairs[g] {
                for (t, xs) in sim[g].iter().enumerate() {
                    for va in 0..2usize {
                        for vb in 0..2usize {
                            // "signal ≠ value" literals; `None` if the
                            // literal is true (the clause is satisfied).
                            let ne = |sig: usize, v: usize| -> Option<Option<Lit>> {
                                if sig < m {
                                    if (t >> sig) & 1 == v {
                                        Some(None)
                                    } else {
                                        None
                                    }
                                } else {
                                    Some(Some(sim[sig - m][t].lit(v == 0)))
                                }
                            };
                            let (Some(la), Some(lb)) = (ne(a, va), ne(b, vb)) else {
                                continue;
                            };
                            let mut c = vec![sel.neg()];
                            c.extend(la);
                            c.extend(lb);
                            let fl = fv[va | vb << 1];
                            let mut c1 = c.clone();
                            c1.extend([xs.neg(), fl.pos()]);
                            s.add_clause(&c1);
                            c.extend([xs.pos(), fl.neg()]);
                            s.add_clause(&c);
                        }
                    }
                }
            }
        }
        // The last gate computes f up to the output polarity.
        let q = self.polarity;
        for (t, &x) in sim[k - 1].iter().enumerate().take(rows) {
            if (f >> t) & 1 == 1 {
                s.add_clause(&[x.pos(), q.pos()]);
                s.add_clause(&[x.neg(), q.neg()]);
            } else {
                s.add_clause(&[x.neg(), q.pos()]);
                s.add_clause(&[x.pos(), q.neg()]);
            }
        }
        // Every gate but the last is used.
        for g in 0..k.saturating_sub(1) {
            let sig = m + g;
            let users: Vec<Lit> = (g + 1..k)
                .flat_map(|h| {
                    self.pairs[h]
                        .iter()
                        .filter(move |p| p.0 == sig || p.1 == sig)
                })
                .map(|p| p.2.pos())
                .collect();
            s.add_clause(&users);
        }
        // Independent consecutive gates in colexicographic pair order:
        // pairs are generated in that order, so compare positions.
        for g in 0..k.saturating_sub(1) {
            let sig = m + g;
            for (i, &(_, _, x)) in self.pairs[g].iter().enumerate() {
                for &(a, b, y) in self.pairs[g + 1].iter().take(i) {
                    if a != sig && b != sig {
                        s.add_clause(&[x.neg(), y.neg()]);
                    }
                }
            }
        }
        // No reapplication: a gate does not combine a gate with one of
        // that gate's own fanins (the result would be a fanin, a constant or
        // a function of the inner pair, never smaller).
        for g in 0..k {
            for &(a, b, x) in &self.pairs[g] {
                if b >= m {
                    for &(c, d, y) in &self.pairs[b - m] {
                        if c == a || d == a {
                            s.add_clause(&[x.neg(), y.neg()]);
                        }
                    }
                }
            }
        }
        // Symmetric inputs p < q: q is not used before p.
        for q in 1..m {
            for p in 0..q {
                if !symmetric(f, m, p, q) {
                    continue;
                }
                for g in 0..k {
                    let earlier: Vec<Lit> = (0..=g)
                        .flat_map(|h| self.pairs[h].iter())
                        .filter(|e| e.0 == p || e.1 == p)
                        .map(|e| e.2.pos())
                        .collect();
                    for &(a, b, x) in &self.pairs[g] {
                        if (a == q || b == q) && a != p {
                            let mut c = vec![x.neg()];
                            c.extend(earlier.iter().copied());
                            s.add_clause(&c);
                        }
                    }
                }
            }
        }
    }

    /// Order-encoded levels: `above[g][j]` holds if gate `g` has level
    /// greater than `j`; every gate has level at least 1 and at most `d`.
    fn depth_bound(&mut self, d: usize) {
        let (m, k) = (self.m, self.k);
        let s = &mut self.solver;
        let above: Vec<Vec<Var>> = (0..k)
            .map(|_| (0..=d).map(|_| s.new_var()).collect())
            .collect();
        for g in 0..k {
            s.add_clause(&[above[g][0].pos()]);
            s.add_clause(&[above[g][d].neg()]);
            for j in 1..=d {
                s.add_clause(&[above[g][j].neg(), above[g][j - 1].pos()]);
            }
            for &(a, b, x) in &self.pairs[g] {
                for sig in [a, b] {
                    if sig >= m {
                        for j in 0..d {
                            s.add_clause(&[
                                x.neg(),
                                above[sig - m][j].neg(),
                                above[g][j + 1].pos(),
                            ]);
                        }
                    }
                }
            }
        }
    }

    fn chosen(&self, g: usize) -> (usize, usize, Var) {
        let s = &self.solver;
        self.pairs[g]
            .iter()
            .copied()
            .find(|p| s.value(p.2.pos()) == Some(true))
            .unwrap_or(self.pairs[g][0])
    }

    fn hot(&self, g: usize) -> usize {
        (0..4)
            .find(|&i| self.solver.value(self.func[g][i].pos()) == Some(true))
            .unwrap_or(3)
    }

    /// The structure of the current model, over the original `n` inputs.
    fn decode(&self, n: u8, support: &[usize]) -> SmallAig {
        let base = 1 + usize::from(n);
        let node = |sig: usize| -> usize {
            if sig < self.m {
                1 + support[sig]
            } else {
                base + sig - self.m
            }
        };
        let lit =
            |sig: usize, compl: bool| u8::try_from(2 * node(sig) + usize::from(compl)).unwrap_or(0);
        let mut ands = Vec::with_capacity(self.k);
        for g in 0..self.k {
            let (a, b, _) = self.chosen(g);
            let h = self.hot(g);
            // The gate is 1 iff a = h & 1 and b = h >> 1.
            ands.push([lit(a, h & 1 == 0), lit(b, h >> 1 == 0)]);
        }
        let q = self.solver.value(self.polarity.pos()) == Some(true);
        SmallAig {
            inputs: n,
            ands,
            output: lit(self.m + self.k - 1, q),
        }
    }

    /// Excludes the current model's structure from later solutions.
    fn block(&mut self) {
        let mut c = Vec::with_capacity(2 * self.k + 1);
        for g in 0..self.k {
            c.push(self.chosen(g).2.neg());
            c.push(self.func[g][self.hot(g)].neg());
        }
        let q = self.solver.value(self.polarity.pos()) == Some(true);
        c.push(self.polarity.lit(!q));
        self.solver.add_clause(&c);
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;
    use eda_ir::tt::VAR_MASKS;
    fn var6(i: usize) -> u64 {
        VAR_MASKS[i]
    }

    fn opt(tt: u64, n: usize) -> ExactResult {
        exact_aig(tt, n, &ExactOptions::default()).unwrap().unwrap()
    }

    #[test]
    fn small_functions_have_known_optima() {
        let (a, b, c, d) = (var6(0), var6(1), var6(2), var6(3));
        let cases = [
            (0, 0),
            (!a, 0),
            (a & b, 1),
            (!(a | b), 1),
            (a ^ b, 3),
            (a ^ b ^ c, 6),
            ((a & b) | (b & c) | (a & c), 4),
            ((a & b) | (!a & c), 3),
            (a & b & c & d, 3),
            (a ^ b ^ c ^ d, 9),
        ];
        for (f, k) in cases {
            let r = opt(f, 4);
            assert_eq!((r.gates, r.optimal), (k, true), "{f:#x}");
            let mask = 0xFFFF;
            assert_eq!(r.structures[0].truth() & mask, f & mask);
            assert_eq!(r.structures[0].num_ands(), k);
        }
    }

    #[test]
    fn alternatives_are_distinct_and_correct() {
        let (a, b, c) = (var6(0), var6(1), var6(2));
        let f = (a & b) | (b & c) | (a & c);
        let o = ExactOptions {
            solutions: 20,
            ..ExactOptions::default()
        };
        let r = exact_aig(f, 3, &o).unwrap().unwrap();
        assert!(r.structures.len() > 1);
        let mut seen = std::collections::BTreeSet::new();
        for s in &r.structures {
            assert_eq!(s.truth() & 0xFF, f & 0xFF);
            assert_eq!(s.num_ands(), 4);
            assert!(seen.insert(s.clone()));
        }
    }

    #[test]
    fn depth_bounds_trade_size_for_levels() {
        let x: Vec<u64> = (0..4).map(var6).collect();
        // Read-once x0 & (x1 | (x2 & x3)): 3 gates, depth 3 at best.
        let f = x[0] & (x[1] | (x[2] & x[3]));
        let r = opt(f, 4);
        assert_eq!((r.gates, r.structures[0].depth()), (3, 3));
        let bounded = |f: u64, d: u32| {
            let o = ExactOptions {
                max_depth: Some(d),
                ..ExactOptions::default()
            };
            exact_aig(f, 4, &o).unwrap()
        };
        assert_eq!(bounded(f, 3).unwrap().gates, 3);
        assert!(bounded(f, 2).is_none());
        // Under tighter bounds the size never shrinks; results respect
        // the bound and compute the function.
        for f in [
            x[0] ^ x[1] ^ x[2],
            (x[0] & x[1]) | (x[2] & !x[3]) | (x[1] & x[3]),
        ] {
            let mut last = opt(f, 4).gates;
            for d in (1..=6).rev() {
                let Some(r) = bounded(f, d) else { break };
                assert!(r.gates >= last);
                last = r.gates;
                for s in &r.structures {
                    assert!(s.depth() <= d);
                    assert_eq!(s.truth() & 0xFFFF, f & 0xFFFF);
                }
            }
        }
        assert_eq!(bounded(x[0] ^ x[1] ^ x[2], 4).unwrap().gates, 6);
    }

    #[test]
    fn support_is_reduced_and_mapped_back() {
        let f = var6(1) & !var6(3);
        let r = opt(f, 4);
        assert_eq!(r.gates, 1);
        assert_eq!(r.structures[0].truth() & 0xFFFF, f & 0xFFFF);
        assert!(exact_aig(0, 7, &ExactOptions::default()).is_err());
    }
}
