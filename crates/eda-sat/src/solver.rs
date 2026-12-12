//! The CDCL search engine.
//!
//! Conflict-driven clause learning (Marques-Silva & Sakallah 1996) with
//!
//! * two watched literals with blocking literals and specialised binary
//!   watches (Moskewicz et al. 2001; Chu, Harwood & Stuckey 2008);
//! * first-UIP learning with recursive clause minimisation (Sörensson &
//!   Biere 2009);
//! * literal block distance (Audemard & Simon 2009) and a three-tier learnt
//!   clause database (Oh 2015);
//! * decision heuristics EVSIDS (MiniSat), LRB (Liang et al., SAT 2016) and
//!   CHB (Liang et al., AAAI 2016) with phase saving (Pipatsrisawat &
//!   Darwiche 2007);
//! * Glucose / Luby / hybrid restarts ([`crate::restart`]);
//! * incremental solving under assumptions with final-conflict analysis for
//!   UNSAT cores (Eén & Sörensson 2003);
//! * DRAT proof logging ([`crate::proof`]).
//!
//! Inprocessing (subsumption, bounded variable elimination, vivification)
//! lives in [`crate::inprocess`].

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use eda_core::DetRng;

use crate::clause::{CRef, ClauseDb, Relocation, Tier};
use crate::heap::VarHeap;
use crate::proof::Proof;
use crate::restart::{RestartPolicy, Restarter};
use crate::types::{Lit, SolveResult, Var};

/// Decision heuristic.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Default)]
pub enum Heuristic {
    /// Exponential VSIDS (MiniSat 2).
    #[default]
    Vsids,
    /// Learning-rate branching (MapleSAT).
    Lrb,
    /// Conflict-history-based branching.
    Chb,
}

/// Solver configuration. The defaults are tuned for mixed industrial
/// (equivalence-checking) workloads.
#[allow(clippy::struct_excessive_bools)] // independent feature switches
#[derive(Clone, Debug)]
pub struct SolverConfig {
    /// Decision heuristic.
    pub heuristic: Heuristic,
    /// Restart policy.
    pub restarts: RestartPolicy,
    /// VSIDS activity decay factor.
    pub var_decay: f64,
    /// Clause activity decay factor.
    pub clause_decay: f64,
    /// Save and reuse phases.
    pub phase_saving: bool,
    /// Initial polarity of unsaved variables (`false` = negative).
    pub default_phase: bool,
    /// Probability of a random decision.
    pub random_decision_freq: f64,
    /// Seed for random decisions.
    pub seed: u64,
    /// LBD at or below which learnt clauses are kept forever.
    pub tier1_lbd: u32,
    /// LBD at or below which learnt clauses are kept while used.
    pub tier2_lbd: u32,
    /// Conflicts before the first database reduction.
    pub reduce_first: u64,
    /// Increment of the reduction interval.
    pub reduce_inc: u64,
    /// Run inprocessing (preprocessing on first solve, then periodically).
    pub inprocessing: bool,
    /// Subsumption and self-subsuming resolution.
    pub subsumption: bool,
    /// Bounded variable elimination.
    pub elimination: bool,
    /// Vivification of learnt clauses.
    pub vivification: bool,
    /// Max occurrences per polarity for an elimination candidate.
    pub elim_occ_limit: usize,
    /// Max resolvent length during elimination.
    pub elim_resolvent_limit: usize,
    /// Conflicts before the first inprocessing round.
    pub inprocess_first: u64,
}

impl Default for SolverConfig {
    fn default() -> Self {
        Self {
            heuristic: Heuristic::Vsids,
            restarts: RestartPolicy::Glucose,
            var_decay: 0.95,
            clause_decay: 0.999,
            phase_saving: true,
            default_phase: false,
            random_decision_freq: 0.0,
            seed: 0x5eed,
            tier1_lbd: 2,
            tier2_lbd: 6,
            reduce_first: 2000,
            reduce_inc: 300,
            inprocessing: true,
            subsumption: true,
            elimination: true,
            vivification: true,
            elim_occ_limit: 16,
            elim_resolvent_limit: 32,
            inprocess_first: 5000,
        }
    }
}

/// Search counters.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SolverStats {
    /// `solve` calls.
    pub solves: u64,
    /// Conflicts.
    pub conflicts: u64,
    /// Decisions (excluding assumptions).
    pub decisions: u64,
    /// Propagated literals.
    pub propagations: u64,
    /// Restarts.
    pub restarts: u64,
    /// Learnt clauses (including units).
    pub learnt_clauses: u64,
    /// Learnt literals after minimisation.
    pub learnt_literals: u64,
    /// Literals removed by minimisation.
    pub minimized_literals: u64,
    /// Database reductions.
    pub reductions: u64,
    /// Learnt clauses deleted by reductions.
    pub reduced_clauses: u64,
    /// Inprocessing rounds.
    pub inprocessings: u64,
    /// Clauses removed by subsumption.
    pub subsumed: u64,
    /// Literals removed by self-subsuming resolution.
    pub strengthened: u64,
    /// Variables eliminated.
    pub eliminated: u64,
    /// Variables brought back from elimination.
    pub reactivated: u64,
    /// Literals removed by vivification.
    pub vivified_literals: u64,
    /// Arena garbage collections.
    pub collections: u64,
}

/// A watch: the clause and a blocking literal. Binary clauses are flagged
/// in the top bit of the clause reference; their blocker is the other
/// literal, so they never touch the arena during propagation.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub(crate) struct Watch {
    pub(crate) blocker: Lit,
    pub(crate) cref: u32,
}

pub(crate) const BIN_FLAG: u32 = 1 << 31;

impl Watch {
    #[inline]
    pub(crate) fn cref(self) -> CRef {
        CRef(self.cref & !BIN_FLAG)
    }

    #[inline]
    pub(crate) fn is_binary(self) -> bool {
        self.cref & BIN_FLAG != 0
    }
}

