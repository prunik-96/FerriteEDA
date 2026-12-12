//! Equivalence classes of the snapshot union for `dch` (ABC
//! `Dch_ComputeChoices`): random simulation proposes classes, SAT proves
//! or refutes each node against the representative of its class, and
//! every counterexample refines the classes at once.
//!
//! The engine works on the union as it is and reports, for each node, the
//! earliest node proven equivalent to it (in topological order) with the
//! phase; a FRAIG of the union ([`eda_verify::fraig()`]) would give the
//! same information through its node map, but rebuilds its classes from a
//! full simulation of the graph (with fresh buffers) after every
//! counterexample and keeps one solver for the whole run. Here:
//!
//! * simulation values live in flat reusable buffers (`W` words per node
//!   for the initial classes, one word per node for refinement);
//! * a counterexample is simulated as one word (the counterexample and 63
//!   neighbours at Hamming distance one, as in `eda_verify`), and only the
//!   classes that still have unprocessed members are split;
//! * class lists hold a representative and its *unprocessed* members, so
//!   refinement costs the size of the open classes, not of the graph;
//! * SAT runs on the functionally reduced graph built along the way
//!   (proven nodes are merged, as in a FRAIG), with lazily encoded cones,
//!   and the solver is recycled once it holds more than
//!   [`SAT_VAR_MAX`] variables and has answered [`CALLS_RECYCLE`] calls
//!   since the last recycle (ABC `Dch_ManSetDefaultParams`: 5000, 100).
//!
//! Every reported equivalence is proven by SAT (or structurally, by the
//! reduced graph's hashing); nodes whose query hits the conflict limit get
//! no class.
//!
//! Sources: Mishchenko, Chatterjee, Jiang, Brayton, *FRAIGs: a unifying
//! representation for logic synthesis and verification*, 2005; ABC
//! `Dch_ComputeChoices`, `Dch_NodesAreEquiv`, `Dch_ManResimulateCex`
//! (`src/proof/dch`).
//!
//! Complexity: `O(W · n)` initial simulation; per counterexample `O(n)`
//! simulation plus the size of the open classes; one SAT query per node
//! in a class.

use eda_core::DetRng;
use eda_core::hash::FxHashMap;
use eda_ir::{Aig, AigLit, AigNode, NodeKind, analysis};
use eda_sat::{Lit, SolveResult, Solver, SolverConfig};
use eda_verify::encode::Encoder;

/// Recycle the solver only once it has more variables than this (ABC
/// `nSatVarMax`).
pub const SAT_VAR_MAX: usize = 5000;

/// ... and has answered at least this many calls since the last recycle
/// (ABC `nCallsRecycle`).
pub const CALLS_RECYCLE: usize = 100;

const NONE: u32 = u32::MAX;

/// Most leaves of the common cut over which [`CutProver`] compares two
/// nodes (truth tables of `2^CUT_LEAVES` bits).
pub(super) const CUT_LEAVES: usize = 10;

/// Proves `x ≡ t` by truth tables over a common cut of both, found as a
/// reconvergence-driven cut (ABC `Abc_NodeFindCut`): starting from the two
/// nodes, repeatedly expand the frontier node whose fanins add the fewest
/// new leaves (ties: the higher level) while at most [`CUT_LEAVES`] leaves
/// remain. Equal functions over any cut prove equivalence; different ones
/// prove nothing (the leaves may be correlated), and SAT decides. Rewriting
/// and refactoring change cones over small cuts, so most equivalences
/// between snapshots are found here. All buffers are reused; `O(cone ·
/// 2^CUT_LEAVES / 64)` per call.
#[derive(Debug, Default)]
struct CutProver {
    /// Epoch stamps per node of the reduced graph: in the cone.
    mark: Vec<u32>,
    epoch: u32,
    frontier: Vec<AigNode>,
    inner: Vec<AigNode>,
    /// Node → slot in `tt`.
    slot: Vec<u32>,
    tt: Vec<u64>,
}

