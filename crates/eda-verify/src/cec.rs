//! Combinational equivalence checking by SAT sweeping (functional reduction,
//! "FRAIG").
//!
//! Algorithm (Kuehlmann & Krohm, DAC 1997; Mishchenko, Chatterjee, Jiang &
//! Brayton, "FRAIGs", 2005; Mishchenko et al., "Improvements to
//! combinational equivalence checking", ICCAD 2006):
//!
//! 1. Random simulation partitions nodes into candidate equivalence classes
//!    (up to complementation; the constant forms a class too).
//! 2. Nodes are rebuilt in topological order into a fresh, structurally
//!    hashed graph. Each node is compared with its class representative by
//!    incremental SAT on the lazily Tseitin-encoded new graph.
//!    *Proved* pairs are merged (the node maps to the representative, so all
//!    downstream logic is rebuilt on top of the merge and structural hashing
//!    finds further matches); *disproved* pairs yield a counterexample that
//!    is simulated together with its 63 distance-1 neighbours to refine all
//!    classes at once; queries hitting the conflict limit are left unmerged.
//! 3. For CEC the compared points (outputs, next-state functions) of the
//!    two designs are then either identical literals, or checked by a final
//!    SAT call; any counterexample is validated by simulating both designs.
//!
//! Complexity: `O(n · w)` simulation, one or two SAT calls per candidate
//! node, `O(n)` per refinement. Memory `O(n · w)`.

use eda_core::DetRng;
use eda_core::hash::FxHashMap;
use eda_ir::analysis::topo_order;
use eda_ir::sim::{Patterns, simulate};
use eda_ir::{Aig, AigLit, AigNode, LatchId, NodeKind, OutputId};
use eda_sat::{SatBackend, SolveResult, Solver, SolverConfig};

use crate::VerifyError;
use crate::encode::Encoder;
use crate::miter::joint;

const NONE: u32 = u32::MAX;

/// Options of SAT sweeping.
#[derive(Clone, Debug)]
pub struct FraigOptions {
    /// 64-bit words of random simulation for the initial classes.
    pub sim_words: usize,
    /// Seed for simulation and refinement patterns.
    pub seed: u64,
    /// Conflict limit per equivalence query (`None` = unlimited).
    pub conflict_limit: Option<u64>,
    /// How often a node is re-checked against a new representative after
    /// its class was refined.
    pub max_retries: usize,
}

impl Default for FraigOptions {
    fn default() -> Self {
        Self {
            sim_words: 16,
            seed: 0x00f1_a1c5,
            conflict_limit: Some(1000),
            max_retries: 2,
        }
    }
}

/// Sweeping statistics.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FraigStats {
    /// Candidate classes after the initial simulation (≥ 2 members).
    pub initial_classes: usize,
    /// SAT calls.
    pub sat_calls: u64,
    /// Pairs proved equivalent by SAT.
    pub proved: u64,
    /// Pairs merged by structural hashing alone.
    pub structural: u64,
    /// Pairs disproved (each gives a refinement).
    pub disproved: u64,
    /// Pairs left open at the conflict limit.
    pub undecided: u64,
}

/// Result of [`fraig`].
#[derive(Clone, Debug)]
pub struct FraigResult {
    /// The functionally reduced graph (compacted).
    pub aig: Aig,
    /// Old node → new literal (`INVALID` for nodes that disappeared).
    pub map: Vec<AigLit>,
    /// Statistics.
    pub stats: FraigStats,
}

/// Outcome of one equivalence query.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Query {
    Proved,
    Disproved(Vec<bool>),
    Unknown,
}

pub(crate) struct Sweeper<'a, S: SatBackend> {
    old: &'a Aig,
    new: Aig,
    map: Vec<AigLit>,
    enc: Encoder,
    solver: S,
    class_of: Vec<u32>,
    classes: Vec<Vec<AigNode>>,
    phase: Vec<bool>,
    opts: FraigOptions,
    rng: DetRng,
    stats: FraigStats,
}