/// Clauses removed when a variable was eliminated, each with the pivot
/// literal first (for model extension and reactivation).
#[derive(Clone, Debug)]
pub(crate) struct ElimGroup {
    pub(crate) var: Var,
    pub(crate) clauses: Vec<Vec<Lit>>,
    pub(crate) active: bool,
}

pub(crate) enum SearchOutcome {
    Sat,
    Unsat,
    Restart,
    Unknown,
}

pub(crate) const TRUE: i8 = 1;
pub(crate) const FALSE: i8 = -1;
const NO_GROUP: u32 = u32::MAX;

/// A CDCL SAT solver (see the [crate documentation](crate) for the techniques).
///
/// ```
/// use eda_sat::{Solver, SolveResult, Var};
/// let mut s = Solver::new();
/// let (a, b) = (s.new_var(), s.new_var());
/// s.add_clause(&[a.pos(), b.pos()]);
/// s.add_clause(&[a.neg()]);
/// assert_eq!(s.solve(), SolveResult::Sat);
/// assert_eq!(s.value(b.pos()), Some(true));
/// assert_eq!(s.solve_with(&[b.neg()]), SolveResult::Unsat);
/// assert_eq!(s.core(), &[b.neg()]);
/// ```
pub struct Solver {
    pub(crate) cfg: SolverConfig,
    pub(crate) db: ClauseDb,
    pub(crate) clauses: Vec<CRef>,
    pub(crate) learnts: Vec<CRef>,
    pub(crate) watches: Vec<Vec<Watch>>,
    pub(crate) vals: Vec<i8>,
    pub(crate) level: Vec<u32>,
    pub(crate) reason: Vec<CRef>,
    pub(crate) trail: Vec<Lit>,
    pub(crate) trail_lim: Vec<usize>,
    pub(crate) qhead: usize,
    // Decision heuristic state.
    activity: Vec<f64>,
    var_inc: f64,
    step_size: f64,
    heap: VarHeap,
    phase: Vec<bool>,
    assigned_at: Vec<u64>,
    participated: Vec<u32>,
    reasoned: Vec<u32>,
    last_conflict: Vec<u64>,
    chb_mark: usize,
    cla_inc: f32,
    // Analysis scratch.
    pub(crate) seen: Vec<u8>,
    analyze_stack: Vec<Lit>,
    analyze_clear: Vec<Lit>,
    level_stamp: Vec<u64>,
    stamp: u64,
    learnt_buf: Vec<Lit>,
    // Variable status.
    pub(crate) frozen: Vec<u32>,
    pub(crate) eliminated: Vec<bool>,
    pub(crate) elim_stack: Vec<ElimGroup>,
    pub(crate) elim_group_of: Vec<u32>,
    // Status.
    pub(crate) ok: bool,
    assumptions: Vec<Lit>,
    core: Vec<Lit>,
    model: Vec<bool>,
    has_model: bool,
    // Scheduling.
    restarter: Restarter,
    next_reduce: u64,
    reduce_count: u64,
    pub(crate) next_inprocess: u64,
    pub(crate) inprocess_interval: u64,
    pub(crate) preprocessed: bool,
    pub(crate) simp_trail: usize,
    pub(crate) units_logged: usize,
    simp_props: u64,
    pub(crate) vivify_props: u64,
    // Limits.
    conflict_budget: Option<u64>,
    propagation_budget: Option<u64>,
    interrupt: Arc<AtomicBool>,
    pub(crate) proof: Option<Proof>,
    rng: DetRng,
    pub(crate) stats: SolverStats,
}

impl std::fmt::Debug for Solver {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Solver")
            .field("vars", &self.num_vars())
            .field("clauses", &self.clauses.len())
            .field("learnts", &self.learnts.len())
            .field("ok", &self.ok)
            .field("stats", &self.stats)
            .finish_non_exhaustive()
    }
}

impl Default for Solver {
    fn default() -> Self {
        Self::new()
    }
}

impl Solver {
    /// Solver with the default configuration.
    #[must_use]
    pub fn new() -> Self {
        Self::with_config(SolverConfig::default())
    }

    /// Solver with the given configuration.
    #[must_use]
    pub fn with_config(cfg: SolverConfig) -> Self {
        let restarter = Restarter::new(cfg.restarts);
        let rng = DetRng::seed_from_u64(cfg.seed);
        Self {
            next_reduce: cfg.reduce_first,
            next_inprocess: cfg.inprocess_first,
            inprocess_interval: cfg.inprocess_first,
            cfg,
            db: ClauseDb::default(),
            clauses: Vec::new(),
            learnts: Vec::new(),
            watches: Vec::new(),
            vals: Vec::new(),
            level: Vec::new(),
            reason: Vec::new(),
            trail: Vec::new(),
            trail_lim: Vec::new(),
            qhead: 0,
            activity: Vec::new(),
            var_inc: 1.0,
            step_size: 0.4,
            heap: VarHeap::default(),
            phase: Vec::new(),
            assigned_at: Vec::new(),
            participated: Vec::new(),
            reasoned: Vec::new(),
            last_conflict: Vec::new(),
            chb_mark: 0,
            cla_inc: 1.0,
            seen: Vec::new(),
            analyze_stack: Vec::new(),
            analyze_clear: Vec::new(),
            level_stamp: vec![0],
            stamp: 0,
            learnt_buf: Vec::new(),
            frozen: Vec::new(),
            eliminated: Vec::new(),
            elim_stack: Vec::new(),
            elim_group_of: Vec::new(),
            ok: true,
            assumptions: Vec::new(),
            core: Vec::new(),
            model: Vec::new(),
            has_model: false,
            restarter,
            reduce_count: 0,
            preprocessed: false,
            simp_trail: 0,
            units_logged: 0,
            simp_props: 0,
            vivify_props: 0,
            conflict_budget: None,
            propagation_budget: None,
            interrupt: Arc::new(AtomicBool::new(false)),
            proof: None,
            rng,
            stats: SolverStats::default(),
        }
    }

