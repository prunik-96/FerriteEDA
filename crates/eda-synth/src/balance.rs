//! AND-tree balancing (ABC `balance`, `b`).
//!
//! Every maximal multi-input AND — a *supergate*: a root and the
//! non-complemented single-fanout AND nodes below it — is collected as a
//! set of leaf literals and rebuilt as a tree. Leaves are combined two at a
//! time, lowest level first (optimal for the depth of the supergate given
//! its leaf levels, as in Huffman coding with `max`); among the leaves at
//! the level of the second one, a leaf that forms an existing AND with the
//! first is preferred, so that logic is shared. With level preservation
//! off (`b -l`) the shared partner is searched among all leaves (smaller,
//! possibly deeper). Duplicate leaves are merged and complementary leaves
//! make the supergate constant 0. Multi-fanout nodes are supergate
//! boundaries, so nothing is duplicated: the AND count never grows, and
//! with level preservation the depth never grows either.
//!
//! Source: ABC `Dar_ManBalance` (`darBalance.c`): `Dar_BalanceCone`,
//! `Dar_BalanceFindLeft`, `Dar_BalancePermute`,
//! `Dar_BalancePushUniqueOrderByLevel`.
//!
//! Complexity: `O(n + Σ k²)` for supergates of `k` leaves (sorted
//! insertion), with `k` capped at [`MAX_SUPERGATE`].

use crate::{Pass, PassCtx, PassId, PassOptions, SynthError};
use eda_core::hash::FxHashMap;
use eda_ir::{Aig, AigLit, AigNode};
use std::cmp::Reverse;

/// Supergates stop growing at this many leaves (as in ABC).
pub const MAX_SUPERGATE: usize = 10_000;

/// The balancing pass, `b`; `-l` turns level minimisation off.
#[derive(Copy, Clone, Debug, Default)]
pub struct Balance;

impl Pass for Balance {
    fn id(&self) -> PassId {
        PassId::Balance
    }

    fn name(&self) -> &'static str {
        "b"
    }

    fn flags(&self) -> &'static str {
        "l"
    }

    fn run(&self, aig: &mut Aig, opts: &PassOptions, _ctx: &mut PassCtx) -> Result<(), SynthError> {
        balance(aig, opts.keep_levels)
    }
}

/// Balances `aig` in place (see the module documentation); clears choices
/// and leaves the graph compacted.
///
/// # Errors
/// [`SynthError::Ir`] on an internal error.
pub fn balance(aig: &mut Aig, min_levels: bool) -> Result<(), SynthError> {
    aig.clear_choices();
    // Exact levels: the tree building compares them.
    let _ = aig.compact();
    let n = aig.num_nodes();
    let refs: Vec<u32> = (0..n)
        .map(|i| aig.refs(AigNode::from_raw(i as u32)))
        .collect();
    let mut map = vec![AigLit::INVALID; n];
    for (i, m) in map.iter_mut().enumerate() {
        let node = AigNode::from_raw(i as u32);
        if !aig.is_and(node) {
            *m = node.lit();
        }
    }
    let mut stack: Vec<(AigNode, bool)> = Vec::new();
    aig.for_each_sink(|l| {
        if aig.is_and(l.node()) {
            stack.push((l.node(), false));
        }
    });
    stack.reverse();
    let mut supers: FxHashMap<AigNode, Vec<AigLit>> = FxHashMap::default();
    while let Some((r, built)) = stack.pop() {
        if map[r.index()].is_valid() {
            continue;
        }
        if built {
            let leaves = supers.remove(&r).unwrap_or_default();
            let lits = leaves
                .iter()
                .map(|l| map[l.node().index()] ^ l.is_compl())
                .collect();
            map[r.index()] = build(aig, lits, min_levels);
        } else {
            let leaves = supergate(aig, &refs, r);
            stack.push((r, true));
            for l in leaves.iter().rev() {
                if !map[l.node().index()].is_valid() {
                    stack.push((l.node(), false));
                }
            }
            supers.insert(r, leaves);
        }
    }
    aig.map_sinks(|l| map[l.node().index()] ^ l.is_compl())?;
    let _ = aig.compact();
    Ok(())
}

/// Leaves of the supergate rooted at AND node `r`.
fn supergate(aig: &Aig, refs: &[u32], r: AigNode) -> Vec<AigLit> {
    let mut leaves = Vec::new();
    let mut stack = vec![aig.fanin1(r), aig.fanin0(r)];
    while let Some(l) = stack.pop() {
        let m = l.node();
        if !l.is_compl()
            && aig.is_and(m)
            && refs[m.index()] == 1
            && leaves.len() + stack.len() < MAX_SUPERGATE
        {
            stack.push(aig.fanin1(m));
            stack.push(aig.fanin0(m));
        } else {
            leaves.push(l);
        }
    }
    leaves
}