impl CutProver {
    fn proves(&mut self, g: &Aig, x: AigLit, t: AigLit) -> bool {
        let n = g.num_nodes();
        if self.mark.len() < n {
            self.mark.resize(n, 0);
            self.slot.resize(n, 0);
        }
        if self.epoch == u32::MAX {
            self.mark.fill(0);
            self.epoch = 0;
        }
        self.epoch += 1;
        let e = self.epoch;
        self.frontier.clear();
        self.inner.clear();
        for v in [x.node(), t.node()] {
            if self.mark[v.index()] != e {
                self.mark[v.index()] = e;
                self.frontier.push(v);
            }
        }
        loop {
            // The cheapest expansion: the fewest fanins not yet in the cone
            // (the expanded node itself leaves the frontier).
            let mut best: Option<(usize, usize, u32)> = None;
            for (k, &v) in self.frontier.iter().enumerate() {
                if !g.is_and(v) {
                    continue;
                }
                let cost = usize::from(self.mark[g.fanin0(v).node().index()] != e)
                    + usize::from(self.mark[g.fanin1(v).node().index()] != e);
                let lv = g.level(v);
                if best.is_none_or(|(_, c, l)| cost < c || (cost == c && lv > l)) {
                    best = Some((k, cost, lv));
                }
            }
            let Some((k, cost, _)) = best else { break };
            if self.frontier.len() - 1 + cost > CUT_LEAVES {
                break;
            }
            let v = self.frontier.swap_remove(k);
            self.inner.push(v);
            for c in [g.fanin0(v).node(), g.fanin1(v).node()] {
                if self.mark[c.index()] != e {
                    self.mark[c.index()] = e;
                    self.frontier.push(c);
                }
            }
        }
        let vars = self.frontier.len();
        let words = (1usize << vars).div_ceil(64);
        self.inner.sort_unstable();
        self.tt.clear();
        self.tt.resize((vars + self.inner.len()) * words, 0);
        for (i, &leaf) in self.frontier.iter().enumerate() {
            self.slot[leaf.index()] = i as u32;
            let base = i * words;
            for w in 0..words {
                self.tt[base + w] = if i < 6 {
                    eda_ir::tt::VAR_MASKS[i]
                } else if (w >> (i - 6)) & 1 == 1 {
                    u64::MAX
                } else {
                    0
                };
            }
        }
        for (j, &v) in self.inner.iter().enumerate() {
            let s = vars + j;
            self.slot[v.index()] = s as u32;
            let (a, b) = (g.fanin0(v), g.fanin1(v));
            let (sa, sb) = (
                self.slot[a.node().index()] as usize * words,
                self.slot[b.node().index()] as usize * words,
            );
            let (ma, mb) = (
                if a.is_compl() { u64::MAX } else { 0 },
                if b.is_compl() { u64::MAX } else { 0 },
            );
            for w in 0..words {
                self.tt[s * words + w] = (self.tt[sa + w] ^ ma) & (self.tt[sb + w] ^ mb);
            }
        }
        let (sx, st) = (
            self.slot[x.node().index()] as usize * words,
            self.slot[t.node().index()] as usize * words,
        );
        let (mx, mt) = (
            if x.is_compl() { u64::MAX } else { 0 },
            if t.is_compl() { u64::MAX } else { 0 },
        );
        let live = if vars < 6 {
            (1u64 << (1 << vars)) - 1
        } else {
            u64::MAX
        };
        (0..words).all(|w| ((self.tt[sx + w] ^ mx) ^ (self.tt[st + w] ^ mt)) & live == 0)
    }
}