    // ------------------------------------------------------------------
    // Variables and clauses
    // ------------------------------------------------------------------

    /// Number of variables.
    #[must_use]
    pub fn num_vars(&self) -> usize {
        self.level.len()
    }

    /// Creates a fresh variable.
    pub fn new_var(&mut self) -> Var {
        let v = Var::new(self.num_vars() as u32);
        self.ensure_vars(self.num_vars() + 1);
        v
    }

    /// Makes sure variables `0..n` exist.
    ///
    /// # Panics
    /// If `n > MAX_VARS` (2^30); input parsers reject such formulas first.
    pub fn ensure_vars(&mut self, n: usize) {
        let old = self.num_vars();
        if n <= old {
            return;
        }
        assert!(n <= crate::types::MAX_VARS, "too many variables");
        self.vals.resize(2 * n, 0);
        self.watches.resize_with(2 * n, Vec::new);
        self.level.resize(n, 0);
        self.reason.resize(n, CRef::NONE);
        self.activity.resize(n, 0.0);
        self.phase.resize(n, self.cfg.default_phase);
        self.assigned_at.resize(n, 0);
        self.participated.resize(n, 0);
        self.reasoned.resize(n, 0);
        self.last_conflict.resize(n, 0);
        self.seen.resize(n, 0);
        self.level_stamp.resize(n + 1, 0);
        self.frozen.resize(n, 0);
        self.eliminated.resize(n, false);
        self.elim_group_of.resize(n, NO_GROUP);
        self.heap.grow(n);
        for v in old..n {
            self.heap.insert(v as u32, &self.activity);
        }
    }

    /// Number of irredundant clauses (binary and longer; units are kept on
    /// the trail).
    #[must_use]
    pub fn num_clauses(&self) -> usize {
        self.clauses.len()
    }

    /// Number of learnt clauses.
    #[must_use]
    pub fn num_learnts(&self) -> usize {
        self.learnts.len()
    }

    /// `false` once the formula is known to be unsatisfiable (regardless of
    /// assumptions).
    #[must_use]
    pub fn is_ok(&self) -> bool {
        self.ok
    }

    /// Adds a clause. Variables are created on demand. Returns `false` if the
    /// formula became trivially unsatisfiable.
    ///
    /// `O(|clause| log |clause|)` plus root propagation.
    pub fn add_clause(&mut self, lits: &[Lit]) -> bool {
        if !self.ok {
            return false;
        }
        self.has_model = false;
        self.cancel_until(0);
        if let Some(m) = lits.iter().map(|l| l.var().index() + 1).max() {
            self.ensure_vars(m);
        }
        if lits.iter().any(|l| self.eliminated[l.var().index()]) {
            self.restore(lits);
        }
        self.add_clause_internal(lits, false)
    }

    /// Adds a clause that is part of the problem (or re-added from the
    /// elimination stack when `log_add`). Assumes level 0.
    pub(crate) fn add_clause_internal(&mut self, lits: &[Lit], log_add: bool) -> bool {
        if !self.ok {
            return false;
        }
        let mut c: Vec<Lit> = lits.to_vec();
        if log_add && let Some(p) = &mut self.proof {
            p.add(&c);
        }
        c.sort_unstable();
        c.dedup();
        if c.windows(2).any(|w| w[0] == !w[1]) || c.iter().any(|&l| self.lit_value(l) == TRUE) {
            return true;
        }
        let before = c.len();
        c.retain(|&l| self.lit_value(l) != FALSE);
        if c.len() < before
            && let Some(p) = &mut self.proof
        {
            p.add(&c);
            p.delete(lits);
        }
        match c.len() {
            0 => {
                self.ok = false;
                if c.len() == before
                    && let Some(p) = &mut self.proof
                {
                    p.add(&[]);
                }
                false
            }
            1 => {
                self.assign(c[0], CRef::NONE);
                if self.propagate().is_some() {
                    self.ok = false;
                    if let Some(p) = &mut self.proof {
                        p.add(&[]);
                    }
                }
                self.ok
            }
            _ => {
                let cr = self.db.alloc(&c, false, 0);
                self.clauses.push(cr);
                self.attach(cr);
                true
            }
        }
    }

    /// Prevents `v` from being eliminated (counted: call [`Self::melt`]
    /// as often to undo). Freezing an eliminated variable reactivates it.
    pub fn freeze(&mut self, v: Var) {
        self.ensure_vars(v.index() + 1);
        self.frozen[v.index()] += 1;
        if self.eliminated[v.index()] {
            self.cancel_until(0);
            self.restore(&[v.pos()]);
        }
    }

    /// Undoes one [`Self::freeze`].
    pub fn melt(&mut self, v: Var) {
        if let Some(f) = self.frozen.get_mut(v.index()) {
            *f = f.saturating_sub(1);
        }
    }

    /// `true` if `v` is currently eliminated.
    #[must_use]
    pub fn is_eliminated(&self, v: Var) -> bool {
        self.eliminated.get(v.index()).copied().unwrap_or(false)
    }

    /// Enables DRAT proof logging. Must be called before adding clauses for
    /// the proof to be checkable against the input formula.
    pub fn set_proof(&mut self, proof: Proof) {
        self.proof = Some(proof);
    }

    /// Detaches and returns the proof (flush it before dropping).
    pub fn take_proof(&mut self) -> Option<Proof> {
        self.proof.take()
    }

    /// Limits the number of conflicts of the next `solve` calls (`None`
    /// removes the limit). Exhausting it yields [`SolveResult::Unknown`].
    pub fn set_conflict_limit(&mut self, limit: Option<u64>) {
        self.conflict_budget = limit;
    }

    /// Limits the number of propagations of the next `solve` calls.
    pub fn set_propagation_limit(&mut self, limit: Option<u64>) {
        self.propagation_budget = limit;
    }

    /// A flag that makes the running `solve` return
    /// [`SolveResult::Unknown`] when set (checked once per conflict and
    /// restart). The solver clears it at the start of each call.
    #[must_use]
    pub fn interrupt_handle(&self) -> Arc<AtomicBool> {
        Arc::clone(&self.interrupt)
    }

