//! Priority cut enumeration with truth tables.
//!
//! A *k-feasible cut* of node `n` is a set of at most `k` nodes (leaves)
//! such that every path from a combinational input to `n` passes through a
//! leaf. Cuts are computed bottom-up by merging the cut sets of the two
//! fanins; only the `C` best cuts per node are kept (*priority cuts*,
//! Mishchenko, Cho, Chatterjee & Brayton, ICCAD 2007), which bounds the work
//! to `O(n · C²)` merges. Dominated cuts (supersets of another cut of the
//! same node) are removed. Each cut carries the function of `n` over its
//! leaves as a replicated 6-variable truth table (leaf `i` = variable `i`,
//! leaves sorted by node index).
//!
//! Every node additionally has its trivial cut `{n}`, stored last.

use crate::aig::Aig;
use crate::lit::AigNode;
use crate::tt::{self, VAR_MASKS};

/// Cut ordering used to select the `C` best cuts.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Default)]
pub enum CutPriority {
    /// Minimum depth, then fewer leaves, then smaller area flow.
    #[default]
    Depth,
    /// Fewer leaves, then minimum depth.
    Size,
    /// Minimum area flow, then depth.
    AreaFlow,
}

/// Parameters of cut enumeration.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct CutParams {
    /// Maximum leaves per cut, `1..=6`.
    pub max_leaves: usize,
    /// Maximum non-trivial cuts kept per node (`C`).
    pub max_cuts: usize,
    /// Compute truth tables.
    pub truth: bool,
    /// Selection order.
    pub priority: CutPriority,
}

impl Default for CutParams {
    fn default() -> Self {
        Self {
            max_leaves: 6,
            max_cuts: 8,
            truth: true,
            priority: CutPriority::Depth,
        }
    }
}

/// A cut with at most 6 leaves.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct Cut {
    leaves: [u32; 6],
    size: u8,
    /// Bloom signature of the leaf set (`1 << (leaf % 64)`).
    pub signature: u64,
    /// Function of the root over the leaves (leaf `i` = variable `i`,
    /// replicated): for every input assignment, the root's value equals
    /// `truth` at the leaves' values. It is composed from the fanins' cut
    /// functions, so when a leaf is itself a function of other leaves it
    /// may differ from [`cone_truth`] on leaf assignments that no input
    /// produces (satisfiability don't-cares), as in ABC.
    pub truth: u64,
    /// Unit-delay depth when the root is implemented by this cut.
    pub depth: u32,
    /// Area flow estimate (Cong et al.; ABC `if` mapper).
    pub area_flow: f32,
}

impl Cut {
    fn trivial(n: AigNode, depth: u32, area_flow: f32) -> Self {
        let mut leaves = [0u32; 6];
        leaves[0] = n.raw();
        Self {
            leaves,
            size: 1,
            signature: 1u64 << (n.raw() % 64),
            truth: VAR_MASKS[0],
            depth,
            area_flow,
        }
    }