impl<'a, S: SatBackend> Sweeper<'a, S> {
    pub(crate) fn new(old: &'a Aig, solver: S, opts: &FraigOptions) -> Result<Self, VerifyError> {
        let n = old.num_nodes();
        let mut sw = Self {
            old,
            new: Aig::new(),
            map: vec![AigLit::INVALID; n],
            enc: Encoder::new(),
            solver,
            class_of: vec![NONE; n],
            classes: Vec::new(),
            phase: vec![false; n],
            opts: opts.clone(),
            rng: DetRng::seed_from_u64(opts.seed ^ 0x5eed),
            stats: FraigStats::default(),
        };
        sw.initial_classes()?;
        Ok(sw)
    }

    fn order(&self) -> Vec<AigNode> {
        let mut v = vec![AigNode::CONST0];
        v.extend_from_slice(self.old.inputs());
        v.extend(self.old.latches().iter().map(|l| l.node));
        v.extend(topo_order(self.old));
        v
    }

    fn initial_classes(&mut self) -> Result<(), VerifyError> {
        let words = self.opts.sim_words.max(1);
        let pats = Patterns::random_for(self.old, words, self.opts.seed);
        let sim = simulate(self.old, &pats)?;
        let mut by_key: FxHashMap<Vec<u64>, u32> = FxHashMap::default();
        let mut key = Vec::with_capacity(words);
        for n in self.order() {
            let ph = sim.word(n, 0) & 1 == 1;
            self.phase[n.index()] = ph;
            key.clear();
            key.extend((0..words).map(|w| sim.word(n, w) ^ if ph { u64::MAX } else { 0 }));
            let next = self.classes.len() as u32;
            let c = *by_key.entry(key.clone()).or_insert(next);
            if c == next {
                self.classes.push(Vec::new());
            }
            self.classes[c as usize].push(n);
            self.class_of[n.index()] = c;
        }
        self.stats.initial_classes = self.classes.iter().filter(|c| c.len() > 1).count();
        Ok(())
    }

    /// Splits every class by the values of one refinement word.
    fn refine(&mut self, cex: &[bool]) -> Result<(), VerifyError> {
        let ncis = cex.len();
        let mut pats = Patterns::zeros(ncis, 1);
        // Bit 0: the counterexample; bits 1..63: distance-1 neighbours, each
        // with one random CI flipped.
        let mut flips = vec![0u64; ncis];
        if ncis > 0 {
            for bit in 1..64 {
                flips[self.rng.below_usize(ncis)] |= 1 << bit;
            }
        }
        for (i, &b) in cex.iter().enumerate() {
            pats.ci_words_mut(i)[0] = (if b { u64::MAX } else { 0 }) ^ flips[i];
        }
        let sim = simulate(self.old, &pats)?;
        let nclasses = self.classes.len();
        for c in 0..nclasses {
            if self.classes[c].len() < 2 {
                continue;
            }
            let members = std::mem::take(&mut self.classes[c]);
            let mut groups: Vec<(u64, Vec<AigNode>)> = Vec::new();
            for m in members {
                let v = sim.word(m, 0) ^ if self.phase[m.index()] { u64::MAX } else { 0 };
                match groups.iter_mut().find(|(k, _)| *k == v) {
                    Some((_, g)) => g.push(m),
                    None => groups.push((v, vec![m])),
                }
            }
            let mut it = groups.into_iter();
            if let Some((_, first)) = it.next() {
                self.classes[c] = first;
            }
            for (_, g) in it {
                let id = self.classes.len() as u32;
                for &m in &g {
                    self.class_of[m.index()] = id;
                }
                self.classes.push(g);
            }
        }
        Ok(())
    }

    fn detach_from_class(&mut self, n: AigNode) {
        let c = self.class_of[n.index()];
        if c != NONE {
            self.classes[c as usize].retain(|&m| m != n);
            self.class_of[n.index()] = NONE;
        }
    }

