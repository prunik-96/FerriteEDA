//! Bounded model checking, k-induction and invariant certificates.
//!
//! * **BMC** (Biere, Cimatti, Clarke & Zhu, TACAS 1999): incremental
//!   unrolling from the initial states; frame `k` asks whether a bad
//!   property can hold at step `k` (earlier failures are excluded, so the
//!   first counterexample found is a shortest one).
//! * **k-induction** (Sheeran, Singh & Stålmarck, FMCAD 2000) with lazily
//!   added simple-path constraints (Eén & Sörensson, BMC 2003): the step case
//!   asks for `k` good states followed by a bad one from an arbitrary state;
//!   when it succeeds only through a path that repeats a state, a
//!   distinctness constraint for that pair is added and the query repeated.
//!
//! All engines operate on [`crate::miter::prepare`]d graphs (latch enables
//! and resets lowered, bad properties merged).

use eda_ir::{Aig, AigLit};
use eda_sat::{Lit, SolveResult, Solver, SolverConfig};

use crate::VerifyError;
use crate::encode::{Encoder, InitMode, Unroller, fresh, xor_clauses};
use crate::miter::{init_value, prepare};
use crate::trace::Trace;

/// An inductive invariant over latches: the conjunction of the negations of
/// the `cubes` (each cube a list of `(latch index, value)`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Invariant {
    /// Blocked cubes.
    pub cubes: Vec<Vec<(usize, bool)>>,
}

/// Evidence for a "safe" verdict.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Certificate {
    /// The property is `k`-inductive (with simple-path constraints).
    Induction {
        /// The induction depth.
        k: usize,
    },
    /// An inductive invariant implying the property (checkable with
    /// [`check_invariant`]).
    Invariant(Invariant),
    /// No latch can influence the property and it is combinationally false.
    Combinational,
}

/// Verdict of a safety check.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SafetyResult {
    /// No reachable state violates the property.
    Safe(Certificate),
    /// A counterexample.
    Unsafe(Trace),
    /// Undecided: bounded proof up to `depth` frames.
    Unknown {
        /// Frames proven free of violations (from the initial states).
        depth: usize,
    },
}

/// Options of [`bmc`] and [`k_induction`].
#[derive(Clone, Debug)]
pub struct BmcOptions {
    /// Maximum number of frames (`depth` = last frame index + 1).
    pub max_depth: usize,
    /// Conflict limit per SAT call.
    pub conflict_limit: Option<u64>,
}

impl Default for BmcOptions {
    fn default() -> Self {
        Self {
            max_depth: 20,
            conflict_limit: None,
        }
    }
}

pub(crate) fn mc_solver() -> Solver {
    Solver::with_config(SolverConfig {
        elimination: false,
        ..SolverConfig::default()
    })
}

/// Incremental BMC state over a prepared graph.
struct Bmc<'a> {
    g: &'a Aig,
    bad: AigLit,
    s: Solver,
    u: Unroller,
    depth: usize,
}

impl<'a> Bmc<'a> {
    fn new(g: &'a Aig, bad: AigLit, limit: Option<u64>) -> Self {
        let mut s = mc_solver();
        s.set_conflict_limit(limit);
        Self {
            g,
            bad,
            s,
            u: Unroller::new(InitMode::Reset),
            depth: 0,
        }
    }

    /// Checks frame `self.depth`; on success advances.
    fn step(&mut self) -> Result<Option<Trace>, VerifyError> {
        let k = self.depth;
        for &c in self.g.constraints() {
            let l = self.u.lit(self.g, &mut self.s, k, c);
            self.s.add_clause(&[l]);
        }
        let b = self.u.lit(self.g, &mut self.s, k, self.bad);
        match self.s.solve_with(&[b]) {
            SolveResult::Sat => Ok(Some(self.extract(k))),
            SolveResult::Unsat => {
                self.s.add_clause(&[!b]);
                self.depth += 1;
                Ok(None)
            }
            SolveResult::Unknown => Err(VerifyError::Limit),
        }
    }

    fn extract(&self, k: usize) -> Trace {
        let val = |l: Option<Lit>| l.and_then(|l| self.s.value(l)).unwrap_or(false);
        let init = self
            .g
            .latches()
            .iter()
            .map(|l| init_value(l.init).unwrap_or_else(|| val(self.u.get(0, l.node))))
            .collect();
        let inputs = (0..=k)
            .map(|f| {
                self.g
                    .inputs()
                    .iter()
                    .map(|&n| val(self.u.get(f, n)))
                    .collect()
            })
            .collect();
        Trace { init, inputs }
    }
}

