//! Cone refactoring (ABC `refactor`, `rf`, `rfz`).
//!
//! Every AND node of the input graph is visited once in topological order.
//! Its *reconvergence-driven cut* is grown from the fanins by repeatedly
//! expanding the leaf that adds the fewest new leaves, up to `K` leaves
//! (10 by default, `-K`). The cone's function over the cut is collapsed
//! into a truth table, an irredundant SOP of the function and of its
//! complement is computed and factored algebraically, and the smaller
//! factored form is evaluated in place like a rewriting candidate (gates
//! that already exist outside the node's MFFC are free). It replaces the
//! node if it saves gates (`rfz`: if it does not add any) and, with level
//! preservation (default; `-l` turns it off), if its output is no later
//! than the node's required level.
//!
//! Sources: ABC `Abc_NtkRefactor`, `Abc_NodeRefactor` (`abcRefactor.c`),
//! reconvergence-driven cuts `Abc_NodeFindCut` (`abcReconv.c`); factoring
//! and covers: see the sources of the crate's `sop` module (Minato–Morreale
//! ISOP, Brayton GFACTOR).
//!
//! The factored gate lists of both polarities are memoised per (cut size,
//! truth table) for the whole pass: regular structures (arithmetic above
//! all) repeat cone functions, and factoring dominates the pass. Results
//! are identical with and without the memo.
//!
//! Complexity: per node `O(K · cone)` for the cut, `O(cone · 2^K / 64)`
//! for the truth table, the SOP and factoring of a `K`-input function
//! (once per distinct function), and `O(form)` hash lookups.

use crate::dag::{Required, Scratch, build, evaluate};
use crate::sop::{forms, var, words};
use crate::{Pass, PassCtx, PassId, PassOptions, SynthError};
use eda_core::hash::FxHashMap;
use eda_ir::{Aig, AigLit, AigNode, IrError};

/// Default cut size (`nNodeSizeMax` in ABC).
pub const DEFAULT_LEAVES: usize = 10;
/// Largest accepted cut size.
pub const MAX_LEAVES: usize = 12;
/// Entries of the factoring memo before it is cleared (bounds memory to
/// a few tens of MB at 12 leaves).
const MEMO_LIMIT: usize = 1 << 16;

/// A factored form as gates and output literal ([`crate::sop`]).
type GateList = (Vec<[u32; 2]>, u32);

/// The refactoring pass: `rf` (`-z` or `rfz`: zero-gain replacements,
/// `-l`: allow the depth to grow, `-K n`: cut size, at most 12).
#[derive(Copy, Clone, Debug, Default)]
pub struct Refactor;

impl Pass for Refactor {
    fn id(&self) -> PassId {
        PassId::Refactor
    }

    fn name(&self) -> &'static str {
        "rf"
    }

    fn flags(&self) -> &'static str {
        "lzK"
    }

    fn run(&self, aig: &mut Aig, opts: &PassOptions, ctx: &mut PassCtx) -> Result<(), SynthError> {
        let k = opts.cut_size.map_or(DEFAULT_LEAVES, |k| k as usize);
        refactor(aig, k, opts.keep_levels, opts.zero_cost, ctx).map(|_| ())
    }
}

/// Counters of one [`refactor`] run.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RefactorStats {
    /// Nodes visited.
    pub visited: usize,
    /// Replacements made.
    pub replaced: usize,
    /// Sum of the estimated gains of the replacements.
    pub gain: usize,
    /// Distinct functions factored (the others came from the memo).
    pub factored: usize,
}

/// Epoch-stamped node marks and slots, reused across nodes.
#[derive(Default)]
pub(crate) struct Window {
    stamp: Vec<u32>,
    slot: Vec<u32>,
    epoch: u32,
    /// Nodes strictly between the leaves and the root, root included.
    pub(crate) cone: Vec<AigNode>,
    /// The cut, sorted by node index.
    pub(crate) leaves: Vec<AigNode>,
}

impl Window {
    fn begin(&mut self, n: usize) {
        if self.stamp.len() < n {
            self.stamp.resize(n, 0);
            self.slot.resize(n, 0);
        }
        self.epoch = self.epoch.wrapping_add(1);
        if self.epoch == 0 {
            self.stamp.fill(0);
            self.epoch = 1;
        }
    }

    fn seen(&self, x: AigNode) -> bool {
        self.stamp[x.index()] == self.epoch
    }

    fn see(&mut self, x: AigNode) {
        self.stamp[x.index()] = self.epoch;
    }

