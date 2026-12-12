//! Window-based Boolean resubstitution (ABC `resub`, `rs -K k -N n`).
//!
//! Every AND node of the input graph is visited once in topological order.
//! Its reconvergence-driven cut (`K` leaves, 8 by default) bounds a
//! window; the *divisors* are the leaves, the cone nodes outside the
//! node's MFFC, and nodes whose fanins are both divisors (up to
//! [`MAX_DIVISORS`]); all are simulated exhaustively over the leaves. The
//! node is re-expressed with at most `N` new gates (1 by default, ≤ 3):
//!
//! * 0 gates: the node equals a divisor or its complement;
//! * 1 gate: `x ∧ y` of two literals that each contain the node's onset,
//!   or `x ∨ y` of two literals inside it (unate divisors);
//! * 2 gates: `x ∧ (y ∨ z)` / `x ∨ (y ∧ z)`, with `y ∨ z` (`y ∧ z`) one of
//!   the precomputed unate pairs of binate divisors;
//! * 3 gates: `(a ∨ b) ∧ (c ∨ d)` / `(a ∧ b) ∨ (c ∧ d)` of two such pairs.
//!
//! The first form found with positive gain (MFFC size minus new gates)
//! replaces the node; with level preservation (default, `-l` turns it
//! off) only divisors and forms within the node's required level qualify.
//!
//! Source: Mishchenko, Brayton, *Scalable logic synthesis using a simple
//! circuit structure*, IWLS 2006; ABC `Abc_NtkResubstitute`
//! (`abcResub.c`: `Abc_ManResubCollectDivs`, `Abc_ManResubDivsS`,
//! `Abc_ManResubDivsD`, `Abc_ManResubQuit0..3`).
//!
//! Complexity: per node `O(D · W)` simulation and unateness for `D`
//! divisors of `W = 2^K / 64` words, `O(U² · W)` for the 1-gate and
//! pair searches over unate (`U`) and binate divisors (capped), and
//! `O(MFFC)`.

use crate::dag::{Required, Scratch};
use crate::refactor::Window;
use crate::sop::{var, words};
use crate::{Pass, PassCtx, PassId, PassOptions, SynthError};
use eda_core::hash::FxHashMap;
use eda_ir::{Aig, AigLit, AigNode, IrError};

/// Default cut size (`rs`).
pub const DEFAULT_LEAVES: usize = 8;
/// Largest accepted cut size.
pub const MAX_LEAVES: usize = 16;
/// Divisors per window (as `nDivsMax` in ABC).
pub const MAX_DIVISORS: usize = 150;
/// Unate pairs kept per polarity.
const MAX_PAIRS: usize = 500;

/// The resubstitution pass: `rs` (`-K n`: cut size ≤ 16, `-N n`: new
/// gates ≤ 3, `-l`: allow the depth to grow).
#[derive(Copy, Clone, Debug, Default)]
pub struct Resub;

impl Pass for Resub {
    fn id(&self) -> PassId {
        PassId::Resub
    }

    fn name(&self) -> &'static str {
        "rs"
    }

    fn flags(&self) -> &'static str {
        "lKN"
    }

    fn run(&self, aig: &mut Aig, opts: &PassOptions, ctx: &mut PassCtx) -> Result<(), SynthError> {
        let k = opts.cut_size.map_or(DEFAULT_LEAVES, |k| k as usize);
        let n = opts.max_nodes.map_or(1, |n| n as usize);
        resub(aig, k, n, opts.keep_levels, ctx).map(|_| ())
    }
}

/// Counters of one [`resub`] run.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ResubStats {
    /// Nodes visited.
    pub visited: usize,
    /// Replacements by 0, 1, 2 and 3 new gates.
    pub replaced: [usize; 4],
    /// Sum of the gains.
    pub gain: usize,
}

/// A divisor literal: index into the divisor list and complement.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
struct DLit(u32, bool);