/// Bounded model checking up to `opts.max_depth` frames.
///
/// Returns [`SafetyResult::Unsafe`] with a shortest counterexample, or
/// [`SafetyResult::Unknown`] with the depth proven safe.
///
/// # Errors
/// [`VerifyError::Ir`] if latch controls cannot be lowered.
pub fn bmc(aig: &Aig, opts: &BmcOptions) -> Result<SafetyResult, VerifyError> {
    let (g, bad) = prepare(aig)?;
    if let Some(r) = trivial(&g, bad) {
        return Ok(r);
    }
    let mut e = Bmc::new(&g, bad, opts.conflict_limit);
    while e.depth < opts.max_depth {
        match e.step() {
            Ok(Some(t)) => return Ok(SafetyResult::Unsafe(t)),
            Ok(None) => {}
            Err(VerifyError::Limit) => break,
            Err(err) => return Err(err),
        }
    }
    Ok(SafetyResult::Unknown { depth: e.depth })
}

pub(crate) fn trivial(g: &Aig, bad: AigLit) -> Option<SafetyResult> {
    if bad == AigLit::FALSE && g.constraints().is_empty() {
        return Some(SafetyResult::Safe(Certificate::Combinational));
    }
    None
}

/// k-induction with simple-path constraints, combined with BMC for the
/// base case, for `k = 0..=opts.max_depth`.
///
/// # Errors
/// [`VerifyError::Ir`] if latch controls cannot be lowered.
pub fn k_induction(aig: &Aig, opts: &BmcOptions) -> Result<SafetyResult, VerifyError> {
    let (g, bad) = prepare(aig)?;
    if let Some(r) = trivial(&g, bad) {
        return Ok(r);
    }
    let mut base = Bmc::new(&g, bad, opts.conflict_limit);
    let mut s = mc_solver();
    s.set_conflict_limit(opts.conflict_limit);
    let mut u = Unroller::new(InitMode::Free);
    let latches: Vec<eda_ir::AigNode> = g.latches().iter().map(|l| l.node).collect();
    let mut distinct = std::collections::BTreeSet::new();
    for k in 0..=opts.max_depth {
        // Base case: no counterexample of length k + 1.
        match base.step() {
            Ok(Some(t)) => return Ok(SafetyResult::Unsafe(t)),
            Ok(None) => {}
            Err(VerifyError::Limit) => return Ok(SafetyResult::Unknown { depth: base.depth }),
            Err(e) => return Err(e),
        }
        // Step case: good frames 0..k-1 (asserted permanently), bad at k.
        for &c in g.constraints() {
            let l = u.lit(&g, &mut s, k, c);
            s.add_clause(&[l]);
        }
        if k > 0 {
            let prev = u.lit(&g, &mut s, k - 1, bad);
            s.add_clause(&[!prev]);
        }
        let b = u.lit(&g, &mut s, k, bad);
        loop {
            match s.solve_with(&[b]) {
                SolveResult::Unsat => return Ok(SafetyResult::Safe(Certificate::Induction { k })),
                SolveResult::Unknown => return Ok(SafetyResult::Unknown { depth: base.depth }),
                SolveResult::Sat => {
                    // Look for two equal states on the path.
                    let state = |f: usize| -> Vec<bool> {
                        latches
                            .iter()
                            .map(|&n| u.get(f, n).and_then(|l| s.value(l)).unwrap_or(false))
                            .collect()
                    };
                    let states: Vec<Vec<bool>> = (0..=k).map(state).collect();
                    let mut pair = None;
                    'find: for i in 0..=k {
                        for j in i + 1..=k {
                            if states[i] == states[j] && !distinct.contains(&(i, j)) {
                                pair = Some((i, j));
                                break 'find;
                            }
                        }
                    }
                    let Some((i, j)) = pair else { break };
                    distinct.insert((i, j));
                    let mut diff = Vec::with_capacity(latches.len());
                    for &n in &latches {
                        let a = u.lit(&g, &mut s, i, n.lit());
                        let c = u.lit(&g, &mut s, j, n.lit());
                        let d = fresh(&mut s);
                        xor_clauses(&mut s, d, a, c);
                        diff.push(d);
                    }
                    if !s.add_clause(&diff) {
                        return Ok(SafetyResult::Safe(Certificate::Induction { k }));
                    }
                }
            }
        }
    }
    Ok(SafetyResult::Unknown { depth: base.depth })
}

