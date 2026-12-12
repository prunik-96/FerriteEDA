//! IC3 / property-directed reachability.
//!
//! Bradley, "SAT-based model checking without unrolling", VMCAI 2011; Eén,
//! Mishchenko & Brayton, "Efficient implementation of property directed
//! reachability", FMCAD 2011.
//!
//! Implementation notes:
//! * One incremental solver holds the transition relation `T` once
//!   (current-state latch variables, inputs, next-state literals). Frame
//!   `F_k` (`k ≥ 1`) is the set of lemmas stored at levels `≥ k` ("delta"
//!   encoding); a lemma `¬c` at level `j` is the clause `¬act_j ∨ ¬c`, so a
//!   query on `F_k` assumes `act_k … act_K`. `F_0` is the initial states,
//!   enabled by an activation literal.
//! * Bad states and predecessors are lifted to cubes by ternary simulation
//!   with the inputs fixed (FMCAD'11 §4), which also keeps constraints
//!   satisfied.
//! * Blocked cubes are generalised by the UNSAT core over the next-state
//!   assumptions, then by literal dropping (a light MIC, Bradley & Manna
//!   2007), and pushed to the highest frame where they stay relatively
//!   inductive. Obligations are processed lowest-frame first and re-queued
//!   one frame higher after being blocked.
//! * Termination: after propagation an empty delta level `k` means
//!   `F_k = F_{k+1}`; the lemmas of `F_k` form an inductive invariant that
//!   is returned as a certificate ([`crate::mc::check_invariant`]).
//!
//! Complexity: exponential in the worst case (PSPACE-complete problem);
//! each SAT query is incremental on a solver of size `O(|T| + |lemmas|)`.

use std::cmp::Reverse;
use std::collections::BinaryHeap;

use eda_ir::{Aig, AigLit};
use eda_sat::{Lit, SolveResult, Solver};

use crate::VerifyError;
use crate::encode::{Encoder, fresh};
use crate::mc::{Certificate, Invariant, SafetyResult, mc_solver, trivial};
use crate::miter::{init_value, prepare};
use crate::trace::{T0, T1, TX, Ternary, Trace};

/// Options of [`pdr`].
#[derive(Clone, Debug)]
pub struct PdrOptions {
    /// Maximum number of frames before giving up.
    pub max_frames: usize,
    /// Conflict limit per SAT query (`None` = complete).
    pub conflict_limit: Option<u64>,
    /// Inductive generalisation by literal dropping.
    pub generalize: bool,
}

impl Default for PdrOptions {
    fn default() -> Self {
        Self {
            max_frames: 200,
            conflict_limit: None,
            generalize: true,
        }
    }
}

/// PDR statistics.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PdrStats {
    /// Frames opened.
    pub frames: usize,
    /// SAT queries.
    pub queries: u64,
    /// Proof obligations processed.
    pub obligations: u64,
    /// Lemmas learnt.
    pub lemmas: u64,
    /// Lemmas pushed during propagation.
    pub pushed: u64,
}

type Cube = Vec<(u32, bool)>;

struct Obligation {
    cube: Cube,
    level: usize,
    /// Inputs that lead from this cube to the successor's cube (or make the
    /// property fail, for the root).
    inputs: Vec<bool>,
    succ: Option<usize>,
}

enum Rel {
    /// Predecessor: latch values and inputs.
    Sat(Vec<bool>, Vec<bool>),
    /// Blocked; the literals of the cube used in the proof.
    Unsat(Cube),
}

struct Pdr<'a> {
    g: &'a Aig,
    s: Solver,
    cs: Vec<Lit>,
    ns: Vec<Lit>,
    ins: Vec<Lit>,
    bad: Lit,
    bad_aig: AigLit,
    init_act: Lit,
    acts: Vec<Lit>,
    frames: Vec<Vec<Cube>>,
    init: Vec<Option<bool>>,
    tern: Ternary,
    opts: PdrOptions,
    stats: PdrStats,
}

