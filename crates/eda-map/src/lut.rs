//! LUT mapping with priority cuts, area recovery and structural choices.
//!
//! The flow is ABC's `if` mapper (`If_ManPerformMappingComb` in
//! `ifCore.c`, `If_ObjPerformMappingAnd`/`If_ObjPerformMappingChoice` in
//! `ifMap.c`), after Mishchenko, Cho, Chatterjee, Brayton, *Combinational
//! and sequential mapping with priority cuts*, ICCAD 2007, and Mishchenko,
//! Chatterjee, Brayton, *Improvements to technology mapping for LUT-based
//! FPGAs*, FPGA 2006. Every pass reruns the [cut engine](crate::cuts) with
//! its own ranking:
//!
//! 1. **Delay**: each class takes the cut of least depth (unit LUT delay),
//!    ties broken by fewer leaves and smaller area flow. This is
//!    depth-optimal for the cuts the engine keeps, and exactly
//!    depth-optimal when the engine keeps all cuts (FlowMap's labels,
//!    Cong and Ding, 1994).
//! 2. With [`LutParams::preprocess`] (ABC's default), two more delay
//!    passes with other tie-breaking (area flow before size) and with
//!    area-flow sorting, each keeping a class's previous cut unless the new
//!    best meets the class's required time.
//! 3. **Area flow** passes (Cong, Wu, Ding, *Cut ranking and pruning*,
//!    FPGA 1999): cuts ranked by area flow, the area of a cut shared among
//!    the estimated fanouts of its leaves, skipping cuts that miss the
//!    class's required time.
//! 4. **Exact area** passes: cuts ranked by the area they add to the
//!    current mapping (the size of the cut's MFFC in the mapping, computed
//!    by referencing and dereferencing the cut), under required times.
//!
//! Required times are propagated over the mapping after every pass from
//! the depth the delay pass reached (raised by [`LutParams::relax_percent`]
//! or to [`LutParams::delay_target`]); with [`LutParams::area_only`] they
//! are ignored (ABC `if -a`). Each pass offers every class its previous
//! best cut first, so the required times stay feasible and the final depth
//! equals the target.
//!
//! **Choices**: classes of [`Aig::choices`] are mapped as one node whose
//! cuts come from all members ([`crate::cuts`]); the mapped network uses
//! whichever member's structure gives the best cut.
//!
//! The result is a [`LutNetwork`]; [`LutNetwork::to_aig`] rebuilds it for
//! equivalence checking with [`eda_verify::cec()`].

pub mod network;

pub use network::{Driver, Lut, LutLatch, LutNetwork, Signal};

use crate::cuts::{Cut, CutEngine, CutParams, CutRanking, CutStats};
use crate::{MapError, class_lit};
use eda_ir::{Aig, AigLit, AigNode};
use eda_query::CancellationToken;
use std::cmp::Ordering;
use std::time::{Duration, Instant};

/// Errors of the LUT mapper.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum LutError {
    /// A parameter is out of range.
    #[error("invalid LUT mapping parameters: {0}")]
    InvalidParams(String),
    /// The graph has sinks the LUT network cannot represent.
    #[error("unsupported graph: {0}")]
    Unsupported(String),
    /// Cancelled (or out of time) before the first pass finished.
    #[error("LUT mapping was cancelled before a mapping existed")]
    Cancelled,
}

/// Parameters of [`map`]. Defaults are ABC `if -K 6`.
// Independent on/off options of the flow, as ABC's flags.
#[allow(clippy::struct_excessive_bools)]
#[derive(Clone, Debug)]
pub struct LutParams {
    /// LUT size `K`, `2..=6` (default 6).
    pub lut_size: usize,
    /// Priority cuts per class `C`, `1..=1024` (default 8).
    pub cuts: usize,
    /// Ignore delay: minimise area only (ABC `if -a`).
    pub area_only: bool,
    /// The two extra delay passes of ABC's `fPreprocess` (default on).
    pub preprocess: bool,
    /// Area-flow passes (default 1).
    pub flow_passes: usize,
    /// Exact-area passes (default 2).
    pub exact_passes: usize,
    /// Break area ties by edges (LUT inputs; ABC `-e`, ABC's default).
    /// Off by default: on the EPFL suite it gives 4 % more LUTs overall
    /// (18,829 against 18,035 on the inputs), although it helps chains
    /// such as `priority` (223 against 230).
    pub edge: bool,
    /// Also run area recovery from a second starting mapping and keep
    /// whichever result has fewer LUTs (default on): with
    /// [`Self::preprocess`], from the first delay pass's mapping (the
    /// extra delay passes help most designs and hurt a few long chains
    /// such as EPFL `priority`); with [`Self::area_only`], from a
    /// delay-ranked first pass instead of the area-flow-ranked one. About
    /// 1.5× the time.
    pub portfolio: bool,
    /// Relax the depth target by this percentage of the optimum found by
    /// the delay pass (default 0).
    pub relax_percent: u32,
    /// Depth target; used when larger than the depth the delay pass
    /// reached (default none).
    pub delay_target: Option<u32>,
    /// Remove cut leaves the function does not depend on (default on).
    pub minimize_support: bool,
    /// Wall-clock budget; once spent, the mapping of the last finished pass
    /// is returned (a time budget makes results depend on machine speed).
    pub time_budget: Option<Duration>,
    /// Cooperative cancellation, with the same effect as the budget.
    pub cancel: CancellationToken,
}

