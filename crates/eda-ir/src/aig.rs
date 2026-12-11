//! The structurally hashed And-Inverter Graph.
//!
//! ## Storage (ADR-002, ADR-003)
//! Struct-of-arrays indexed by [`AigNode`]: `kind`, `fanin0`, `fanin1`,
//! `refs`, `level`, plus intrusive doubly-linked fanout lists over *fanin
//! edges* (`edge = 2·node + slot`): `fo_head[node]`, `fo_next[edge]`,
//! `fo_prev[edge]`. Adding or removing a fanout is `O(1)` and allocation-free.
//!
//! Primary outputs, latch next-state / enable / reset functions and the
//! AIGER 1.9 property sections (bad, constraint, justice, fairness) are
//! *sinks*: literals stored in side tables, not nodes. They contribute to
//! `refs`. Inputs, latch outputs and the constant are leaf nodes.
//!
//! ## Structural hashing (ADR-004)
//! `and(a, b)` normalises the operands with the one-level identities
//! (`a∧0 = 0`, `a∧1 = a`, `a∧a = a`, `a∧¬a = 0`) and — unless disabled in
//! [`StrashConfig`] — the two-level rules of Brummayer & Biere, *Local
//! Two-Level And-Inverter Graph Minimization without Blowup* (MEMICS 2006):
//! contradiction, idempotence, subsumption, resolution and asymmetric
//! substitution. The canonical pair `(min, max)` of raw literals is then
//! looked up in an `FxHashMap<u64, AigNode>` keyed by the packed pair.
//!
//! ## Choices (ADR-005)
//! Functionally equivalent nodes form classes headed by a representative;
//! members are kept alive by a virtual reference.
//!
//! ## Levels
//! `level` is kept *consistent* (`level(n) > level(fanin)`) under
//! [`Aig::replace`] by raising levels along the fanout; it is exact after
//! construction and after [`Aig::compact`]. Consistency makes level-pruned
//! reachability checks sound and a level-bucketed order topological.

use crate::error::IrError;
use crate::lit::{AigLit, AigNode, MAX_NODE};
use eda_core::hash::{FxHashMap, FxHashSet};
use eda_core::{IndexVec, Interner, Symbol};

eda_core::define_index! {
    /// Index of a primary input.
    pub struct InputId;
}
eda_core::define_index! {
    /// Index of a primary output.
    pub struct OutputId;
}
eda_core::define_index! {
    /// Index of a latch (sequential element).
    pub struct LatchId;
}
eda_core::define_index! {
    /// Index of a clock domain.
    pub struct ClockDomainId;
}

const NIL: u32 = u32::MAX;

/// The kind of a node.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum NodeKind {
    /// The constant-0 node (index 0).
    Const0 = 0,
    /// A primary input.
    Input = 1,
    /// The output (current state) of a latch.
    Latch = 2,
    /// A two-input AND.
    And = 3,
    /// Removed node; index kept until [`Aig::compact`].
    Dead = 4,
    /// Transient state inside [`Aig::replace`]: detached and awaiting
    /// replacement. Never observable after a public method returns.
    Pending = 5,
}

/// Initial value of a latch.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash, Default)]
pub enum LatchInit {
    /// Initialised to 0 (AIGER default).
    #[default]
    Zero,
    /// Initialised to 1.
    One,
    /// Uninitialised / don't-care.
    X,
}

/// Reset behaviour of a latch.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum ResetKind {
    /// Reset is sampled at the active clock edge.
    Sync,
    /// Reset acts asynchronously. Cycle-based simulation and AIGER lowering
    /// approximate it as synchronous (see [`Aig::lower_latch_controls`]).
    Async,
}

/// Reset attribute of a latch.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub struct Reset {
    /// Active-high reset condition (complement the literal for active-low).
    pub signal: AigLit,
    /// Synchronous or asynchronous.
    pub kind: ResetKind,
    /// Value loaded while reset is active.
    pub value: bool,
}

/// Active clock edge.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash, Default)]
pub enum ClockEdge {
    /// Rising edge.
    #[default]
    Rising,
    /// Falling edge.
    Falling,
}

/// A clock domain: latches of one domain are clocked together.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub struct ClockDomain {
    /// Clock name.
    pub name: Symbol,
    /// Active edge.
    pub edge: ClockEdge,
}

/// A latch / D flip-flop.
///
/// Next-state semantics per active clock edge:
/// `d = enable ? next : q; if reset { d = reset_value }; q' = d`.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub struct Latch {
    /// The node carrying the current state `q`.
    pub node: AigNode,
    /// Next-state function.
    pub next: AigLit,
    /// Initial value.
    pub init: LatchInit,
    /// Optional clock enable.
    pub enable: Option<AigLit>,
    /// Optional reset.
    pub reset: Option<Reset>,
    /// Clock domain.
    pub domain: ClockDomainId,
}

/// Structural hashing configuration.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct StrashConfig {
    /// Apply the Brummayer–Biere two-level rules.
    pub two_level: bool,
}

impl Default for StrashConfig {
    fn default() -> Self {
        Self { two_level: true }
    }
}

/// Mapping from old node indices to literals of a rebuilt graph.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Remap {
    map: Vec<AigLit>,
}

impl Remap {
    /// New literal of old node `n` (`None` if removed).
    #[must_use]
    pub fn node(&self, n: AigNode) -> Option<AigLit> {
        self.map.get(n.index()).copied().filter(|l| l.is_valid())
    }

    /// New literal of old literal `l` (`None` if removed).
    #[must_use]
    pub fn lit(&self, l: AigLit) -> Option<AigLit> {
        self.node(l.node()).map(|m| m ^ l.is_compl())
    }

    /// Number of old nodes covered.
    #[must_use]
    pub fn len(&self) -> usize {
        self.map.len()
    }

    /// `true` if empty.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.map.is_empty()
    }
}

/// Counts of the graph's components.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Default)]
pub struct AigStats {
    /// Primary inputs.
    pub inputs: usize,
    /// Primary outputs.
    pub outputs: usize,
    /// Latches.
    pub latches: usize,
    /// Live AND nodes.
    pub ands: usize,
    /// Maximum consistent level over sinks.
    pub depth: u32,
}

enum Norm {
    Lit(AigLit),
    Pair(AigLit, AigLit),
}

enum TwoLevel {
    None,
    Lit(AigLit),
    Pair(AigLit, AigLit),
}

/// A structurally hashed And-Inverter Graph with latches and choices.
#[derive(Clone, Debug)]
pub struct Aig {
    kind: Vec<NodeKind>,
    fanin0: Vec<AigLit>,
    fanin1: Vec<AigLit>,
    refs: Vec<u32>,
    level: Vec<u32>,
    fo_head: Vec<u32>,
    fo_next: Vec<u32>,
    fo_prev: Vec<u32>,
    strash: FxHashMap<u64, AigNode>,
    inputs: IndexVec<InputId, AigNode>,
    outputs: IndexVec<OutputId, AigLit>,
    output_names: IndexVec<OutputId, Option<Symbol>>,
    latches: IndexVec<LatchId, Latch>,
    domains: IndexVec<ClockDomainId, ClockDomain>,
    bad: Vec<AigLit>,
    constraints: Vec<AigLit>,
    justice: Vec<Vec<AigLit>>,
    fairness: Vec<AigLit>,
    names: Interner,
    node_names: FxHashMap<AigNode, Symbol>,
    choice_next: Vec<AigNode>,
    choice_repr: Vec<AigLit>,
    num_ands: usize,
    config: StrashConfig,
    model_name: Option<String>,
    comments: Vec<String>,
}

impl Default for Aig {
    fn default() -> Self {
        Self::new()
    }
}

#[inline]
const fn strash_key(a: AigLit, b: AigLit) -> u64 {
    ((a.raw() as u64) << 32) | b.raw() as u64
}

impl Aig {
    // ===================================================================
    // Construction
    // ===================================================================

    /// Creates an empty graph containing only the constant node, with the
    /// default [`StrashConfig`].
    #[must_use]
    pub fn new() -> Self {
        Self::with_config(StrashConfig::default())
    }

    /// Creates an empty graph with an explicit hashing configuration.
    #[must_use]
    pub fn with_config(config: StrashConfig) -> Self {
        let mut aig = Self {
            kind: Vec::new(),
            fanin0: Vec::new(),
            fanin1: Vec::new(),
            refs: Vec::new(),
            level: Vec::new(),
            fo_head: Vec::new(),
            fo_next: Vec::new(),
            fo_prev: Vec::new(),
            strash: FxHashMap::default(),
            inputs: IndexVec::new(),
            outputs: IndexVec::new(),
            output_names: IndexVec::new(),
            latches: IndexVec::new(),
            domains: IndexVec::new(),
            bad: Vec::new(),
            constraints: Vec::new(),
            justice: Vec::new(),
            fairness: Vec::new(),
            names: Interner::new(),
            node_names: FxHashMap::default(),
            choice_next: Vec::new(),
            choice_repr: Vec::new(),
            num_ands: 0,
            config,
            model_name: None,
            comments: Vec::new(),
        };
        aig.alloc_node(NodeKind::Const0, AigLit::FALSE, AigLit::FALSE);
        let clk = aig.names.intern("clk");
        aig.domains.push(ClockDomain {
            name: clk,
            edge: ClockEdge::Rising,
        });
        aig
    }