    /// Grows the reconvergence-driven cut of AND node `root` with at most
    /// `k` leaves: the leaf whose expansion adds the fewest new leaves
    /// first, the highest on ties (ABC `Abc_NodeFindCut_int`). Fills
    /// `leaves` and `cone`. `O(k · cone)`.
    pub(crate) fn reconvergent_cut(&mut self, aig: &Aig, root: AigNode, k: usize) {
        self.begin(aig.num_nodes());
        self.leaves.clear();
        self.cone.clear();
        self.see(root);
        self.cone.push(root);
        for f in [aig.fanin0(root), aig.fanin1(root)] {
            if !self.seen(f.node()) {
                self.see(f.node());
                self.leaves.push(f.node());
            }
        }
        loop {
            // Expanding a leaf removes it and adds its `new` unseen fanins.
            let mut best: Option<(usize, u32, usize)> = None;
            for (i, &l) in self.leaves.iter().enumerate() {
                if !aig.is_and(l) {
                    continue;
                }
                let new = [aig.fanin0(l), aig.fanin1(l)]
                    .iter()
                    .filter(|f| !self.seen(f.node()))
                    .count();
                let level = aig.level(l);
                if best.is_none_or(|(c, lv, _)| new < c || (new == c && level > lv)) {
                    best = Some((new, level, i));
                }
            }
            let Some((new, _, i)) = best else { break };
            if self.leaves.len() + new > k + 1 {
                break;
            }
            let l = self.leaves.swap_remove(i);
            self.cone.push(l);
            for f in [aig.fanin0(l), aig.fanin1(l)] {
                if !self.seen(f.node()) {
                    self.see(f.node());
                    self.leaves.push(f.node());
                }
            }
        }
        self.leaves.sort_unstable();
    }

    /// The function of the root over the leaves (leaf `i` = variable `i`).
    /// `O(cone · 2^k / 64)`.
    pub(crate) fn function(&mut self, aig: &Aig) -> Vec<u64> {
        let k = self.leaves.len();
        let w = words(k);
        // Levels strictly increase along edges, so this is topological.
        self.cone.sort_unstable_by_key(|&m| (aig.level(m), m));
        let mut table = vec![0u64; (k + self.cone.len()) * w];
        for (i, &l) in self.leaves.iter().enumerate() {
            self.slot[l.index()] = i as u32;
            table[i * w..(i + 1) * w].copy_from_slice(&var(k, i));
        }
        for (j, &m) in self.cone.iter().enumerate() {
            self.slot[m.index()] = (k + j) as u32;
        }
        for (j, &m) in self.cone.iter().enumerate() {
            let (f0, f1) = (aig.fanin0(m), aig.fanin1(m));
            let (a, b) = (
                self.slot[f0.node().index()] as usize,
                self.slot[f1.node().index()] as usize,
            );
            let (ca, cb) = (
                if f0.is_compl() { u64::MAX } else { 0 },
                if f1.is_compl() { u64::MAX } else { 0 },
            );
            let o = (k + j) * w;
            for x in 0..w {
                table[o + x] = (table[a * w + x] ^ ca) & (table[b * w + x] ^ cb);
            }
        }
        // The root is above every other cone node: it sorts last.
        let root = k + self.cone.len() - 1;
        table[root * w..(root + 1) * w].to_vec()
    }
}

/// `f` (over `n` variables) is a constant or a single literal.
fn is_trivial(f: &[u64], n: usize) -> bool {
    if f.iter().all(|&w| w == 0) || f.iter().all(|&w| w == u64::MAX) {
        return true;
    }
    (0..n).any(|i| {
        let v = var(n, i);
        f == v.as_slice() || f.iter().zip(&v).all(|(a, b)| *a == !*b)
    })
}