impl Default for LutParams {
    fn default() -> Self {
        Self {
            lut_size: 6,
            cuts: 8,
            area_only: false,
            preprocess: true,
            flow_passes: 1,
            exact_passes: 2,
            edge: false,
            portfolio: true,
            relax_percent: 0,
            delay_target: None,
            minimize_support: true,
            time_budget: None,
            cancel: CancellationToken::default(),
        }
    }
}

impl LutParams {
    /// Default parameters with LUT size `k`.
    #[must_use]
    pub fn new(k: usize) -> Self {
        Self {
            lut_size: k,
            ..Self::default()
        }
    }
}

/// What one pass produced.
#[derive(Clone, Debug, PartialEq)]
pub struct PassStats {
    /// Pass name (`delay`, `delay-2`, `delay-area`, `flow`, `exact`).
    pub name: &'static str,
    /// 0 for the main sequence, 1 for the portfolio branch
    /// ([`LutParams::portfolio`]).
    pub branch: usize,
    /// LUTs in the mapping after the pass (before materialising
    /// complemented outputs).
    pub luts: usize,
    /// Depth of the mapping after the pass.
    pub depth: u32,
    /// Wall-clock time of the pass.
    pub time: Duration,
    /// Cut-engine counts.
    pub cuts: CutStats,
}

/// Statistics of a mapping run.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct LutStats {
    /// Every finished pass, in order.
    pub passes: Vec<PassStats>,
    /// The branch whose mapping was kept (see [`LutParams::portfolio`]).
    pub branch: usize,
    /// The budget or the cancellation stopped the run early.
    pub stopped: bool,
    /// Depth target used for the required times (`None` in area-only
    /// mode).
    pub target: Option<u32>,
    /// LUTs added to drive complemented outputs whose driver is also used
    /// in the positive phase (a complemented copy) or is an input (an
    /// inverter).
    pub output_luts: usize,
    /// Total time.
    pub time: Duration,
}

/// A LUT mapping and how it was obtained.
#[derive(Clone, Debug)]
pub struct LutMapping {
    /// The network.
    pub network: LutNetwork,
    /// Statistics.
    pub stats: LutStats,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
enum Sort {
    /// Delay, leaves, area (ABC `If_CutCompareDelay`).
    Delay,
    /// Delay, area, leaves.
    DelayArea,
    /// Area, average leaf references (more first), leaves, delay
    /// (ABC `If_CutCompareArea`).
    Area,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
enum Kind {
    /// No delay constraint while ranking; with `guard`, the previous cut
    /// stays unless the new best meets the required time.
    Delay { guard: bool },
    /// Area flow under required times.
    Flow,
    /// Exact area under required times.
    Exact,
}

#[derive(Copy, Clone, Debug)]
struct Cost {
    delay: u32,
    area: f32,
    /// Edge flow, or the exact number of LUT inputs the cut adds (ABC
    /// `-e`, on by default): the tie-break after area.
    edge: f32,
    ave_refs: f32,
    size: u8,
}

const EPS: f32 = 0.005;
const UNCONSTRAINED: u32 = u32::MAX;

fn cmp_f(a: f32, b: f32) -> Ordering {
    if a < b - EPS {
        Ordering::Less
    } else if a > b + EPS {
        Ordering::Greater
    } else {
        Ordering::Equal
    }
}

/// Per-node mapping state (indexed by node; only class nodes and
/// combinational inputs are used).
struct State {
    is_class: Vec<bool>,
    best: Vec<Cut>,
    has_best: Vec<bool>,
    arrival: Vec<u32>,
    required: Vec<u32>,
    flow: Vec<f32>,
    edge_flow: Vec<f32>,
    refs: Vec<u32>,
    struct_refs: Vec<u32>,
    est: Vec<f32>,
    stack: Vec<AigNode>,
    deadline: Option<Instant>,
    cancel: CancellationToken,
}

impl State {
    fn stop(&self) -> bool {
        self.cancel.is_cancelled() || self.deadline.is_some_and(|d| Instant::now() >= d)
    }