    /// Counters.
    #[must_use]
    pub fn stats(&self) -> &SolverStats {
        &self.stats
    }

    /// Configuration.
    #[must_use]
    pub fn config(&self) -> &SolverConfig {
        &self.cfg
    }

    // ------------------------------------------------------------------
    // Results
    // ------------------------------------------------------------------

    /// Value of `lit` in the model of the last satisfiable `solve`
    /// (`None` if there is none or the variable is unknown).
    #[must_use]
    pub fn value(&self, lit: Lit) -> Option<bool> {
        if !self.has_model {
            return None;
        }
        self.model
            .get(lit.var().index())
            .map(|&b| b != lit.is_negated())
    }

    /// The full model of the last satisfiable call (`model[v]`).
    #[must_use]
    pub fn model(&self) -> Option<&[bool]> {
        self.has_model.then_some(&self.model[..])
    }

    /// Root-level value of `lit` (implied by the formula alone).
    #[must_use]
    pub fn fixed(&self, lit: Lit) -> Option<bool> {
        let v = lit.var().index();
        if v >= self.num_vars() || self.level[v] != 0 {
            return None;
        }
        match self.vals[lit.index()] {
            TRUE => Some(true),
            FALSE => Some(false),
            _ => None,
        }
    }

    /// After an unsatisfiable `solve_with`: the subset of assumptions used
    /// in the refutation (empty if the formula itself is unsatisfiable).
    #[must_use]
    pub fn core(&self) -> &[Lit] {
        &self.core
    }

    /// `true` if assumption `lit` is part of the last core.
    #[must_use]
    pub fn failed(&self, lit: Lit) -> bool {
        self.core.contains(&lit)
    }

    // ------------------------------------------------------------------
    // Solving
    // ------------------------------------------------------------------

    /// Solves the formula.
    pub fn solve(&mut self) -> SolveResult {
        self.solve_with(&[])
    }

    /// Solves under the given assumptions (temporary unit literals).
    pub fn solve_with(&mut self, assumptions: &[Lit]) -> SolveResult {
        self.stats.solves += 1;
        self.core.clear();
        self.has_model = false;
        self.interrupt.store(false, Ordering::Relaxed);
        if !self.ok {
            return SolveResult::Unsat;
        }
        self.cancel_until(0);
        if let Some(m) = assumptions.iter().map(|l| l.var().index() + 1).max() {
            self.ensure_vars(m);
        }
        if assumptions.iter().any(|l| self.eliminated[l.var().index()]) {
            self.restore(assumptions);
            if !self.ok {
                return SolveResult::Unsat;
            }
        }
        self.assumptions.clear();
        self.assumptions.extend_from_slice(assumptions);
        for a in assumptions {
            self.frozen[a.var().index()] += 1;
        }
        let conflict_stop = self
            .conflict_budget
            .map(|b| self.stats.conflicts.saturating_add(b));
        let prop_stop = self
            .propagation_budget
            .map(|b| self.stats.propagations.saturating_add(b));

        let mut result = SolveResult::Unknown;
        if self.cfg.inprocessing && !self.preprocessed {
            self.preprocessed = true;
            if !self.inprocess() {
                result = SolveResult::Unsat;
            }
        }
        if result == SolveResult::Unknown {
            result = loop {
                match self.search(conflict_stop, prop_stop) {
                    SearchOutcome::Sat => break SolveResult::Sat,
                    SearchOutcome::Unsat => break SolveResult::Unsat,
                    SearchOutcome::Unknown => break SolveResult::Unknown,
                    SearchOutcome::Restart => {
                        self.stats.restarts += 1;
                        if self.cfg.inprocessing && self.stats.conflicts >= self.next_inprocess {
                            self.inprocess_interval = self.inprocess_interval.saturating_mul(3) / 2;
                            self.next_inprocess = self.stats.conflicts + self.inprocess_interval;
                            if !self.inprocess() {
                                break SolveResult::Unsat;
                            }
                        }
                    }
                }
            };
        }
        if result == SolveResult::Sat {
            self.extract_model();
        }
        for a in assumptions {
            self.frozen[a.var().index()] -= 1;
        }
        self.assumptions.clear();
        self.cancel_until(0);
        if let Some(p) = &mut self.proof
            && let Err(e) = p.flush()
        {
            tracing::warn!(error = %e, "proof output failed");
        }
        result
    }

    fn extract_model(&mut self) {
        let n = self.num_vars();
        self.model.clear();
        self.model.extend((0..n).map(|v| match self.vals[2 * v] {
            TRUE => true,
            FALSE => false,
            _ => self.phase[v],
        }));
        for g in self.elim_stack.iter().rev() {
            if !g.active {
                continue;
            }
            for c in &g.clauses {
                let sat = c
                    .iter()
                    .any(|l| self.model[l.var().index()] != l.is_negated());
                if !sat {
                    let p = c[0];
                    self.model[p.var().index()] = !p.is_negated();
                }
            }
        }
        self.has_model = true;
    }

    // ------------------------------------------------------------------
    // Assignment and propagation
    // ------------------------------------------------------------------

    #[inline]
    pub(crate) fn lit_value(&self, l: Lit) -> i8 {
        self.vals[l.index()]
    }

    #[inline]
    pub(crate) fn decision_level(&self) -> usize {
        self.trail_lim.len()
    }

    #[inline]
    pub(crate) fn new_decision_level(&mut self) {
        self.trail_lim.push(self.trail.len());
    }

    #[inline]
    pub(crate) fn assign(&mut self, l: Lit, reason: CRef) {
        let v = l.var().index();
        self.vals[l.index()] = TRUE;
        self.vals[(!l).index()] = FALSE;
        self.level[v] = self.trail_lim.len() as u32;
        self.reason[v] = reason;
        self.trail.push(l);
        if self.cfg.heuristic == Heuristic::Lrb {
            self.assigned_at[v] = self.stats.conflicts;
            self.participated[v] = 0;
            self.reasoned[v] = 0;
        }
    }

