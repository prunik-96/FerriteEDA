//! # eda-egraph
//!
//! Equality saturation over windows of an AIG ([`eda_ir::Aig`]) with the
//! [`egg`] e-graph library: rewriting for area or depth, or adding the
//! alternatives as choice nodes for mapping.
//!
//! Each window (a root, the cone down to a cut of leaves, split into the
//! interior freed by a replacement and the shared nodes that stay;
//! [`window`]) goes through
//!
//! 1. **e-graph construction** over the [`BoolLang`] language: one e-node
//!    per AND of the cone, complemented edges as `!`, leaves as variables,
//!    and every shared node also as a free [`Signal`];
//! 2. **saturation** with a [`RuleSet`] under [`SaturationLimits`], with
//!    the truth-table analysis [`TtAnalysis`] checking every merge and
//!    merging e-classes of equal function;
//! 3. **extraction** of several candidates: depth-optimal and area-optimal
//!    tree extraction (Knuth's generalisation of Dijkstra's algorithm), and
//!    optionally seeded randomised area extractions;
//! 4. **evaluation**: every candidate is rebuilt as a structurally hashed
//!    AIG over the window's leaves and shared nodes and ranked by a
//!    [`CostModel`]; the
//!    window changes only for a candidate strictly cheaper than the
//!    original;
//! 5. **verification**: the chosen candidate, composed with the shared
//!    nodes, is compared with the window's cone by exhaustive simulation
//!    over the leaves (a complete check: windows have at most
//!    [`MAX_LEAVES`] leaves), and also with SAT-based CEC
//!    ([`eda_verify::cec()`]) when [`EgraphOptions::verify`] is set;
//! 6. **splicing**: [`optimize`] works from the outputs towards the inputs:
//!    it builds the candidate into the graph, measures it there exactly
//!    (new ANDs against the root's current MFFC, levels in the graph), and
//!    replaces the root ([`eda_ir::Aig::replace`]) only if the cost model
//!    still prefers it; [`to_choices`] adds the candidates as choices of
//!    the roots ([`eda_ir::Aig::add_choice`]).
//!
//! Steps 1–5 run in parallel over windows (rayon); results do not depend
//! on the number of threads (ADR-015): windows are independent, each has
//! its own random stream, and splicing is sequential. Saturation has no
//! time limit by default, since one would make results machine-dependent.
//! Design decisions: ADR-016.

pub mod cost;
mod extract;
pub mod lang;
pub mod rules;
pub mod tt;
pub mod window;

pub use cost::{AreaCost, AreaKeepDepth, Candidate, CostModel, DepthThenArea, Metrics};
pub use lang::{BoolLang, Leaf, ParseLeafError, Signal};
pub use rules::{BOOLEAN_RULES, BoolRewrite, MAJORITY_RULES, RuleSet, RuleSpec};
pub use tt::{MAX_LEAVES, TtAnalysis};
pub use window::{Window, WindowOptions, windows};

use eda_core::DetRng;
use eda_core::hash::FxHashMap;
use eda_ir::{Aig, AigLit, AigNode, IrError, analysis, sim};
use eda_verify::{CecOptions, CecVerdict, VerifyError};
use egg::{EGraph, Id, Runner, StopReason};
use extract::{AreaProxy, Built, DepthProxy, Index, Inputs};
use rayon::prelude::*;
use std::time::Duration;