    #[inline]
    fn cut_delay(&self, cut: &Cut) -> u32 {
        1 + cut
            .leaves()
            .iter()
            .map(|l| self.arrival[l.index()])
            .max()
            .unwrap_or(0)
    }

    #[inline]
    fn cut_flow(&self, cut: &Cut) -> f32 {
        let mut f = 1.0f32;
        for l in cut.leaves() {
            let i = l.index();
            if !self.is_class[i] {
                continue;
            }
            f += if self.refs[i] == 0 || self.est[i] <= 0.0 {
                self.flow[i]
            } else {
                self.flow[i] / self.est[i]
            };
        }
        f.min(1e32)
    }

    /// Edge flow (ABC `If_CutEdgeFlow`): the cut's inputs plus its
    /// leaves' edge flows shared among their estimated fanouts.
    #[inline]
    fn cut_edge_flow(&self, cut: &Cut) -> f32 {
        let mut f = cut.size() as f32;
        for l in cut.leaves() {
            let i = l.index();
            if !self.is_class[i] {
                continue;
            }
            f += if self.refs[i] == 0 || self.est[i] <= 0.0 {
                self.edge_flow[i]
            } else {
                self.edge_flow[i] / self.est[i]
            };
        }
        f.min(1e32)
    }

    #[inline]
    fn ave_refs(&self, cut: &Cut) -> f32 {
        if cut.size() == 0 {
            return 0.0;
        }
        let s: u32 = cut.leaves().iter().map(|l| self.refs[l.index()]).sum();
        s as f32 / cut.size() as f32
    }

    /// References `cut` in the mapping; returns the LUTs it adds (itself
    /// and the classes whose reference count goes from 0 to 1, with their
    /// best cuts, transitively). Iterative.
    /// Also returns the LUT inputs (edges) added.
    fn ref_cut(&mut self, cut: &Cut) -> (u32, u32) {
        let (mut area, mut edges) = (1, cut.size() as u32);
        self.stack.clear();
        self.stack.extend_from_slice(cut.leaves());
        while let Some(l) = self.stack.pop() {
            let i = l.index();
            self.refs[i] += 1;
            if self.refs[i] == 1 && self.is_class[i] {
                area += 1;
                let b = self.best[i];
                edges += b.size() as u32;
                self.stack.extend_from_slice(b.leaves());
            }
        }
        (area, edges)
    }

    /// Inverse of [`Self::ref_cut`].
    fn deref_cut(&mut self, cut: &Cut) -> (u32, u32) {
        let (mut area, mut edges) = (1, cut.size() as u32);
        self.stack.clear();
        self.stack.extend_from_slice(cut.leaves());
        while let Some(l) = self.stack.pop() {
            let i = l.index();
            debug_assert!(self.refs[i] > 0, "dereferencing an unreferenced node");
            self.refs[i] -= 1;
            if self.refs[i] == 0 && self.is_class[i] {
                area += 1;
                let b = self.best[i];
                edges += b.size() as u32;
                self.stack.extend_from_slice(b.leaves());
            }
        }
        (area, edges)
    }

    /// The area and edges `cut` would add to the current mapping (ABC
    /// `If_CutAreaDerefed`, `If_CutEdgeDerefed`): referenced, then
    /// dereferenced.
    fn area_derefed(&mut self, cut: &Cut) -> (u32, u32) {
        let a = self.ref_cut(cut);
        let b = self.deref_cut(cut);
        debug_assert_eq!(a, b);
        a
    }
}

/// The mapping state after a finished pass, restored when a later pass
/// is cancelled.
#[derive(Clone)]
struct Snapshot {
    best: Vec<Cut>,
    has_best: Vec<bool>,
    arrival: Vec<u32>,
    flow: Vec<f32>,
    edge_flow: Vec<f32>,
    est: Vec<f32>,
}

impl Snapshot {
    fn take(st: &State) -> Self {
        Self {
            best: st.best.clone(),
            has_best: st.has_best.clone(),
            arrival: st.arrival.clone(),
            flow: st.flow.clone(),
            edge_flow: st.edge_flow.clone(),
            est: st.est.clone(),
        }
    }

