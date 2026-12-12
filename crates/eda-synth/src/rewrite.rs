//! DAG-aware AIG rewriting with 4-input cuts (ABC `rewrite`, `rw`, `rwz`).
//!
//! Every AND node of the input graph is visited once in topological order.
//! For each of its 4-feasible priority cuts the cut function is mapped to
//! its NPN class ([`eda_ir::npn::class_of`]) and every precomputed
//! structure of the class ([`eda_ir::npn::library`]) is evaluated in
//! place: its gates are looked up in the structural hash table over the
//! cut leaves, so logic that already exists is free, and the gain is the
//! size of the node's maximum fanout-free cone above the leaves minus the
//! gates that would be added (an existing gate inside that cone counts as
//! added, since it would no longer be freed). The best structure replaces
//! the node if the gain is positive (`rwz`: non-negative) and, with level
//! preservation (the default; `-l` turns it off), if its output is no later
//! than the node's required level, so the depth never grows.
//!
//! Cuts are computed on demand and memoised per node; a memo is recomputed
//! when the node's fanins changed or a leaf died. Nodes created by the pass
//! are not revisited, so the pass terminates and `rwz` cannot cycle.
//!
//! Sources: Mishchenko, Chatterjee, Brayton, *DAG-aware AIG rewriting: a
//! fresh look at combinational logic synthesis*, DAC 2006; ABC
//! `Dar_ManRewrite`, `Dar_LibEval` (`darCore.c`, `darLib.c`), cut values
//! from `Dar_CutFindValue` (`darCut.c`).
//!
//! Complexity: `O(n · C · (C + S · G))` hash lookups for `C` cuts per node
//! (8), `S` structures per class (≤ 12) and `G` gates per structure (≤ 12),
//! plus MFFC sizes; memory `O(n · C)`.

use crate::dag::{Required, Scratch, evaluate};
use crate::{Pass, PassCtx, PassId, PassOptions, SynthError};
use eda_ir::npn::{self, NpnTransform, Structure};
use eda_ir::{Aig, AigLit, AigNode, IrError, tt};

/// Cuts kept per node (as `nCutsMax` in ABC's `rewrite`).
pub const MAX_CUTS: usize = 8;

/// The rewriting pass: `rw` (`-z` or `rwz`: accept zero-gain
/// replacements, `-l`: allow the depth to grow).
#[derive(Copy, Clone, Debug, Default)]
pub struct Rewrite;

impl Pass for Rewrite {
    fn id(&self) -> PassId {
        PassId::Rewrite
    }

    fn name(&self) -> &'static str {
        "rw"
    }

    fn flags(&self) -> &'static str {
        "lz"
    }

    fn run(&self, aig: &mut Aig, opts: &PassOptions, ctx: &mut PassCtx) -> Result<(), SynthError> {
        rewrite(aig, opts.keep_levels, opts.zero_cost, ctx).map(|_| ())
    }
}

/// Counters of one [`rewrite`] run.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RewriteStats {
    /// Nodes visited.
    pub visited: usize,
    /// Cuts evaluated.
    pub cuts: usize,
    /// Replacements made.
    pub replaced: usize,
    /// Sum of the estimated gains of the replacements.
    pub gain: usize,
}

/// A cut with at most four leaves and its function over them (leaf `i` is
/// variable `i`, leaves sorted by node index; low 16 bits used).
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
struct Cut {
    leaves: [AigNode; 4],
    size: u8,
    truth: u64,
}

impl Cut {
    fn trivial(n: AigNode) -> Self {
        Self {
            leaves: [n, AigNode::INVALID, AigNode::INVALID, AigNode::INVALID],
            size: 1,
            truth: tt::VAR_MASKS[0],
        }
    }

    fn leaves(&self) -> &[AigNode] {
        &self.leaves[..usize::from(self.size)]
    }

    fn is_subset_of(&self, other: &Self) -> bool {
        self.leaves().iter().all(|l| other.leaves().contains(l))
    }
}

/// Memoised cut sets, valid while the node keeps its fanins and leaves.
#[derive(Default)]
struct Cuts {
    sets: Vec<Option<(AigLit, AigLit, Vec<Cut>)>>,
}

impl Cuts {
    fn valid(&self, aig: &Aig, n: AigNode) -> bool {
        let Some(Some((f0, f1, cuts))) = self.sets.get(n.index()) else {
            return false;
        };
        (!aig.is_and(n) || (aig.fanin0(n) == *f0 && aig.fanin1(n) == *f1))
            && cuts
                .iter()
                .all(|c| c.leaves().iter().all(|&l| aig.is_live(l)))
    }