/// Errors of the e-graph layer.
#[derive(Debug, thiserror::Error)]
pub enum EgraphError {
    /// Out-of-range options.
    #[error("invalid options: {0}")]
    Options(String),
    /// A rewrite rule that does not parse or binds no right-hand variable.
    #[error("invalid rewrite rule `{name}`: {message}")]
    Rule {
        /// Rule name.
        name: String,
        /// What is wrong with it.
        message: String,
    },
    /// An IR operation failed (a bug: windows are spliced only where the
    /// graph allows it).
    #[error(transparent)]
    Ir(#[from] IrError),
    /// The SAT-based window check failed to run.
    #[error(transparent)]
    Verify(#[from] VerifyError),
}

/// Saturation limits, per window.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SaturationLimits {
    /// Stop once the e-graph has more e-nodes.
    pub nodes: usize,
    /// Stop after this many rounds of rule applications.
    pub iterations: usize,
    /// Stop after this long. `None` (the default) keeps results
    /// independent of machine speed.
    pub time: Option<Duration>,
}

impl Default for SaturationLimits {
    fn default() -> Self {
        Self {
            nodes: 4_000,
            iterations: 3,
            time: None,
        }
    }
}

/// Options of [`optimize`] and [`to_choices`].
#[derive(Clone, Debug)]
pub struct EgraphOptions {
    /// Window size limits.
    pub windows: WindowOptions,
    /// Rules used for saturation.
    pub rules: RuleSet,
    /// Saturation limits per window.
    pub limits: SaturationLimits,
    /// Merge e-classes of equal function (see [`TtAnalysis`]).
    pub functional: bool,
    /// Randomised area extractions per window, besides the depth and area
    /// ones (none by default: on the EPFL set they were the only best
    /// candidate in 7 of 3,668 improved windows).
    pub random_candidates: usize,
    /// Seed of the randomised extractions (window `i` of a pass uses
    /// stream `i`).
    pub seed: u64,
    /// Rounds of [`optimize`] (windows are recomputed on the result of the
    /// previous round); it stops early after a round that changes nothing.
    /// [`to_choices`] makes one round.
    pub passes: usize,
    /// Also prove every changed window with SAT-based CEC (exhaustive
    /// simulation over the leaves checks every window regardless).
    pub verify: bool,
}

impl Default for EgraphOptions {
    fn default() -> Self {
        Self {
            windows: WindowOptions::default(),
            rules: RuleSet::Boolean,
            limits: SaturationLimits::default(),
            functional: true,
            random_candidates: 0,
            seed: 0,
            passes: 1,
            verify: false,
        }
    }
}

impl EgraphOptions {
    fn validate(&self) -> Result<(), EgraphError> {
        self.windows.validate()?;
        if self.limits.nodes == 0 || self.limits.iterations == 0 || self.passes == 0 {
            return Err(EgraphError::Options(
                "saturation limits and passes must be positive".into(),
            ));
        }
        Ok(())
    }
}

/// What a run did.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct EgraphReport {
    /// AND nodes before ([`optimize`] counts them after removing dangling
    /// nodes).
    pub ands_before: usize,
    /// AND nodes after (for [`to_choices`], including the alternatives).
    pub ands_after: usize,
    /// Depth before.
    pub depth_before: u32,
    /// Depth after.
    pub depth_after: u32,
    /// Windows processed (over all rounds).
    pub windows: usize,
    /// Windows whose saturation reached a fixpoint within the limits.
    pub saturated: usize,
    /// Windows replaced ([`optimize`]).
    pub improved: usize,
    /// Choices added ([`to_choices`]).
    pub choices_added: usize,
    /// Windows left unchanged because a rule proved unsound or a candidate
    /// failed verification (zero with the built-in rules).
    pub rejected: usize,
    /// E-nodes over all windows after saturation.
    pub egraph_nodes: usize,
    /// E-classes over all windows after saturation.
    pub egraph_classes: usize,
}