    fn restore(self, st: &mut State) {
        st.best = self.best;
        st.has_best = self.has_best;
        st.arrival = self.arrival;
        st.flow = self.flow;
        st.edge_flow = self.edge_flow;
        st.est = self.est;
    }
}

struct Ranking<'s> {
    st: &'s mut State,
    kind: Kind,
    sort: Sort,
    edge: bool,
}

impl CutRanking for Ranking<'_> {
    type Cost = Cost;

    fn begin(&mut self, class: AigNode) -> Option<Cut> {
        let c = class.index();
        let st = &mut *self.st;
        match self.kind {
            Kind::Delay { .. } => st.est[c] = st.refs[c] as f32,
            Kind::Flow => st.est[c] = (2.0 * st.est[c] + st.refs[c] as f32) / 3.0,
            Kind::Exact => {
                if st.refs[c] > 0 && st.has_best[c] {
                    let b = st.best[c];
                    st.deref_cut(&b);
                }
            }
        }
        match self.kind {
            Kind::Flow | Kind::Exact if st.has_best[c] => Some(st.best[c]),
            _ => None,
        }
    }

    fn evaluate(&mut self, class: AigNode, cut: &Cut) -> Option<Cost> {
        let st = &mut *self.st;
        let delay = st.cut_delay(cut);
        let constrained = matches!(self.kind, Kind::Flow | Kind::Exact);
        if constrained && delay > st.required[class.index()] {
            return None;
        }
        let (area, edge) = match self.kind {
            Kind::Exact => {
                let (a, e) = st.area_derefed(cut);
                (a as f32, e as f32)
            }
            _ => (st.cut_flow(cut), st.cut_edge_flow(cut)),
        };
        let ave_refs = if constrained { st.ave_refs(cut) } else { 0.0 };
        Some(Cost {
            delay,
            area,
            edge,
            ave_refs,
            size: cut.size() as u8,
        })
    }

    fn compare(&self, a: &Cost, b: &Cost) -> Ordering {
        match self.sort {
            Sort::Delay => a
                .delay
                .cmp(&b.delay)
                .then(a.size.cmp(&b.size))
                .then(cmp_f(a.area, b.area)),
            Sort::DelayArea => a
                .delay
                .cmp(&b.delay)
                .then(cmp_f(a.area, b.area))
                .then(a.size.cmp(&b.size)),
            Sort::Area => cmp_f(a.area, b.area)
                .then(if self.edge {
                    cmp_f(a.edge, b.edge)
                } else {
                    Ordering::Equal
                })
                .then(cmp_f(b.ave_refs, a.ave_refs))
                .then(a.size.cmp(&b.size))
                .then(a.delay.cmp(&b.delay)),
        }
    }

    fn finish(&mut self, class: AigNode, cuts: &[Cut], costs: &[Cost]) {
        let c = class.index();
        let st = &mut *self.st;
        let take = match (cuts.first(), self.kind) {
            (None, _) => false,
            (Some(_), Kind::Delay { guard: true, .. }) => {
                !st.has_best[c] || costs[0].delay <= st.required[c]
            }
            (Some(_), _) => true,
        };
        if take {
            st.best[c] = cuts[0];
            st.has_best[c] = true;
        }
        if st.has_best[c] {
            let b = st.best[c];
            st.arrival[c] = st.cut_delay(&b);
            st.flow[c] = st.cut_flow(&b);
            st.edge_flow[c] = st.cut_edge_flow(&b);
            if self.kind == Kind::Exact && st.refs[c] > 0 {
                st.ref_cut(&b);
            }
        }
    }

    fn cancelled(&mut self) -> bool {
        self.st.stop()
    }
}

