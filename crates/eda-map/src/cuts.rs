//! Choice-aware priority cuts with truth tables, ranked by the mapper.
//!
//! A *K-feasible cut* of a node is a set of at most `K` nodes (leaves)
//! such that the node is a function of the leaves. Cuts are computed
//! bottom-up by merging the cut sets of the two fanins; only the `C` best
//! cuts per node are kept (*priority cuts*: Mishchenko, Cho, Chatterjee,
//! Brayton, *Combinational and sequential mapping with priority cuts*,
//! ICCAD 2007), which bounds the work to `O(n · C²)` merges per pass.
//! "Best" is the mapper's choice: the engine takes a [`CutRanking`] that
//! evaluates and orders candidate cuts (by delay, area flow, exact area or
//! a cell-matching cost) and is rerun for every mapping pass, as ABC's
//! `if` mapper does (`If_ManPerformMappingRound`, `If_ObjPerformMappingAnd`
//! in `ifMap.c`).
//!
//! **Choices** (Chatterjee, Mishchenko, Brayton, Wang, Kam, *Reducing
//! structural bias in technology mapping*, ICCAD 2005; ABC
//! `If_ObjPerformMappingChoice`): the engine works on choice classes in
//! [`class_order`]. The candidate cuts of a class are
//! the merges of the fanin cut sets of *every* member, with the member's
//! phase applied to the cut function, so a class's cut set is the best of
//! the union of its members' cuts. Leaves are always class nodes
//! (representatives, inputs or latch outputs): a fanin that is a class
//! member is read through [`class_lit`].
//!
//! Each cut carries the function of its class over the leaves as a `u64`
//! truth table (leaf `i` = variable `i`, leaves in increasing node order,
//! replicated above the cut size; ABC `If_CutComputeTruth`), a 64-bit
//! signature of the leaf set for fast subset tests, and is filtered for
//! dominance (a cut whose leaves are a superset of another cut's leaves of
//! the same class is dropped). With [`CutParams::minimize_support`] leaves
//! the function does not depend on are removed (ABC `if -m`).
//!
//! Storage is flat: one arena of `C` cuts per slot, slots handed out to
//! classes as they are processed and, unless [`CutParams::keep_cuts`] is
//! set, returned once every class that reads them is done (ABC's
//! `If_ManDerefNodeCutSet`), so the peak memory is the cut sets of the
//! mapping frontier. A pass allocates nothing per node once the arena has
//! grown to its peak in the first pass. The result is deterministic: it
//! depends only on the graph, the parameters and the ranking (ties keep
//! the candidate generated first).

use crate::MapError;
use crate::order::{class_lit, class_order};
use eda_ir::tt::{self, VAR_MASKS};
use eda_ir::{Aig, AigLit, AigNode};
use std::cmp::Ordering;

/// Largest supported cut size (`u64` truth tables).
pub const MAX_CUT_LEAVES: usize = 6;

/// Errors of the cut engine.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum CutError {
    /// A parameter is out of range.
    #[error("invalid cut parameters: {0}")]
    InvalidParams(String),
    /// [`CutRanking::cancelled`] returned `true` during a pass.
    #[error("cut enumeration was cancelled")]
    Cancelled,
}

/// A cut of at most [`MAX_CUT_LEAVES`] leaves with the function of its
/// class over them.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub struct Cut {
    leaves: [AigNode; MAX_CUT_LEAVES],
    size: u8,
    signature: u64,
    truth: u64,
}

/// Bit of a leaf in a cut signature.
#[inline]
const fn leaf_bit(n: AigNode) -> u64 {
    1u64 << (n.raw() % 64)
}

impl Cut {
    /// The trivial cut `{n}` of a node (function `x0`), or for the constant
    /// node the cut without leaves whose function is constant 0.
    ///
    /// Complexity: `O(1)`.
    #[must_use]
    pub fn trivial(n: AigNode) -> Self {
        let mut leaves = [AigNode::INVALID; MAX_CUT_LEAVES];
        if n == AigNode::CONST0 {
            return Self {
                leaves,
                size: 0,
                signature: 0,
                truth: 0,
            };
        }
        leaves[0] = n;
        Self {
            leaves,
            size: 1,
            signature: leaf_bit(n),
            truth: VAR_MASKS[0],
        }
    }