/// Rewrites `aig` window by window, keeping each window's best candidate
/// under `cost` when it is strictly cheaper than the window, as measured in
/// the graph at the time of the replacement. Returns the new graph,
/// compacted, and a report. Choices of `aig` are dropped.
///
/// The result is equivalent to `aig` output by output (latches and their
/// next-state functions keep their order). The AND count does not grow
/// with [`AreaCost`] or [`AreaKeepDepth`], and no node gets deeper (so
/// neither does the graph) with [`AreaKeepDepth`] or [`DepthThenArea`].
///
/// # Errors
/// [`EgraphError::Options`] for invalid options; [`EgraphError::Rule`] for
/// a built-in rule that does not parse; [`EgraphError::Verify`] if the SAT
/// check cannot run; [`EgraphError::Ir`] on an internal splicing error.
pub fn optimize(
    aig: &Aig,
    opts: &EgraphOptions,
    cost: &dyn CostModel,
) -> Result<(Aig, EgraphReport), EgraphError> {
    opts.validate()?;
    let rules = opts.rules.rewrites()?;
    let mut g = aig.clone();
    g.clear_choices();
    // Exact levels: the splice-time check compares them.
    let _ = g.compact();
    let mut report = EgraphReport {
        ands_before: g.num_ands(),
        depth_before: analysis::depth(&g),
        ..EgraphReport::default()
    };
    for _ in 0..opts.passes {
        if optimize_pass(&mut g, opts, &rules, cost, &mut report)? == 0 {
            break;
        }
    }
    report.ands_after = g.num_ands();
    report.depth_after = analysis::depth(&g);
    tracing::info!(
        target: "eda_egraph",
        windows = report.windows,
        improved = report.improved,
        ands_before = report.ands_before,
        ands_after = report.ands_after,
        depth_before = report.depth_before,
        depth_after = report.depth_after,
        "e-graph optimisation"
    );
    Ok((g, report))
}

/// One round of [`optimize`] on a compacted graph; returns the number of
/// windows replaced and leaves `g` compacted.
fn optimize_pass(
    g: &mut Aig,
    opts: &EgraphOptions,
    rules: &[BoolRewrite],
    cost: &dyn CostModel,
    report: &mut EgraphReport,
) -> Result<usize, EgraphError> {
    let wins = windows(g, &opts.windows)?;
    let levels = analysis::levels(g);
    let models = [cost];
    let ctx = Ctx {
        opts,
        rules,
        levels: &levels,
        models: &models,
    };
    let outcomes = run_windows(g, &wins, &ctx)?;
    report.absorb(&outcomes);
    let mut improved = 0;
    // From the outputs towards the inputs. A replacement only rewrites the
    // fanout cone of its root and frees nodes no longer referenced, so the
    // cone of a later window (in the fanin of its root) is unchanged, with
    // exact levels, as long as its root is alive.
    for (w, o) in wins.iter().zip(&outcomes).rev() {
        let Some(b) = o.recipes.first() else { continue };
        if !g.is_live(w.root) {
            continue;
        }
        let inputs: Vec<AigLit> = w.leaves.iter().chain(&w.shared).map(|n| n.lit()).collect();
        let before = g.num_ands();
        let new = extract::copy_into(g, &b.aig, b.root, &inputs);
        if new == w.root.lit() {
            continue;
        }
        // Exact costs in the graph: the new nodes against the nodes the
        // replacement frees (computed with the new nodes in place, so nodes
        // they reuse do not count as freed), and graph levels.
        let added = (g.num_ands() - before) as u32;
        let freed = analysis::mffc(g, w.root).nodes.len() as u32;
        let arrival: Vec<u32> = inputs.iter().map(|l| g.level(l.node())).collect();
        let now = Candidate {
            aig: &b.aig,
            root: b.root,
            leaf_arrival: &arrival,
            metrics: Metrics {
                ands: added,
                depth: g.level(new.node()),
            },
            original: Metrics {
                ands: freed,
                depth: g.level(w.root),
            },
        };
        let was = Candidate {
            metrics: now.original,
            ..now
        };
        if cost.cost(&now) < cost.cost(&was) {
            g.replace(w.root, new)?;
            improved += 1;
        }
    }
    // Rejected candidates leave dangling nodes; compaction also makes the
    // levels exact again for the next round.
    let _ = g.compact();
    report.improved += improved;
    Ok(improved)
}