/// Maps `aig` into `K`-input LUTs; see the [module documentation](self).
///
/// The graph may have latches without enables and resets
/// ([`Aig::lower_latch_controls`] removes them); justice, fairness, bad
/// and constraint properties are not supported.
///
/// Complexity: per pass `O(n · C² · K)` cut merges plus the ranking (for
/// exact area, the MFFC of each evaluated cut).
///
/// # Errors
/// [`LutError::InvalidParams`], [`LutError::Unsupported`],
/// [`LutError::Cancelled`] if stopped before the first pass finished,
/// [`MapError::CyclicChoices`] for a cyclic class graph.
pub fn map(aig: &Aig, params: &LutParams) -> Result<LutMapping, MapError> {
    let start = Instant::now();
    if !(2..=6).contains(&params.lut_size) {
        return Err(LutError::InvalidParams(format!(
            "lut_size = {} is not in 2..=6",
            params.lut_size
        ))
        .into());
    }
    if !aig.bad().is_empty()
        || !aig.constraints().is_empty()
        || !aig.justice().is_empty()
        || !aig.fairness().is_empty()
    {
        return Err(LutError::Unsupported(
            "bad, constraint, justice and fairness properties cannot be mapped".into(),
        )
        .into());
    }
    if aig
        .latches()
        .iter()
        .any(|l| l.enable.is_some() || l.reset.is_some())
    {
        return Err(LutError::Unsupported(
            "latches with enables or resets (call Aig::lower_latch_controls first)".into(),
        )
        .into());
    }
    let cut_params = CutParams {
        minimize_support: params.minimize_support,
        ..CutParams::new(params.lut_size, params.cuts)
    };
    let mut engine = CutEngine::new(aig, cut_params)?;
    let n = aig.num_nodes();
    let order: Vec<AigNode> = engine.order().to_vec();
    let mut sinks: Vec<AigLit> = Vec::new();
    aig.for_each_sink(|l| sinks.push(class_lit(aig, l)));

    let mut st = State {
        is_class: vec![false; n],
        best: aig
            .live_nodes()
            .fold(vec![Cut::trivial(AigNode::CONST0); n], |mut v, x| {
                v[x.index()] = Cut::trivial(x);
                v
            }),
        has_best: vec![false; n],
        arrival: vec![0; n],
        required: vec![UNCONSTRAINED; n],
        flow: vec![0.0; n],
        edge_flow: vec![0.0; n],
        refs: vec![0; n],
        struct_refs: vec![0; n],
        est: vec![0.0; n],
        stack: Vec::new(),
        deadline: params.time_budget.map(|b| start + b),
        cancel: params.cancel.clone(),
    };
    for &c in &order {
        st.is_class[c.index()] = true;
    }
    for i in 0..order.len() {
        for (_, _, f0, f1) in engine.members(i) {
            st.struct_refs[f0.node().index()] += 1;
            st.struct_refs[f1.node().index()] += 1;
        }
    }
    for s in &sinks {
        st.struct_refs[s.node().index()] += 1;
    }
    for i in 0..n {
        st.est[i] = st.struct_refs[i] as f32;
    }

    let first = Kind::Delay { guard: false };
    let guard = Kind::Delay { guard: true };
    let mut lead: Vec<(&'static str, Kind, Sort)> = Vec::new();
    if params.area_only {
        lead.push(("delay-area", first, Sort::Area));
    } else {
        lead.push(("delay", first, Sort::Delay));
        if params.preprocess {
            lead.push(("delay-2", guard, Sort::DelayArea));
            lead.push(("delay-area", guard, Sort::Area));
        }
    }
    let mut recovery: Vec<(&'static str, Kind, Sort)> = Vec::new();
    recovery.extend(std::iter::repeat_n(
        ("flow", Kind::Flow, Sort::Area),
        params.flow_passes,
    ));
    recovery.extend(std::iter::repeat_n(
        ("exact", Kind::Exact, Sort::Area),
        params.exact_passes,
    ));

    let mut run = Run {
        engine: &mut engine,
        order: &order,
        sinks: &sinks,
        params,
        stats: LutStats::default(),
        target: None,
        last: None,
        branch: 0,
    };
    // Branch 0: the lead passes, then area recovery.
    let mut after_delay: Option<Snapshot> = None;
    let mut going = true;
    for (i, &(name, kind, sort)) in lead.iter().chain(&recovery).enumerate() {
        going = run.pass(&mut st, name, kind, sort)?;
        if i == 0 && going {
            after_delay = Some(Snapshot::take(&st));
        }
        if !going {
            break;
        }
    }
    // Branch 1 (portfolio): area recovery straight from the delay pass
    // (in area-only mode, from a delay-ranked first pass), kept if it
    // gives fewer LUTs.
    if going && params.portfolio && !recovery.is_empty() && (lead.len() > 1 || params.area_only) {
        let luts_a = run.stats.passes.last().map_or(usize::MAX, |p| p.luts);
        let result_a = Snapshot::take(&st);
        run.branch = 1;
        // A stop inside branch 1 falls back to branch 0's result.
        run.last = Some(result_a.clone());
        let mut done = if params.area_only {
            run.pass(&mut st, "delay", first, Sort::Delay)?
        } else if let Some(snap) = after_delay {
            snap.restore(&mut st);
            finalize_pass(&mut st, &order, &sinks);
            set_required(&mut st, &order, &sinks, run.target);
            true
        } else {
            false
        };
        if done {
            for &(name, kind, sort) in &recovery {
                if !run.pass(&mut st, name, kind, sort)? {
                    done = false;
                    break;
                }
            }
        }
        let luts_b = run.stats.passes.last().map_or(usize::MAX, |p| p.luts);
        if done && luts_b < luts_a {
            run.stats.branch = 1;
        } else {
            result_a.restore(&mut st);
            finalize_pass(&mut st, &order, &sinks);
        }
    }
    let Run {
        mut stats, target, ..
    } = run;
    stats.target = target;
    let network = derive_network(aig, &st, &order, &sinks, &mut stats);
    stats.time = start.elapsed();
    Ok(LutMapping { network, stats })
}

/// Runs passes and keeps the statistics.
struct Run<'a> {
    engine: &'a mut CutEngine,
    order: &'a [AigNode],
    sinks: &'a [AigLit],
    params: &'a LutParams,
    stats: LutStats,
    target: Option<u32>,
    /// The state after the last finished pass of the current branch.
    last: Option<Snapshot>,
    branch: usize,
}

impl Run<'_> {
    /// Runs one pass; `Ok(false)` if the run must stop (budget or
    /// cancellation), with `st` holding the last finished mapping.
    fn pass(
        &mut self,
        st: &mut State,
        name: &'static str,
        kind: Kind,
        sort: Sort,
    ) -> Result<bool, MapError> {
        let t0 = Instant::now();
        if matches!(kind, Kind::Delay { .. }) {
            st.refs.clone_from(&st.struct_refs);
        }
        let mut ranking = Ranking {
            st,
            kind,
            sort,
            edge: self.params.edge,
        };
        match self.engine.run(&mut ranking) {
            Ok(cut_stats) => {
                let (luts, depth) = finalize_pass(st, self.order, self.sinks);
                if self.target.is_none() && !self.params.area_only {
                    let relaxed = (u64::from(depth) * u64::from(100 + self.params.relax_percent)
                        / 100) as u32;
                    self.target = Some(
                        relaxed
                            .max(self.params.delay_target.unwrap_or(0))
                            .max(depth),
                    );
                }
                set_required(st, self.order, self.sinks, self.target);
                self.stats.passes.push(PassStats {
                    name,
                    branch: self.branch,
                    luts,
                    depth,
                    time: t0.elapsed(),
                    cuts: cut_stats,
                });
                if st.stop() {
                    self.stats.stopped = true;
                    return Ok(false);
                }
                self.last = Some(Snapshot::take(st));
                Ok(true)
            }
            Err(MapError::Cuts(crate::cuts::CutError::Cancelled)) => {
                self.stats.stopped = true;
                let Some(snap) = self.last.take() else {
                    return Err(LutError::Cancelled.into());
                };
                snap.restore(st);
                finalize_pass(st, self.order, self.sinks);
                Ok(false)
            }
            Err(e) => Err(e),
        }
    }
}