    pub(crate) fn cancel_until(&mut self, lvl: usize) {
        if self.decision_level() <= lvl {
            return;
        }
        let start = self.trail_lim[lvl];
        let lrb = self.cfg.heuristic == Heuristic::Lrb;
        for i in (start..self.trail.len()).rev() {
            let l = self.trail[i];
            let v = l.var().index();
            self.vals[l.index()] = 0;
            self.vals[(!l).index()] = 0;
            if self.cfg.phase_saving {
                self.phase[v] = !l.is_negated();
            }
            if lrb {
                let interval = self.stats.conflicts - self.assigned_at[v];
                if interval > 0 {
                    let r = f64::from(self.participated[v]) / interval as f64;
                    let rsr = f64::from(self.reasoned[v]) / interval as f64;
                    self.activity[v] =
                        (1.0 - self.step_size) * self.activity[v] + self.step_size * (r + rsr);
                    self.heap.update(v as u32, &self.activity);
                }
            }
            if !self.eliminated[v] {
                self.heap.insert(v as u32, &self.activity);
            }
        }
        self.qhead = start;
        self.trail.truncate(start);
        self.trail_lim.truncate(lvl);
        self.chb_mark = self.chb_mark.min(start);
    }

    pub(crate) fn attach(&mut self, cr: CRef) {
        let lits = self.db.lits(cr);
        debug_assert!(lits.len() >= 2);
        let (a, b) = (lits[0], lits[1]);
        let flag = if lits.len() == 2 { BIN_FLAG } else { 0 };
        self.watches[(!a).index()].push(Watch {
            blocker: b,
            cref: cr.0 | flag,
        });
        self.watches[(!b).index()].push(Watch {
            blocker: a,
            cref: cr.0 | flag,
        });
    }

    pub(crate) fn detach(&mut self, cr: CRef) {
        let lits = self.db.lits(cr);
        let (a, b) = (lits[0], lits[1]);
        for l in [a, b] {
            let ws = &mut self.watches[(!l).index()];
            if let Some(i) = ws.iter().position(|w| w.cref() == cr) {
                ws.swap_remove(i);
            }
        }
    }

    /// Unit propagation from `qhead`. Returns the conflicting clause or
    /// [`CRef::NONE`]. `O(visited watches)`.
    pub(crate) fn propagate(&mut self) -> CRef {
        let mut confl = CRef::NONE;
        let start = self.qhead;
        while self.qhead < self.trail.len() {
            let p = self.trail[self.qhead];
            self.qhead += 1;
            let false_lit = !p;
            let mut ws = std::mem::take(&mut self.watches[p.index()]);
            let n = ws.len();
            let mut i = 0;
            let mut j = 0;
            while i < n {
                let w = ws[i];
                i += 1;
                let bv = self.vals[w.blocker.index()];
                if bv == TRUE {
                    ws[j] = w;
                    j += 1;
                    continue;
                }
                if w.is_binary() {
                    ws[j] = w;
                    j += 1;
                    if bv == FALSE {
                        confl = w.cref();
                        break;
                    }
                    self.assign(w.blocker, w.cref());
                    continue;
                }
                let cr = w.cref();
                let lits = self.db.lits_mut(cr);
                if lits[0] == false_lit {
                    lits.swap(0, 1);
                }
                let first = lits[0];
                let nw = Watch {
                    blocker: first,
                    cref: w.cref,
                };
                if first != w.blocker && self.vals[first.index()] == TRUE {
                    ws[j] = nw;
                    j += 1;
                    continue;
                }
                let mut found = false;
                for k in 2..lits.len() {
                    if self.vals[lits[k].index()] != FALSE {
                        lits.swap(1, k);
                        let nl = lits[1];
                        self.watches[(!nl).index()].push(nw);
                        found = true;
                        break;
                    }
                }
                if found {
                    continue;
                }
                ws[j] = nw;
                j += 1;
                if self.vals[first.index()] == FALSE {
                    confl = cr;
                    break;
                }
                self.assign(first, cr);
            }
            if confl.is_some() {
                while i < n {
                    ws[j] = ws[i];
                    i += 1;
                    j += 1;
                }
                self.qhead = self.trail.len();
            }
            ws.truncate(j);
            debug_assert!(self.watches[p.index()].is_empty());
            self.watches[p.index()] = ws;
            if confl.is_some() {
                break;
            }
        }
        self.stats.propagations += (self.qhead - start) as u64;
        confl
    }

    // ------------------------------------------------------------------
    // Heuristics
    // ------------------------------------------------------------------

    #[inline]
    fn bump_var(&mut self, v: usize) {
        match self.cfg.heuristic {
            Heuristic::Vsids => {
                self.activity[v] += self.var_inc;
                if self.activity[v] > 1e100 {
                    for a in &mut self.activity {
                        *a *= 1e-100;
                    }
                    self.var_inc *= 1e-100;
                }
                self.heap.increased(v as u32, &self.activity);
            }
            Heuristic::Lrb => self.participated[v] += 1,
            Heuristic::Chb => self.last_conflict[v] = self.stats.conflicts,
        }
    }

    fn bump_clause(&mut self, cr: CRef) {
        let a = self.db.activity(cr) + self.cla_inc;
        self.db.set_activity(cr, a);
        if a > 1e20 {
            for &c in &self.learnts {
                let x = self.db.activity(c) * 1e-20;
                self.db.set_activity(c, x);
            }
            self.cla_inc *= 1e-20;
        }
    }

    fn chb_reward(&mut self, conflict: bool) {
        if self.cfg.heuristic != Heuristic::Chb {
            return;
        }
        let mult = if conflict { 1.0 } else { 0.9 };
        for i in self.chb_mark..self.trail.len() {
            let v = self.trail[i].var().index();
            let reward = mult / ((self.stats.conflicts - self.last_conflict[v]) as f64 + 1.0);
            self.activity[v] = (1.0 - self.step_size) * self.activity[v] + self.step_size * reward;
            self.heap.update(v as u32, &self.activity);
        }
        self.chb_mark = self.trail.len();
    }