/// Adds, for every window root, the best candidates under [`AreaCost`] and
/// [`DepthThenArea`] as choices (when strictly better than the window and
/// different from it), for choice-aware mapping (ADR-005). The original
/// structure stays the representative, so the outputs are unchanged.
/// Returns a report; alternatives that could not be added are removed.
///
/// # Errors
/// As [`optimize`].
pub fn to_choices(aig: &mut Aig, opts: &EgraphOptions) -> Result<EgraphReport, EgraphError> {
    opts.validate()?;
    let mut report = EgraphReport {
        ands_before: aig.num_ands(),
        depth_before: analysis::depth(aig),
        ..EgraphReport::default()
    };
    let wins = windows(aig, &opts.windows)?;
    let rules = opts.rules.rewrites()?;
    let levels = analysis::levels(aig);
    let models: [&dyn CostModel; 2] = [&AreaCost, &DepthThenArea];
    let ctx = Ctx {
        opts,
        rules: &rules,
        levels: &levels,
        models: &models,
    };
    let outcomes = run_windows(aig, &wins, &ctx)?;
    report.absorb(&outcomes);
    for (w, o) in wins.iter().zip(&outcomes) {
        if aig.choice_repr(w.root).is_some() {
            continue;
        }
        let inputs: Vec<AigLit> = w.leaves.iter().chain(&w.shared).map(|n| n.lit()).collect();
        for b in &o.recipes {
            let new = extract::copy_into(aig, &b.aig, b.root, &inputs);
            if new.node() != w.root && aig.is_and(new.node()) && aig.add_choice(w.root, new).is_ok()
            {
                report.choices_added += 1;
            }
        }
    }
    aig.remove_dangling();
    report.ands_after = aig.num_ands();
    report.depth_after = analysis::depth(aig);
    Ok(report)
}

/// Shared, read-only state of the per-window workers.
struct Ctx<'a> {
    opts: &'a EgraphOptions,
    rules: &'a [BoolRewrite],
    levels: &'a [u32],
    models: &'a [&'a dyn CostModel],
}

/// What happened to one window.
#[derive(Debug, Default)]
struct Outcome {
    /// Verified candidates, at most one per cost model, strictly better
    /// than the window under that model.
    recipes: Vec<Built>,
    saturated: bool,
    nodes: usize,
    classes: usize,
    rejected: usize,
}

impl EgraphReport {
    fn absorb(&mut self, outcomes: &[Outcome]) {
        self.windows += outcomes.len();
        for o in outcomes {
            self.saturated += usize::from(o.saturated);
            self.egraph_nodes += o.nodes;
            self.egraph_classes += o.classes;
            self.rejected += o.rejected;
        }
    }
}

fn run_windows(aig: &Aig, wins: &[Window], ctx: &Ctx<'_>) -> Result<Vec<Outcome>, EgraphError> {
    wins.par_iter()
        .enumerate()
        .map(|(i, w)| process(aig, w, i, ctx))
        .collect()
}

fn lit_id(eg: &mut EGraph<BoolLang, TtAnalysis>, ids: &FxHashMap<AigNode, Id>, l: AigLit) -> Id {
    let id = ids[&l.node()];
    if l.is_compl() {
        eg.add(BoolLang::Not(id))
    } else {
        id
    }
}

fn candidate<'a>(b: &'a Built, original: &Built, arrival: &'a [u32]) -> Candidate<'a> {
    Candidate {
        aig: &b.aig,
        root: b.root,
        leaf_arrival: arrival,
        metrics: b.metrics,
        original: original.metrics,
    }
}