/// Recomputes the mapping references from the sinks; returns the number
/// of mapped classes and the depth.
fn finalize_pass(st: &mut State, order: &[AigNode], sinks: &[AigLit]) -> (usize, u32) {
    st.refs.iter_mut().for_each(|r| *r = 0);
    let mut depth = 0;
    for s in sinks {
        let i = s.node().index();
        st.refs[i] += 1;
        // A complemented input at a sink becomes an inverter LUT.
        let inv = s.is_compl() && !st.is_class[i] && s.node() != AigNode::CONST0;
        depth = depth.max(st.arrival[i]).max(u32::from(inv));
    }
    let mut luts = 0;
    for &c in order.iter().rev() {
        let i = c.index();
        if st.refs[i] == 0 {
            continue;
        }
        luts += 1;
        let b = st.best[i];
        for l in b.leaves() {
            st.refs[l.index()] += 1;
        }
    }
    (luts, depth)
}

/// Required times of the current mapping for the depth `target`
/// (unconstrained without one).
fn set_required(st: &mut State, order: &[AigNode], sinks: &[AigLit], target: Option<u32>) {
    st.required.iter_mut().for_each(|r| *r = UNCONSTRAINED);
    let Some(t) = target else { return };
    for s in sinks {
        let i = s.node().index();
        st.required[i] = st.required[i].min(t);
    }
    for &c in order.iter().rev() {
        let i = c.index();
        if st.refs[i] == 0 || st.required[i] == UNCONSTRAINED {
            continue;
        }
        let r = st.required[i].saturating_sub(1);
        let b = st.best[i];
        for l in b.leaves() {
            let j = l.index();
            st.required[j] = st.required[j].min(r);
        }
    }
}