    fn pick_branch(&mut self) -> Option<Lit> {
        if self.cfg.random_decision_freq > 0.0
            && !self.heap.is_empty()
            && self.rng.chance(self.cfg.random_decision_freq)
        {
            let v = self.rng.below_usize(self.num_vars());
            if self.vals[2 * v] == 0 && !self.eliminated[v] {
                return Some(Var::new(v as u32).lit(self.phase[v]));
            }
        }
        loop {
            let v = self.heap.pop(&self.activity)? as usize;
            if self.vals[2 * v] == 0 && !self.eliminated[v] {
                return Some(Var::new(v as u32).lit(self.phase[v]));
            }
        }
    }

    // ------------------------------------------------------------------
    // Conflict analysis
    // ------------------------------------------------------------------

    fn compute_lbd(&mut self, lits_of: CRef) -> u32 {
        self.stamp += 1;
        let mut n = 0;
        for k in 0..self.db.len(lits_of) {
            let l = self.db.lits(lits_of)[k];
            let lv = self.level[l.var().index()] as usize;
            if self.level_stamp[lv] != self.stamp {
                self.level_stamp[lv] = self.stamp;
                n += 1;
            }
        }
        n
    }

    fn lbd_of_buf(&mut self) -> u32 {
        self.stamp += 1;
        let mut n = 0;
        for &l in &self.learnt_buf {
            let lv = self.level[l.var().index()] as usize;
            if self.level_stamp[lv] != self.stamp {
                self.level_stamp[lv] = self.stamp;
                n += 1;
            }
        }
        n
    }

    /// First-UIP analysis; leaves the learnt clause in `learnt_buf` with the
    /// asserting literal first and a literal of the backjump level second.
    /// Returns `(backjump level, lbd)`.
    fn analyze(&mut self, mut cr: CRef) -> (usize, u32) {
        let dl = self.decision_level() as u32;
        let mut learnt = std::mem::take(&mut self.learnt_buf);
        learnt.clear();
        learnt.push(Lit::from_code(0));
        let mut path = 0u32;
        let mut p: Option<Lit> = None;
        let mut idx = self.trail.len();
        loop {
            if self.db.is_learnt(cr) {
                self.bump_clause(cr);
                if self.db.tier(cr) != Tier::Core {
                    let lbd = self.compute_lbd(cr);
                    if lbd < self.db.lbd(cr) {
                        self.db.set_lbd(cr, lbd);
                        if lbd <= self.cfg.tier1_lbd {
                            self.db.set_tier(cr, Tier::Core);
                        } else if lbd <= self.cfg.tier2_lbd {
                            self.db.set_tier(cr, Tier::Tier2);
                        }
                    }
                }
                self.db.set_used(cr, true);
            }
            for k in 0..self.db.len(cr) {
                let q = self.db.lits(cr)[k];
                if Some(q) == p {
                    continue;
                }
                let v = q.var().index();
                if self.seen[v] == 0 && self.level[v] > 0 {
                    self.seen[v] = 1;
                    self.bump_var(v);
                    if self.level[v] >= dl {
                        path += 1;
                    } else {
                        learnt.push(q);
                    }
                }
            }
            loop {
                idx -= 1;
                if self.seen[self.trail[idx].var().index()] != 0 {
                    break;
                }
            }
            let pl = self.trail[idx];
            let v = pl.var().index();
            p = Some(pl);
            cr = self.reason[v];
            self.seen[v] = 0;
            path -= 1;
            if path == 0 {
                break;
            }
        }
        if let Some(pl) = p {
            learnt[0] = !pl;
        }

        // Recursive minimisation.
        self.analyze_clear.clear();
        self.analyze_clear.extend_from_slice(&learnt);
        let mut abstract_levels = 0u32;
        for &l in &learnt[1..] {
            abstract_levels |= 1 << (self.level[l.var().index()] & 31);
        }
        let before = learnt.len();
        let mut j = 1;
        for i in 1..learnt.len() {
            let l = learnt[i];
            if self.reason[l.var().index()].is_none() || !self.lit_redundant(l, abstract_levels) {
                learnt[j] = l;
                j += 1;
            }
        }
        learnt.truncate(j);
        self.stats.minimized_literals += (before - j) as u64;

        // LRB reason-side rate.
        if self.cfg.heuristic == Heuristic::Lrb {
            for &l in &learnt {
                let r = self.reason[l.var().index()];
                if r.is_some() {
                    for k in 0..self.db.len(r) {
                        let q = self.db.lits(r)[k];
                        let v = q.var().index();
                        if self.seen[v] == 0 {
                            self.reasoned[v] += 1;
                        }
                    }
                }
            }
        }
        for i in 0..self.analyze_clear.len() {
            let v = self.analyze_clear[i].var().index();
            self.seen[v] = 0;
        }

        let bt = if learnt.len() == 1 {
            0
        } else {
            let mut mi = 1;
            for i in 2..learnt.len() {
                if self.level[learnt[i].var().index()] > self.level[learnt[mi].var().index()] {
                    mi = i;
                }
            }
            learnt.swap(1, mi);
            self.level[learnt[1].var().index()] as usize
        };
        self.learnt_buf = learnt;
        let lbd = self.lbd_of_buf();
        (bt, lbd)
    }