/// Steps 1–5 of the crate documentation for window `w` (the `index`-th).
fn process(aig: &Aig, w: &Window, index: usize, ctx: &Ctx<'_>) -> Result<Outcome, EgraphError> {
    let arrival: Vec<u32> = w
        .leaves
        .iter()
        .chain(&w.shared)
        .map(|l| ctx.levels[l.index()])
        .collect();
    let ins = Inputs {
        arrival: &arrival,
        leaves: w.leaves.len(),
    };
    let original = extract::window_aig(aig, w, &arrival);
    let k = w.leaves.len() as u32;
    let mut eg: EGraph<BoolLang, TtAnalysis> = EGraph::new(TtAnalysis::new(k, ctx.opts.functional));
    eg.add(BoolLang::Const(false));
    eg.add(BoolLang::Const(true));
    let mut ids: FxHashMap<AigNode, Id> = FxHashMap::default();
    for (i, &l) in w.leaves.iter().enumerate() {
        ids.insert(l, eg.add(BoolLang::Var(Leaf(i as u32))));
    }
    // Shared nodes only depend on leaves and shared nodes; the interior may
    // use all three. Each shared node is also a free signal.
    for &n in w.shared.iter().chain(&w.interior) {
        let (a, b) = (aig.fanin0(n), aig.fanin1(n));
        let ia = lit_id(&mut eg, &ids, a);
        let ib = lit_id(&mut eg, &ids, b);
        ids.insert(n, eg.add(BoolLang::And([ia, ib])));
    }
    for &n in &w.shared {
        let table = eg[ids[&n]].data.clone();
        let s = eg.analysis.add_signal(table);
        let sig = eg.add(BoolLang::Sig(s));
        eg.union(sig, ids[&n]);
    }
    let root = ids[&w.root];
    eg.rebuild();
    let limits = &ctx.opts.limits;
    let runner: Runner<BoolLang, TtAnalysis> = Runner::default()
        .with_egraph(eg)
        .with_node_limit(limits.nodes)
        .with_iter_limit(limits.iterations)
        .with_time_limit(limits.time.unwrap_or(Duration::MAX))
        .run(ctx.rules);
    let saturated = matches!(runner.stop_reason, Some(StopReason::Saturated));
    let mut eg = runner.egraph;
    eg.rebuild();
    let mut out = Outcome {
        saturated,
        nodes: eg.total_size(),
        classes: eg.number_of_classes(),
        ..Outcome::default()
    };
    if eg.analysis.is_unsound() {
        out.rejected = 1;
        return Ok(out);
    }
    let ix = Index::new(&eg);
    let rc = ix.class(&eg, root);
    let mut sels = vec![
        extract::knuth(&ix, &DepthProxy { inputs: ins }),
        extract::knuth(&ix, &AreaProxy::new(ins)),
    ];
    let mut rng = DetRng::seed_from_u64(ctx.opts.seed).fork(index as u64);
    for _ in 0..ctx.opts.random_candidates {
        let p = AreaProxy::randomized(ins, ix.num_nodes(), &mut rng);
        sels.push(extract::knuth(&ix, &p));
    }
    let mut built: Vec<Option<Built>> = sels
        .iter()
        .filter_map(|s| extract::build(&ix, s, rc, ins))
        .map(Some)
        .collect();
    let mut chosen: Vec<usize> = Vec::new();
    for m in ctx.models {
        let base = m.cost(&candidate(&original, &original, &arrival));
        let mut best: Option<(u64, usize)> = None;
        for (i, b) in built.iter().enumerate() {
            let Some(b) = b else { continue };
            let c = m.cost(&candidate(b, &original, &arrival));
            if c < base && best.is_none_or(|(bc, _)| c < bc) {
                best = Some((c, i));
            }
        }
        if let Some((_, i)) = best
            && !chosen.contains(&i)
        {
            chosen.push(i);
        }
    }
    if chosen.is_empty() {
        return Ok(out);
    }
    let reference = extract::cone_aig(aig, w);
    let expected = sim::exhaustive(&reference)?;
    for i in chosen {
        let Some(b) = built[i].take() else { continue };
        let composed = extract::compose(aig, w, &b);
        let mut ok = sim::exhaustive(&composed)? == expected;
        if ok && ctx.opts.verify {
            let r = eda_verify::cec(&reference, &composed, &CecOptions::default())?;
            ok = matches!(r.verdict, CecVerdict::Equivalent);
        }
        if ok {
            out.recipes.push(b);
        } else {
            out.rejected += 1;
        }
    }
    Ok(out)
}