    fn cex_from_model(&self) -> Vec<bool> {
        let mut cis: Vec<AigNode> = self.new.inputs().to_vec();
        cis.extend(self.new.latches().iter().map(|l| l.node));
        cis.iter()
            .map(|&n| {
                self.enc
                    .get(n)
                    .and_then(|l| self.solver.value(l))
                    .unwrap_or(false)
            })
            .collect()
    }

    /// Checks `x ≡ t` in the new graph.
    pub(crate) fn prove(&mut self, x: AigLit, t: AigLit, limit: Option<u64>) -> Query {
        if x == t {
            return Query::Proved;
        }
        if x == !t {
            return Query::Disproved(vec![false; self.new.num_inputs() + self.new.num_latches()]);
        }
        let ex = self.enc.lit(&self.new, &mut self.solver, x);
        let et = self.enc.lit(&self.new, &mut self.solver, t);
        self.solver.set_conflict_limit(limit);
        for assumptions in [[ex, !et], [!ex, et]] {
            self.stats.sat_calls += 1;
            match self.solver.solve_with(&assumptions) {
                SolveResult::Sat => return Query::Disproved(self.cex_from_model()),
                SolveResult::Unknown => return Query::Unknown,
                SolveResult::Unsat => {}
            }
        }
        self.solver.add_clause(&[!ex, et]);
        self.solver.add_clause(&[ex, !et]);
        Query::Proved
    }

    /// Rebuilds the graph with proven equivalences merged.
    pub(crate) fn run(&mut self) -> Result<(), VerifyError> {
        let old = self.old;
        self.map[0] = AigLit::FALSE;
        for &n in old.inputs() {
            self.map[n.index()] = self.new.add_input();
        }
        for l in old.latches() {
            self.map[l.node.index()] = self.new.add_latch_in(l.init, l.domain).1;
        }
        for n in topo_order(old) {
            let (a, b) = (old.fanin0(n), old.fanin1(n));
            let x = self.new.and(
                self.map[a.node().index()] ^ a.is_compl(),
                self.map[b.node().index()] ^ b.is_compl(),
            );
            self.map[n.index()] = x;
            let mut tries = 0;
            loop {
                let c = self.class_of[n.index()];
                if c == NONE {
                    break;
                }
                let r = self.classes[c as usize][0];
                if r == n {
                    break;
                }
                let t = self.map[r.index()] ^ (self.phase[n.index()] ^ self.phase[r.index()]);
                if x == t {
                    self.stats.structural += 1;
                    break;
                }
                if tries > self.opts.max_retries {
                    self.detach_from_class(n);
                    break;
                }
                tries += 1;
                match self.prove(x, t, self.opts.conflict_limit) {
                    Query::Proved => {
                        self.stats.proved += 1;
                        self.map[n.index()] = t;
                        break;
                    }
                    Query::Disproved(cex) => {
                        self.stats.disproved += 1;
                        self.refine(&cex)?;
                    }
                    Query::Unknown => {
                        self.stats.undecided += 1;
                        self.detach_from_class(n);
                        break;
                    }
                }
            }
        }
        Ok(())
    }

    pub(crate) fn map_lit(&self, l: AigLit) -> AigLit {
        self.map[l.node().index()] ^ l.is_compl()
    }

    fn finish(mut self) -> FraigResult {
        let old = self.old;
        let ml = |m: &[AigLit], l: AigLit| m[l.node().index()] ^ l.is_compl();
        for (i, &o) in old.outputs().iter().enumerate() {
            let id = self.new.add_output(ml(&self.map, o));
            if let Some(name) = old.output_name(OutputId::from_raw(i as u32)) {
                let name = name.to_owned();
                self.new.set_output_name(id, &name);
            }
        }
        for (i, l) in old.latches().iter().enumerate() {
            let id = LatchId::from_raw(i as u32);
            self.new.set_latch_next(id, ml(&self.map, l.next));
            self.new
                .set_latch_enable(id, l.enable.map(|e| ml(&self.map, e)));
            self.new.set_latch_reset(
                id,
                l.reset.map(|r| eda_ir::Reset {
                    signal: ml(&self.map, r.signal),
                    ..r
                }),
            );
        }
        for &b in old.bad() {
            self.new.add_bad(ml(&self.map, b));
        }
        for &c in old.constraints() {
            self.new.add_constraint(ml(&self.map, c));
        }
        let remap = self.new.compact();
        let map = self
            .map
            .iter()
            .map(|&l| {
                if l.is_valid() {
                    remap.lit(l).unwrap_or(AigLit::INVALID)
                } else {
                    l
                }
            })
            .collect();
        FraigResult {
            aig: self.new,
            map,
            stats: self.stats,
        }
    }
}