/// Counters of one sweep.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SweepStats {
    /// Candidate classes after the initial simulation (≥ 2 nodes).
    pub initial_classes: usize,
    /// SAT calls.
    pub sat_calls: u64,
    /// Nodes proven equivalent by SAT.
    pub proved: u64,
    /// Nodes found equivalent by hashing in the reduced graph.
    pub structural: u64,
    /// Refuted candidate pairs (each refines the classes).
    pub disproved: u64,
    /// Queries left open at the conflict limit.
    pub undecided: u64,
    /// Solver recycles.
    pub recycles: u64,
    /// Nodes proven equivalent by truth tables over a common cut, without
    /// SAT.
    pub cut_proved: u64,
}

/// Options of [`sweep`].
#[derive(Clone, Copy, Debug)]
pub(super) struct SweepOptions {
    /// 64-bit words of random simulation for the initial classes.
    pub words: usize,
    /// Conflict limit per SAT call.
    pub conflicts: u64,
    /// Seed of the simulation patterns.
    pub seed: u64,
}

/// For every node of `aig`: the literal of the earliest node proven
/// equivalent to it (`n ≡ result[n]`), or `INVALID` if none is earlier.
/// Constant and inputs head their classes; the constant node's literal
/// is `FALSE`.
pub(super) fn sweep(aig: &Aig, opts: &SweepOptions) -> (Vec<AigLit>, SweepStats) {
    let mut sw = Sweeper::new(aig, opts);
    sw.run();
    (sw.equiv, sw.stats)
}

struct Sweeper<'a> {
    aig: &'a Aig,
    opts: SweepOptions,
    /// Constant, inputs, latches, then ANDs in topological order.
    order: Vec<AigNode>,
    /// Bit 0 of the first simulation word: the node's phase.
    phase: Vec<bool>,
    /// Class head of each node still in a class (`NONE` otherwise).
    head: Vec<u32>,
    /// Next node of the class list (`NONE` at the end).
    next: Vec<u32>,
    /// Heads of classes that had members when last refined.
    open: Vec<u32>,
    /// One simulation word per node (refinement).
    word: Vec<u64>,
    /// Refinement groups of one class: (value, head, tail).
    groups: Vec<(u64, u32, u32)>,
    rng: DetRng,
    /// The reduced graph and each node's literal in it.
    red: Aig,
    lit: Vec<AigLit>,
    enc: Encoder,
    solver: Solver,
    since_recycle: usize,
    equiv: Vec<AigLit>,
    stats: SweepStats,
    cut: CutProver,
}

fn new_solver() -> Solver {
    Solver::with_config(SolverConfig {
        elimination: false,
        ..SolverConfig::default()
    })
}

impl<'a> Sweeper<'a> {
    fn new(aig: &'a Aig, opts: &SweepOptions) -> Self {
        let n = aig.num_nodes();
        let mut order = Vec::with_capacity(n);
        order.push(AigNode::CONST0);
        order.extend_from_slice(aig.inputs());
        order.extend(aig.latches().iter().map(|l| l.node));
        order.extend(analysis::topo_order(aig));
        let mut red = Aig::new();
        let mut lit = vec![AigLit::INVALID; n];
        lit[0] = AigLit::FALSE;
        for &i in aig.inputs() {
            lit[i.index()] = red.add_input();
        }
        for l in aig.latches() {
            lit[l.node.index()] = red.add_input();
        }
        let mut sw = Self {
            aig,
            opts: *opts,
            order,
            phase: vec![false; n],
            head: vec![NONE; n],
            next: vec![NONE; n],
            open: Vec::new(),
            word: vec![0; n],
            groups: Vec::new(),
            rng: DetRng::seed_from_u64(opts.seed ^ 0x00dc_5eed),
            red,
            lit,
            enc: Encoder::new(),
            solver: new_solver(),
            since_recycle: 0,
            equiv: vec![AigLit::INVALID; n],
            stats: SweepStats::default(),
            cut: CutProver::default(),
        };
        sw.initial_classes();
        sw
    }