/// Refactors `aig` in place with cuts of at most `k` leaves (see the
/// module documentation); clears choices and leaves the graph compacted.
///
/// # Errors
/// [`SynthError::InvalidArgument`] if `k` is not in `2..=12`;
/// [`SynthError::Ir`] on an internal error.
pub fn refactor(
    aig: &mut Aig,
    k: usize,
    keep_levels: bool,
    zero_cost: bool,
    ctx: &PassCtx,
) -> Result<RefactorStats, SynthError> {
    if !(2..=MAX_LEAVES).contains(&k) {
        return Err(SynthError::InvalidArgument(format!(
            "refactoring cut size must be in 2..={MAX_LEAVES}, got {k}"
        )));
    }
    aig.clear_choices();
    let _ = aig.compact();
    let n0 = aig.num_nodes();
    let required = Required::new(aig);
    let mut scratch = Scratch::new();
    let mut win = Window::default();
    let mut stats = RefactorStats::default();
    // Factored gate lists of both polarities per (cut size, function):
    // regular structures repeat functions, and factoring dominates.
    let mut memo: FxHashMap<(usize, Vec<u64>), [GateList; 2]> = FxHashMap::default();
    for i in 0..n0 {
        let n = AigNode::from_raw(i as u32);
        if !aig.is_and(n) || !aig.is_live(n) {
            continue;
        }
        if i % 64 == 0 && ctx.should_stop() {
            break;
        }
        stats.visited += 1;
        win.reconvergent_cut(aig, n, k);
        if win.leaves.len() < 2 {
            continue;
        }
        let leaves = win.leaves.clone();
        // At least 1: the root.
        let saved = scratch.mffc(aig, n, &leaves);
        let need = usize::from(!zero_cost);
        let f = win.function(aig);
        // A node that frees only itself gains only if the cone is a
        // constant or a literal, or if the factored form already exists
        // outside it (or, with `-z`, needs one gate on top of existing
        // logic). Those merges are rare and are what `rs` and `fraig`
        // find; skipping the factoring here halves the run time for a few
        // gates in total on the EPFL designs.
        if saved == 1 && !is_trivial(&f, leaves.len()) {
            continue;
        }
        let inputs: Vec<AigLit> = leaves.iter().map(|l| l.lit()).collect();
        let req = if keep_levels {
            required.of(n)
        } else {
            u32::MAX
        };
        // Both polarities, evaluated in place: (added, level, gates, out).
        let mut best: Option<(usize, u32, Vec<[u32; 2]>, u32)> = None;
        let key = (leaves.len(), f);
        if !memo.contains_key(&key) {
            stats.factored += 1;
            if memo.len() >= MEMO_LIMIT {
                memo.clear();
            }
            let gates =
                forms(&key.1, leaves.len()).map(|(form, compl)| form.to_gates(leaves.len(), compl));
            memo.insert(key.clone(), gates);
        }
        let candidates = &memo[&key];
        for (gates, out) in candidates.iter().cloned() {
            let limit = best.as_ref().map_or(saved - need, |b| b.0);
            let Some((added, level)) = evaluate(aig, &mut scratch, &gates, out, &inputs, n, limit)
            else {
                continue;
            };
            let better = best
                .as_ref()
                .is_none_or(|b| added < b.0 || (added == b.0 && level < b.1));
            if level <= req && better {
                best = Some((added, level, gates, out));
            }
        }
        let Some((added, _, gates, out)) = best else {
            continue;
        };
        let new = build(aig, &gates, out, &inputs);
        if new.node() == n {
            continue;
        }
        match aig.replace(n, new) {
            Ok(()) => {
                stats.replaced += 1;
                stats.gain += saved - added;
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

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;
    use eda_ir::sim;

    /// Every path from the root to an input passes through a leaf.
    fn is_cut(g: &Aig, root: AigNode, leaves: &[AigNode]) -> bool {
        let mut stack = vec![root];
        while let Some(m) = stack.pop() {
            if leaves.contains(&m) {
                continue;
            }
            if !g.is_and(m) {
                return false;
            }
            stack.extend([g.fanin0(m).node(), g.fanin1(m).node()]);
        }
        true
    }

    #[test]
    fn cuts_are_bounded_and_cover_the_cone() {
        let mut g = Aig::new();
        let x = g.add_inputs(8);
        let mut acc = x[0];
        for &l in &x[1..] {
            acc = g.xor(acc, l);
        }
        g.add_output(acc);
        let mut win = Window::default();
        let mut last = 0;
        for k in 2..=12 {
            win.reconvergent_cut(&g, acc.node(), k);
            let leaves = win.leaves.clone();
            assert!(leaves.len() <= k && leaves.len() >= 2, "{k}: {leaves:?}");
            assert!(is_cut(&g, acc.node(), &leaves), "{k}: {leaves:?}");
            assert!(leaves.windows(2).all(|w| w[0] < w[1]));
            last = leaves.len();
        }
        assert!(last >= 8);
    }

    #[test]
    fn a_flat_sum_of_products_is_factored() {
        // ab + ac + ad + ae as four ANDs and an OR tree: 7 gates; a(b+c+d+e)
        // needs 4.
        let mut g = Aig::new();
        let x = g.add_inputs(5);
        let terms: Vec<AigLit> = (1..5).map(|i| g.and(x[0], x[i])).collect();
        let o1 = g.or(terms[0], terms[1]);
        let o2 = g.or(terms[2], terms[3]);
        let o = g.or(o1, o2);
        g.add_output(o);
        assert_eq!(g.num_ands(), 7);
        let before = sim::exhaustive(&g).unwrap();
        let s = refactor(&mut g, 10, true, false, &PassCtx::new()).unwrap();
        assert_eq!(g.num_ands(), 4, "{s:?}");
        assert_eq!(sim::exhaustive(&g).unwrap(), before);
    }
}