fn level(aig: &Aig, l: AigLit) -> u32 {
    aig.level(l.node())
}

/// Builds the AND of `lits` as a balanced tree.
fn build(aig: &mut Aig, mut lits: Vec<AigLit>, min_levels: bool) -> AigLit {
    if lits.contains(&AigLit::FALSE) {
        return AigLit::FALSE;
    }
    lits.retain(|&l| l != AigLit::TRUE);
    lits.sort_unstable();
    lits.dedup();
    // After deduplication, a repeated node means both polarities.
    if lits.windows(2).any(|w| w[0].node() == w[1].node()) {
        return AigLit::FALSE;
    }
    // Decreasing level: the two lowest are at the end.
    lits.sort_by_key(|&l| (Reverse(level(aig, l)), l.raw()));
    while lits.len() > 1 {
        let left = if min_levels { find_left(aig, &lits) } else { 0 };
        permute(aig, &mut lits, left);
        let (Some(a), Some(b)) = (lits.pop(), lits.pop()) else {
            break;
        };
        let c = aig.and(a, b);
        push_by_level(aig, &mut lits, c);
    }
    lits.first().copied().unwrap_or(AigLit::TRUE)
}

/// First index of the run of leaves at the level of the second-lowest.
fn find_left(aig: &Aig, lits: &[AigLit]) -> usize {
    let cur = lits.len() - 2;
    let lvl = level(aig, lits[cur]);
    let mut i = cur;
    while i > 0 && level(aig, lits[i - 1]) == lvl {
        i -= 1;
    }
    i
}

/// Moves into the second-to-last position a leaf in `lits[left..]` that
/// forms an existing AND with the last one, if there is one.
fn permute(aig: &Aig, lits: &mut [AigLit], left: usize) {
    let right = lits.len() - 2;
    if left == right {
        return;
    }
    let last = lits[right + 1];
    for i in (left..=right).rev() {
        if aig.find_and(last, lits[i]).is_some() {
            lits.swap(i, right);
            return;
        }
    }
}

/// Inserts `c` keeping decreasing levels (after the leaves of its level);
/// a literal already present is not added again.
fn push_by_level(aig: &Aig, lits: &mut Vec<AigLit>, c: AigLit) {
    if lits.contains(&c) {
        return;
    }
    lits.push(c);
    let mut i = lits.len() - 1;
    while i > 0 && level(aig, lits[i]) > level(aig, lits[i - 1]) {
        lits.swap(i, i - 1);
        i -= 1;
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use eda_ir::analysis;

    #[test]
    fn chains_become_trees() {
        let mut g = Aig::new();
        let x = g.add_inputs(8);
        let mut acc = x[0];
        for &l in &x[1..] {
            acc = g.and(acc, l);
        }
        g.add_output(acc);
        balance(&mut g, true).unwrap();
        g.check().unwrap();
        assert_eq!((g.num_ands(), analysis::depth(&g)), (7, 3));
    }

    #[test]
    fn late_leaves_go_on_top() {
        // x0..x3 at level 0, d at level 3: the best tree is ((x0 x1)(x2 x3)) d.
        let mut g = Aig::new();
        let x = g.add_inputs(4);
        let y = g.add_inputs(4);
        let d1 = g.and(y[0], y[1]);
        let d2 = g.and(d1, !y[2]);
        let d = !g.and(!d2, y[3]);
        g.add_output(d);
        let mut acc = d;
        for &l in &x {
            acc = g.and(acc, l);
        }
        g.add_output(acc);
        assert_eq!(analysis::depth(&g), 7);
        balance(&mut g, true).unwrap();
        g.check().unwrap();
        assert_eq!(analysis::depth(&g), 4);
    }

    #[test]
    fn constants_and_duplicates() {
        // Without two-level rules, so that strash keeps the redundancy.
        let mut g = Aig::with_config(eda_ir::StrashConfig { two_level: false });
        let [a, b, c, d, e, f] = [0; 6].map(|_| g.add_input());
        // (a & b) & (c & !a) is 0; (d & e) & (e & f) is d & e & f.
        let ab = g.and(a, b);
        let ca = g.and(c, !a);
        let zero = g.and(ab, ca);
        let de = g.and(d, e);
        let ef = g.and(e, f);
        let abc = g.and(de, ef);
        g.add_output(zero);
        g.add_output(abc);
        let before = eda_ir::sim::exhaustive(&g).unwrap();
        balance(&mut g, true).unwrap();
        g.check().unwrap();
        assert_eq!(eda_ir::sim::exhaustive(&g).unwrap(), before);
        assert_eq!(g.outputs()[0], AigLit::FALSE);
        assert_eq!(g.num_ands(), 2);
    }
}