    fn lit_redundant(&mut self, p: Lit, abstract_levels: u32) -> bool {
        self.analyze_stack.clear();
        self.analyze_stack.push(p);
        let top = self.analyze_clear.len();
        while let Some(q) = self.analyze_stack.pop() {
            let cr = self.reason[q.var().index()];
            for k in 0..self.db.len(cr) {
                let l = self.db.lits(cr)[k];
                let v = l.var().index();
                if v == q.var().index() || self.seen[v] != 0 || self.level[v] == 0 {
                    continue;
                }
                if self.reason[v].is_some() && (1 << (self.level[v] & 31)) & abstract_levels != 0 {
                    self.seen[v] = 1;
                    self.analyze_stack.push(l);
                    self.analyze_clear.push(l);
                } else {
                    for i in top..self.analyze_clear.len() {
                        let u = self.analyze_clear[i].var().index();
                        self.seen[u] = 0;
                    }
                    self.analyze_clear.truncate(top);
                    return false;
                }
            }
        }
        true
    }

    /// Computes the set of assumptions responsible for `p` (an assumption
    /// found false) into `core`.
    fn analyze_final(&mut self, p: Lit) {
        self.core.clear();
        self.core.push(p);
        let pv = p.var().index();
        if self.level[pv] == 0 {
            return;
        }
        self.seen[pv] = 1;
        let start = self.trail_lim[0];
        for i in (start..self.trail.len()).rev() {
            let l = self.trail[i];
            let v = l.var().index();
            if self.seen[v] == 0 {
                continue;
            }
            let r = self.reason[v];
            if r.is_none() {
                // A decision below the conflict level is an assumption
                // (possibly the complement of `p` itself).
                self.core.push(l);
            } else {
                for k in 0..self.db.len(r) {
                    let q = self.db.lits(r)[k];
                    let u = q.var().index();
                    if u != v && self.level[u] > 0 {
                        self.seen[u] = 1;
                    }
                }
            }
            self.seen[v] = 0;
        }
        self.seen[pv] = 0;
    }

    // ------------------------------------------------------------------
    // Search
    // ------------------------------------------------------------------

    fn search(&mut self, conflict_stop: Option<u64>, prop_stop: Option<u64>) -> SearchOutcome {
        loop {
            let confl = self.propagate();
            if confl.is_some() {
                self.stats.conflicts += 1;
                if self.decision_level() == 0 {
                    self.ok = false;
                    if let Some(p) = &mut self.proof {
                        p.add(&[]);
                    }
                    return SearchOutcome::Unsat;
                }
                let trail_len = self.trail.len();
                let (bt, lbd) = self.analyze(confl);
                self.chb_reward(true);
                self.cancel_until(bt);
                self.chb_mark = self.trail.len();
                self.learn(lbd);
                self.restarter
                    .on_conflict(lbd, trail_len, self.stats.conflicts);
                self.var_inc /= self.cfg.var_decay;
                self.cla_inc /= self.cfg.clause_decay as f32;
                if self.step_size > 0.06 {
                    self.step_size -= 1e-6;
                }
                if conflict_stop.is_some_and(|s| self.stats.conflicts >= s)
                    || self.interrupt.load(Ordering::Relaxed)
                {
                    self.cancel_until(0);
                    return SearchOutcome::Unknown;
                }
            } else {
                self.chb_reward(false);
                if prop_stop.is_some_and(|s| self.stats.propagations >= s) {
                    self.cancel_until(0);
                    return SearchOutcome::Unknown;
                }
                if self.restarter.should_restart() {
                    self.restarter.restarted();
                    self.cancel_until(0);
                    return SearchOutcome::Restart;
                }
                if self.decision_level() == 0
                    && self.trail.len() > self.simp_trail
                    && self.stats.propagations >= self.simp_props
                {
                    self.simplify_root();
                    self.simp_props = self.stats.propagations + 2 * self.db.size() as u64;
                }
                if self.stats.conflicts >= self.next_reduce {
                    self.reduce_count += 1;
                    self.next_reduce = self.stats.conflicts
                        + self.cfg.reduce_first
                        + self.reduce_count * self.cfg.reduce_inc;
                    self.reduce_db();
                }
                let mut next = None;
                while self.decision_level() < self.assumptions.len() {
                    let a = self.assumptions[self.decision_level()];
                    match self.lit_value(a) {
                        TRUE => self.new_decision_level(),
                        FALSE => {
                            self.analyze_final(a);
                            return SearchOutcome::Unsat;
                        }
                        _ => {
                            next = Some(a);
                            break;
                        }
                    }
                }
                let next = if let Some(a) = next {
                    a
                } else {
                    self.stats.decisions += 1;
                    let Some(l) = self.pick_branch() else {
                        return SearchOutcome::Sat;
                    };
                    l
                };
                self.new_decision_level();
                self.chb_mark = self.trail.len();
                self.assign(next, CRef::NONE);
            }
        }
    }

    fn learn(&mut self, lbd: u32) {
        let learnt = std::mem::take(&mut self.learnt_buf);
        self.stats.learnt_clauses += 1;
        self.stats.learnt_literals += learnt.len() as u64;
        if let Some(p) = &mut self.proof {
            p.add(&learnt);
        }
        if learnt.len() == 1 {
            self.assign(learnt[0], CRef::NONE);
        } else {
            let cr = self.db.alloc(&learnt, true, lbd);
            if lbd <= self.cfg.tier1_lbd {
                self.db.set_tier(cr, Tier::Core);
            } else if lbd <= self.cfg.tier2_lbd {
                self.db.set_tier(cr, Tier::Tier2);
            }
            self.learnts.push(cr);
            self.attach(cr);
            self.bump_clause(cr);
            self.assign(learnt[0], cr);
        }
        self.learnt_buf = learnt;
    }

    // ------------------------------------------------------------------
    // Clause database maintenance
    // ------------------------------------------------------------------

    pub(crate) fn is_locked(&self, cr: CRef) -> bool {
        let lits = self.db.lits(cr);
        lits.iter()
            .take(2)
            .any(|&l| self.lit_value(l) == TRUE && self.reason[l.var().index()] == cr)
    }

    pub(crate) fn delete_clause(&mut self, cr: CRef) {
        if self.db.is_deleted(cr) {
            return;
        }
        if let Some(p) = &mut self.proof {
            p.delete(self.db.lits(cr));
        }
        self.db.free(cr);
    }