    /// Reserves capacity for `n` additional nodes.
    pub fn reserve(&mut self, n: usize) {
        self.kind.reserve(n);
        self.fanin0.reserve(n);
        self.fanin1.reserve(n);
        self.refs.reserve(n);
        self.level.reserve(n);
        self.fo_head.reserve(n);
        self.fo_next.reserve(2 * n);
        self.fo_prev.reserve(2 * n);
        self.strash.reserve(n);
    }

    /// The hashing configuration.
    #[must_use]
    pub fn config(&self) -> StrashConfig {
        self.config
    }

    fn alloc_node(&mut self, kind: NodeKind, f0: AigLit, f1: AigLit) -> AigNode {
        let idx = self.kind.len();
        assert!(
            idx <= MAX_NODE as usize,
            "AIG capacity exceeded (2^31 - 1 nodes)"
        );
        self.kind.push(kind);
        self.fanin0.push(f0);
        self.fanin1.push(f1);
        self.refs.push(0);
        self.level.push(0);
        self.fo_head.push(NIL);
        self.fo_next.push(NIL);
        self.fo_next.push(NIL);
        self.fo_prev.push(NIL);
        self.fo_prev.push(NIL);
        if !self.choice_next.is_empty() {
            self.choice_next.push(AigNode::INVALID);
            self.choice_repr.push(AigLit::INVALID);
        }
        AigNode::from_raw(idx as u32)
    }

    /// Adds a primary input and returns its positive literal.
    pub fn add_input(&mut self) -> AigLit {
        let id = self.inputs.next_index();
        let n = self.alloc_node(NodeKind::Input, AigLit::from_raw(id.raw()), AigLit::FALSE);
        self.inputs.push(n);
        n.lit()
    }

    /// Adds a named primary input.
    pub fn add_named_input(&mut self, name: &str) -> AigLit {
        let l = self.add_input();
        self.set_node_name(l.node(), name);
        l
    }

    /// Adds `n` inputs, returning their literals (LSB first for words).
    pub fn add_inputs(&mut self, n: usize) -> Vec<AigLit> {
        (0..n).map(|_| self.add_input()).collect()
    }

    /// Adds a primary output driven by `lit`.
    ///
    /// # Panics
    /// Panics if `lit` does not refer to a live node.
    pub fn add_output(&mut self, lit: AigLit) -> OutputId {
        self.assert_live(lit);
        self.add_ref(lit.node());
        self.output_names.push(None);
        self.outputs.push(lit)
    }

    /// Adds a named primary output.
    ///
    /// # Panics
    /// Panics if `lit` does not refer to a live node.
    pub fn add_named_output(&mut self, name: &str, lit: AigLit) -> OutputId {
        let id = self.add_output(lit);
        self.output_names[id] = Some(self.names.intern(name));
        id
    }

    /// Redirects output `id` to `lit`.
    ///
    /// # Panics
    /// Panics if `lit` is not live or `id` is out of range.
    pub fn set_output(&mut self, id: OutputId, lit: AigLit) {
        self.assert_live(lit);
        self.add_ref(lit.node());
        let old = std::mem::replace(&mut self.outputs[id], lit);
        self.deref(old.node());
    }

    /// Adds a clock domain.
    pub fn add_clock_domain(&mut self, name: &str, edge: ClockEdge) -> ClockDomainId {
        let name = self.names.intern(name);
        self.domains.push(ClockDomain { name, edge })
    }

    /// Adds a latch in the default clock domain with next state `FALSE`
    /// (set it with [`Aig::set_latch_next`]). Returns the latch and the
    /// literal of its current-state output.
    pub fn add_latch(&mut self, init: LatchInit) -> (LatchId, AigLit) {
        self.add_latch_in(init, ClockDomainId::from_raw(0))
    }

    /// Adds a latch in clock domain `domain`.
    ///
    /// # Panics
    /// Panics if `domain` does not exist.
    pub fn add_latch_in(&mut self, init: LatchInit, domain: ClockDomainId) -> (LatchId, AigLit) {
        assert!(
            domain.raw() < self.domains.len() as u32,
            "unknown clock domain {domain:?}"
        );
        let id = self.latches.next_index();
        let n = self.alloc_node(NodeKind::Latch, AigLit::from_raw(id.raw()), AigLit::FALSE);
        self.add_ref(AigNode::CONST0);
        self.latches.push(Latch {
            node: n,
            next: AigLit::FALSE,
            init,
            enable: None,
            reset: None,
            domain,
        });
        (id, n.lit())
    }

    /// Sets the next-state function of a latch.
    ///
    /// # Panics
    /// Panics if `next` is not live.
    pub fn set_latch_next(&mut self, latch: LatchId, next: AigLit) {
        self.assert_live(next);
        self.add_ref(next.node());
        let old = std::mem::replace(&mut self.latches[latch].next, next);
        self.deref(old.node());
    }

    /// Sets (or clears) the clock enable of a latch.
    ///
    /// # Panics
    /// Panics if `enable` is not live.
    pub fn set_latch_enable(&mut self, latch: LatchId, enable: Option<AigLit>) {
        if let Some(e) = enable {
            self.assert_live(e);
            self.add_ref(e.node());
        }
        if let Some(old) = std::mem::replace(&mut self.latches[latch].enable, enable) {
            self.deref(old.node());
        }
    }

    /// Sets (or clears) the reset of a latch.
    ///
    /// # Panics
    /// Panics if the reset signal is not live.
    pub fn set_latch_reset(&mut self, latch: LatchId, reset: Option<Reset>) {
        if let Some(r) = reset {
            self.assert_live(r.signal);
            self.add_ref(r.signal.node());
        }
        if let Some(old) = std::mem::replace(&mut self.latches[latch].reset, reset) {
            self.deref(old.signal.node());
        }
    }

    /// Sets the initial value of a latch.
    pub fn set_latch_init(&mut self, latch: LatchId, init: LatchInit) {
        self.latches[latch].init = init;
    }

    /// Adds an AIGER 1.9 bad-state property.
    ///
    /// # Panics
    /// Panics if `lit` is not live.
    pub fn add_bad(&mut self, lit: AigLit) {
        self.assert_live(lit);
        self.add_ref(lit.node());
        self.bad.push(lit);
    }

    /// Adds an AIGER 1.9 invariant constraint.
    ///
    /// # Panics
    /// Panics if `lit` is not live.
    pub fn add_constraint(&mut self, lit: AigLit) {
        self.assert_live(lit);
        self.add_ref(lit.node());
        self.constraints.push(lit);
    }

    /// Adds an AIGER 1.9 justice property (a set of literals that must be
    /// true infinitely often).
    ///
    /// # Panics
    /// Panics if a literal is not live.
    pub fn add_justice(&mut self, lits: Vec<AigLit>) {
        for &l in &lits {
            self.assert_live(l);
            self.add_ref(l.node());
        }
        self.justice.push(lits);
    }

    /// Adds an AIGER 1.9 fairness constraint.
    ///
    /// # Panics
    /// Panics if `lit` is not live.
    pub fn add_fairness(&mut self, lit: AigLit) {
        self.assert_live(lit);
        self.add_ref(lit.node());
        self.fairness.push(lit);
    }

    /// Sets the model name (used by BLIF `.model`).
    pub fn set_model_name(&mut self, name: impl Into<String>) {
        self.model_name = Some(name.into());
    }

    /// The model name, if any.
    #[must_use]
    pub fn model_name(&self) -> Option<&str> {
        self.model_name.as_deref()
    }

    /// Adds a free-form comment (written into the AIGER comment section).
    pub fn add_comment(&mut self, c: impl Into<String>) {
        self.comments.push(c.into());
    }

    /// Comments.
    #[must_use]
    pub fn comments(&self) -> &[String] {
        &self.comments
    }

    // ===================================================================
    // Names
    // ===================================================================

    /// Names a node (inputs, latches or internal nodes).
    pub fn set_node_name(&mut self, n: AigNode, name: &str) {
        let s = self.names.intern(name);
        self.node_names.insert(n, s);
    }

    /// Name of a node, if any.
    #[must_use]
    pub fn node_name(&self, n: AigNode) -> Option<&str> {
        self.node_names.get(&n).map(|&s| self.names.resolve(s))
    }

    /// Names output `id`.
    pub fn set_output_name(&mut self, id: OutputId, name: &str) {
        self.output_names[id] = Some(self.names.intern(name));
    }

    /// Name of output `id`, if any.
    #[must_use]
    pub fn output_name(&self, id: OutputId) -> Option<&str> {
        self.output_names
            .get(id)
            .copied()
            .flatten()
            .map(|s| self.names.resolve(s))
    }

    /// Name of input `id`, if any.
    #[must_use]
    pub fn input_name(&self, id: InputId) -> Option<&str> {
        self.node_name(self.inputs[id])
    }

    /// Name of latch `id`, if any.
    #[must_use]
    pub fn latch_name(&self, id: LatchId) -> Option<&str> {
        self.node_name(self.latches[id].node)
    }