/// A solver configured for many small incremental queries.
pub(crate) fn sweep_solver() -> Solver {
    Solver::with_config(SolverConfig {
        elimination: false,
        ..SolverConfig::default()
    })
}

/// Functionally reduces `aig`: nodes proven equivalent (up to
/// complementation) are merged. Sequential designs are reduced
/// combinationally (latch outputs are free inputs), which is sound for any
/// initial state.
///
/// # Errors
/// [`VerifyError::Ir`] only on internal simulation shape errors.
pub fn fraig(aig: &Aig, opts: &FraigOptions) -> Result<FraigResult, VerifyError> {
    let mut sw = Sweeper::new(aig, sweep_solver(), opts)?;
    sw.run()?;
    Ok(sw.finish())
}

/// A compared point of a combinational equivalence check.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum ComparePoint {
    /// Primary output `i`.
    Output(usize),
    /// Next-state function of latch `i`.
    NextState(usize),
}

/// Verdict of [`cec`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CecVerdict {
    /// All compared points are equivalent.
    Equivalent,
    /// A distinguishing assignment (validated by simulation).
    NotEquivalent {
        /// The point that differs.
        point: ComparePoint,
        /// Primary-input values.
        inputs: Vec<bool>,
        /// Latch (pseudo-input) values.
        latches: Vec<bool>,
    },
    /// Some points could not be decided within the limits.
    Undecided {
        /// The open points.
        points: Vec<ComparePoint>,
    },
}

/// Options of [`cec`].
#[derive(Clone, Debug, Default)]
pub struct CecOptions {
    /// Sweeping options.
    pub fraig: FraigOptions,
    /// Conflict limit for the final per-point checks (`None` = complete).
    pub final_conflict_limit: Option<u64>,
}

/// Report of [`cec`].
#[derive(Clone, Debug)]
pub struct CecReport {
    /// The verdict.
    pub verdict: CecVerdict,
    /// Sweeping statistics.
    pub stats: FraigStats,
    /// Points proven equal structurally after sweeping.
    pub merged_points: usize,
}

/// Checks combinational equivalence of `a` and `b` (inputs, outputs and
/// latches matched by position; latch outputs are pseudo-inputs and
/// next-state functions are compared too).
///
/// # Errors
/// [`VerifyError::Interface`] on mismatching interfaces,
/// [`VerifyError::Unsupported`] for unlowered latch controls,
/// [`VerifyError::Internal`] if a counterexample fails validation.
pub fn cec(a: &Aig, b: &Aig, opts: &CecOptions) -> Result<CecReport, VerifyError> {
    cec_with(a, b, opts, sweep_solver())
}

/// [`cec`] with a caller-provided SAT backend.
///
/// # Errors
/// As for [`cec`].
pub fn cec_with<S: SatBackend>(
    a: &Aig,
    b: &Aig,
    opts: &CecOptions,
    solver: S,
) -> Result<CecReport, VerifyError> {
    let j = joint(a, b)?;
    let mut sw = Sweeper::new(&j.aig, solver, &opts.fraig)?;
    sw.run()?;
    let mut merged_points = 0;
    let mut open = Vec::new();
    for (i, &(x, y)) in j.pairs.iter().enumerate() {
        let point = if i < j.num_output_pairs {
            ComparePoint::Output(i)
        } else {
            ComparePoint::NextState(i - j.num_output_pairs)
        };
        let (nx, ny) = (sw.map_lit(x), sw.map_lit(y));
        if nx == ny {
            merged_points += 1;
            continue;
        }
        match sw.prove(nx, ny, opts.final_conflict_limit) {
            Query::Proved => {}
            Query::Unknown => open.push(point),
            Query::Disproved(cex) => {
                let ni = a.num_inputs();
                let (inputs, latches) = (cex[..ni].to_vec(), cex[ni..].to_vec());
                validate(a, b, point, &inputs, &latches)?;
                return Ok(CecReport {
                    verdict: CecVerdict::NotEquivalent {
                        point,
                        inputs,
                        latches,
                    },
                    stats: sw.stats,
                    merged_points,
                });
            }
        }
    }
    let verdict = if open.is_empty() {
        CecVerdict::Equivalent
    } else {
        CecVerdict::Undecided { points: open }
    };
    Ok(CecReport {
        verdict,
        stats: sw.stats,
        merged_points,
    })
}