/// Builds the LUT network of the mapping in `st` (references set by
/// [`finalize_pass`]).
fn derive_network(
    aig: &Aig,
    st: &State,
    order: &[AigNode],
    sinks: &[AigLit],
    stats: &mut LutStats,
) -> LutNetwork {
    let n = aig.num_nodes();
    let mut net = LutNetwork::new(aig.num_inputs() as u32);
    net.model = aig.model_name().map(str::to_owned);
    net.input_names = (0..aig.num_inputs())
        .map(|i| {
            aig.input_name(eda_ir::InputId::from_raw(i as u32))
                .map(str::to_owned)
        })
        .collect();
    net.output_names = (0..aig.num_outputs())
        .map(|i| {
            aig.output_name(eda_ir::OutputId::from_raw(i as u32))
                .map(str::to_owned)
        })
        .collect();
    let mut ci_index = vec![u32::MAX; n];
    for (i, &x) in aig.inputs().iter().enumerate() {
        ci_index[x.index()] = i as u32;
    }
    for (j, l) in aig.latches().iter().enumerate() {
        ci_index[l.node.index()] = (aig.num_inputs() + j) as u32;
    }
    // How each mapped class is used: as a LUT input or a positive sink,
    // and as a complemented sink.
    let mut pos_use = vec![false; n];
    let mut neg_use = vec![false; n];
    for &c in order {
        if st.refs[c.index()] == 0 {
            continue;
        }
        for l in st.best[c.index()].leaves() {
            pos_use[l.index()] = true;
        }
    }
    for s in sinks {
        if s.is_compl() {
            neg_use[s.node().index()] = true;
        } else {
            pos_use[s.node().index()] = true;
        }
    }
    let mut lut_id = vec![u32::MAX; n];
    let mut fanins: Vec<Driver> = Vec::with_capacity(6);
    let driver = |x: AigNode, lut_id: &[u32]| -> Driver {
        if x == AigNode::CONST0 {
            Driver::Const0
        } else if ci_index[x.index()] != u32::MAX {
            Driver::Ci(ci_index[x.index()])
        } else {
            Driver::Lut(lut_id[x.index()])
        }
    };
    for &c in order {
        let i = c.index();
        if st.refs[i] == 0 {
            continue;
        }
        let b = st.best[i];
        fanins.clear();
        fanins.extend(b.leaves().iter().map(|&l| driver(l, &lut_id)));
        // A class used only complemented takes the complement itself.
        let flip = neg_use[i] && !pos_use[i];
        let truth = eda_ir::tt::replicate(if flip { !b.truth() } else { b.truth() }, b.size());
        lut_id[i] = net.push_lut(&fanins, truth);
    }
    // Complemented sinks of drivers also used positively: a complemented
    // copy of the LUT (same level) or, for inputs, an inverter.
    let mut neg_id = vec![u32::MAX; n];
    let mut sig = |s: AigLit, net: &mut LutNetwork, stats: &mut LutStats| -> Signal {
        let x = s.node();
        let i = x.index();
        if x == AigNode::CONST0 {
            return Signal {
                driver: Driver::Const0,
                compl: s.is_compl(),
            };
        }
        let d = driver(x, &lut_id);
        if !s.is_compl() {
            return Signal {
                driver: d,
                compl: false,
            };
        }
        if let Driver::Lut(_) = d
            && !pos_use[i]
        {
            // Flipped above.
            return Signal {
                driver: d,
                compl: false,
            };
        }
        if neg_id[i] == u32::MAX {
            neg_id[i] = match d {
                Driver::Lut(j) => {
                    let l = net.lut(j as usize);
                    let f: Vec<Driver> = l.fanins.to_vec();
                    let t = eda_ir::tt::replicate(!l.truth, f.len());
                    net.push_lut(&f, t)
                }
                _ => net.push_lut(&[d], eda_ir::tt::replicate(!eda_ir::tt::VAR_MASKS[0], 1)),
            };
            stats.output_luts += 1;
        }
        Signal {
            driver: Driver::Lut(neg_id[i]),
            compl: false,
        }
    };
    let num_out = aig.num_outputs();
    for s in &sinks[..num_out] {
        let o = sig(*s, &mut net, stats);
        net.outputs.push(o);
    }
    for (j, l) in aig.latches().iter().enumerate() {
        let next = sig(sinks[num_out + j], &mut net, stats);
        net.latches.push(LutLatch {
            next,
            init: l.init,
            name: aig
                .latch_name(eda_ir::LatchId::from_raw(j as u32))
                .map(str::to_owned),
        });
    }
    net
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;
    use crate::cuts::tests::random_aig;

    fn check(aig: &Aig, m: &LutMapping, k: usize) {
        for l in m.network.luts() {
            assert!(l.fanins.len() <= k);
        }
        let v = m.network.check_equivalence(aig).unwrap();
        assert_eq!(v, eda_verify::CecVerdict::Equivalent);
    }

    #[test]
    fn maps_an_adder() {
        let mut g = Aig::new();
        let a = g.add_inputs(8);
        let b = g.add_inputs(8);
        let (s, c) = g.ripple_adder(&a, &b, AigLit::FALSE);
        for l in s {
            g.add_output(l);
        }
        g.add_output(!c);
        let m = map(&g, &LutParams::default()).unwrap();
        check(&g, &m, 6);
        assert_eq!(m.network.depth(), m.stats.passes.last().unwrap().depth);
        assert!(m.network.num_luts() < g.num_ands());
    }

    #[test]
    fn complemented_outputs_and_inputs() {
        let mut g = Aig::new();
        let x = g.add_inputs(3);
        let y = g.and(x[0], x[1]);
        let z = g.and(y, x[2]);
        g.add_output(z);
        g.add_output(!z);
        g.add_output(!y);
        g.add_output(!x[2]);
        g.add_output(AigLit::TRUE);
        g.add_output(x[0]);
        let m = map(&g, &LutParams::default()).unwrap();
        check(&g, &m, 6);
        assert!(
            m.network
                .outputs()
                .iter()
                .all(|o| !o.compl || o.driver == Driver::Const0)
        );
    }

    #[test]
    fn sequential_graphs_keep_their_latches() {
        let mut g = Aig::new();
        let x = g.add_inputs(2);
        let (l0, q0) = g.add_latch(eda_ir::LatchInit::Zero);
        let (l1, q1) = g.add_latch(eda_ir::LatchInit::One);
        let a = g.xor(x[0], q0);
        let b = g.and(a, q1);
        g.set_latch_next(l0, !b);
        g.set_latch_next(l1, a);
        g.add_output(b);
        let m = map(&g, &LutParams::new(4)).unwrap();
        check(&g, &m, 4);
        assert_eq!(m.network.latches().len(), 2);
        let blif = m.network.to_blif();
        assert!(blif.contains(".latch"));
    }

    #[test]
    fn unsupported_and_invalid_inputs_are_errors() {
        let mut g = Aig::new();
        let x = g.add_input();
        g.add_bad(x);
        assert!(map(&g, &LutParams::default()).is_err());
        assert!(map(&Aig::new(), &LutParams::new(7)).is_err());
    }

    #[test]
    fn cancellation_before_the_first_pass_is_an_error() {
        let g = random_aig(5, 8, 40, false);
        let p = LutParams::default();
        p.cancel.cancel();
        assert!(matches!(
            map(&g, &p),
            Err(MapError::Lut(LutError::Cancelled))
        ));
    }

    #[test]
    fn an_empty_budget_after_the_first_pass_returns_a_mapping() {
        let g = random_aig(9, 8, 200, false);
        let p = LutParams {
            time_budget: Some(Duration::ZERO),
            ..LutParams::default()
        };
        // The first pass may finish before the deadline is polled.
        match map(&g, &p) {
            Ok(m) => {
                assert!(m.stats.stopped);
                check(&g, &m, 6);
            }
            Err(e) => assert!(matches!(e, MapError::Lut(LutError::Cancelled))),
        }
    }
}