    /// Halves the local tier by activity; demotes unused tier-2 clauses.
    fn reduce_db(&mut self) {
        self.stats.reductions += 1;
        let mut cands = Vec::new();
        for i in 0..self.learnts.len() {
            let cr = self.learnts[i];
            if self.db.is_deleted(cr) {
                continue;
            }
            match self.db.tier(cr) {
                Tier::Core => {}
                Tier::Tier2 => {
                    if !self.db.is_used(cr) {
                        self.db.set_tier(cr, Tier::Local);
                    }
                }
                Tier::Local => {
                    if !self.is_locked(cr) && !self.db.is_used(cr) {
                        cands.push(cr);
                    }
                }
            }
            self.db.set_used(cr, false);
        }
        cands.sort_by(|&a, &b| {
            self.db
                .lbd(b)
                .cmp(&self.db.lbd(a))
                .then(self.db.activity(a).total_cmp(&self.db.activity(b)))
        });
        let k = cands.len() / 2;
        for &cr in &cands[..k] {
            self.delete_clause(cr);
        }
        self.stats.reduced_clauses += k as u64;
        self.purge_deleted();
    }

    /// Removes deleted clauses from the clause lists and watch lists, and
    /// collects garbage if worthwhile.
    pub(crate) fn purge_deleted(&mut self) {
        let db = &self.db;
        self.learnts.retain(|&c| !db.is_deleted(c));
        self.clauses.retain(|&c| !db.is_deleted(c));
        for ws in &mut self.watches {
            ws.retain(|w| !db.is_deleted(w.cref()));
        }
        if self.db.wasted() > self.db.size() / 4 && self.db.wasted() > 1 << 14 {
            self.collect_garbage();
        }
    }

    fn collect_garbage(&mut self) {
        self.stats.collections += 1;
        let roots: Vec<CRef> = self
            .clauses
            .iter()
            .chain(self.learnts.iter())
            .copied()
            .collect();
        let reloc: Relocation = self.db.collect(roots.into_iter());
        let fwd = |c: CRef| reloc.get(c);
        self.clauses = self.clauses.iter().filter_map(|&c| fwd(c)).collect();
        self.learnts = self.learnts.iter().filter_map(|&c| fwd(c)).collect();
        for ws in &mut self.watches {
            ws.retain_mut(|w| match fwd(w.cref()) {
                Some(n) => {
                    w.cref = n.0 | (w.cref & BIN_FLAG);
                    true
                }
                None => false,
            });
        }
        for &l in &self.trail {
            let v = l.var().index();
            self.reason[v] = fwd(self.reason[v]).unwrap_or(CRef::NONE);
        }
    }

    /// Root-level simplification: logs derived units, forgets root reasons
    /// and removes satisfied clauses.
    pub(crate) fn simplify_root(&mut self) {
        debug_assert_eq!(self.decision_level(), 0);
        self.log_root_units();
        for &l in &self.trail {
            self.reason[l.var().index()] = CRef::NONE;
        }
        for i in 0..self.clauses.len() + self.learnts.len() {
            let cr = if i < self.clauses.len() {
                self.clauses[i]
            } else {
                self.learnts[i - self.clauses.len()]
            };
            if !self.db.is_deleted(cr)
                && self.db.lits(cr).iter().any(|&l| self.lit_value(l) == TRUE)
            {
                self.delete_clause(cr);
            }
        }
        self.purge_deleted();
        self.simp_trail = self.trail.len();
    }

    /// Writes root-level units derived by propagation to the proof so that
    /// their reasons may be deleted.
    pub(crate) fn log_root_units(&mut self) {
        if let Some(p) = &mut self.proof {
            let end = if self.trail_lim.is_empty() {
                self.trail.len()
            } else {
                self.trail_lim[0]
            };
            for i in self.units_logged..end {
                let l = self.trail[i];
                if self.reason[l.var().index()].is_some() {
                    p.add(&[l]);
                }
            }
        }
        self.units_logged = if self.trail_lim.is_empty() {
            self.trail.len()
        } else {
            self.trail_lim[0]
        };
    }

    // ------------------------------------------------------------------
    // Elimination bookkeeping (algorithms in `inprocess`)
    // ------------------------------------------------------------------

    pub(crate) fn push_elim_group(&mut self, g: ElimGroup) {
        let v = g.var.index();
        self.eliminated[v] = true;
        self.elim_group_of[v] = self.elim_stack.len() as u32;
        self.elim_stack.push(g);
    }

    /// Reactivates every eliminated variable of `lits` (and, transitively,
    /// those occurring in their stored clauses), re-adding the clauses in
    /// reverse elimination order so each step is RAT on its pivot.
    pub(crate) fn restore(&mut self, lits: &[Lit]) {
        let mut groups: Vec<u32> = Vec::new();
        let mut work: Vec<usize> = lits.iter().map(|l| l.var().index()).collect();
        while let Some(v) = work.pop() {
            if !self.eliminated[v] {
                continue;
            }
            let gi = self.elim_group_of[v];
            if gi == NO_GROUP || !self.elim_stack[gi as usize].active {
                continue;
            }
            self.eliminated[v] = false;
            self.elim_stack[gi as usize].active = false;
            groups.push(gi);
            for c in &self.elim_stack[gi as usize].clauses {
                work.extend(c.iter().map(|l| l.var().index()));
            }
        }
        groups.sort_unstable_by(|a, b| b.cmp(a));
        for &gi in &groups {
            let v = self.elim_stack[gi as usize].var.index();
            self.elim_group_of[v] = NO_GROUP;
            self.heap.insert(v as u32, &self.activity);
            self.stats.reactivated += 1;
        }
        for gi in groups {
            let clauses = std::mem::take(&mut self.elim_stack[gi as usize].clauses);
            for c in clauses {
                if !self.add_clause_internal(&c, true) {
                    return;
                }
            }
        }
        while self.elim_stack.last().is_some_and(|g| !g.active) {
            self.elim_stack.pop();
        }
    }
}