/// Evaluates compared point `p` of `g` under a CI assignment.
#[must_use]
pub fn eval_point(g: &Aig, p: ComparePoint, inputs: &[bool], latches: &[bool]) -> bool {
    let mut val = vec![false; g.num_nodes()];
    for (i, &n) in g.inputs().iter().enumerate() {
        val[n.index()] = inputs.get(i).copied().unwrap_or(false);
    }
    for (i, l) in g.latches().iter().enumerate() {
        val[l.node.index()] = latches.get(i).copied().unwrap_or(false);
    }
    let lit = match p {
        ComparePoint::Output(i) => g.outputs()[i],
        ComparePoint::NextState(i) => g.latches()[i].next,
    };
    for n in g.dfs_post_order(&[lit.node()]) {
        if g.kind(n) == NodeKind::And {
            let (a, b) = (g.fanin0(n), g.fanin1(n));
            val[n.index()] =
                (val[a.node().index()] ^ a.is_compl()) && (val[b.node().index()] ^ b.is_compl());
        }
    }
    val[lit.node().index()] ^ lit.is_compl()
}

fn validate(
    a: &Aig,
    b: &Aig,
    p: ComparePoint,
    inputs: &[bool],
    latches: &[bool],
) -> Result<(), VerifyError> {
    if eval_point(a, p, inputs, latches) == eval_point(b, p, inputs, latches) {
        return Err(VerifyError::Internal(format!(
            "counterexample for {p:?} does not distinguish the designs"
        )));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fraig_merges_redundant_logic() {
        // f = (a ∧ b) ∨ (a ∧ c) built twice in different shapes.
        let mut g = Aig::new();
        let a = g.add_input();
        let b = g.add_input();
        let c = g.add_input();
        let ab = g.and(a, b);
        let ac = g.and(a, c);
        let f1 = g.or(ab, ac);
        let bc = g.or(b, c);
        let f2 = g.and(a, bc);
        g.add_output(f1);
        g.add_output(f2);
        let before = g.num_ands();
        let r = fraig(&g, &FraigOptions::default()).unwrap();
        assert_eq!(r.aig.outputs()[0], r.aig.outputs()[1]);
        assert!(r.aig.num_ands() < before);
        assert!(r.stats.proved >= 1);
        assert!(r.map[f1.node().index()].is_valid());
    }

    #[test]
    fn cec_finds_difference() {
        let mut g = Aig::new();
        let a = g.add_input();
        let b = g.add_input();
        let o = g.xor(a, b);
        g.add_output(o);
        let mut h = Aig::new();
        let a2 = h.add_input();
        let b2 = h.add_input();
        let o2 = h.or(a2, b2);
        h.add_output(o2);
        let r = cec(&g, &h, &CecOptions::default()).unwrap();
        match r.verdict {
            CecVerdict::NotEquivalent { point, inputs, .. } => {
                assert_eq!(point, ComparePoint::Output(0));
                assert_eq!(inputs, vec![true, true]);
            }
            v => panic!("unexpected {v:?}"),
        }
        let r = cec(&g, &g.clone(), &CecOptions::default()).unwrap();
        assert_eq!(r.verdict, CecVerdict::Equivalent);
    }
}