    /// The cuts of `n` (trivial cut last), computing missing fanin cut sets
    /// iteratively.
    fn get(&mut self, aig: &Aig, n: AigNode) -> &[Cut] {
        if self.sets.len() < aig.num_nodes() {
            self.sets.resize(aig.num_nodes(), None);
        }
        let mut stack = vec![(n, false)];
        while let Some((m, ready)) = stack.pop() {
            if self.valid(aig, m) {
                continue;
            }
            if !aig.is_and(m) {
                self.sets[m.index()] = Some((AigLit::FALSE, AigLit::FALSE, vec![Cut::trivial(m)]));
                continue;
            }
            let (f0, f1) = (aig.fanin0(m), aig.fanin1(m));
            if !ready {
                stack.push((m, true));
                for f in [f1, f0] {
                    if !self.valid(aig, f.node()) {
                        stack.push((f.node(), false));
                    }
                }
                continue;
            }
            let cuts = self.merge(aig, m, f0, f1);
            self.sets[m.index()] = Some((f0, f1, cuts));
        }
        self.sets[n.index()].as_ref().map_or(&[], |s| &s.2)
    }

    fn merge(&self, aig: &Aig, m: AigNode, f0: AigLit, f1: AigLit) -> Vec<Cut> {
        let set = |f: AigLit| {
            self.sets[f.node().index()]
                .as_ref()
                .map_or(&[][..], |s| &s.2[..])
        };
        let (c0, c1) = (set(f0), set(f1));
        let mut cands: Vec<(u32, Cut)> = Vec::with_capacity(c0.len() * c1.len());
        for a in c0 {
            for b in c1 {
                let Some(cut) = merge_pair(a, b, f0.is_compl(), f1.is_compl()) else {
                    continue;
                };
                if cands.iter().any(|(_, c)| c.is_subset_of(&cut)) {
                    continue;
                }
                cands.retain(|(_, c)| !cut.is_subset_of(c));
                cands.push((value(aig, &cut), cut));
            }
        }
        // Highest value first; ties by leaves for determinism.
        cands.sort_by(|x, y| y.0.cmp(&x.0).then_with(|| x.1.leaves().cmp(y.1.leaves())));
        cands.truncate(MAX_CUTS);
        let mut out: Vec<Cut> = cands.into_iter().map(|(_, c)| c).collect();
        out.push(Cut::trivial(m));
        out
    }
}

/// ABC's cut value (`Dar_CutFindValue`): total leaf fanout, capped at
/// 1000, lowest for cuts of four single-fanout leaves.
fn value(aig: &Aig, c: &Cut) -> u32 {
    if c.size < 2 {
        return 1001;
    }
    let (mut sum, mut single) = (0u32, 0u32);
    for &l in c.leaves() {
        let r = aig.refs(l);
        sum += r;
        single += u32::from(r == 1);
    }
    // Four single-fanout leaves: the lowest value (ABC: `5 - nOnes`).
    if single > 3 {
        5 - single
    } else {
        sum.min(1000)
    }
}

/// The cut of an AND whose fanins have cuts `a` and `b`, with its truth
/// table; `None` if it has more than four leaves.
fn merge_pair(a: &Cut, b: &Cut, ca: bool, cb: bool) -> Option<Cut> {
    let mut leaves = [AigNode::INVALID; 4];
    let mut n = 0usize;
    let (la, lb) = (a.leaves(), b.leaves());
    let (mut i, mut j) = (0, 0);
    while i < la.len() || j < lb.len() {
        let x = if j >= lb.len() || (i < la.len() && la[i] <= lb[j]) {
            if j < lb.len() && lb[j] == la[i] {
                j += 1;
            }
            i += 1;
            la[i - 1]
        } else {
            j += 1;
            lb[j - 1]
        };
        if n == 4 {
            return None;
        }
        leaves[n] = x;
        n += 1;
    }
    let ls = &leaves[..n];
    let stretch = |c: &Cut, compl: bool| {
        let mut pos = [0u8; 4];
        for (k, l) in c.leaves().iter().enumerate() {
            pos[k] = ls.iter().position(|x| x == l).unwrap_or(0) as u8;
        }
        let t = tt::stretch(c.truth, &pos[..c.leaves().len()]);
        if compl { !t } else { t }
    };
    Some(Cut {
        leaves,
        size: n as u8,
        truth: stretch(a, ca) & stretch(b, cb),
    })
}