impl<'a> Pdr<'a> {
    fn new(g: &'a Aig, bad: AigLit, opts: &PdrOptions) -> Self {
        let mut s = mc_solver();
        s.set_conflict_limit(opts.conflict_limit);
        let mut e = Encoder::new();
        let cs: Vec<Lit> = g
            .latches()
            .iter()
            .map(|l| e.lit(g, &mut s, l.node.lit()))
            .collect();
        let ins: Vec<Lit> = g
            .inputs()
            .iter()
            .map(|&n| e.lit(g, &mut s, n.lit()))
            .collect();
        let ns: Vec<Lit> = g
            .latches()
            .iter()
            .map(|l| e.lit(g, &mut s, l.next))
            .collect();
        let b = e.lit(g, &mut s, bad);
        for &c in g.constraints() {
            let l = e.lit(g, &mut s, c);
            s.add_clause(&[l]);
        }
        let init: Vec<Option<bool>> = g.latches().iter().map(|l| init_value(l.init)).collect();
        let init_act = fresh(&mut s);
        for (j, v) in init.iter().enumerate() {
            if let Some(v) = *v {
                s.add_clause(&[!init_act, if v { cs[j] } else { !cs[j] }]);
            }
        }
        let mut roots: Vec<AigLit> = g.latches().iter().map(|l| l.next).collect();
        roots.push(bad);
        roots.extend_from_slice(g.constraints());
        let tern = Ternary::new(g, &roots);
        Self {
            g,
            s,
            cs,
            ns,
            ins,
            bad: b,
            bad_aig: bad,
            init_act,
            acts: vec![init_act],
            frames: vec![Vec::new()],
            init,
            tern,
            opts: opts.clone(),
            stats: PdrStats::default(),
        }
    }

    fn top(&self) -> usize {
        self.frames.len() - 1
    }

    fn open_frame(&mut self) {
        let a = fresh(&mut self.s);
        self.acts.push(a);
        self.frames.push(Vec::new());
        self.stats.frames = self.top();
    }

    fn frame_assumptions(&self, k: usize) -> Vec<Lit> {
        if k == 0 {
            vec![self.init_act]
        } else {
            self.acts[k..].to_vec()
        }
    }

    fn solve(&mut self, assumptions: &[Lit]) -> Result<bool, VerifyError> {
        self.stats.queries += 1;
        match self.s.solve_with(assumptions) {
            SolveResult::Sat => Ok(true),
            SolveResult::Unsat => Ok(false),
            SolveResult::Unknown => Err(VerifyError::Limit),
        }
    }

    fn model(&self) -> (Vec<bool>, Vec<bool>) {
        let v = |l: &Lit| self.s.value(*l).unwrap_or(false);
        (
            self.cs.iter().map(v).collect(),
            self.ins.iter().map(v).collect(),
        )
    }

    fn intersects_init(&self, c: &Cube) -> bool {
        c.iter()
            .all(|&(j, v)| self.init[j as usize].is_none_or(|i| i == v))
    }

    /// Lifts a concrete state to a cube that, with the given inputs, still
    /// forces every `(target, value)`.
    fn lift(&mut self, state: &[bool], inputs: &[bool], targets: &[(AigLit, bool)]) -> Cube {
        let g = self.g;
        for (i, &n) in g.inputs().iter().enumerate() {
            self.tern.set(n, if inputs[i] { T1 } else { T0 });
        }
        for (j, l) in g.latches().iter().enumerate() {
            self.tern.set(l.node, if state[j] { T1 } else { T0 });
        }
        self.tern.eval(g);
        let mut cube = Vec::new();
        for (j, l) in g.latches().iter().enumerate() {
            self.tern.set(l.node, TX);
            self.tern.eval(g);
            let ok = targets
                .iter()
                .all(|&(t, v)| self.tern.value(t) == if v { T1 } else { T0 });
            if !ok {
                self.tern.set(l.node, if state[j] { T1 } else { T0 });
                cube.push((j as u32, state[j]));
            }
        }
        self.tern.eval(g);
        cube
    }

    fn targets_for(&self, cube: &Cube) -> Vec<(AigLit, bool)> {
        let mut t: Vec<(AigLit, bool)> = cube
            .iter()
            .map(|&(j, v)| (self.g.latches()[j as usize].next, v))
            .collect();
        t.extend(self.g.constraints().iter().map(|&c| (c, true)));
        t
    }

    /// `F_k ∧ T ∧ cube'`.
    fn rel(&mut self, k: usize, cube: &Cube) -> Result<Rel, VerifyError> {
        let mut a = self.frame_assumptions(k);
        let base = a.len();
        a.extend(cube.iter().map(|&(j, v)| {
            if v {
                self.ns[j as usize]
            } else {
                !self.ns[j as usize]
            }
        }));
        if self.solve(&a)? {
            let (st, inp) = self.model();
            return Ok(Rel::Sat(st, inp));
        }
        let core: Cube = cube
            .iter()
            .zip(&a[base..])
            .filter(|&(_, &l)| self.s.failed(l))
            .map(|(&c, _)| c)
            .collect();
        Ok(Rel::Unsat(core))
    }