/// A new gate over divisor literals or earlier new gates.
#[derive(Copy, Clone, Debug)]
enum Arg {
    Div(DLit),
    /// Earlier gate, complemented.
    Gate(usize, bool),
}

/// The divisors of one window and their simulation.
struct Divisors {
    nodes: Vec<AigNode>,
    /// `nodes.len() × w` words.
    sims: Vec<u64>,
    w: usize,
}

impl Divisors {
    fn sim(&self, d: DLit) -> impl Iterator<Item = u64> + '_ {
        let i = d.0 as usize * self.w;
        let c = if d.1 { u64::MAX } else { 0 };
        self.sims[i..i + self.w].iter().map(move |&x| x ^ c)
    }

    fn lit(&self, d: DLit) -> AigLit {
        self.nodes[d.0 as usize].lit() ^ d.1
    }
}

/// `x ⊆ y` bitwise.
fn subset(x: impl Iterator<Item = u64>, y: impl Iterator<Item = u64>) -> bool {
    x.zip(y).all(|(a, b)| a & !b == 0)
}

/// Resubstitutes `aig` in place (see the module documentation); clears
/// choices and leaves the graph compacted.
///
/// # Errors
/// [`SynthError::InvalidArgument`] if `k ∉ 2..=16` or `n > 3`;
/// [`SynthError::Ir`] on an internal error.
pub fn resub(
    aig: &mut Aig,
    k: usize,
    n: usize,
    keep_levels: bool,
    ctx: &PassCtx,
) -> Result<ResubStats, SynthError> {
    if !(2..=MAX_LEAVES).contains(&k) || n > 3 {
        return Err(SynthError::InvalidArgument(format!(
            "resubstitution takes a cut size in 2..={MAX_LEAVES} and at most 3 new nodes, got -K {k} -N {n}"
        )));
    }
    aig.clear_choices();
    let _ = aig.compact();
    let n0 = aig.num_nodes();
    let required = Required::new(aig);
    let mut scratch = Scratch::new();
    let mut win = Window::default();
    let mut mark: Vec<u32> = Vec::new();
    let mut epoch = 0u32;
    let mut stats = ResubStats::default();
    for i in 0..n0 {
        let root = AigNode::from_raw(i as u32);
        if !aig.is_and(root) || !aig.is_live(root) {
            continue;
        }
        if i % 64 == 0 && ctx.should_stop() {
            break;
        }
        stats.visited += 1;
        win.reconvergent_cut(aig, root, k);
        let leaves = win.leaves.clone();
        let saved = scratch.mffc(aig, root, &leaves);
        if saved == 0 {
            continue;
        }
        let req = if keep_levels {
            required.of(root)
        } else {
            u32::MAX
        };
        // Divisors: leaves, cone outside the MFFC, then closed fanouts.
        if mark.len() < aig.num_nodes() {
            mark.resize(aig.num_nodes(), 0);
        }
        epoch = epoch.wrapping_add(1).max(1);
        let mut nodes: Vec<AigNode> = leaves.clone();
        for &l in &leaves {
            mark[l.index()] = epoch;
        }
        let mut cone = win.cone.clone();
        cone.sort_unstable_by_key(|&m| (aig.level(m), m));
        let mut mffc_nodes = Vec::new();
        for &m in &cone {
            mark[m.index()] = epoch;
            if scratch.in_mffc(m) {
                mffc_nodes.push(m);
            } else {
                nodes.push(m);
            }
        }
        let mut d = 0;
        while d < nodes.len() && nodes.len() < MAX_DIVISORS {
            let x = nodes[d];
            d += 1;
            if aig.fanout_count(x) > 100 {
                continue;
            }
            for fo in aig.fanouts(x).collect::<Vec<_>>() {
                if nodes.len() >= MAX_DIVISORS {
                    break;
                }
                if mark[fo.index()] == epoch || !aig.is_and(fo) || aig.level(fo) > req {
                    continue;
                }
                let (f0, f1) = (aig.fanin0(fo).node(), aig.fanin1(fo).node());
                if f0 == root
                    || f1 == root
                    || mark[f0.index()] != epoch
                    || mark[f1.index()] != epoch
                {
                    continue;
                }
                if scratch.in_mffc(f0) || scratch.in_mffc(f1) {
                    continue;
                }
                mark[fo.index()] = epoch;
                nodes.push(fo);
            }
        }
        // Simulation over the leaves: divisors, then the MFFC (root last).
        let w = words(leaves.len());
        let mut slot: FxHashMap<AigNode, usize> = FxHashMap::default();
        let mut sims = vec![0u64; (nodes.len() + mffc_nodes.len()) * w];
        for (j, &x) in nodes.iter().chain(&mffc_nodes).enumerate() {
            slot.insert(x, j);
            if j < leaves.len() {
                sims[j * w..(j + 1) * w].copy_from_slice(&var(leaves.len(), j));
                continue;
            }
            let (f0, f1) = (aig.fanin0(x), aig.fanin1(x));
            let (Some(&a), Some(&b)) = (slot.get(&f0.node()), slot.get(&f1.node())) else {
                continue;
            };
            let (ca, cb) = (
                if f0.is_compl() { u64::MAX } else { 0 },
                if f1.is_compl() { u64::MAX } else { 0 },
            );
            for t in 0..w {
                sims[j * w + t] = (sims[a * w + t] ^ ca) & (sims[b * w + t] ^ cb);
            }
        }
        let r = slot.get(&root).copied().unwrap_or(0);
        let target: Vec<u64> = sims[r * w..(r + 1) * w].to_vec();
        sims.truncate(nodes.len() * w);
        let divs = Divisors { nodes, sims, w };
        let lvl = |x: DLit| aig.level(divs.nodes[x.0 as usize]);
        let Some((gates, out)) = find(&divs, &target, n.min(saved - 1), req, &lvl) else {
            continue;
        };
        // Build and replace.
        let mut built: Vec<AigLit> = Vec::with_capacity(gates.len());
        for &(a, b) in &gates {
            let get = |x: Arg, built: &[AigLit]| match x {
                Arg::Div(dl) => divs.lit(dl),
                Arg::Gate(g, c) => built[g] ^ c,
            };
            let (x, y) = (get(a, &built), get(b, &built));
            built.push(aig.and(x, y));
        }
        let new = match out {
            Arg::Div(dl) => divs.lit(dl),
            Arg::Gate(g, c) => built[g] ^ c,
        };
        if new.node() == root {
            let _ = aig.remove_dangling();
            continue;
        }
        match aig.replace(root, new) {
            Ok(()) => {
                stats.replaced[gates.len()] += 1;
                stats.gain += saved - gates.len();
            }
            Err(IrError::WouldCreateCycle { .. }) => {
                let _ = aig.remove_dangling();
            }
            Err(e) => return Err(e.into()),
        }
    }
    let _ = aig.compact();
    Ok(stats)
}