    /// A cut with the given leaves (strictly increasing, at most
    /// [`MAX_CUT_LEAVES`], none [`AigNode::INVALID`]) and function (leaf
    /// `i` = variable `i`; it must not depend on variables `≥ leaves.len()`,
    /// that is, be replicated as in [`eda_ir::tt`]). Returns `None` if
    /// either condition fails. The engine does not check that the leaves
    /// form a cut of anything: a mapper passes back cuts the engine gave
    /// it (see [`CutRanking::begin`]).
    ///
    /// Complexity: `O(|leaves|)`.
    #[must_use]
    pub fn new(leaves: &[AigNode], truth: u64) -> Option<Self> {
        if leaves.len() > MAX_CUT_LEAVES
            || leaves.windows(2).any(|w| w[0] >= w[1])
            || leaves.iter().any(|l| !l.is_valid())
            || tt::replicate(truth, leaves.len()) != truth
        {
            return None;
        }
        let mut c = Self {
            leaves: [AigNode::INVALID; MAX_CUT_LEAVES],
            size: leaves.len() as u8,
            signature: leaves.iter().fold(0, |s, &l| s | leaf_bit(l)),
            truth,
        };
        c.leaves[..leaves.len()].copy_from_slice(leaves);
        Some(c)
    }

    /// Leaves in increasing node order (class nodes: representatives,
    /// inputs, latch outputs).
    #[must_use]
    #[inline]
    pub fn leaves(&self) -> &[AigNode] {
        &self.leaves[..self.size as usize]
    }

    /// Number of leaves.
    #[must_use]
    #[inline]
    pub fn size(&self) -> usize {
        self.size as usize
    }

    /// Signature of the leaf set: the OR of `1 << (leaf % 64)`.
    #[must_use]
    #[inline]
    pub fn signature(&self) -> u64 {
        self.signature
    }

    /// Function of the class over the leaves: for every input assignment
    /// the class representative's value is `truth` at the leaves' values
    /// (leaf `i` = variable `i`; replicated above [`Self::size`]). It is
    /// composed from the fanins' cut functions, so when a leaf is itself a
    /// function of other leaves it may differ from the cone's function on
    /// leaf assignments no input produces, as in ABC.
    #[must_use]
    #[inline]
    pub fn truth(&self) -> u64 {
        self.truth
    }

    /// `true` for a cut with a single leaf.
    #[must_use]
    #[inline]
    pub fn is_trivial(&self) -> bool {
        self.size == 1
    }

    /// Position of `n` among the leaves.
    ///
    /// Complexity: `O(K)`.
    #[must_use]
    pub fn position(&self, n: AigNode) -> Option<usize> {
        self.leaves().iter().position(|&l| l == n)
    }

    /// `true` if this cut's leaves are a subset of `other`'s (equal sets
    /// included).
    ///
    /// Complexity: `O(K)` after an `O(1)` signature test.
    #[must_use]
    #[inline]
    pub fn is_subset_of(&self, other: &Self) -> bool {
        if self.size > other.size || self.signature & !other.signature != 0 {
            return false;
        }
        let b = other.leaves();
        let mut j = 0;
        for &x in self.leaves() {
            while j < b.len() && b[j] < x {
                j += 1;
            }
            if j == b.len() || b[j] != x {
                return false;
            }
            j += 1;
        }
        true
    }
}

/// Parameters of the cut engine.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct CutParams {
    /// Maximum leaves per cut (`K`), `1..=6`.
    pub max_leaves: usize,
    /// Maximum non-trivial cuts kept per class (`C`), `1..=1024`. Every
    /// class also has its trivial cut, which is not stored.
    pub max_cuts: usize,
    /// Remove leaves the cut function does not depend on (ABC `if -m`).
    /// A cut whose function is constant keeps its leaves.
    pub minimize_support: bool,
    /// Keep the cut set of every class after a pass ([`CutEngine::cuts`]);
    /// otherwise a class's cuts are recycled once all its readers are done.
    pub keep_cuts: bool,
}

impl Default for CutParams {
    fn default() -> Self {
        Self {
            max_leaves: 6,
            max_cuts: 8,
            minimize_support: true,
            keep_cuts: false,
        }
    }
}

impl CutParams {
    /// Parameters with `K = max_leaves`, `C = max_cuts` and the other
    /// fields at their defaults.
    #[must_use]
    pub fn new(max_leaves: usize, max_cuts: usize) -> Self {
        Self {
            max_leaves,
            max_cuts,
            ..Self::default()
        }
    }

    /// Checks the ranges.
    ///
    /// # Errors
    /// [`CutError::InvalidParams`] if `max_leaves` is not in `1..=6` or
    /// `max_cuts` not in `1..=1024`.
    pub fn validate(&self) -> Result<(), CutError> {
        if !(1..=MAX_CUT_LEAVES).contains(&self.max_leaves) {
            return Err(CutError::InvalidParams(format!(
                "max_leaves = {} is not in 1..=6",
                self.max_leaves
            )));
        }
        if !(1..=1024).contains(&self.max_cuts) {
            return Err(CutError::InvalidParams(format!(
                "max_cuts = {} is not in 1..=1024",
                self.max_cuts
            )));
        }
        Ok(())
    }
}