    /// Value of AND node `v` from the values of its fanins in `vals`
    /// (`w` words per node, word `k`).
    #[inline]
    fn and_word(aig: &Aig, vals: &[u64], w: usize, v: AigNode, k: usize) -> u64 {
        let (a, b) = (aig.fanin0(v), aig.fanin1(v));
        let x = vals[a.node().index() * w + k] ^ if a.is_compl() { u64::MAX } else { 0 };
        let y = vals[b.node().index() * w + k] ^ if b.is_compl() { u64::MAX } else { 0 };
        x & y
    }

    fn initial_classes(&mut self) {
        let aig = self.aig;
        let w = self.opts.words.max(1);
        let n = aig.num_nodes();
        let mut sim = vec![0u64; n * w];
        let mut rng = DetRng::seed_from_u64(self.opts.seed);
        for &v in &self.order {
            let i = v.index();
            match aig.kind(v) {
                NodeKind::Input | NodeKind::Latch => {
                    for k in 0..w {
                        sim[i * w + k] = rng.next_u64();
                    }
                }
                NodeKind::And => {
                    for k in 0..w {
                        sim[i * w + k] = Self::and_word(aig, &sim, w, v, k);
                    }
                }
                _ => {}
            }
        }
        // Normalise each signature to bit 0 = 0, then group.
        for &v in &self.order {
            let i = v.index();
            let ph = sim[i * w] & 1 == 1;
            self.phase[i] = ph;
            if ph {
                for x in &mut sim[i * w..(i + 1) * w] {
                    *x = !*x;
                }
            }
        }
        let mut tail = vec![NONE; n];
        {
            let mut first: FxHashMap<&[u64], u32> = FxHashMap::default();
            first.reserve(n);
            for &v in &self.order {
                let i = v.index();
                let h = *first.entry(&sim[i * w..(i + 1) * w]).or_insert(v.raw());
                self.head[i] = h;
                if h == v.raw() {
                    tail[i] = h;
                } else {
                    let t = tail[h as usize];
                    self.next[t as usize] = v.raw();
                    tail[h as usize] = v.raw();
                }
            }
        }
        for &v in &self.order {
            let i = v.index();
            if self.head[i] == v.raw() {
                if self.next[i] == NONE {
                    self.head[i] = NONE;
                } else {
                    self.open.push(v.raw());
                }
            }
        }
        self.stats.initial_classes = self.open.len();
    }

    /// Removes `v` (not a head) from its class list.
    fn unlink(&mut self, v: u32) {
        let h = self.head[v as usize];
        if h == NONE || h == v {
            return;
        }
        let mut p = h;
        while self.next[p as usize] != v {
            p = self.next[p as usize];
        }
        self.next[p as usize] = self.next[v as usize];
        self.next[v as usize] = NONE;
        self.head[v as usize] = NONE;
    }