    /// Makes `c` (a subset of `full`) disjoint from the initial states.
    fn fix_init(&self, mut c: Cube, full: &Cube) -> Cube {
        if self.intersects_init(&c)
            && let Some(&lit) = full
                .iter()
                .find(|&&(j, v)| self.init[j as usize] == Some(!v))
        {
            c.push(lit);
            c.sort_unstable();
        }
        c
    }

    fn generalize(&mut self, level: usize, core: Cube, full: &Cube) -> Result<Cube, VerifyError> {
        let mut c = self.fix_init(core, full);
        if !self.opts.generalize {
            return Ok(c);
        }
        let mut i = 0;
        while i < c.len() && c.len() > 1 {
            let mut cand = c.clone();
            cand.remove(i);
            if self.intersects_init(&cand) {
                i += 1;
                continue;
            }
            match self.rel(level - 1, &cand)? {
                Rel::Unsat(core) => {
                    let reduced = self.fix_init(core, &cand);
                    c = if reduced.len() < cand.len() && !self.intersects_init(&reduced) {
                        reduced
                    } else {
                        cand
                    };
                }
                Rel::Sat(..) => i += 1,
            }
        }
        Ok(c)
    }

    fn add_lemma(&mut self, cube: Cube, level: usize) {
        let mut clause = vec![!self.acts[level]];
        clause.extend(cube.iter().map(|&(j, v)| {
            if v {
                !self.cs[j as usize]
            } else {
                self.cs[j as usize]
            }
        }));
        self.s.add_clause(&clause);
        for k in 1..=level {
            self.frames[k].retain(|d| !cube.iter().all(|x| d.contains(x)));
        }
        self.frames[level].push(cube);
        self.stats.lemmas += 1;
    }

    fn blocked_syntactically(&self, cube: &Cube, level: usize) -> bool {
        self.frames[level..]
            .iter()
            .flatten()
            .any(|d| d.iter().all(|x| cube.contains(x)))
    }

    fn trace_from(
        obs: &[Obligation],
        first: usize,
        init_state: Vec<bool>,
        pre_inputs: Option<Vec<bool>>,
    ) -> Trace {
        let mut inputs = Vec::new();
        if let Some(p) = pre_inputs {
            inputs.push(p);
        }
        let mut cur = Some(first);
        while let Some(i) = cur {
            inputs.push(obs[i].inputs.clone());
            cur = obs[i].succ;
        }
        Trace {
            init: init_state,
            inputs,
        }
    }

    fn init_state_in(&self, cube: &Cube) -> Vec<bool> {
        (0..self.init.len())
            .map(|j| {
                self.init[j].unwrap_or_else(|| {
                    cube.iter()
                        .find(|&&(k, _)| k as usize == j)
                        .is_some_and(|&(_, v)| v)
                })
            })
            .collect()
    }

    /// Blocks the bad cube `root` at the top frame; returns a trace if it is
    /// reachable.
    fn block(&mut self, root: Obligation) -> Result<Option<Trace>, VerifyError> {
        let mut obs = vec![root];
        if self.intersects_init(&obs[0].cube) {
            let st = self.init_state_in(&obs[0].cube);
            return Ok(Some(Self::trace_from(&obs, 0, st, None)));
        }
        let mut queue = BinaryHeap::new();
        queue.push(Reverse((obs[0].level, 0usize)));
        while let Some(Reverse((level, idx))) = queue.pop() {
            self.stats.obligations += 1;
            if level == 0 || self.blocked_syntactically(&obs[idx].cube, level) {
                continue;
            }
            let cube = obs[idx].cube.clone();
            match self.rel(level - 1, &cube)? {
                Rel::Sat(state, inputs) => {
                    if level == 1 {
                        return Ok(Some(Self::trace_from(&obs, idx, state, Some(inputs))));
                    }
                    let targets = self.targets_for(&cube);
                    let pred = self.lift(&state, &inputs, &targets);
                    let ob = Obligation {
                        cube: pred,
                        level: level - 1,
                        inputs,
                        succ: Some(idx),
                    };
                    obs.push(ob);
                    let pi = obs.len() - 1;
                    if self.intersects_init(&obs[pi].cube) {
                        let st = self.init_state_in(&obs[pi].cube);
                        return Ok(Some(Self::trace_from(&obs, pi, st, None)));
                    }
                    queue.push(Reverse((level - 1, pi)));
                    queue.push(Reverse((level, idx)));
                }
                Rel::Unsat(core) => {
                    let c = self.generalize(level, core, &cube)?;
                    let mut lvl = level;
                    while lvl < self.top() {
                        match self.rel(lvl, &c)? {
                            Rel::Unsat(_) => lvl += 1,
                            Rel::Sat(..) => break,
                        }
                    }
                    self.add_lemma(c, lvl);
                    if lvl < self.top() {
                        queue.push(Reverse((lvl + 1, idx)));
                    }
                }
            }
        }
        Ok(None)
    }