/// The mapper's side of a cut-enumeration pass: it evaluates candidate
/// cuts, orders them and learns each class's final cut set.
///
/// For each class in [`CutEngine::order`] the engine calls
/// [`begin`](Self::begin), then [`evaluate`](Self::evaluate) on every
/// candidate that survives the dominance test (merges of the members'
/// fanin cuts, in member order, fanin-0 cut major), keeps the `C` best by
/// [`compare`](Self::compare), and ends with [`finish`](Self::finish). The
/// classes of all leaves of a candidate have finished before it is
/// evaluated, so a ranking can read their state (arrival times, area
/// flows, references) from its own tables.
pub trait CutRanking {
    /// Cost of a cut, as the ranking computes it.
    type Cost: Copy;

    /// Called before the candidates of `class` are generated. A returned
    /// cut is evaluated and offered first; ABC's `if` keeps the previous
    /// pass's best cut this way, so that a pass under required times
    /// always has a cut that meets them. The cut must be one the engine
    /// gave for this class (any pass). Default: none.
    fn begin(&mut self, class: AigNode) -> Option<Cut> {
        let _ = class;
        None
    }

    /// The cost of a candidate cut of `class`, or `None` to reject it
    /// (for example, a cut that misses the class's required time).
    fn evaluate(&mut self, class: AigNode, cut: &Cut) -> Option<Self::Cost>;

    /// Orders two costs; `Less` means `a` is better. Equal costs keep the
    /// candidate generated first.
    fn compare(&self, a: &Self::Cost, b: &Self::Cost) -> Ordering;

    /// The final cut set of `class`, best first, with the costs
    /// [`evaluate`](Self::evaluate) gave. Empty if every candidate was
    /// rejected: then the class has only its trivial cut.
    fn finish(&mut self, class: AigNode, cuts: &[Cut], costs: &[Self::Cost]);

    /// Checked every 1024 classes; `true` stops the pass with
    /// [`CutError::Cancelled`]. Default: never.
    fn cancelled(&mut self) -> bool {
        false
    }
}

/// Counts of the last pass.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
pub struct CutStats {
    /// Classes processed.
    pub classes: usize,
    /// Leaf-set merges that fit in `K` leaves.
    pub merged: u64,
    /// Candidates evaluated by the ranking.
    pub evaluated: u64,
    /// Cuts stored in the final cut sets.
    pub stored: u64,
    /// Largest number of cut-set slots in use at once.
    pub peak_slots: usize,
}

const NO_SLOT: u32 = u32::MAX;

/// The cut engine for one AIG: its classes, their members and the fanin
/// classes of every member, and the cut arena. Build it once per graph
/// with [`CutEngine::new`] and run one pass per mapping round with
/// [`CutEngine::run`].
#[derive(Clone, Debug)]
pub struct CutEngine {
    params: CutParams,
    num_nodes: usize,
    order: Vec<AigNode>,
    /// Members of `order[i]` are `mem_*[mem_start[i]..mem_start[i + 1]]`,
    /// the representative first.
    mem_start: Vec<u32>,
    mem_node: Vec<AigNode>,
    /// Class literals of the member's fanins.
    mem_f0: Vec<AigLit>,
    mem_f1: Vec<AigLit>,
    /// `repr ≡ member ^ phase`.
    mem_phase: Vec<bool>,
    /// Number of member fanins that read each class (per node index).
    readers: Vec<u32>,
    // Per-pass state.
    pending: Vec<u32>,
    slot: Vec<u32>,
    slot_len: Vec<u8>,
    free: Vec<u32>,
    store: Vec<Cut>,
    stats: CutStats,
}

impl CutEngine {
    /// Prepares the engine for `aig`: the class order
    /// ([`class_order`]), the members of every class
    /// with their phases and fanin class literals, and reader counts for
    /// recycling.
    ///
    /// Complexity: `O(n + m)` for `n` nodes and `m` choice members.
    ///
    /// # Errors
    /// [`CutError::InvalidParams`] for parameters out of range,
    /// [`MapError::CyclicChoices`] if the class graph is cyclic.
    pub fn new(aig: &Aig, params: CutParams) -> Result<Self, MapError> {
        params.validate()?;
        let order = class_order(aig)?;
        let n = aig.num_nodes();
        let mut mem_start = Vec::with_capacity(order.len() + 1);
        let mut mem_node = Vec::with_capacity(order.len());
        let mut mem_f0 = Vec::with_capacity(order.len());
        let mut mem_f1 = Vec::with_capacity(order.len());
        let mut mem_phase = Vec::with_capacity(order.len());
        let mut readers = vec![0u32; n];
        mem_start.push(0);
        for &c in &order {
            let members = std::iter::once(c.lit()).chain(aig.choices(c));
            for m in members {
                let Some((a, b)) = aig.fanins(m.node()) else {
                    continue;
                };
                let (a, b) = (class_lit(aig, a), class_lit(aig, b));
                readers[a.node().index()] += 1;
                readers[b.node().index()] += 1;
                mem_node.push(m.node());
                mem_f0.push(a);
                mem_f1.push(b);
                mem_phase.push(m.is_compl());
            }
            mem_start.push(eda_core::index::len_u32(mem_node.len(), "choice members"));
        }
        Ok(Self {
            params,
            num_nodes: n,
            order,
            mem_start,
            mem_node,
            mem_f0,
            mem_f1,
            mem_phase,
            readers,
            pending: Vec::new(),
            slot: vec![NO_SLOT; n],
            slot_len: vec![0; n],
            free: Vec::new(),
            store: Vec::new(),
            stats: CutStats::default(),
        })
    }