    /// Simulates the counterexample `cex` (values of inputs then latches)
    /// and its distance-1 neighbours as one word, and splits every open
    /// class by it.
    fn refine(&mut self, cex: &[bool]) {
        let aig = self.aig;
        let ncis = cex.len();
        let mut flips = vec![0u64; ncis];
        if ncis > 0 {
            for bit in 1..64 {
                flips[self.rng.below_usize(ncis)] |= 1 << bit;
            }
        }
        let cis = aig
            .inputs()
            .iter()
            .copied()
            .chain(aig.latches().iter().map(|l| l.node));
        for (k, v) in cis.enumerate() {
            self.word[v.index()] = if cex[k] { u64::MAX } else { 0 } ^ flips[k];
        }
        self.word[0] = 0;
        for &v in &self.order {
            if aig.is_and(v) {
                self.word[v.index()] = Self::and_word(aig, &self.word, 1, v, 0);
            }
        }
        let norm = |s: &Self, v: u32| -> u64 {
            s.word[v as usize] ^ if s.phase[v as usize] { u64::MAX } else { 0 }
        };
        let mut open = std::mem::take(&mut self.open);
        let end = open.len();
        let mut kept = 0;
        for k in 0..end {
            let h = open[k];
            if self.next[h as usize] == NONE {
                self.head[h as usize] = NONE;
                continue;
            }
            let hv = norm(self, h);
            self.groups.clear();
            let mut prev = h;
            let mut cur = self.next[h as usize];
            while cur != NONE {
                let nxt = self.next[cur as usize];
                let v = norm(self, cur);
                if v == hv {
                    prev = cur;
                } else {
                    // Move `cur` to the group of value `v`.
                    self.next[prev as usize] = nxt;
                    self.next[cur as usize] = NONE;
                    if let Some(g) = self.groups.iter_mut().find(|g| g.0 == v) {
                        self.next[g.2 as usize] = cur;
                        g.2 = cur;
                        self.head[cur as usize] = g.1;
                    } else {
                        self.groups.push((v, cur, cur));
                        self.head[cur as usize] = cur;
                    }
                }
                cur = nxt;
            }
            if self.next[h as usize] == NONE {
                self.head[h as usize] = NONE;
            } else {
                open[kept] = h;
                kept += 1;
            }
            for g in 0..self.groups.len() {
                let gh = self.groups[g].1;
                if self.next[gh as usize] == NONE {
                    self.head[gh as usize] = NONE;
                } else {
                    open.push(gh);
                }
            }
        }
        // Classes appended after `end` were split off by this word already.
        let appended = open.len() - end;
        open.copy_within(end.., kept);
        open.truncate(kept + appended);
        self.open = open;
    }

    fn recycle_if_needed(&mut self) {
        if self.solver.num_vars() > SAT_VAR_MAX && self.since_recycle > CALLS_RECYCLE {
            self.solver = new_solver();
            self.enc = Encoder::new();
            self.since_recycle = 0;
            self.stats.recycles += 1;
        }
    }

    fn cex(&self) -> Vec<bool> {
        let n = self.red.num_inputs();
        (0..n)
            .map(|i| {
                let v = self.red.inputs()[i];
                self.enc
                    .get(v)
                    .and_then(|l| self.solver.value(l))
                    .unwrap_or(false)
            })
            .collect()
    }

    /// `Some(true)` if `x ≡ t` in the reduced graph, `Some(false)` with a
    /// counterexample left in the solver if not, `None` at the limit.
    fn prove(&mut self, x: AigLit, t: AigLit) -> Option<bool> {
        self.recycle_if_needed();
        let ex = self.enc.lit(&self.red, &mut self.solver, x);
        let et = self.enc.lit(&self.red, &mut self.solver, t);
        self.solver.set_conflict_limit(Some(self.opts.conflicts));
        self.since_recycle += 1;
        for (a, b) in [(ex, !et), (!ex, et)] {
            self.stats.sat_calls += 1;
            match self.solver.solve_with(&[a, b]) {
                SolveResult::Sat => return Some(false),
                SolveResult::Unknown => return None,
                SolveResult::Unsat => {
                    let c: [Lit; 2] = [!a, !b];
                    self.solver.add_clause(&c);
                }
            }
        }
        Some(true)
    }