    /// Pushes lemmas forward; returns the invariant if two frames meet.
    fn propagate(&mut self) -> Result<Option<Invariant>, VerifyError> {
        for k in 1..self.top() {
            let lemmas = std::mem::take(&mut self.frames[k]);
            let mut keep = Vec::new();
            for c in lemmas {
                match self.rel(k, &c)? {
                    Rel::Unsat(_) => {
                        self.stats.pushed += 1;
                        self.add_lemma(c, k + 1);
                    }
                    Rel::Sat(..) => keep.push(c),
                }
            }
            self.frames[k].extend(keep);
            if self.frames[k].is_empty() {
                let cubes = self.frames[k + 1..]
                    .iter()
                    .flatten()
                    .map(|c| c.iter().map(|&(j, v)| (j as usize, v)).collect())
                    .collect();
                return Ok(Some(Invariant { cubes }));
            }
        }
        Ok(None)
    }

    fn run(&mut self) -> Result<SafetyResult, VerifyError> {
        // Zero-step counterexample.
        if self.solve(&[self.init_act, self.bad])? {
            let (st, inp) = self.model();
            return Ok(SafetyResult::Unsafe(Trace {
                init: st,
                inputs: vec![inp],
            }));
        }
        self.open_frame();
        loop {
            loop {
                let mut a = self.frame_assumptions(self.top());
                a.push(self.bad);
                if !self.solve(&a)? {
                    break;
                }
                let (st, inp) = self.model();
                let mut targets = vec![(self.bad_aig, true)];
                targets.extend(self.g.constraints().iter().map(|&c| (c, true)));
                let cube = self.lift(&st, &inp, &targets);
                let root = Obligation {
                    cube,
                    level: self.top(),
                    inputs: inp,
                    succ: None,
                };
                if let Some(t) = self.block(root)? {
                    return Ok(SafetyResult::Unsafe(t));
                }
            }
            self.open_frame();
            if let Some(inv) = self.propagate()? {
                return Ok(SafetyResult::Safe(Certificate::Invariant(inv)));
            }
            if self.top() > self.opts.max_frames {
                return Ok(SafetyResult::Unknown {
                    depth: self.top() - 1,
                });
            }
        }
    }
}

/// Runs IC3/PDR on `aig` (all bad properties merged; outputs if none).
///
/// Returns [`SafetyResult::Safe`] with an inductive invariant,
/// [`SafetyResult::Unsafe`] with a counterexample, or
/// [`SafetyResult::Unknown`] at the frame or conflict limit.
///
/// # Errors
/// [`VerifyError::Ir`] if latch controls cannot be lowered.
pub fn pdr(aig: &Aig, opts: &PdrOptions) -> Result<SafetyResult, VerifyError> {
    pdr_with_stats(aig, opts).map(|(r, _)| r)
}

/// [`pdr`] that also returns statistics.
///
/// # Errors
/// As for [`pdr`].
pub fn pdr_with_stats(
    aig: &Aig,
    opts: &PdrOptions,
) -> Result<(SafetyResult, PdrStats), VerifyError> {
    let (g, bad) = prepare(aig)?;
    if let Some(r) = trivial(&g, bad) {
        return Ok((r, PdrStats::default()));
    }
    let mut p = Pdr::new(&g, bad, opts);
    let r = match p.run() {
        Ok(r) => r,
        Err(VerifyError::Limit) => SafetyResult::Unknown {
            depth: p.top().saturating_sub(1),
        },
        Err(e) => return Err(e),
    };
    Ok((r, p.stats))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mc::check_invariant;
    use crate::mc::tests::counter;

    #[test]
    fn proves_with_invariant_and_finds_cex() {
        let safe = counter(4, 13, Some(9));
        let (r, st) = pdr_with_stats(&safe, &PdrOptions::default()).unwrap();
        let SafetyResult::Safe(Certificate::Invariant(inv)) = r else {
            panic!("{r:?}")
        };
        assert!(check_invariant(&safe, &inv).unwrap());
        assert!(st.lemmas > 0);
        let bad = counter(4, 7, Some(9));
        let r = pdr(&bad, &PdrOptions::default()).unwrap();
        let SafetyResult::Unsafe(t) = r else {
            panic!("{r:?}")
        };
        assert!(t.violates(&bad), "trace {t:?}");
    }
}