    /// The parameters.
    #[must_use]
    pub fn params(&self) -> &CutParams {
        &self.params
    }

    /// The classes (named by their representatives) in the order a pass
    /// visits them: topological in the class graph.
    #[must_use]
    pub fn order(&self) -> &[AigNode] {
        &self.order
    }

    /// The members of the class at position `i` of [`Self::order`], the
    /// representative first, as `(member, phase, fanin0, fanin1)` with
    /// `repr ≡ member ^ phase` and the fanins as class literals.
    ///
    /// # Panics
    /// If `i >= order().len()`.
    pub fn members(&self, i: usize) -> impl Iterator<Item = (AigNode, bool, AigLit, AigLit)> + '_ {
        let r = self.mem_start[i] as usize..self.mem_start[i + 1] as usize;
        r.map(|j| {
            (
                self.mem_node[j],
                self.mem_phase[j],
                self.mem_f0[j],
                self.mem_f1[j],
            )
        })
    }

    /// The cuts the last pass stored for `class`, best first (the trivial
    /// cut is not included). Only filled with [`CutParams::keep_cuts`];
    /// otherwise empty once the pass is over.
    #[must_use]
    pub fn cuts(&self, class: AigNode) -> &[Cut] {
        match self.slot.get(class.index()) {
            Some(&s) if s != NO_SLOT => {
                let base = s as usize * self.params.max_cuts;
                &self.store[base..base + self.slot_len[class.index()] as usize]
            }
            _ => &[],
        }
    }

    /// Counts of the last pass.
    #[must_use]
    pub fn stats(&self) -> CutStats {
        self.stats
    }

    /// Frees every slot; the arena keeps its size, so later passes reuse
    /// it (lowest slots first) without allocating.
    fn release_all(&mut self) {
        for s in &mut self.slot {
            *s = NO_SLOT;
        }
        let slots = eda_core::index::len_u32(self.store.len() / self.params.max_cuts, "cut slots");
        self.free.clear();
        self.free.extend((0..slots).rev());
    }

    /// Cuts the arena can hold (slots × `C`); stable after the first pass.
    #[must_use]
    pub fn arena_capacity(&self) -> usize {
        self.store.len()
    }

    fn alloc_slot(&mut self, class: AigNode) -> u32 {
        let s = if let Some(s) = self.free.pop() {
            s
        } else {
            let s = eda_core::index::len_u32(self.store.len() / self.params.max_cuts, "cut slots");
            self.store.resize(
                self.store.len() + self.params.max_cuts,
                Cut::trivial(AigNode::CONST0),
            );
            s
        };
        self.slot[class.index()] = s;
        s
    }

    fn read_done(&mut self, class: AigNode) {
        let i = class.index();
        if self.params.keep_cuts || self.pending[i] == 0 {
            return;
        }
        self.pending[i] -= 1;
        if self.pending[i] == 0 && self.slot[i] != NO_SLOT {
            self.free.push(self.slot[i]);
            self.slot[i] = NO_SLOT;
        }
    }

    /// Runs one pass: computes the cut sets of all classes in
    /// [`Self::order`], ranked by `ranking`.
    ///
    /// Complexity: `O(Σ_classes Σ_members (C + 1)² · (K + C))` merges and
    /// dominance tests plus one truth-table merge per evaluated candidate
    /// (`O(K²)` word operations) and the ranking's own cost.
    ///
    /// # Errors
    /// [`CutError::Cancelled`] if [`CutRanking::cancelled`] returns
    /// `true`; the engine can be run again afterwards.
    pub fn run<R: CutRanking>(&mut self, ranking: &mut R) -> Result<CutStats, MapError> {
        let k = self.params.max_leaves;
        let c_max = self.params.max_cuts;
        self.release_all();
        self.pending.clone_from(&self.readers);
        self.stats = CutStats::default();
        let mut set: Vec<Cut> = Vec::with_capacity(c_max + 1);
        let mut costs: Vec<R::Cost> = Vec::with_capacity(c_max + 1);
        let mut in_use = 0usize;
        for i in 0..self.order.len() {
            if i % 1024 == 0 && ranking.cancelled() {
                self.release_all();
                return Err(CutError::Cancelled.into());
            }
            let class = self.order[i];
            set.clear();
            costs.clear();
            if let Some(seed) = ranking.begin(class)
                && let Some(cost) = ranking.evaluate(class, &seed)
            {
                self.stats.evaluated += 1;
                set.push(seed);
                costs.push(cost);
            }
            for j in self.mem_start[i] as usize..self.mem_start[i + 1] as usize {
                let (f0, f1) = (self.mem_f0[j], self.mem_f1[j]);
                let phase = if self.mem_phase[j] { u64::MAX } else { 0 };
                let (s0, n0) = self.slot_range(f0.node());
                let (s1, n1) = self.slot_range(f1.node());
                let t0c = if f0.is_compl() { u64::MAX } else { 0 };
                let t1c = if f1.is_compl() { u64::MAX } else { 0 };
                let triv0 = Cut::trivial(f0.node());
                let triv1 = Cut::trivial(f1.node());
                for a in 0..=n0 {
                    let ca = if a < n0 { self.store[s0 + a] } else { triv0 };
                    for b in 0..=n1 {
                        let cb = if b < n1 { &self.store[s1 + b] } else { &triv1 };
                        if ((ca.signature | cb.signature).count_ones() as usize) > k {
                            continue;
                        }
                        let Some(mut cut) = merge(&ca, cb, k) else {
                            continue;
                        };
                        self.stats.merged += 1;
                        if set.iter().any(|c| c.is_subset_of(&cut)) {
                            continue;
                        }
                        let ta = expand(&ca, &cut) ^ t0c;
                        let tb = expand(cb, &cut) ^ t1c;
                        cut.truth = (ta & tb) ^ phase;
                        if self.params.minimize_support {
                            minimize(&mut cut);
                        }
                        let Some(cost) = ranking.evaluate(class, &cut) else {
                            continue;
                        };
                        self.stats.evaluated += 1;
                        insert(&mut set, &mut costs, cut, cost, c_max, |x, y| {
                            ranking.compare(x, y)
                        });
                    }
                }
            }
            ranking.finish(class, &set, &costs);
            self.stats.stored += set.len() as u64;
            // Store the set if anyone reads it.
            let readers = self.readers[class.index()];
            if (readers > 0 || self.params.keep_cuts) && !set.is_empty() {
                let s = self.alloc_slot(class) as usize * c_max;
                self.store[s..s + set.len()].copy_from_slice(&set);
                self.slot_len[class.index()] = set.len() as u8;
                in_use += 1;
            } else {
                self.slot_len[class.index()] = 0;
            }
            // The fanin classes have one reader less.
            for j in self.mem_start[i] as usize..self.mem_start[i + 1] as usize {
                let (a, b) = (self.mem_f0[j].node(), self.mem_f1[j].node());
                for f in [a, b] {
                    let had = self.slot[f.index()] != NO_SLOT;
                    self.read_done(f);
                    if had && self.slot[f.index()] == NO_SLOT {
                        in_use -= 1;
                    }
                }
            }
            self.stats.peak_slots = self.stats.peak_slots.max(in_use);
        }
        self.stats.classes = self.order.len();
        if !self.params.keep_cuts {
            self.release_all();
        }
        Ok(self.stats)
    }

    /// Start and length of `class`'s stored cuts in the arena.
    #[inline]
    fn slot_range(&self, class: AigNode) -> (usize, usize) {
        match self.slot.get(class.index()) {
            Some(&s) if s != NO_SLOT => (
                s as usize * self.params.max_cuts,
                self.slot_len[class.index()] as usize,
            ),
            _ => (0, 0),
        }
    }

    /// Number of nodes of the graph the engine was built for.
    #[must_use]
    pub fn num_nodes(&self) -> usize {
        self.num_nodes
    }
}