    fn run(&mut self) {
        let aig = self.aig;
        for idx in 0..self.order.len() {
            let v = self.order[idx];
            let i = v.index();
            if aig.is_and(v) {
                let (a, b) = (aig.fanin0(v), aig.fanin1(v));
                let x = self.red.and(
                    self.lit[a.node().index()] ^ a.is_compl(),
                    self.lit[b.node().index()] ^ b.is_compl(),
                );
                self.lit[i] = x;
            }
            let mut tries = 0;
            loop {
                let h = self.head[i];
                if h == NONE || h == v.raw() {
                    break;
                }
                let hn = AigNode::from_raw(h);
                let ph = self.phase[i] ^ self.phase[h as usize];
                let t = self.lit[h as usize] ^ ph;
                let x = self.lit[i];
                if x == t {
                    self.stats.structural += 1;
                    self.equiv[i] = hn.lit() ^ ph;
                    self.unlink(v.raw());
                    break;
                }
                if x == !t || tries > 2 {
                    self.unlink(v.raw());
                    break;
                }
                tries += 1;
                if self.cut.proves(&self.red, x, t) {
                    self.stats.cut_proved += 1;
                    self.lit[i] = t;
                    self.equiv[i] = hn.lit() ^ ph;
                    self.unlink(v.raw());
                    break;
                }
                match self.prove(x, t) {
                    Some(true) => {
                        self.stats.proved += 1;
                        self.lit[i] = t;
                        self.equiv[i] = hn.lit() ^ ph;
                        self.unlink(v.raw());
                        break;
                    }
                    Some(false) => {
                        self.stats.disproved += 1;
                        let cex = self.cex();
                        self.refine(&cex);
                    }
                    None => {
                        self.stats.undecided += 1;
                        self.unlink(v.raw());
                        break;
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;
    use eda_ir::sim;

    /// A random graph with a restructured copy of its logic next to it
    /// (dangling), so that many nodes have equivalent partners.
    fn doubled(seed: u64, inputs: usize, gates: usize) -> Aig {
        let mut g = Aig::new();
        let mut rng = DetRng::seed_from_u64(seed);
        let x = g.add_inputs(inputs);
        let mut a = x.clone();
        let mut b = x;
        for _ in 0..gates {
            let (i, j, k) = (
                rng.below_usize(a.len()),
                rng.below_usize(a.len()),
                rng.below_usize(a.len()),
            );
            let (p, q) = (rng.next_bool(), rng.next_bool());
            // a: (u ∧ v) ∧ w; b: u ∧ (v ∧ w), or an XOR built two ways.
            if rng.next_bool() {
                let t = g.and(a[i] ^ p, a[j] ^ q);
                a.push(g.and(t, a[k]));
                let t = g.and(b[j] ^ q, b[k]);
                b.push(g.and(b[i] ^ p, t));
            } else {
                a.push(g.xor(a[i], a[j] ^ p));
                let o = g.or(b[i], b[j] ^ p);
                let n = g.and(b[i], b[j] ^ p);
                b.push(g.and(o, !n));
            }
        }
        g.add_output(*a.last().unwrap());
        g
    }

    #[test]
    fn every_reported_equivalence_holds() {
        for seed in 0..40 {
            let g = doubled(seed, 6, 30);
            let opts = SweepOptions {
                words: 2,
                conflicts: 1000,
                seed,
            };
            let (equiv, stats) = sweep(&g, &opts);
            // All 64 patterns of the six inputs in one word.
            let mut pats = sim::Patterns::zeros(6, 1);
            for v in 0..6 {
                pats.ci_words_mut(v)[0] = eda_ir::tt::VAR_MASKS[v];
            }
            let vals = sim::simulate(&g, &pats).unwrap();
            let tts: Vec<[u64; 1]> = (0..g.num_nodes())
                .map(|i| [vals.word(AigNode::from_raw(i as u32), 0)])
                .collect();
            let mut found = 0;
            for (i, &e) in equiv.iter().enumerate() {
                if !e.is_valid() {
                    continue;
                }
                found += 1;
                assert!(
                    e.node().index() < i || !g.is_and(e.node()),
                    "{seed}: not earlier"
                );
                let (a, b) = (&tts[i], &tts[e.node().index()]);
                assert!(
                    a.iter()
                        .zip(b)
                        .all(|(x, y)| *x == (*y ^ if e.is_compl() { u64::MAX } else { 0 })),
                    "{seed}: n{i} vs {e:?}"
                );
            }
            assert!(found > 0, "{seed}: {stats:?}");
            // Deterministic.
            assert_eq!(sweep(&g, &opts).0, equiv);
        }
    }
}