/// Rewrites `aig` in place (see the module documentation); clears choices
/// and leaves the graph compacted.
///
/// # Errors
/// [`SynthError::Ir`] on an internal error.
pub fn rewrite(
    aig: &mut Aig,
    keep_levels: bool,
    zero_cost: bool,
    ctx: &PassCtx,
) -> Result<RewriteStats, SynthError> {
    aig.clear_choices();
    let _ = aig.compact();
    let n0 = aig.num_nodes();
    let required = Required::new(aig);
    let mut cuts = Cuts::default();
    let mut scratch = Scratch::new();
    let mut stats = RewriteStats::default();
    for i in 0..n0 {
        let n = AigNode::from_raw(i as u32);
        if !aig.is_and(n) || !aig.is_live(n) {
            continue;
        }
        if i % 256 == 0 && ctx.should_stop() {
            break;
        }
        stats.visited += 1;
        let req = if keep_levels {
            required.of(n)
        } else {
            u32::MAX
        };
        let node_cuts: Vec<Cut> = cuts.get(aig, n).to_vec();
        // Best: (gain, level, structure, transform, leaves).
        let mut best: Option<(usize, u32, &'static Structure, NpnTransform, [AigLit; 4])> = None;
        for c in node_cuts.iter().filter(|c| c.size >= 2) {
            stats.cuts += 1;
            let saved = scratch.mffc(aig, n, c.leaves());
            let f = c.truth as u16;
            let class = npn::class_of(f);
            let t = npn::transform_from_canonical(f);
            let mut leaves = [AigLit::FALSE; 4];
            for (k, &l) in c.leaves().iter().enumerate() {
                leaves[k] = l.lit();
            }
            let inputs = t.place_leaves(leaves);
            for s in class.structures {
                let need = usize::from(!zero_cost);
                let best_gain = best.map_or(0, |b| b.0);
                // Added gates must leave a gain of at least `need` and at
                // least the best gain so far.
                let Some(limit) = saved.checked_sub(need.max(best_gain)) else {
                    continue;
                };
                let Some((added, level)) =
                    evaluate(aig, &mut scratch, s.ands, s.output, &inputs, n, limit)
                else {
                    continue;
                };
                if level > req {
                    continue;
                }
                let gain = saved - added;
                let better = match best {
                    None => true,
                    Some((g, l, ..)) => gain > g || (gain == g && level < l),
                };
                if better {
                    best = Some((gain, level, s, t, leaves));
                }
            }
        }
        if let Some((gain, _, s, t, leaves)) = best {
            let new = s.build_transformed(aig, leaves, t);
            if new.node() == n {
                continue;
            }
            match aig.replace(n, new) {
                Ok(()) => {
                    stats.replaced += 1;
                    stats.gain += gain;
                }
                // Two-level hashing can fold the structure onto logic
                // above the node; leave such a node unchanged.
                Err(IrError::WouldCreateCycle { .. }) => {
                    let _ = aig.remove_dangling();
                }
                Err(e) => return Err(e.into()),
            }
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

    fn run(g: &mut Aig, keep: bool, zero: bool) -> RewriteStats {
        rewrite(g, keep, zero, &PassCtx::new()).unwrap()
    }

    #[test]
    fn redundant_logic_shrinks() {
        // (a & b) | (a & !b) = a, built without two-level rules.
        let mut g = Aig::with_config(eda_ir::StrashConfig { two_level: false });
        let x = g.add_inputs(3);
        let p = g.and(x[0], x[1]);
        let q = g.and(x[0], !x[1]);
        let o = g.or(p, q);
        let r = g.and(o, x[2]);
        g.add_output(r);
        let before = sim::exhaustive(&g).unwrap();
        assert_eq!(g.num_ands(), 4);
        let s = run(&mut g, true, false);
        assert_eq!(g.num_ands(), 1, "{s:?}");
        assert_eq!(sim::exhaustive(&g).unwrap(), before);
    }

    #[test]
    fn a_redundant_xor_becomes_three_gates() {
        // ((a & !b) | (!a & b)) & (a | b): 5 gates for a ^ b.
        let mut g = Aig::with_config(eda_ir::StrashConfig { two_level: false });
        let x = g.add_inputs(2);
        let p = g.and(x[0], !x[1]);
        let q = g.and(!x[0], x[1]);
        let o = g.or(p, q);
        let r = g.or(x[0], x[1]);
        let y = g.and(o, r);
        g.add_output(y);
        assert_eq!(g.num_ands(), 5);
        let before = sim::exhaustive(&g).unwrap();
        run(&mut g, true, false);
        assert_eq!(g.num_ands(), 3);
        assert_eq!(sim::exhaustive(&g).unwrap(), before);
    }

    #[test]
    fn cut_truth_tables_match_cones() {
        let mut g = Aig::new();
        let x = g.add_inputs(4);
        let a = g.and(x[0], !x[1]);
        let b = g.xor(a, x[2]);
        let c = g.mux(x[3], b, a);
        g.add_output(c);
        let mut cuts = Cuts::default();
        for n in g.and_nodes().collect::<Vec<_>>() {
            for cut in cuts.get(&g, n).to_vec() {
                if cut.size == 1 {
                    continue;
                }
                let t = eda_ir::cuts::cone_truth(&g, n, cut.leaves()).unwrap();
                let k = usize::from(cut.size);
                let mask = (1u64 << (1 << k)) - 1;
                assert_eq!(cut.truth & mask, t & mask);
            }
        }
    }
}