/// Merges the sorted leaf sets of `a` and `b`; `None` if the union has
/// more than `k` leaves. The truth table is left at 0.
#[inline]
fn merge(a: &Cut, b: &Cut, k: usize) -> Option<Cut> {
    let (la, lb) = (a.leaves(), b.leaves());
    let mut out = [AigNode::INVALID; MAX_CUT_LEAVES];
    let (mut i, mut j, mut n) = (0, 0, 0usize);
    while i < la.len() || j < lb.len() {
        let x = if j >= lb.len() || (i < la.len() && la[i] < lb[j]) {
            i += 1;
            la[i - 1]
        } else if i >= la.len() || lb[j] < la[i] {
            j += 1;
            lb[j - 1]
        } else {
            i += 1;
            j += 1;
            la[i - 1]
        };
        if n == k {
            return None;
        }
        out[n] = x;
        n += 1;
    }
    Some(Cut {
        leaves: out,
        size: n as u8,
        signature: a.signature | b.signature,
        truth: 0,
    })
}

/// The truth table of `sub` (a cut whose leaves are a subset of `sup`'s)
/// re-expressed over the leaves of `sup` (ABC `If_CutTruthStretch`).
#[inline]
fn expand(sub: &Cut, sup: &Cut) -> u64 {
    let mut pos = [0u8; MAX_CUT_LEAVES];
    let leaves = sup.leaves();
    let mut j = 0;
    for (i, &l) in sub.leaves().iter().enumerate() {
        while leaves[j] != l {
            j += 1;
        }
        pos[i] = j as u8;
    }
    tt::stretch(sub.truth, &pos[..sub.size()])
}