type Gates = (Vec<(Arg, Arg)>, Arg);

/// The cheapest form of `target` with at most `max_new` gates whose level
/// is within `req`.
fn find(
    divs: &Divisors,
    target: &[u64],
    max_new: usize,
    req: u32,
    level: &dyn Fn(DLit) -> u32,
) -> Option<Gates> {
    let nd = divs.nodes.len() as u32;
    let f = || target.iter().copied();
    let lits = (0..nd).flat_map(|i| [DLit(i, false), DLit(i, true)]);
    // 0 gates.
    for x in lits.clone() {
        if divs.sim(x).eq(f()) {
            return Some((Vec::new(), Arg::Div(x)));
        }
    }
    if max_new == 0 {
        return None;
    }
    // Unate literals: AND candidates contain the onset, OR candidates lie
    // inside it; binate literals are the rest.
    let usable = |x: DLit| level(x) < req;
    let mut and_c = Vec::new();
    let mut or_c = Vec::new();
    let mut binate = Vec::new();
    for x in lits.filter(|&x| usable(x)) {
        let a = subset(f(), divs.sim(x));
        let o = subset(divs.sim(x), f());
        if a {
            and_c.push(x);
        }
        if o {
            or_c.push(x);
        }
        if !a && !o && !x.1 {
            binate.push(x.0);
        }
    }
    // 1 gate.
    for (i, &x) in and_c.iter().enumerate() {
        for &y in &and_c[i + 1..] {
            if divs.sim(x).zip(divs.sim(y)).map(|(a, b)| a & b).eq(f()) {
                return Some((vec![(Arg::Div(x), Arg::Div(y))], Arg::Gate(0, false)));
            }
        }
    }
    for (i, &x) in or_c.iter().enumerate() {
        for &y in &or_c[i + 1..] {
            if divs.sim(x).zip(divs.sim(y)).map(|(a, b)| a | b).eq(f()) {
                let g = (Arg::Div(DLit(x.0, !x.1)), Arg::Div(DLit(y.0, !y.1)));
                return Some((vec![g], Arg::Gate(0, true)));
            }
        }
    }
    if max_new < 2 {
        return None;
    }
    // Unate pairs of binate divisors: y ∨ z containing the onset (for
    // x ∧ (y ∨ z)) and y ∧ z inside it (for x ∨ (y ∧ z)).
    let mut or_pairs: Vec<(DLit, DLit)> = Vec::new();
    let mut and_pairs: Vec<(DLit, DLit)> = Vec::new();
    'pairs: for (i, &a) in binate.iter().enumerate() {
        for &b in &binate[i + 1..] {
            for (ca, cb) in [(false, false), (false, true), (true, false), (true, true)] {
                let (x, y) = (DLit(a, ca), DLit(b, cb));
                let or = || divs.sim(x).zip(divs.sim(y)).map(|(p, q)| p | q);
                let and = || divs.sim(x).zip(divs.sim(y)).map(|(p, q)| p & q);
                if or_pairs.len() < MAX_PAIRS && subset(f(), or()) {
                    or_pairs.push((x, y));
                }
                if and_pairs.len() < MAX_PAIRS && subset(and(), f()) {
                    and_pairs.push((x, y));
                }
                if or_pairs.len() >= MAX_PAIRS && and_pairs.len() >= MAX_PAIRS {
                    break 'pairs;
                }
            }
        }
    }
    let pair_level = |p: (DLit, DLit)| 1 + level(p.0).max(level(p.1));
    // 2 gates: x ∧ (y ∨ z) = x ∧ ¬(¬y ∧ ¬z).
    for &x in &and_c {
        for &(y, z) in &or_pairs {
            if 1 + level(x).max(pair_level((y, z))) > req {
                continue;
            }
            let ok = divs
                .sim(x)
                .zip(divs.sim(y).zip(divs.sim(z)))
                .map(|(a, (b, c))| a & (b | c))
                .eq(f());
            if ok {
                let g0 = (Arg::Div(DLit(y.0, !y.1)), Arg::Div(DLit(z.0, !z.1)));
                let g1 = (Arg::Div(x), Arg::Gate(0, true));
                return Some((vec![g0, g1], Arg::Gate(1, false)));
            }
        }
    }
    // x ∨ (y ∧ z) = ¬(¬x ∧ ¬(y ∧ z)).
    for &x in &or_c {
        for &(y, z) in &and_pairs {
            if 1 + level(x).max(pair_level((y, z))) > req {
                continue;
            }
            let ok = divs
                .sim(x)
                .zip(divs.sim(y).zip(divs.sim(z)))
                .map(|(a, (b, c))| a | (b & c))
                .eq(f());
            if ok {
                let g0 = (Arg::Div(y), Arg::Div(z));
                let g1 = (Arg::Div(DLit(x.0, !x.1)), Arg::Gate(0, true));
                return Some((vec![g0, g1], Arg::Gate(1, true)));
            }
        }
    }
    if max_new < 3 {
        return None;
    }
    // 3 gates: (a ∨ b) ∧ (c ∨ d) and (a ∧ b) ∨ (c ∧ d).
    for (i, &p) in or_pairs.iter().enumerate() {
        for &q in &or_pairs[i + 1..] {
            if 1 + pair_level(p).max(pair_level(q)) > req {
                continue;
            }
            let ok = divs
                .sim(p.0)
                .zip(divs.sim(p.1))
                .zip(divs.sim(q.0).zip(divs.sim(q.1)))
                .map(|((a, b), (c, d))| (a | b) & (c | d))
                .eq(f());
            if ok {
                let g0 = (Arg::Div(DLit(p.0.0, !p.0.1)), Arg::Div(DLit(p.1.0, !p.1.1)));
                let g1 = (Arg::Div(DLit(q.0.0, !q.0.1)), Arg::Div(DLit(q.1.0, !q.1.1)));
                let g2 = (Arg::Gate(0, true), Arg::Gate(1, true));
                return Some((vec![g0, g1, g2], Arg::Gate(2, false)));
            }
        }
    }
    for (i, &p) in and_pairs.iter().enumerate() {
        for &q in &and_pairs[i + 1..] {
            if 1 + pair_level(p).max(pair_level(q)) > req {
                continue;
            }
            let ok = divs
                .sim(p.0)
                .zip(divs.sim(p.1))
                .zip(divs.sim(q.0).zip(divs.sim(q.1)))
                .map(|((a, b), (c, d))| (a & b) | (c & d))
                .eq(f());
            if ok {
                let g0 = (Arg::Div(p.0), Arg::Div(p.1));
                let g1 = (Arg::Div(q.0), Arg::Div(q.1));
                let g2 = (Arg::Gate(0, true), Arg::Gate(1, true));
                return Some((vec![g0, g1, g2], Arg::Gate(2, true)));
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;
    use eda_ir::sim;

    #[test]
    fn a_node_equal_to_existing_logic_is_merged() {
        // y = a & b & c built twice in different shapes, both used.
        let mut g = Aig::new();
        let x = g.add_inputs(3);
        let ab = g.and(x[0], x[1]);
        let y1 = g.and(ab, x[2]);
        let bc = g.and(x[1], x[2]);
        let y2 = g.and(x[0], bc);
        let z = g.and(y2, !x[0]);
        g.add_output(y1);
        let o = g.or(y2, z);
        g.add_output(o);
        let before = sim::exhaustive(&g).unwrap();
        let n_before = g.num_ands();
        let s = resub(&mut g, 8, 1, true, &PassCtx::new()).unwrap();
        assert!(g.num_ands() < n_before, "{s:?}");
        assert_eq!(sim::exhaustive(&g).unwrap(), before);
    }

    #[test]
    fn one_gate_resubstitution_uses_divisors() {
        // f = (a & b) | (a & c) is rebuilt as a & (b | c) where b | c
        // exists: 1 new gate instead of 3.
        let mut g = Aig::with_config(eda_ir::StrashConfig { two_level: false });
        let x = g.add_inputs(3);
        let bc = g.or(x[1], x[2]);
        g.add_output(bc);
        let ab = g.and(x[0], x[1]);
        let ac = g.and(x[0], x[2]);
        let f = g.or(ab, ac);
        g.add_output(f);
        let before = sim::exhaustive(&g).unwrap();
        assert_eq!(g.num_ands(), 4);
        let s = resub(&mut g, 8, 1, false, &PassCtx::new()).unwrap();
        assert_eq!(g.num_ands(), 2, "{s:?}");
        assert_eq!(sim::exhaustive(&g).unwrap(), before);
    }
}