    /// Leaves in increasing node order.
    #[must_use]
    pub fn leaves(&self) -> impl ExactSizeIterator<Item = AigNode> + '_ {
        self.leaves[..self.size as usize]
            .iter()
            .map(|&l| AigNode::from_raw(l))
    }

    /// Number of leaves.
    #[must_use]
    pub fn size(&self) -> usize {
        self.size as usize
    }

    /// `true` if this cut's leaves are a subset of `other`'s.
    #[must_use]
    pub fn is_subset_of(&self, other: &Self) -> bool {
        if self.size > other.size || self.signature & !other.signature != 0 {
            return false;
        }
        let (a, b) = (
            &self.leaves[..self.size as usize],
            &other.leaves[..other.size as usize],
        );
        let mut j = 0;
        for &x in a {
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

/// Cut sets of all nodes, stored contiguously.
#[derive(Clone, Debug, Default)]
pub struct CutSet {
    offsets: Vec<u32>,
    cuts: Vec<Cut>,
}

impl CutSet {
    /// Cuts of node `n` (best first; the trivial cut is last). Empty for
    /// dead nodes.
    #[must_use]
    pub fn cuts(&self, n: AigNode) -> &[Cut] {
        let i = n.index();
        &self.cuts[self.offsets[i] as usize..self.offsets[i + 1] as usize]
    }

    /// Total number of stored cuts.
    #[must_use]
    pub fn total(&self) -> usize {
        self.cuts.len()
    }
}

fn merge_leaves(a: &Cut, b: &Cut, k: usize, out: &mut [u32; 6]) -> Option<u8> {
    let (la, lb) = (&a.leaves[..a.size as usize], &b.leaves[..b.size as usize]);
    let (mut i, mut j, mut n) = (0, 0, 0usize);
    while i < la.len() || j < lb.len() {
        let x = if j >= lb.len() || (i < la.len() && la[i] <= lb[j]) {
            let x = la[i];
            if j < lb.len() && lb[j] == x {
                j += 1;
            }
            i += 1;
            x
        } else {
            let y = lb[j];
            j += 1;
            y
        };
        if n == k {
            return None;
        }
        out[n] = x;
        n += 1;
    }
    Some(n as u8)
}

fn positions(sub: &Cut, leaves: &[u32]) -> ([u8; 6], usize) {
    let mut pos = [0u8; 6];
    let mut j = 0;
    for (i, &l) in sub.leaves[..sub.size as usize].iter().enumerate() {
        while leaves[j] != l {
            j += 1;
        }
        pos[i] = j as u8;
    }
    (pos, sub.size as usize)
}

fn better(a: &Cut, b: &Cut, p: CutPriority) -> std::cmp::Ordering {
    let af = |c: &Cut| c.area_flow;
    match p {
        CutPriority::Depth => a
            .depth
            .cmp(&b.depth)
            .then(a.size.cmp(&b.size))
            .then(af(a).total_cmp(&af(b))),
        CutPriority::Size => a
            .size
            .cmp(&b.size)
            .then(a.depth.cmp(&b.depth))
            .then(af(a).total_cmp(&af(b))),
        CutPriority::AreaFlow => af(a)
            .total_cmp(&af(b))
            .then(a.depth.cmp(&b.depth))
            .then(a.size.cmp(&b.size)),
    }
    .then_with(|| a.leaves[..a.size as usize].cmp(&b.leaves[..b.size as usize]))
}

/// Enumerates priority cuts for every live node. `O(n · C² · k)`.
///
/// # Panics
/// Panics if `params.max_leaves` is not in `1..=6` or `max_cuts == 0`.
#[must_use]
pub fn enumerate_cuts(aig: &Aig, params: &CutParams) -> CutSet {
    assert!(
        (1..=6).contains(&params.max_leaves),
        "max_leaves must be in 1..=6"
    );
    assert!(params.max_cuts > 0, "max_cuts must be positive");
    let n = aig.num_nodes();
    // Topological order of all live ANDs (dangling ones included).
    let roots: Vec<AigNode> = aig.and_nodes().collect();
    let order = aig.dfs_post_order(&roots);
    // Per-node cut lists are built in order, then compacted into CSR.
    let mut per_node: Vec<Vec<Cut>> = vec![Vec::new(); n];
    let mut best_depth = vec![0u32; n];
    let mut best_flow = vec![0f32; n];
    for node in aig.live_nodes() {
        if aig.is_ci(node) {
            per_node[node.index()].push(Cut::trivial(node, 0, 0.0));
        }
    }
    let mut cands: Vec<Cut> = Vec::with_capacity(params.max_cuts * params.max_cuts + 4);
    for &node in &order {
        let (f0, f1) = (aig.fanin0(node), aig.fanin1(node));
        let (c0, c1) = (&per_node[f0.node().index()], &per_node[f1.node().index()]);
        cands.clear();
        let mut leaves = [0u32; 6];
        for a in c0 {
            for b in c1 {
                if (a.signature | b.signature).count_ones() as usize > params.max_leaves {
                    continue;
                }
                let Some(size) = merge_leaves(a, b, params.max_leaves, &mut leaves) else {
                    continue;
                };
                let ls = &leaves[..size as usize];
                let mut cut = Cut {
                    leaves,
                    size,
                    signature: ls.iter().fold(0, |s, &l| s | 1u64 << (l % 64)),
                    truth: 0,
                    depth: 1 + ls
                        .iter()
                        .map(|&l| best_depth[l as usize])
                        .max()
                        .unwrap_or(0),
                    area_flow: 1.0
                        + ls.iter()
                            .map(|&l| {
                                let r = aig.refs(AigNode::from_raw(l)).max(1) as f32;
                                best_flow[l as usize] / r
                            })
                            .sum::<f32>(),
                };
                // Dominance: skip if an existing candidate is a subset.
                if cands.iter().any(|c| c.is_subset_of(&cut)) {
                    continue;
                }
                cands.retain(|c| !cut.is_subset_of(c));
                if params.truth {
                    let (pa, ka) = positions(a, ls);
                    let (pb, kb) = positions(b, ls);
                    let ta =
                        tt::stretch(a.truth, &pa[..ka]) ^ if f0.is_compl() { u64::MAX } else { 0 };
                    let tb =
                        tt::stretch(b.truth, &pb[..kb]) ^ if f1.is_compl() { u64::MAX } else { 0 };
                    cut.truth = ta & tb;
                }
                cands.push(cut);
            }
        }
        cands.sort_by(|a, b| better(a, b, params.priority));
        cands.truncate(params.max_cuts);
        let (d, f) = cands.first().map_or((0, 0.0), |c| (c.depth, c.area_flow));
        best_depth[node.index()] = d;
        best_flow[node.index()] = f;
        let list = &mut per_node[node.index()];
        list.extend_from_slice(&cands);
        list.push(Cut::trivial(node, d, f));
    }
    let mut offsets = Vec::with_capacity(n + 1);
    let mut cuts = Vec::with_capacity(per_node.iter().map(Vec::len).sum());
    offsets.push(0u32);
    for list in per_node {
        cuts.extend(list);
        offsets.push(eda_core::index::len_u32(cuts.len(), "cuts"));
    }
    CutSet { offsets, cuts }
}

/// Computes the function of `root` over `leaves` (≤ 6, any order; leaf `i`
/// is variable `i`) by evaluating the cone between them, every leaf being a
/// free variable (unlike [`Cut::truth`], which may use the dependence of a
/// leaf on other leaves). Returns `None` if
/// the leaves do not form a cut of `root`. `O(|cone|)`.
#[must_use]
pub fn cone_truth(aig: &Aig, root: AigNode, leaves: &[AigNode]) -> Option<u64> {
    if leaves.len() > 6 {
        return None;
    }
    let mut val: eda_core::hash::FxHashMap<AigNode, u64> = eda_core::hash::FxHashMap::default();
    for (i, &l) in leaves.iter().enumerate() {
        val.insert(l, VAR_MASKS[i]);
    }
    val.entry(AigNode::CONST0).or_insert(0);
    let mut stack = vec![(root, false)];
    while let Some((n, expanded)) = stack.pop() {
        if val.contains_key(&n) {
            continue;
        }
        let (a, b) = aig.fanins(n)?;
        if expanded {
            let va = val[&a.node()] ^ if a.is_compl() { u64::MAX } else { 0 };
            let vb = val[&b.node()] ^ if b.is_compl() { u64::MAX } else { 0 };
            val.insert(n, va & vb);
        } else {
            stack.push((n, true));
            for c in [a.node(), b.node()] {
                if !val.contains_key(&c) {
                    stack.push((c, false));
                }
            }
        }
    }
    val.get(&root).copied()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cuts_of_small_graph() {
        let mut g = Aig::new();
        let (a, b, c) = (g.add_input(), g.add_input(), g.add_input());
        let ab = g.and(a, b);
        let top = g.and(ab, !c);
        g.add_output(top);
        let cs = enumerate_cuts(&g, &CutParams::default());
        let cuts = cs.cuts(top.node());
        // {ab, c}, {a, b, c}, trivial.
        assert_eq!(cuts.len(), 3);
        let full = cuts.iter().find(|c| c.size() == 3).unwrap();
        // Leaves (a, b, c) -> a ∧ b ∧ ¬c.
        assert_eq!(full.truth, VAR_MASKS[0] & VAR_MASKS[1] & !VAR_MASKS[2]);
        let leaves: Vec<_> = full.leaves().collect();
        assert_eq!(cone_truth(&g, top.node(), &leaves), Some(full.truth));
        assert_eq!(cuts.last().unwrap().size(), 1);
    }

    #[test]
    fn subset_check() {
        let mut x = Cut::trivial(AigNode::from_raw(3), 0, 0.0);
        let mut y = x;
        y.leaves[..3].copy_from_slice(&[1, 3, 7]);
        y.size = 3;
        y.signature = (1 << 1) | (1 << 3) | (1 << 7);
        assert!(x.is_subset_of(&y));
        assert!(!y.is_subset_of(&x));
        x.leaves[0] = 4;
        x.signature = 1 << 4;
        assert!(!x.is_subset_of(&y));
    }
}