/// Removes the leaves `cut.truth` does not depend on, moving the remaining
/// variables down (sound: the variables passed over are don't-cares). A
/// constant function keeps its leaves.
#[inline]
fn minimize(cut: &mut Cut) {
    let n = cut.size();
    let mut sup = 0u8;
    for v in 0..n {
        if tt::has_var(cut.truth, v) {
            sup |= 1 << v;
        }
    }
    if sup == 0 || u32::from(sup) == (1u32 << n) - 1 {
        return;
    }
    let mut t = cut.truth;
    let mut leaves = [AigNode::INVALID; MAX_CUT_LEAVES];
    let mut signature = 0;
    let mut m = 0usize;
    for v in 0..n {
        if sup & (1 << v) == 0 {
            continue;
        }
        // Move variable v down to position m.
        for p in (m..v).rev() {
            t = tt::swap_adjacent(t, p);
        }
        leaves[m] = cut.leaves[v];
        signature |= leaf_bit(cut.leaves[v]);
        m += 1;
    }
    cut.leaves = leaves;
    cut.size = m as u8;
    cut.signature = signature;
    cut.truth = tt::replicate(t, m);
}

/// Inserts `cut` into the sorted set (best first), removing the cuts it
/// dominates and keeping at most `c_max`.
#[inline]
fn insert<C: Copy>(
    set: &mut Vec<Cut>,
    costs: &mut Vec<C>,
    cut: Cut,
    cost: C,
    c_max: usize,
    cmp: impl Fn(&C, &C) -> Ordering,
) {
    // Drop the cuts the new one dominates (their leaves are a superset).
    let mut w = 0;
    for r in 0..set.len() {
        if !cut.is_subset_of(&set[r]) {
            set[w] = set[r];
            costs[w] = costs[r];
            w += 1;
        }
    }
    set.truncate(w);
    costs.truncate(w);
    let pos = costs
        .iter()
        .position(|c| cmp(&cost, c) == Ordering::Less)
        .unwrap_or(set.len());
    if pos >= c_max {
        return;
    }
    set.insert(pos, cut);
    costs.insert(pos, cost);
    if set.len() > c_max {
        set.pop();
        costs.pop();
    }
}