    /// Name of a clock domain.
    #[must_use]
    pub fn clock_domain_name(&self, id: ClockDomainId) -> &str {
        self.names.resolve(self.domains[id].name)
    }

    /// The string interner holding all names.
    #[must_use]
    pub fn interner(&self) -> &Interner {
        &self.names
    }

    // ===================================================================
    // Accessors
    // ===================================================================

    /// Total number of node slots (including constant and dead nodes).
    #[must_use]
    #[inline]
    pub fn num_nodes(&self) -> usize {
        self.kind.len()
    }

    /// Number of live AND nodes.
    #[must_use]
    #[inline]
    pub fn num_ands(&self) -> usize {
        self.num_ands
    }

    /// Number of primary inputs.
    #[must_use]
    #[inline]
    pub fn num_inputs(&self) -> usize {
        self.inputs.len()
    }

    /// Number of primary outputs.
    #[must_use]
    #[inline]
    pub fn num_outputs(&self) -> usize {
        self.outputs.len()
    }

    /// Number of latches.
    #[must_use]
    #[inline]
    pub fn num_latches(&self) -> usize {
        self.latches.len()
    }

    /// Kind of node `n`.
    #[must_use]
    #[inline]
    pub fn kind(&self, n: AigNode) -> NodeKind {
        self.kind[n.index()]
    }

    /// `true` if `n` is an AND node.
    #[must_use]
    #[inline]
    pub fn is_and(&self, n: AigNode) -> bool {
        self.kind[n.index()] == NodeKind::And
    }

    /// `true` if `n` is a combinational input (constant, PI or latch output).
    #[must_use]
    #[inline]
    pub fn is_ci(&self, n: AigNode) -> bool {
        matches!(
            self.kind[n.index()],
            NodeKind::Const0 | NodeKind::Input | NodeKind::Latch
        )
    }

    /// `true` if `n` exists and is not dead.
    #[must_use]
    #[inline]
    pub fn is_live(&self, n: AigNode) -> bool {
        n.index() < self.kind.len()
            && !matches!(self.kind[n.index()], NodeKind::Dead | NodeKind::Pending)
    }

    /// First fanin of AND node `n` (meaningless for other kinds).
    #[must_use]
    #[inline]
    pub fn fanin0(&self, n: AigNode) -> AigLit {
        self.fanin0[n.index()]
    }

    /// Second fanin of AND node `n` (meaningless for other kinds).
    #[must_use]
    #[inline]
    pub fn fanin1(&self, n: AigNode) -> AigLit {
        self.fanin1[n.index()]
    }

    /// Both fanins of an AND node, `None` for other kinds.
    #[must_use]
    #[inline]
    pub fn fanins(&self, n: AigNode) -> Option<(AigLit, AigLit)> {
        self.is_and(n)
            .then(|| (self.fanin0[n.index()], self.fanin1[n.index()]))
    }

    /// Number of references (AND fanouts, sinks and choice membership).
    #[must_use]
    #[inline]
    pub fn refs(&self, n: AigNode) -> u32 {
        self.refs[n.index()]
    }

    /// Consistent level (exact after construction or compaction).
    #[must_use]
    #[inline]
    pub fn level(&self, n: AigNode) -> u32 {
        self.level[n.index()]
    }