/// Checks that `inv` is an inductive invariant of `aig` excluding all bad
/// states: `I ⇒ Inv`, `Inv ∧ C ∧ T ⇒ Inv'` and `Inv ∧ C ⇒ ¬bad`, where `C`
/// are the constraints. Three SAT calls.
///
/// # Errors
/// [`VerifyError::Ir`] if latch controls cannot be lowered;
/// [`VerifyError::Interface`] if a cube names a latch that does not exist.
pub fn check_invariant(aig: &Aig, inv: &Invariant) -> Result<bool, VerifyError> {
    let (g, bad) = prepare(aig)?;
    if inv
        .cubes
        .iter()
        .flatten()
        .any(|&(j, _)| j >= g.num_latches())
    {
        return Err(VerifyError::Interface(
            "invariant refers to a missing latch".into(),
        ));
    }
    // (1) Every cube must exclude the initial states.
    for cube in &inv.cubes {
        let hits_init = cube
            .iter()
            .all(|&(j, v)| init_value(g.latches()[j].init).is_none_or(|i| i == v));
        if hits_init {
            return Ok(false);
        }
    }
    let mut s = mc_solver();
    let mut e = Encoder::new();
    let cs: Vec<Lit> = g
        .latches()
        .iter()
        .map(|l| e.lit(&g, &mut s, l.node.lit()))
        .collect();
    let ns: Vec<Lit> = g
        .latches()
        .iter()
        .map(|l| e.lit(&g, &mut s, l.next))
        .collect();
    for &c in g.constraints() {
        let l = e.lit(&g, &mut s, c);
        s.add_clause(&[l]);
    }
    for cube in &inv.cubes {
        let clause: Vec<Lit> = cube
            .iter()
            .map(|&(j, v)| if v { !cs[j] } else { cs[j] })
            .collect();
        s.add_clause(&clause);
    }
    // (3) Inv ∧ C ∧ bad is UNSAT.
    let b = e.lit(&g, &mut s, bad);
    if s.solve_with(&[b]) != SolveResult::Unsat {
        return Ok(false);
    }
    // (2) Inv ∧ C ∧ T ∧ cube' is UNSAT for every cube.
    for cube in &inv.cubes {
        let a: Vec<Lit> = cube
            .iter()
            .map(|&(j, v)| if v { ns[j] } else { !ns[j] })
            .collect();
        if s.solve_with(&a) != SolveResult::Unsat {
            return Ok(false);
        }
    }
    Ok(true)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use eda_ir::LatchInit;

    /// `n`-bit counter with a bad property "counter == target".
    pub(crate) fn counter(n: usize, target: u64, wrap_at: Option<u64>) -> Aig {
        let mut g = Aig::new();
        let qs: Vec<(eda_ir::LatchId, AigLit)> =
            (0..n).map(|_| g.add_latch(LatchInit::Zero)).collect();
        let bits: Vec<AigLit> = qs.iter().map(|&(_, q)| q).collect();
        let mut carry = AigLit::TRUE;
        let mut next = Vec::new();
        for &b in &bits {
            next.push(g.xor(b, carry));
            carry = g.and(b, carry);
        }
        let eq = |g: &mut Aig, v: u64| {
            let ls: Vec<AigLit> = bits
                .iter()
                .enumerate()
                .map(|(i, &b)| b ^ (v >> i & 1 == 0))
                .collect();
            g.and_n(&ls)
        };
        let reset = match wrap_at {
            Some(w) => eq(&mut g, w),
            None => AigLit::FALSE,
        };
        for (i, &(id, _)) in qs.iter().enumerate() {
            let d = g.and(next[i], !reset);
            g.set_latch_next(id, d);
        }
        let bad = eq(&mut g, target);
        g.add_bad(bad);
        g
    }

    #[test]
    fn bmc_finds_shortest_cex() {
        let g = counter(4, 9, None);
        let r = bmc(
            &g,
            &BmcOptions {
                max_depth: 20,
                conflict_limit: None,
            },
        )
        .unwrap();
        let SafetyResult::Unsafe(t) = r else {
            panic!("expected cex, got {r:?}")
        };
        assert_eq!(t.len(), 10);
        assert!(t.violates(&g));
        let r = bmc(
            &g,
            &BmcOptions {
                max_depth: 5,
                conflict_limit: None,
            },
        )
        .unwrap();
        assert_eq!(r, SafetyResult::Unknown { depth: 5 });
    }

    #[test]
    fn k_induction_proves_and_refutes() {
        // Counter wrapping at 5 never reaches 7 — needs simple-path
        // constraints (states 6/7 are unreachable but form a loop-free path).
        let safe = counter(3, 7, Some(5));
        let r = k_induction(&safe, &BmcOptions::default()).unwrap();
        assert!(
            matches!(r, SafetyResult::Safe(Certificate::Induction { .. })),
            "{r:?}"
        );
        let unsafe_ = counter(3, 4, Some(5));
        let r = k_induction(&unsafe_, &BmcOptions::default()).unwrap();
        let SafetyResult::Unsafe(t) = r else {
            panic!("{r:?}")
        };
        assert!(t.violates(&unsafe_));
    }

    #[test]
    fn invariant_checker() {
        let g = counter(3, 7, Some(5));
        // States 6 and 7 are unreachable: cubes {q2=1,q1=1}.
        let good = Invariant {
            cubes: vec![vec![(2, true), (1, true)]],
        };
        assert!(check_invariant(&g, &good).unwrap());
        let weak = Invariant {
            cubes: vec![vec![(2, true), (1, true), (0, true)]],
        };
        assert!(
            !check_invariant(&g, &weak).unwrap(),
            "6 → 7 breaks induction"
        );
        let init_hit = Invariant {
            cubes: vec![vec![(0, false)]],
        };
        assert!(!check_invariant(&g, &init_hit).unwrap());
    }
}