#[cfg(test)]
pub(crate) mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;
    use eda_ir::cuts::cone_truth;

    /// Ranks by size, then by leaves (deterministic), keeping all cuts.
    struct BySize {
        finished: Vec<AigNode>,
    }
    impl CutRanking for BySize {
        type Cost = usize;
        fn evaluate(&mut self, _class: AigNode, cut: &Cut) -> Option<usize> {
            Some(cut.size())
        }
        fn compare(&self, a: &usize, b: &usize) -> Ordering {
            a.cmp(b)
        }
        fn finish(&mut self, class: AigNode, cuts: &[Cut], costs: &[usize]) {
            assert!(costs.windows(2).all(|w| w[0] <= w[1]));
            assert_eq!(cuts.len(), costs.len());
            self.finished.push(class);
        }
    }

    fn keep_all(k: usize, c: usize) -> CutParams {
        CutParams {
            keep_cuts: true,
            minimize_support: false,
            ..CutParams::new(k, c)
        }
    }

    #[test]
    fn cuts_of_a_small_graph_match_the_cone() {
        let mut g = Aig::new();
        let x = g.add_inputs(3);
        let ab = g.and(x[0], x[1]);
        let top = g.and(ab, !x[2]);
        g.add_output(top);
        let mut e = CutEngine::new(&g, keep_all(6, 8)).unwrap();
        let mut r = BySize { finished: vec![] };
        e.run(&mut r).unwrap();
        assert_eq!(r.finished, vec![ab.node(), top.node()]);
        let cuts = e.cuts(top.node());
        // {ab, c} and {a, b, c}.
        assert_eq!(cuts.len(), 2);
        for c in cuts {
            assert_eq!(cone_truth(&g, top.node(), c.leaves()), Some(c.truth()));
        }
        let full = cuts.iter().find(|c| c.size() == 3).unwrap();
        assert_eq!(full.truth(), VAR_MASKS[0] & VAR_MASKS[1] & !VAR_MASKS[2]);
    }

    #[test]
    fn minimization_removes_unused_leaves() {
        let mut c = Cut::new(
            &[
                AigNode::from_raw(2),
                AigNode::from_raw(5),
                AigNode::from_raw(9),
            ],
            VAR_MASKS[0] & !VAR_MASKS[2],
        )
        .unwrap();
        minimize(&mut c);
        assert_eq!(c.leaves(), &[AigNode::from_raw(2), AigNode::from_raw(9)]);
        assert_eq!(c.truth(), VAR_MASKS[0] & !VAR_MASKS[1]);
        assert_eq!(c.signature(), (1 << 2) | (1 << 9));
    }

    #[test]
    fn new_checks_its_arguments() {
        let n = AigNode::from_raw;
        assert!(Cut::new(&[n(1), n(1)], 0).is_none());
        assert!(Cut::new(&[n(2), n(1)], 0).is_none());
        assert!(Cut::new(&[n(1)], VAR_MASKS[1]).is_none());
        assert!(Cut::new(&[n(1), n(4)], VAR_MASKS[1]).is_some());
        assert!(Cut::new(&[n(1); 7], 0).is_none());
    }

    #[test]
    fn invalid_params_are_errors() {
        let g = Aig::new();
        assert!(CutEngine::new(&g, CutParams::new(7, 8)).is_err());
        assert!(CutEngine::new(&g, CutParams::new(4, 0)).is_err());
    }

    #[test]
    fn choice_members_contribute_cuts_with_their_phase() {
        // r = (x0 ^ x1) ^ x2 and m = x0 ^ (x1 ^ x2): the class has the
        // cuts of both structures.
        let mut g = Aig::new();
        let x = g.add_inputs(3);
        let p = g.xor(x[0], x[1]);
        let r = g.xor(p, x[2]);
        let q = g.xor(x[1], x[2]);
        let m = g.xor(x[0], q);
        g.add_output(r);
        g.add_choice(r.node(), m ^ r.is_compl()).unwrap();
        let mut e = CutEngine::new(&g, keep_all(2, 16)).unwrap();
        e.run(&mut BySize { finished: vec![] }).unwrap();
        let cuts = e.cuts(r.node());
        // Two-leaf cuts {p, x2} (from r) and {x0, q} (from m).
        let leaves: Vec<Vec<AigNode>> = cuts.iter().map(|c| c.leaves().to_vec()).collect();
        let cl = |l: AigLit| class_lit(&g, l).node();
        let mut a = vec![cl(p), x[2].node()];
        a.sort();
        let mut b = vec![x[0].node(), cl(q)];
        b.sort();
        assert!(leaves.contains(&a), "{leaves:?}");
        assert!(leaves.contains(&b), "{leaves:?}");
        // Every cut function is the class function (r's positive phase).
        for c in cuts {
            check_function(&g, r.node(), c);
        }
    }

    /// A random AIG with `ni` inputs, about `na` ANDs and a few outputs;
    /// with `choices`, `dch` adds choice classes.
    pub(crate) fn random_aig(seed: u64, ni: usize, na: usize, choices: bool) -> Aig {
        let mut rng = eda_core::DetRng::seed_from_u64(seed);
        let mut g = Aig::new();
        let mut lits = g.add_inputs(ni);
        for _ in 0..na {
            let pick = |rng: &mut eda_core::DetRng, lits: &[AigLit]| {
                let l = lits[rng.below(lits.len() as u64) as usize];
                l ^ rng.next_bool()
            };
            let a = pick(&mut rng, &lits);
            let b = pick(&mut rng, &lits);
            let y = match rng.below(4) {
                0 => g.xor(a, b),
                1 => {
                    let c = pick(&mut rng, &lits);
                    g.mux(a, b, c)
                }
                _ => g.and(a, b),
            };
            if !y.is_const() {
                lits.push(y);
            }
        }
        let outs = 1 + rng.below(4) as usize;
        for i in 0..outs.min(lits.len()) {
            g.add_output(lits[lits.len() - 1 - i] ^ (i % 2 == 1));
        }
        if choices {
            let mut ctx = eda_synth::PassCtx::new();
            ctx.verify = eda_synth::VerifyMode::Off;
            eda_synth::run(&mut g, "dch", &mut ctx).unwrap();
        }
        g
    }

    /// Records every class's cut set.
    struct Record(Vec<(AigNode, Vec<Cut>)>);
    impl CutRanking for Record {
        type Cost = (usize, u64);
        fn evaluate(&mut self, _: AigNode, cut: &Cut) -> Option<(usize, u64)> {
            Some((cut.size(), cut.truth()))
        }
        fn compare(&self, a: &(usize, u64), b: &(usize, u64)) -> Ordering {
            a.cmp(b)
        }
        fn finish(&mut self, class: AigNode, cuts: &[Cut], _: &[(usize, u64)]) {
            self.0.push((class, cuts.to_vec()));
        }
    }

    proptest::proptest! {
        #![proptest_config(proptest::prelude::ProptestConfig::with_cases(48))]
        #[test]
        fn cut_sets_are_sound_and_deterministic(
            seed in 0u64..1_000_000,
            ni in 2usize..8,
            na in 4usize..40,
            choices: bool,
            k in 2usize..=6,
            c in 1usize..12,
            minimize_support: bool,
        ) {
            let g = random_aig(seed, ni, na, choices);
            let params = CutParams { minimize_support, ..CutParams::new(k, c) };
            let mut e = CutEngine::new(&g, params).unwrap();
            let mut r = Record(vec![]);
            e.run(&mut r).unwrap();
            proptest::prop_assert_eq!(r.0.len(), e.order().len());
            for (class, cuts) in &r.0 {
                proptest::prop_assert!(cuts.len() <= c);
                for (i, cut) in cuts.iter().enumerate() {
                    proptest::prop_assert!(cut.size() <= k);
                    proptest::prop_assert!(cut.leaves().windows(2).all(|w| w[0] < w[1]));
                    for l in cut.leaves() {
                        proptest::prop_assert!(g.choice_repr(*l).is_none());
                        proptest::prop_assert!(l != class);
                    }
                    for (j, other) in cuts.iter().enumerate() {
                        proptest::prop_assert!(i == j || !other.is_subset_of(cut));
                    }
                    check_function(&g, *class, cut);
                }
            }
            // Same result on a second pass and from a fresh engine.
            let mut r2 = Record(vec![]);
            e.run(&mut r2).unwrap();
            proptest::prop_assert_eq!(&r.0, &r2.0);
            let mut r3 = Record(vec![]);
            CutEngine::new(&g.clone(), params).unwrap().run(&mut r3).unwrap();
            proptest::prop_assert_eq!(&r.0, &r3.0);
        }
    }

    /// Node values (index order is topological) under an input assignment.
    pub(crate) fn eval_nodes(g: &Aig, inputs: u64) -> Vec<bool> {
        let mut v = vec![false; g.num_nodes()];
        for (i, &n) in g.inputs().iter().enumerate() {
            v[n.index()] = inputs >> i & 1 == 1;
        }
        let val = |v: &[bool], l: AigLit| v[l.node().index()] ^ l.is_compl();
        for n in g.and_nodes() {
            let (a, b) = g.fanins(n).unwrap();
            v[n.index()] = val(&v, a) && val(&v, b);
        }
        v
    }

    /// Checks on every input assignment that `class = cut.truth(leaves)`.
    pub(crate) fn check_function(g: &Aig, class: AigNode, cut: &Cut) {
        assert!(g.num_inputs() <= 16);
        for m in 0..1u64 << g.num_inputs() {
            let v = eval_nodes(g, m);
            let idx = cut
                .leaves()
                .iter()
                .enumerate()
                .fold(0, |a, (i, l)| a | usize::from(v[l.index()]) << i);
            assert_eq!(
                cut.truth() >> idx & 1 == 1,
                v[class.index()],
                "{cut:?} of {class:?} at input {m:#x}"
            );
        }
    }

    #[test]
    fn recycling_keeps_results_and_bounds_memory() {
        let mut g = Aig::new();
        let a = g.add_inputs(16);
        let b = g.add_inputs(16);
        let (s, c) = g.ripple_adder(&a, &b, AigLit::FALSE);
        for l in s {
            g.add_output(l);
        }
        g.add_output(c);
        let mut e1 = CutEngine::new(&g, CutParams::new(6, 8)).unwrap();
        let mut r1 = Record(vec![]);
        e1.run(&mut r1).unwrap();
        let mut e2 = CutEngine::new(
            &g,
            CutParams {
                keep_cuts: true,
                ..CutParams::new(6, 8)
            },
        )
        .unwrap();
        let mut r2 = Record(vec![]);
        e2.run(&mut r2).unwrap();
        assert_eq!(r1.0, r2.0);
        assert!(e1.stats().peak_slots < e2.stats().peak_slots);
        // A second pass gives the same result and does not grow the arena.
        let cap = e1.arena_capacity();
        let mut r3 = Record(vec![]);
        e1.run(&mut r3).unwrap();
        assert_eq!(r1.0, r3.0);
        assert_eq!(e1.arena_capacity(), cap);
        assert_eq!(cap, e1.stats().peak_slots * 8);
    }

    #[test]
    fn cancellation_stops_the_pass() {
        struct Stop;
        impl CutRanking for Stop {
            type Cost = ();
            fn evaluate(&mut self, _: AigNode, _: &Cut) -> Option<()> {
                Some(())
            }
            fn compare(&self, (): &(), (): &()) -> Ordering {
                Ordering::Equal
            }
            fn finish(&mut self, _: AigNode, _: &[Cut], _: &[()]) {}
            fn cancelled(&mut self) -> bool {
                true
            }
        }
        let mut g = Aig::new();
        let x = g.add_inputs(2);
        let y = g.and(x[0], x[1]);
        g.add_output(y);
        let mut e = CutEngine::new(&g, CutParams::default()).unwrap();
        assert!(matches!(
            e.run(&mut Stop),
            Err(MapError::Cuts(CutError::Cancelled))
        ));
    }
}