    /// Iterates over the AND fanouts of `n` (each fanout appears once per
    /// edge; an AND never has both fanins on the same node).
    pub fn fanouts(&self, n: AigNode) -> impl Iterator<Item = AigNode> + '_ {
        let mut e = self.fo_head[n.index()];
        std::iter::from_fn(move || {
            if e == NIL {
                return None;
            }
            let cur = e;
            e = self.fo_next[cur as usize];
            Some(AigNode::from_raw(cur >> 1))
        })
    }

    /// Number of AND fanouts of `n`.
    #[must_use]
    pub fn fanout_count(&self, n: AigNode) -> usize {
        self.fanouts(n).count()
    }

    /// The node of input `id`.
    #[must_use]
    #[inline]
    pub fn input(&self, id: InputId) -> AigNode {
        self.inputs[id]
    }

    /// All input nodes in order.
    #[must_use]
    pub fn inputs(&self) -> &[AigNode] {
        self.inputs.as_slice()
    }

    /// Input index of an input node.
    #[must_use]
    pub fn input_index(&self, n: AigNode) -> Option<InputId> {
        (self.kind(n) == NodeKind::Input).then(|| InputId::from_raw(self.fanin0[n.index()].raw()))
    }

    /// Latch index of a latch node.
    #[must_use]
    pub fn latch_index(&self, n: AigNode) -> Option<LatchId> {
        (self.kind(n) == NodeKind::Latch).then(|| LatchId::from_raw(self.fanin0[n.index()].raw()))
    }

    /// Driver of output `id`.
    #[must_use]
    #[inline]
    pub fn output(&self, id: OutputId) -> AigLit {
        self.outputs[id]
    }

    /// All output drivers in order.
    #[must_use]
    pub fn outputs(&self) -> &[AigLit] {
        self.outputs.as_slice()
    }

    /// Latch `id`.
    #[must_use]
    pub fn latch(&self, id: LatchId) -> &Latch {
        &self.latches[id]
    }

    /// All latches.
    #[must_use]
    pub fn latches(&self) -> &[Latch] {
        self.latches.as_slice()
    }

    /// Clock domains.
    #[must_use]
    pub fn clock_domains(&self) -> &[ClockDomain] {
        self.domains.as_slice()
    }

    /// Bad-state properties.
    #[must_use]
    pub fn bad(&self) -> &[AigLit] {
        &self.bad
    }

    /// Invariant constraints.
    #[must_use]
    pub fn constraints(&self) -> &[AigLit] {
        &self.constraints
    }

    /// Justice properties.
    #[must_use]
    pub fn justice(&self) -> &[Vec<AigLit>] {
        &self.justice
    }

    /// Fairness constraints.
    #[must_use]
    pub fn fairness(&self) -> &[AigLit] {
        &self.fairness
    }

    /// Iterates over live AND nodes in index order.
    pub fn and_nodes(&self) -> impl Iterator<Item = AigNode> + '_ {
        self.kind
            .iter()
            .enumerate()
            .filter(|(_, k)| **k == NodeKind::And)
            .map(|(i, _)| AigNode::from_raw(i as u32))
    }

    /// Iterates over all live nodes in index order.
    pub fn live_nodes(&self) -> impl Iterator<Item = AigNode> + '_ {
        self.kind
            .iter()
            .enumerate()
            .filter(|(_, k)| !matches!(k, NodeKind::Dead | NodeKind::Pending))
            .map(|(i, _)| AigNode::from_raw(i as u32))
    }

    /// Calls `f` on every sink literal: outputs, latch next/enable/reset,
    /// bad, constraints, justice and fairness, in that order.
    pub fn for_each_sink(&self, mut f: impl FnMut(AigLit)) {
        self.outputs.iter().for_each(|&l| f(l));
        for l in &self.latches {
            f(l.next);
            if let Some(e) = l.enable {
                f(e);
            }
            if let Some(r) = l.reset {
                f(r.signal);
            }
        }
        self.bad.iter().for_each(|&l| f(l));
        self.constraints.iter().for_each(|&l| f(l));
        self.justice.iter().flatten().for_each(|&l| f(l));
        self.fairness.iter().for_each(|&l| f(l));
    }

    fn for_each_sink_mut(&mut self, mut f: impl FnMut(&mut AigLit)) {
        self.outputs.iter_mut().for_each(&mut f);
        for l in &mut self.latches {
            f(&mut l.next);
            if let Some(e) = &mut l.enable {
                f(e);
            }
            if let Some(r) = &mut l.reset {
                f(&mut r.signal);
            }
        }
        self.bad.iter_mut().for_each(&mut f);
        self.constraints.iter_mut().for_each(&mut f);
        self.justice.iter_mut().flatten().for_each(&mut f);
        self.fairness.iter_mut().for_each(&mut f);
    }

    /// Summary counts.
    #[must_use]
    pub fn stats(&self) -> AigStats {
        let mut depth = 0;
        self.for_each_sink(|l| depth = depth.max(self.level(l.node())));
        AigStats {
            inputs: self.num_inputs(),
            outputs: self.num_outputs(),
            latches: self.num_latches(),
            ands: self.num_ands,
            depth,
        }
    }

    // ===================================================================
    // Structural hashing
    // ===================================================================

    #[inline]
    #[track_caller]
    fn assert_live(&self, l: AigLit) {
        let n = l.node();
        assert!(
            n.index() < self.kind.len() && !matches!(self.kind[n.index()], NodeKind::Dead),
            "literal {l:?} does not refer to a live node"
        );
    }

    /// Validates a literal.
    ///
    /// # Errors
    /// [`IrError::InvalidLiteral`] / [`IrError::DeadNode`].
    pub fn check_lit(&self, l: AigLit) -> Result<(), IrError> {
        let n = l.node();
        if !l.is_valid() || n.index() >= self.kind.len() {
            return Err(IrError::InvalidLiteral(l.raw()));
        }
        if !self.is_live(n) {
            return Err(IrError::DeadNode(n.raw()));
        }
        Ok(())
    }

    /// Returns `a ∧ b`, reusing an existing node when possible.
    ///
    /// Expected `O(1)`.
    ///
    /// # Panics
    /// Panics if an operand does not refer to a live node.
    #[inline]
    pub fn and(&mut self, a: AigLit, b: AigLit) -> AigLit {
        self.assert_live(a);
        self.assert_live(b);
        match self.normalize(a, b) {
            Norm::Lit(l) => l,
            Norm::Pair(x, y) => match self.strash.get(&strash_key(x, y)) {
                Some(&n) => n.lit(),
                None => self.create_and(x, y).lit(),
            },
        }
    }

    /// Looks up `a ∧ b` without creating nodes. Returns the literal if the
    /// conjunction simplifies or already exists.
    #[must_use]
    pub fn find_and(&self, a: AigLit, b: AigLit) -> Option<AigLit> {
        match self.normalize(a, b) {
            Norm::Lit(l) => Some(l),
            Norm::Pair(x, y) => self.strash.get(&strash_key(x, y)).map(|n| n.lit()),
        }
    }

    fn create_and(&mut self, x: AigLit, y: AigLit) -> AigNode {
        let n = self.alloc_node(NodeKind::And, x, y);
        self.attach(n, x, y);
        self.num_ands += 1;
        n
    }

    /// Links `n = AND(x, y)` into strash, fanout lists, refs and levels.
    fn attach(&mut self, n: AigNode, x: AigLit, y: AigLit) {
        self.fanin0[n.index()] = x;
        self.fanin1[n.index()] = y;
        self.strash.insert(strash_key(x, y), n);
        self.add_ref(x.node());
        self.add_ref(y.node());
        self.fo_link(x.node(), 2 * n.raw());
        self.fo_link(y.node(), 2 * n.raw() + 1);
        self.level[n.index()] = 1 + self.level[x.node().index()].max(self.level[y.node().index()]);
    }

    /// Unlinks AND node `n` from strash, fanout lists and its fanins' refs.
    /// Returns the old fanins.
    fn detach(&mut self, n: AigNode) -> (AigLit, AigLit) {
        let (x, y) = (self.fanin0[n.index()], self.fanin1[n.index()]);
        self.strash.remove(&strash_key(x, y));
        self.fo_unlink(x.node(), 2 * n.raw());
        self.fo_unlink(y.node(), 2 * n.raw() + 1);
        self.refs[x.node().index()] -= 1;
        self.refs[y.node().index()] -= 1;
        (x, y)
    }

    #[inline]
    fn add_ref(&mut self, n: AigNode) {
        self.refs[n.index()] += 1;
    }

    #[inline]
    fn deref(&mut self, n: AigNode) {
        self.refs[n.index()] -= 1;
    }

    #[inline]
    fn fo_link(&mut self, n: AigNode, edge: u32) {
        let head = self.fo_head[n.index()];
        self.fo_next[edge as usize] = head;
        self.fo_prev[edge as usize] = NIL;
        if head != NIL {
            self.fo_prev[head as usize] = edge;
        }
        self.fo_head[n.index()] = edge;
    }

    #[inline]
    fn fo_unlink(&mut self, n: AigNode, edge: u32) {
        let (prev, next) = (self.fo_prev[edge as usize], self.fo_next[edge as usize]);
        if prev == NIL {
            self.fo_head[n.index()] = next;
        } else {
            self.fo_next[prev as usize] = next;
        }
        if next != NIL {
            self.fo_prev[next as usize] = prev;
        }
        self.fo_next[edge as usize] = NIL;
        self.fo_prev[edge as usize] = NIL;
    }

    #[inline]
    fn and_fanins(&self, l: AigLit) -> Option<(AigLit, AigLit)> {
        let n = l.node();
        (self.kind[n.index()] == NodeKind::And)
            .then(|| (self.fanin0[n.index()], self.fanin1[n.index()]))
    }

    fn normalize(&self, mut a: AigLit, mut b: AigLit) -> Norm {
        loop {
            if a == b {
                return Norm::Lit(a);
            }
            if a == !b || a == AigLit::FALSE || b == AigLit::FALSE {
                return Norm::Lit(AigLit::FALSE);
            }
            if a == AigLit::TRUE {
                return Norm::Lit(b);
            }
            if b == AigLit::TRUE {
                return Norm::Lit(a);
            }
            if self.config.two_level {
                match self.two_level(a, b) {
                    TwoLevel::None => {}
                    TwoLevel::Lit(l) => return Norm::Lit(l),
                    TwoLevel::Pair(x, y) => {
                        a = x;
                        b = y;
                        continue;
                    }
                }
            }
            if a.raw() > b.raw() {
                std::mem::swap(&mut a, &mut b);
            }
            return Norm::Pair(a, b);
        }
    }

    /// Brummayer–Biere two-level rules (MEMICS 2006, Tables 1–4); only
    /// rules that never increase the node count are applied.
    fn two_level(&self, a: AigLit, b: AigLit) -> TwoLevel {
        let fa = self.and_fanins(a);
        let fb = self.and_fanins(b);
        for (x, fx, y, fy) in [(a, fa, b, fb), (b, fb, a, fa)] {
            let Some((x0, x1)) = fx else { continue };
            if x.is_compl() {
                // x = ¬(x0 ∧ x1)
                // O3 subsumption (asymmetric): ¬(x0∧x1) ∧ ¬x0 = ¬x0.
                if y == !x0 || y == !x1 {
                    return TwoLevel::Lit(y);
                }
                // O4 substitution (asymmetric): ¬(x0∧x1) ∧ x0 = x0 ∧ ¬x1.
                if y == x0 {
                    return TwoLevel::Pair(y, !x1);
                }
                if y == x1 {
                    return TwoLevel::Pair(y, !x0);
                }
                if let Some((y0, y1)) = fy {
                    if y.is_compl() {
                        // O3 resolution: ¬(p∧q) ∧ ¬(p∧¬q) = ¬p.
                        for (p, q) in [(x0, x1), (x1, x0)] {
                            if (y0 == p && y1 == !q) || (y1 == p && y0 == !q) {
                                return TwoLevel::Lit(!p);
                            }
                        }
                    } else {
                        // O3 subsumption (symmetric): ¬(p∧q) ∧ (¬p∧r) = ¬p∧r.
                        if [x0, x1].iter().any(|&xi| xi == !y0 || xi == !y1) {
                            return TwoLevel::Lit(y);
                        }
                    }
                }
            } else {
                // x = x0 ∧ x1
                // O2 contradiction (asymmetric): (x0∧x1) ∧ ¬x0 = 0.
                if y == !x0 || y == !x1 {
                    return TwoLevel::Lit(AigLit::FALSE);
                }
                // O2 idempotence (asymmetric): (x0∧x1) ∧ x0 = x0∧x1.
                if y == x0 || y == x1 {
                    return TwoLevel::Lit(x);
                }
                if let Some((y0, y1)) = fy
                    && !y.is_compl()
                {
                    // O2 contradiction (symmetric): (p∧q) ∧ (¬p∧r) = 0.
                    if [x0, x1].iter().any(|&xi| xi == !y0 || xi == !y1) {
                        return TwoLevel::Lit(AigLit::FALSE);
                    }
                }
            }
        }
        TwoLevel::None
    }

    // ===================================================================
    // Choices
    // ===================================================================

    fn ensure_choice_tables(&mut self) {
        if self.choice_next.is_empty() {
            self.choice_next = vec![AigNode::INVALID; self.kind.len()];
            self.choice_repr = vec![AigLit::INVALID; self.kind.len()];
        }
    }

    /// Declares that node `alt.node()` with phase `alt.is_compl()` is
    /// functionally equivalent to `repr` (i.e. `repr ≡ alt`), adding it to
    /// `repr`'s choice class. The equivalence itself is a precondition
    /// (verify it with `eda-verify`); structural validity is checked here.
    ///
    /// The class must stay acyclic for mapping, where a class stands for
    /// all its members at once: neither `repr`'s class may be in the fanin
    /// of `alt`, nor `alt` in the fanin of the class, with fanins followed
    /// through choice classes ([`Aig::in_choice_tfi`]; ABC's
    /// `Dch_ObjCheckTfi`, which needs only the first check because its
    /// representatives always precede their members).
    ///
    /// Complexity: `O(size of both choice-closed fanin cones)`.
    ///
    /// # Errors
    /// [`IrError::InvalidChoice`] if either node is not a live AND, `alt` is
    /// already in a class, `repr` is itself a non-representative member, or
    /// the class would be cyclic as above.
    pub fn add_choice(&mut self, repr: AigNode, alt: AigLit) -> Result<(), IrError> {
        let m = alt.node();
        if !self.is_live(repr) || !self.is_and(repr) || !self.is_live(m) || !self.is_and(m) {
            return Err(IrError::InvalidChoice(
                "both nodes must be live AND nodes".into(),
            ));
        }
        if repr == m {
            return Err(IrError::InvalidChoice(
                "a node cannot be its own choice".into(),
            ));
        }
        self.ensure_choice_tables();
        if self.choice_repr[m.index()].is_valid() || self.choice_next[m.index()].is_valid() {
            return Err(IrError::InvalidChoice(format!(
                "{m:?} already belongs to a class"
            )));
        }
        if self.choice_repr[repr.index()].is_valid() {
            return Err(IrError::InvalidChoice(format!(
                "{repr:?} is not a class representative"
            )));
        }
        if self.in_choice_tfi(repr, m) {
            return Err(IrError::InvalidChoice(format!(
                "the class of {repr:?} is in the fanin cone of {m:?}"
            )));
        }
        if self.in_choice_tfi(m, repr) {
            return Err(IrError::InvalidChoice(format!(
                "{m:?} is in the fanin cone of the class of {repr:?}"
            )));
        }
        // Append at the end of the class list.
        let mut last = repr;
        while self.choice_next[last.index()].is_valid() {
            last = self.choice_next[last.index()];
        }
        self.choice_next[last.index()] = m;
        self.choice_repr[m.index()] = repr.lit_with(alt.is_compl());
        self.add_ref(m);
        Ok(())
    }

    /// `true` if `n` heads a non-trivial choice class.
    #[must_use]
    pub fn is_choice_repr(&self, n: AigNode) -> bool {
        !self.choice_next.is_empty()
            && self.choice_next[n.index()].is_valid()
            && !self.choice_repr[n.index()].is_valid()
    }

    /// For a class member, the representative literal it is equivalent to.
    #[must_use]
    pub fn choice_repr(&self, n: AigNode) -> Option<AigLit> {
        self.choice_repr
            .get(n.index())
            .copied()
            .filter(|l| l.is_valid())
    }

    /// Members of `repr`'s class as literals equivalent to `repr`
    /// (excluding `repr` itself).
    pub fn choices(&self, repr: AigNode) -> impl Iterator<Item = AigLit> + '_ {
        let mut cur = self
            .choice_next
            .get(repr.index())
            .copied()
            .unwrap_or(AigNode::INVALID);
        std::iter::from_fn(move || {
            if !cur.is_valid() {
                return None;
            }
            let m = cur;
            cur = self.choice_next[m.index()];
            Some(m.lit_with(self.choice_repr[m.index()].is_compl()))
        })
    }

    /// Number of nodes that are non-representative class members.
    #[must_use]
    pub fn num_choices(&self) -> usize {
        self.choice_repr.iter().filter(|l| l.is_valid()).count()
    }

    /// Removes all choice classes (members may become dangling).
    pub fn clear_choices(&mut self) {
        if self.choice_next.is_empty() {
            return;
        }
        for i in 0..self.kind.len() {
            if self.choice_repr[i].is_valid() {
                self.refs[i] -= 1;
            }
        }
        self.choice_next.clear();
        self.choice_repr.clear();
    }

    fn unlink_choice(&mut self, n: AigNode) {
        if self.choice_next.is_empty() {
            return;
        }
        let i = n.index();
        if let Some(r) = self.choice_repr(n) {
            // Member: unlink from its class.
            let mut prev = r.node();
            while self.choice_next[prev.index()] != n {
                prev = self.choice_next[prev.index()];
            }
            self.choice_next[prev.index()] = self.choice_next[i];
            self.choice_next[i] = AigNode::INVALID;
            self.choice_repr[i] = AigLit::INVALID;
            self.refs[i] -= 1;
        } else if self.choice_next[i].is_valid() {
            // Representative: promote the first member.
            let first = self.choice_next[i];
            let phase = self.choice_repr[first.index()].is_compl();
            self.choice_next[i] = AigNode::INVALID;
            self.choice_repr[first.index()] = AigLit::INVALID;
            self.refs[first.index()] -= 1;
            let mut cur = self.choice_next[first.index()];
            while cur.is_valid() {
                let p = self.choice_repr[cur.index()].is_compl();
                // cur ≡ n^p and first ≡ n^phase  ⇒  cur ≡ first^(p⊕phase).
                self.choice_repr[cur.index()] = first.lit_with(p ^ phase);
                cur = self.choice_next[cur.index()];
            }
        }
    }

    // ===================================================================
    // Maintenance
    // ===================================================================

    /// `true` if `target` is in the transitive fanin of `from` (inclusive).
    /// Uses consistent levels to prune: `O(|TFI(from) ∩ {level > level(target)}|)`.
    #[must_use]
    pub fn in_tfi(&self, target: AigNode, from: AigNode) -> bool {
        if target == from {
            return true;
        }
        let tl = self.level[target.index()];
        if self.level[from.index()] <= tl {
            return false;
        }
        let mut seen = FxHashSet::default();
        let mut stack = vec![from];
        while let Some(n) = stack.pop() {
            if let Some((a, b)) = self.fanins(n) {
                for c in [a.node(), b.node()] {
                    if c == target {
                        return true;
                    }
                    if self.level[c.index()] > tl && seen.insert(c) {
                        stack.push(c);
                    }
                }
            }
        }
        false
    }

    /// `true` if `target` or a member of its choice class is in the
    /// transitive fanin of `from` (inclusive), where reaching a class member
    /// reaches the whole class: the fanin cone of a choice graph as
    /// mapping sees it. Equals [`Aig::in_tfi`] without choices.
    ///
    /// Complexity: `O(size of the choice-closed fanin cone of from)`; no
    /// level pruning, since class members can be at any level.
    #[must_use]
    pub fn in_choice_tfi(&self, target: AigNode, from: AigNode) -> bool {
        if self.choice_next.is_empty() {
            return self.in_tfi(target, from);
        }
        // Every member of a class leads to its representative, so finding
        // the representative of `target`'s class suffices.
        let goal = self.choice_repr(target).map_or(target, AigLit::node);
        let mut seen = FxHashSet::default();
        let mut stack = vec![from];
        seen.insert(from);
        while let Some(n) = stack.pop() {
            if n == goal {
                return true;
            }
            let mut next = |c: AigNode| {
                if seen.insert(c) {
                    stack.push(c);
                }
            };
            if let Some((a, b)) = self.fanins(n) {
                next(a.node());
                next(b.node());
            }
            if let Some(r) = self.choice_repr(n) {
                next(r.node());
            } else {
                for m in self.choices(n) {
                    next(m.node());
                }
            }
        }
        false
    }

    /// Replaces every reference to `old` by `new` (and to `¬old` by `¬new`),
    /// then removes nodes that became dangling.
    ///
    /// Choice classes are kept (a member that merges with another node
    /// leaves its class), but a replacement can make a class cyclic in the
    /// sense of [`Aig::add_choice`]; [`Aig::check`] reports that. Clear the
    /// choices before restructuring a graph that has them.
    ///
    /// Fanouts of `old` are re-hashed in place; a fanout that simplifies or
    /// collides with an existing node is itself replaced, recursively
    /// (as `Aig_ObjReplace` in ABC). Inputs and latch outputs may be
    /// replaced (their references move) but are never deleted.
    ///
    /// Complexity: `O(Σ fanouts of replaced nodes + level propagation)`
    /// plus an `O(#sinks)` scan for each replaced node that drives a sink.
    ///
    /// # Errors
    /// * [`IrError::ReplaceConstant`] if `old` is the constant node;
    /// * [`IrError::WouldCreateCycle`] if `new` is in the transitive fanout
    ///   of `old`;
    /// * [`IrError::InvalidLiteral`] / [`IrError::DeadNode`] for bad operands.
    pub fn replace(&mut self, old: AigNode, new: AigLit) -> Result<(), IrError> {
        self.check_lit(old.lit())?;
        self.check_lit(new)?;
        if old == AigNode::CONST0 {
            return Err(IrError::ReplaceConstant);
        }
        if new.node() == old {
            return if new.is_compl() {
                Err(IrError::WouldCreateCycle {
                    old: old.raw(),
                    new: new.raw(),
                })
            } else {
                Ok(())
            };
        }
        if self.in_tfi(old, new.node()) {
            return Err(IrError::WouldCreateCycle {
                old: old.raw(),
                new: new.raw(),
            });
        }
        let mut queue: Vec<(AigNode, AigLit)> = vec![(old, new)];
        let mut forward: FxHashMap<AigNode, AigLit> = FxHashMap::default();
        let mut candidates: Vec<AigNode> = Vec::new();
        while let Some((o, n0)) = queue.pop() {
            let mut n = n0;
            while let Some(&f) = forward.get(&n.node()) {
                n = f ^ n.is_compl();
            }
            if n.node() == o {
                continue;
            }
            forward.insert(o, n);
            let mut moved = 0u32;
            while self.fo_head[o.index()] != NIL {
                let edge = self.fo_head[o.index()];
                let f = AigNode::from_raw(edge >> 1);
                let (f0, f1) = self.detach(f);
                candidates.push(f0.node());
                candidates.push(f1.node());
                moved += 1;
                let subst = |l: AigLit| if l.node() == o { n ^ l.is_compl() } else { l };
                let (a, b) = (subst(f0), subst(f1));
                let target = match self.normalize(a, b) {
                    Norm::Lit(l) => Some(l),
                    Norm::Pair(x, y) => {
                        if let Some(&e) = self.strash.get(&strash_key(x, y)) {
                            Some(e.lit())
                        } else {
                            self.attach(f, x, y);
                            self.raise_levels(f);
                            None
                        }
                    }
                };
                if let Some(t) = target {
                    self.unlink_choice(f);
                    self.kind[f.index()] = NodeKind::Pending;
                    self.num_ands -= 1;
                    queue.push((f, t));
                }
            }
            let _ = moved;
            // Move sink references, if any remain.
            let choice_ref = u32::from(self.choice_repr(o).is_some());
            if self.refs[o.index()] > choice_ref {
                let mut delta = 0u32;
                self.for_each_sink_mut(|l| {
                    if l.node() == o {
                        *l = n ^ l.is_compl();
                        delta += 1;
                    }
                });
                self.refs[o.index()] -= delta;
                self.refs[n.node().index()] += delta;
            }
            candidates.push(o);
        }
        // Pending nodes have no fanins attached; turn them into dead nodes.
        for &o in forward.keys() {
            if self.kind[o.index()] == NodeKind::Pending {
                debug_assert_eq!(self.refs[o.index()], 0);
                self.kind[o.index()] = NodeKind::Dead;
                self.node_names.remove(&o);
            }
        }
        candidates.sort_unstable();
        candidates.dedup();
        for c in candidates {
            self.kill_dangling_from(c);
        }
        Ok(())
    }

    fn raise_levels(&mut self, start: AigNode) {
        let mut stack = vec![start];
        while let Some(n) = stack.pop() {
            let l = self.level[n.index()];
            let mut e = self.fo_head[n.index()];
            while e != NIL {
                let f = (e >> 1) as usize;
                if self.level[f] <= l {
                    self.level[f] = l + 1;
                    stack.push(AigNode::from_raw(e >> 1));
                }
                e = self.fo_next[e as usize];
            }
        }
    }

    /// Deletes `start` if it is an unreferenced AND, then recursively its
    /// fanins that become unreferenced (iterative).
    fn kill_dangling_from(&mut self, start: AigNode) {
        let mut stack = vec![start];
        while let Some(n) = stack.pop() {
            if self.kind[n.index()] != NodeKind::And || self.refs[n.index()] != 0 {
                continue;
            }
            self.unlink_choice(n);
            if self.refs[n.index()] != 0 {
                continue;
            }
            let (x, y) = self.detach(n);
            self.kind[n.index()] = NodeKind::Dead;
            self.num_ands -= 1;
            self.node_names.remove(&n);
            stack.push(x.node());
            stack.push(y.node());
        }
    }

    /// Removes all AND nodes not reachable from sinks or choice classes.
    /// Returns the number of removed nodes.
    pub fn remove_dangling(&mut self) -> usize {
        let before = self.num_ands;
        for i in 1..self.kind.len() {
            if self.kind[i] == NodeKind::And && self.refs[i] == 0 {
                self.kill_dangling_from(AigNode::from_raw(i as u32));
            }
        }
        before - self.num_ands
    }

    /// Redirects every sink literal `l` ([`Aig::for_each_sink`] order) to
    /// `f(l)`, then removes the nodes that became dangling. This is how a
    /// pass that builds new logic next to the old one switches over.
    /// Returns the number of removed nodes. `O(#sinks + removed nodes)`.
    ///
    /// # Errors
    /// [`IrError::InvalidLiteral`] / [`IrError::DeadNode`] if `f` returns a
    /// literal that is not live; the graph is unchanged then.
    pub fn map_sinks(&mut self, mut f: impl FnMut(AigLit) -> AigLit) -> Result<usize, IrError> {
        let mut new = Vec::new();
        self.for_each_sink(|l| new.push(f(l)));
        for &l in &new {
            self.check_lit(l)?;
        }
        let mut old = Vec::with_capacity(new.len());
        let mut it = new.iter();
        self.for_each_sink_mut(|l| {
            if let Some(&n) = it.next() {
                old.push(*l);
                *l = n;
            }
        });
        for &l in &new {
            self.add_ref(l.node());
        }
        for &l in &old {
            self.deref(l.node());
        }
        Ok(self.remove_dangling())
    }

    /// Rebuilds the graph without dead and dangling nodes, in DFS order
    /// from the sinks (inputs first, then latches, then ANDs), so that node
    /// indices are topological and levels are exact. Choice classes whose
    /// nodes survive are preserved.
    ///
    /// Returns the old-node → new-literal map. `O(n)` expected.
    pub fn compact(&mut self) -> Remap {
        let order = self.dfs_from_sinks(true);
        let mut g = Self::with_config(self.config);
        g.domains = self.domains.clone();
        g.names = self.names.clone();
        g.model_name.clone_from(&self.model_name);
        g.comments.clone_from(&self.comments);
        let mut map = vec![AigLit::INVALID; self.kind.len()];
        map[0] = AigLit::FALSE;
        for &n in &self.inputs {
            let l = g.add_input();
            map[n.index()] = l;
            if let Some(&s) = self.node_names.get(&n) {
                g.node_names.insert(l.node(), s);
            }
        }
        for latch in &self.latches {
            let (_, l) = g.add_latch_in(latch.init, latch.domain);
            map[latch.node.index()] = l;
            if let Some(&s) = self.node_names.get(&latch.node) {
                g.node_names.insert(l.node(), s);
            }
        }
        for n in order {
            if let Some((a, b)) = self.fanins(n) {
                let x = map[a.node().index()] ^ a.is_compl();
                let y = map[b.node().index()] ^ b.is_compl();
                let r = g.and(x, y);
                map[n.index()] = r;
                if let Some(&s) = self.node_names.get(&n)
                    && !r.is_compl()
                    && g.is_and(r.node())
                {
                    g.node_names.entry(r.node()).or_insert(s);
                }
            }
        }
        let ml = |l: AigLit| map[l.node().index()] ^ l.is_compl();
        for (i, &o) in self.outputs.iter().enumerate() {
            let id = g.add_output(ml(o));
            g.output_names[id] = self.output_names[OutputId::from_raw(i as u32)];
        }
        for (i, latch) in self.latches.iter().enumerate() {
            let id = LatchId::from_raw(i as u32);
            g.set_latch_next(id, ml(latch.next));
            g.set_latch_enable(id, latch.enable.map(ml));
            g.set_latch_reset(
                id,
                latch.reset.map(|r| Reset {
                    signal: ml(r.signal),
                    ..r
                }),
            );
        }
        for &l in &self.bad {
            g.add_bad(ml(l));
        }
        for &l in &self.constraints {
            g.add_constraint(ml(l));
        }
        for j in &self.justice {
            g.add_justice(j.iter().map(|&l| ml(l)).collect());
        }
        for &l in &self.fairness {
            g.add_fairness(ml(l));
        }
        if !self.choice_next.is_empty() {
            for r in 0..self.kind.len() {
                let rn = AigNode::from_raw(r as u32);
                if !self.is_choice_repr(rn) {
                    continue;
                }
                let rl = map[r];
                for m in self.choices(rn).collect::<Vec<_>>() {
                    let ml_ = map[m.node().index()] ^ m.is_compl();
                    if rl.is_valid() && ml_.is_valid() {
                        // repr ≡ m  ⇒  new(repr) ≡ new(m); normalise phase to repr.
                        let alt = ml_ ^ rl.is_compl();
                        let _ = g.add_choice(rl.node(), alt);
                    }
                }
            }
        }
        // Two-level rewriting may have collapsed the only consumer of an AND
        // created above, leaving it dangling: remove it and re-compact to
        // restore dense topological numbering, composing the maps so the
        // returned remap still refers to the final graph.
        if g.remove_dangling() > 0 {
            let inner = g.compact();
            for m in &mut map {
                if m.is_valid() {
                    *m = inner.lit(*m).unwrap_or(AigLit::INVALID);
                }
            }
        }
        *self = g;
        Remap { map }
    }

    /// Iterative DFS post-order over AND nodes reachable from sinks (and,
    /// if `with_choices`, from choice-class members). Fanin 0 is visited
    /// before fanin 1; sinks in [`Aig::for_each_sink`] order.
    #[must_use]
    pub fn dfs_from_sinks(&self, with_choices: bool) -> Vec<AigNode> {
        let mut roots = Vec::new();
        self.for_each_sink(|l| roots.push(l.node()));
        if with_choices && !self.choice_next.is_empty() {
            for (i, r) in self.choice_repr.iter().enumerate() {
                if r.is_valid() {
                    roots.push(r.node());
                    roots.push(AigNode::from_raw(i as u32));
                }
            }
        }
        self.dfs_post_order(&roots)
    }

    /// Iterative DFS post-order over the AND nodes in the transitive fanin
    /// of `roots`. `O(|TFI|)`.
    #[must_use]
    pub fn dfs_post_order(&self, roots: &[AigNode]) -> Vec<AigNode> {
        let mut visited = eda_core::BitSet::new(self.kind.len());
        let mut order = Vec::new();
        let mut stack: Vec<(AigNode, bool)> = Vec::new();
        for &r in roots {
            if !self.is_and(r) || visited.contains(r.index()) {
                continue;
            }
            stack.push((r, false));
            while let Some((n, expanded)) = stack.pop() {
                if expanded {
                    order.push(n);
                    continue;
                }
                if !visited.insert(n.index()) {
                    continue;
                }
                stack.push((n, true));
                let (a, b) = (self.fanin0[n.index()].node(), self.fanin1[n.index()].node());
                // Push fanin1 first so fanin0 is processed first.
                for c in [b, a] {
                    if self.is_and(c) && !visited.contains(c.index()) {
                        stack.push((c, false));
                    }
                }
            }
        }
        order
    }

    /// Lowers latch enables and resets into the next-state functions,
    /// producing plain AIGER-style latches.
    ///
    /// `allow_async`: asynchronous resets are lowered as synchronous ones
    /// (exact for cycle-based semantics; differs from real hardware between
    /// clock edges). If `false`, an async reset is an error.
    ///
    /// # Errors
    /// [`IrError::Unsupported`] for async resets when `allow_async` is false.
    pub fn lower_latch_controls(&mut self, allow_async: bool) -> Result<(), IrError> {
        for i in 0..self.latches.len() {
            let id = LatchId::from_raw(i as u32);
            let latch = self.latches[id];
            if let Some(r) = latch.reset
                && r.kind == ResetKind::Async
                && !allow_async
            {
                return Err(IrError::Unsupported {
                    format: "AIGER",
                    message: format!("latch {i} has an asynchronous reset"),
                });
            }
            let q = latch.node.lit();
            let mut d = latch.next;
            if let Some(en) = latch.enable {
                d = self.mux(en, d, q);
            }
            if let Some(r) = latch.reset {
                let v = if r.value { AigLit::TRUE } else { AigLit::FALSE };
                d = self.mux(r.signal, v, d);
            }
            self.set_latch_next(id, d);
            self.set_latch_enable(id, None);
            self.set_latch_reset(id, None);
        }
        Ok(())
    }

    // ===================================================================
    // Invariants
    // ===================================================================

    /// A class (named by its representative) on a cycle of the graph whose
    /// nodes are the choice classes, with an edge from the class of each
    /// fanin to the class of its AND. Iterative DFS, `O(n)`.
    fn cyclic_choice_class(&self) -> Option<AigNode> {
        let n = self.kind.len();
        let class = |x: AigNode| self.choice_repr(x).map_or(x, AigLit::node);
        // 0 = unvisited, 1 = on the DFS stack, 2 = done.
        let mut state = vec![0u8; n];
        for start in 0..n {
            let s = AigNode::from_raw(start as u32);
            if state[start] != 0 || class(s) != s || !self.is_live(s) {
                continue;
            }
            // Each frame: a class and the fanin classes still to visit.
            let mut stack: Vec<(AigNode, Vec<AigNode>)> = Vec::new();
            let push = |c: AigNode, stack: &mut Vec<(AigNode, Vec<AigNode>)>, state: &mut [u8]| {
                state[c.index()] = 1;
                let mut kids = Vec::new();
                for m in std::iter::once(c).chain(self.choices(c).map(AigLit::node)) {
                    if let Some((a, b)) = self.fanins(m) {
                        kids.push(class(a.node()));
                        kids.push(class(b.node()));
                    }
                }
                stack.push((c, kids));
            };
            push(s, &mut stack, &mut state);
            while let Some((c, kids)) = stack.last_mut() {
                let c = *c;
                if let Some(k) = kids.pop() {
                    match state[k.index()] {
                        0 => push(k, &mut stack, &mut state),
                        1 => return Some(k),
                        _ => {}
                    }
                } else {
                    state[c.index()] = 2;
                    stack.pop();
                }
            }
        }
        None
    }

    /// Verifies all structural invariants:
    /// node 0 is the constant; AND fanins are live, canonical
    /// (`fanin0 < fanin1`) and non-trivial; strash table, reference counts,
    /// fanout lists and levels are consistent; the graph is acyclic, also
    /// with every choice class taken as one node (see [`Aig::add_choice`]);
    /// input, latch and choice tables are well formed. `O(n)` expected.
    ///
    /// # Errors
    /// [`IrError::Invariant`] describing the first violation.
    pub fn check(&self) -> Result<(), IrError> {
        let inv = |m: String| Err(IrError::Invariant(m));
        let n = self.kind.len();
        if n == 0 || self.kind[0] != NodeKind::Const0 {
            return inv("node 0 must be the constant".into());
        }
        let mut refs = vec![0u32; n];
        let mut fanout_count = vec![0u32; n];
        let mut ands = 0usize;
        for i in 1..n {
            let node = AigNode::from_raw(i as u32);
            match self.kind[i] {
                NodeKind::Const0 => return inv(format!("{node:?}: second constant node")),
                NodeKind::Pending => return inv(format!("{node:?}: pending node outside replace")),
                NodeKind::And => {
                    ands += 1;
                    let (a, b) = (self.fanin0[i], self.fanin1[i]);
                    for c in [a, b] {
                        if c.node().index() >= n || !self.is_live(c.node()) {
                            return inv(format!("{node:?}: fanin {c:?} is not live"));
                        }
                        if c.node() == node {
                            return inv(format!("{node:?}: self loop"));
                        }
                        refs[c.node().index()] += 1;
                        fanout_count[c.node().index()] += 1;
                        if self.level[i] <= self.level[c.node().index()] {
                            return inv(format!("{node:?}: level not greater than fanin {c:?}"));
                        }
                    }
                    if a.raw() >= b.raw() {
                        return inv(format!("{node:?}: fanins not in canonical order"));
                    }
                    if a.node() == b.node() || a.is_const() {
                        return inv(format!("{node:?}: trivial AND({a:?}, {b:?})"));
                    }
                    match self.strash.get(&strash_key(a, b)) {
                        Some(&m) if m == node => {}
                        other => return inv(format!("{node:?}: strash entry is {other:?}")),
                    }
                }
                NodeKind::Input => {
                    let id = self.fanin0[i].raw() as usize;
                    if self.inputs.as_slice().get(id) != Some(&node) {
                        return inv(format!("{node:?}: input table mismatch"));
                    }
                }
                NodeKind::Latch => {
                    let id = self.fanin0[i].raw() as usize;
                    if self.latches.as_slice().get(id).map(|l| l.node) != Some(node) {
                        return inv(format!("{node:?}: latch table mismatch"));
                    }
                }
                NodeKind::Dead => {
                    if self.refs[i] != 0 || self.fo_head[i] != NIL {
                        return inv(format!("{node:?}: dead node still referenced"));
                    }
                }
            }
        }
        if ands != self.num_ands {
            return inv(format!("num_ands {} != counted {ands}", self.num_ands));
        }
        if self.strash.len() != ands {
            return inv(format!(
                "strash has {} entries for {ands} ANDs",
                self.strash.len()
            ));
        }
        let mut bad_sink = None;
        self.for_each_sink(|l| {
            if l.node().index() >= n || !self.is_live(l.node()) {
                bad_sink = Some(l);
            } else {
                refs[l.node().index()] += 1;
            }
        });
        if let Some(l) = bad_sink {
            return inv(format!("sink literal {l:?} is not live"));
        }
        if !self.choice_next.is_empty() {
            if self.choice_next.len() != n || self.choice_repr.len() != n {
                return inv("choice tables have the wrong length".into());
            }
            for (i, r_count) in refs.iter_mut().enumerate() {
                if let Some(r) = self.choice_repr(AigNode::from_raw(i as u32)) {
                    *r_count += 1;
                    if !self.is_and(AigNode::from_raw(i as u32)) || !self.is_and(r.node()) {
                        return inv(format!("choice member n{i} or its repr is not an AND"));
                    }
                    let mut cur = r.node();
                    let mut steps = 0usize;
                    while cur.is_valid() && cur.index() != i {
                        cur = self.choice_next[cur.index()];
                        steps += 1;
                        if steps > n {
                            return inv("cycle in choice list".into());
                        }
                    }
                    if !cur.is_valid() {
                        return inv(format!("choice member n{i} not reachable from its repr"));
                    }
                }
            }
            if let Some(c) = self.cyclic_choice_class() {
                return inv(format!("choice class of {c:?} is in its own fanin cone"));
            }
        }
        for i in 0..n {
            if refs[i] != self.refs[i] {
                return inv(format!(
                    "n{i}: refs {} != counted {}",
                    self.refs[i], refs[i]
                ));
            }
            let listed = self.fanouts(AigNode::from_raw(i as u32)).count() as u32;
            if listed != fanout_count[i] {
                return inv(format!(
                    "n{i}: fanout list has {listed}, expected {}",
                    fanout_count[i]
                ));
            }
            for f in self.fanouts(AigNode::from_raw(i as u32)) {
                let (a, b) = (self.fanin0[f.index()], self.fanin1[f.index()]);
                if self.kind[f.index()] != NodeKind::And
                    || (a.node().index() != i && b.node().index() != i)
                {
                    return inv(format!("n{i}: fanout {f:?} does not use it"));
                }
            }
        }
        // Acyclicity: Kahn's algorithm over AND nodes.
        let mut indeg = vec![0u8; n];
        let mut stack = Vec::new();
        for (i, d) in indeg.iter_mut().enumerate() {
            if self.kind[i] == NodeKind::And {
                let (a, b) = (self.fanin0[i].node(), self.fanin1[i].node());
                *d = u8::from(self.is_and(a)) + u8::from(self.is_and(b));
                if *d == 0 {
                    stack.push(i);
                }
            }
        }
        let mut seen = 0usize;
        while let Some(i) = stack.pop() {
            seen += 1;
            for f in self.fanouts(AigNode::from_raw(i as u32)) {
                indeg[f.index()] -= 1;
                if indeg[f.index()] == 0 {
                    stack.push(f.index());
                }
            }
        }
        if seen != ands {
            return inv("combinational cycle".into());
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn three() -> (Aig, AigLit, AigLit, AigLit) {
        let mut g = Aig::new();
        let a = g.add_input();
        let b = g.add_input();
        let c = g.add_input();
        (g, a, b, c)
    }

    #[test]
    fn one_level_identities() {
        let (mut g, a, b, _) = three();
        assert_eq!(g.and(a, AigLit::FALSE), AigLit::FALSE);
        assert_eq!(g.and(AigLit::TRUE, a), a);
        assert_eq!(g.and(a, a), a);
        assert_eq!(g.and(a, !a), AigLit::FALSE);
        let x = g.and(a, b);
        let y = g.and(b, a);
        assert_eq!(x, y);
        assert_eq!(g.num_ands(), 1);
        g.check().unwrap();
    }

    #[test]
    fn two_level_rules() {
        let (mut g, a, b, c) = three();
        let ab = g.and(a, b);
        // O2 contradiction / idempotence.
        assert_eq!(g.and(ab, !a), AigLit::FALSE);
        assert_eq!(g.and(ab, a), ab);
        let nac = g.and(!a, c);
        assert_eq!(g.and(ab, nac), AigLit::FALSE);
        // O3 subsumption.
        assert_eq!(g.and(!ab, !a), !a);
        assert_eq!(g.and(!ab, nac), nac);
        // O3 resolution: ¬(a∧b) ∧ ¬(a∧¬b) = ¬a.
        let anb = g.and(a, !b);
        assert_eq!(g.and(!ab, !anb), !a);
        // O4 substitution: ¬(a∧b) ∧ a = a ∧ ¬b.
        assert_eq!(g.and(!ab, a), anb);
        g.check().unwrap();
    }

    #[test]
    fn two_level_disabled() {
        let mut g = Aig::with_config(StrashConfig { two_level: false });
        let a = g.add_input();
        let b = g.add_input();
        let ab = g.and(a, b);
        let r = g.and(ab, a);
        assert_ne!(r, ab);
        assert_eq!(g.num_ands(), 2);
    }

    #[test]
    fn replace_rehashes_and_merges() {
        let (mut g, a, b, c) = three();
        let ab = g.and(a, b);
        let ac = g.and(a, c);
        let top = g.and(ab, c);
        let top2 = g.and(ac, b);
        g.add_output(top);
        g.add_output(top2);
        g.check().unwrap();
        // Replace c by b: ac becomes ab (merge), top becomes ab∧b = ab.
        g.replace(c.node(), b).unwrap();
        g.check().unwrap();
        assert_eq!(g.output(OutputId::from_raw(0)), ab);
        assert_eq!(g.output(OutputId::from_raw(1)), ab);
        assert_eq!(g.num_ands(), 1);
    }

    #[test]
    fn replace_rejects_cycles_and_constant() {
        let (mut g, a, b, _) = three();
        let ab = g.and(a, b);
        g.add_output(ab);
        assert!(matches!(
            g.replace(a.node(), ab),
            Err(IrError::WouldCreateCycle { .. })
        ));
        assert!(matches!(
            g.replace(AigNode::CONST0, a),
            Err(IrError::ReplaceConstant)
        ));
        g.replace(ab.node(), AigLit::TRUE).unwrap();
        assert_eq!(g.outputs()[0], AigLit::TRUE);
        assert_eq!(g.num_ands(), 0);
        g.check().unwrap();
    }

    #[test]
    fn compact_removes_dangling() {
        let (mut g, a, b, c) = three();
        let ab = g.and(a, b);
        let unused = g.and(b, c);
        let o = g.and(ab, !c);
        g.add_named_output("o", o);
        let before = g.num_ands();
        let map = g.compact();
        assert_eq!(before, 3);
        assert_eq!(g.num_ands(), 2);
        assert!(map.node(unused.node()).is_none());
        assert_eq!(g.output_name(OutputId::from_raw(0)), Some("o"));
        g.check().unwrap();
    }

    #[test]
    fn choices_basic() {
        let (mut g, a, b, c) = three();
        let ab = g.and(a, b);
        let x = g.and(ab, c);
        let bc = g.and(b, c);
        let y = g.and(a, bc);
        g.add_output(x);
        g.add_choice(x.node(), y).unwrap();
        assert!(g.is_choice_repr(x.node()));
        assert_eq!(g.choices(x.node()).collect::<Vec<_>>(), vec![y]);
        assert_eq!(g.choice_repr(y.node()), Some(x));
        g.check().unwrap();
        // Members survive compaction.
        g.compact();
        assert_eq!(g.num_choices(), 1);
        g.check().unwrap();
        // A node in the fanin of the member is rejected as representative.
        let (mut h, a, b, c) = three();
        let ab = h.and(a, b);
        let top = h.and(ab, c);
        assert!(h.add_choice(ab.node(), top).is_err());
        h.clear_choices();
        h.check().unwrap();
        // So is a member in the fanin of the representative.
        let (mut h, a, b, c) = three();
        let ab = h.and(a, b);
        let top = h.and(ab, c);
        h.add_output(top);
        assert!(h.add_choice(top.node(), ab).is_err());
        h.check().unwrap();
    }

    #[test]
    fn sinks_move_to_new_logic() {
        let mut g = Aig::new();
        let [a, b, c] = [0; 3].map(|_| g.add_input());
        let (id, q) = g.add_latch(LatchInit::Zero);
        let ab = g.and(a, b);
        let old = g.and(ab, c);
        g.add_output(old);
        g.add_output(!old);
        g.set_latch_next(id, old);
        g.add_bad(q);
        // Rebuild (a & b) & c as a & (b & c) and switch over.
        let bc = g.and(b, c);
        let new = g.and(a, bc);
        let removed = g
            .map_sinks(|l| {
                if l.node() == old.node() {
                    new ^ l.is_compl()
                } else {
                    l
                }
            })
            .unwrap();
        assert_eq!(removed, 2);
        assert_eq!(g.outputs(), &[new, !new]);
        assert_eq!(g.latch(LatchId::from_raw(0)).next, new);
        assert_eq!(g.bad(), &[q]);
        g.check().unwrap();
        // A dead target is refused and nothing changes.
        assert!(g.map_sinks(|_| ab).is_err());
        assert_eq!(g.outputs(), &[new, !new]);
        g.check().unwrap();
    }

    #[test]
    fn choice_classes_stay_acyclic() {
        // r1 ∈ TFI(a2) and r2 ∈ TFI(a1): each choice alone is fine, both
        // together make the classes {r1, a1} and {r2, a2} depend on each
        // other.
        let mut g = Aig::new();
        let [a, b, c, d] = [0; 4].map(|_| g.add_input());
        let r1 = g.and(a, b);
        let r2 = g.and(c, d);
        let a1 = g.and(r2, a);
        let a2 = g.and(r1, c);
        for l in [r1, r2, a1, a2] {
            g.add_output(l);
        }
        assert!(g.in_choice_tfi(r2.node(), a1.node()));
        assert!(!g.in_choice_tfi(r1.node(), a1.node()));
        g.add_choice(r1.node(), a1).unwrap();
        assert!(g.in_choice_tfi(r1.node(), a1.node()));
        assert!(
            g.in_choice_tfi(r2.node(), a2.node()),
            "through the class of r1"
        );
        assert!(!g.in_tfi(r2.node(), a2.node()));
        assert!(g.add_choice(r2.node(), a2).is_err());
        g.check().unwrap();
        // A replacement can still close such a cycle; check reports it.
        let mut h = Aig::new();
        let [a, b, c, d] = [0; 4].map(|_| h.add_input());
        let r = h.and(a, b);
        let x = h.and(c, d);
        let m = h.and(x, a);
        h.add_output(r);
        h.add_output(m);
        h.add_choice(r.node(), m).unwrap();
        h.check().unwrap();
        h.replace(c.node(), r).unwrap();
        assert!(matches!(h.check(), Err(IrError::Invariant(_))));
    }

    #[test]
    fn latches_and_lowering() {
        let mut g = Aig::new();
        let en = g.add_named_input("en");
        let rst = g.add_named_input("rst");
        let d = g.add_named_input("d");
        let (l, q) = g.add_latch(LatchInit::One);
        g.set_latch_next(l, d);
        g.set_latch_enable(l, Some(en));
        g.set_latch_reset(
            l,
            Some(Reset {
                signal: rst,
                kind: ResetKind::Async,
                value: false,
            }),
        );
        g.add_output(q);
        g.check().unwrap();
        let mut strict = g.clone();
        assert!(strict.lower_latch_controls(false).is_err());
        g.lower_latch_controls(true).unwrap();
        assert!(g.latch(l).enable.is_none());
        assert!(g.latch(l).reset.is_none());
        g.check().unwrap();
    }
}
