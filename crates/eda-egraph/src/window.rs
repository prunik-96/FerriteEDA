//! Windows: pieces of an AIG that are optimised one at a time.
//!
//! A window is a root AND node and the cone between it and a cut of
//! *leaves*. The cone has two parts:
//!
//! * the **interior** (the root included): nodes referenced only from
//!   inside the interior (no other fanout, no output, no choice
//!   membership) — a subset of the root's maximum fanout-free cone (MFFC),
//!   all of which is freed when the root is replaced. This is how
//!   DAG-aware rewriting counts its gain (Mishchenko, Chatterjee and
//!   Brayton, *DAG-aware AIG rewriting*, DAC 2006);
//! * the **shared** nodes: the rest of the cone, nodes that also feed logic
//!   outside the window and therefore stay. They give the e-graph the
//!   function of the cone across fanout points, and the e-graph may reuse
//!   them for free (as [`crate::lang::Signal`]s).
//!
//! Interiors are disjoint and cover the AND nodes reachable from the sinks:
//! the node closest to the sinks that is not yet covered becomes a root,
//! its interior absorbs leaves whose references all come from the
//! interior, and then the cone grows through shared nodes while the limits
//! allow. Both phases prefer the leaf that adds the fewest new leaves
//! (ties: higher level, then lower index), as in reconvergence-driven cut
//! computation (Mishchenko et al., *Scalable logic synthesis using a simple
//! circuit structure*, IWLS 2006).

use crate::EgraphError;
use crate::tt::MAX_LEAVES;
use eda_core::BitSet;
use eda_ir::{Aig, AigNode, analysis};

/// Window size limits.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WindowOptions {
    /// Most leaves per window (`1..=16`; the e-graph keeps a truth table
    /// of `2^max_leaves` bits per e-class).
    pub max_leaves: usize,
    /// Most AND nodes per cone (interior and shared, the root included).
    pub max_nodes: usize,
    /// Most windows, taken from the outputs towards the inputs.
    pub max_windows: usize,
    /// Windows with fewer cone nodes are not returned (a single AND cannot
    /// be improved).
    pub min_nodes: usize,
    /// Grow cones through shared nodes (otherwise cones are interiors).
    pub shared: bool,
}

impl Default for WindowOptions {
    fn default() -> Self {
        Self {
            max_leaves: 8,
            max_nodes: 32,
            max_windows: usize::MAX,
            min_nodes: 2,
            shared: true,
        }
    }
}

impl WindowOptions {
    pub(crate) fn validate(&self) -> Result<(), EgraphError> {
        if self.max_leaves == 0 || self.max_leaves > MAX_LEAVES {
            return Err(EgraphError::Options(format!(
                "max_leaves must be in 1..={MAX_LEAVES}, not {}",
                self.max_leaves
            )));
        }
        if self.max_nodes == 0 || self.min_nodes == 0 {
            return Err(EgraphError::Options(
                "max_nodes and min_nodes must be positive".into(),
            ));
        }
        Ok(())
    }
}

/// A window of an AIG (see the module documentation).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Window {
    /// The output of the window.
    pub root: AigNode,
    /// The cut, sorted by node index; leaf `i` is variable `i` of the
    /// window's functions.
    pub leaves: Vec<AigNode>,
    /// The nodes freed when the root is replaced, in topological order
    /// (the root last).
    pub interior: Vec<AigNode>,
    /// The other cone nodes, in topological order; shared node `j` is
    /// signal `j` of the e-graph. Their fanins are leaves or shared nodes.
    pub shared: Vec<AigNode>,
}

/// Grows one window per uncovered root, from the sinks towards the inputs
/// (see the module documentation); returns them in topological order of
/// their roots. The interiors are disjoint.
///
/// Choice classes are left alone: a node with a choice reference is never
/// interior to a window.
///
/// Complexity: `O(N · max_nodes · max_leaves · F)` for `N` AND nodes with
/// at most `F` fanouts each (`O(N · max_leaves · F)` without shared
/// nodes).
///
/// # Errors
/// [`EgraphError::Options`] for out-of-range limits.
pub fn windows(aig: &Aig, opts: &WindowOptions) -> Result<Vec<Window>, EgraphError> {
    opts.validate()?;
    let order = aig.dfs_from_sinks(false);
    let mut pos = vec![u32::MAX; aig.num_nodes()];
    for (i, n) in order.iter().enumerate() {
        pos[n.index()] = i as u32;
    }
    let level = analysis::levels(aig);
    let mut covered = BitSet::new(aig.num_nodes());
    let mut stamp = vec![0u32; aig.num_nodes()];
    let mut out = Vec::new();
    let mut grower = Grower {
        aig,
        level: &level,
        stamp: &mut stamp,
        id: 0,
        leaves: Vec::new(),
        interior: Vec::new(),
        shared: Vec::new(),
    };
    for &root in order.iter().rev() {
        if out.len() >= opts.max_windows {
            break;
        }
        if covered.contains(root.index()) {
            continue;
        }
        grower.grow(root, opts);
        for &n in &grower.interior {
            covered.insert(n.index());
        }
        if grower.interior.len() + grower.shared.len() >= opts.min_nodes {
            let mut interior = grower.interior.clone();
            interior.sort_unstable_by_key(|n| pos[n.index()]);
            let mut shared = grower.shared.clone();
            shared.sort_unstable_by_key(|n| pos[n.index()]);
            let mut leaves = grower.leaves.clone();
            leaves.sort_unstable();
            out.push(Window {
                root,
                leaves,
                interior,
                shared,
            });
        }
    }
    out.reverse();
    Ok(out)
}

struct Grower<'a> {
    aig: &'a Aig,
    level: &'a [u32],
    stamp: &'a mut [u32],
    id: u32,
    leaves: Vec<AigNode>,
    interior: Vec<AigNode>,
    shared: Vec<AigNode>,
}

impl Grower<'_> {
    fn inside(&self, n: AigNode) -> bool {
        self.stamp[n.index()] == self.id
    }

    fn grow(&mut self, root: AigNode, opts: &WindowOptions) {
        self.id += 1;
        self.leaves.clear();
        self.interior.clear();
        self.shared.clear();
        self.interior.push(root);
        self.stamp[root.index()] = self.id;
        for f in [self.aig.fanin0(root), self.aig.fanin1(root)] {
            if !self.leaves.contains(&f.node()) {
                self.leaves.push(f.node());
            }
        }
        // Interior first (every reference from the interior), then shared.
        for shared in [false, true] {
            if shared && !opts.shared {
                break;
            }
            while self.interior.len() + self.shared.len() < opts.max_nodes {
                let Some(k) = self.best_leaf(shared, opts.max_leaves) else {
                    break;
                };
                let u = self.leaves.swap_remove(k);
                if shared {
                    self.shared.push(u);
                } else {
                    self.interior.push(u);
                }
                self.stamp[u.index()] = self.id;
                for f in [self.aig.fanin0(u), self.aig.fanin1(u)] {
                    if !self.leaves.contains(&f.node()) && !self.inside(f.node()) {
                        self.leaves.push(f.node());
                    }
                }
            }
        }
    }

    /// The leaf to expand next: an AND whose references all come from the
    /// window (for the interior) or any AND (for shared nodes), keeping at
    /// most `max_leaves` leaves; the one adding the fewest leaves, then the
    /// deepest, then the lowest index.
    fn best_leaf(&self, shared: bool, max_leaves: usize) -> Option<usize> {
        let mut best: Option<((usize, i64, u32), usize)> = None;
        for (k, &u) in self.leaves.iter().enumerate() {
            if !self.aig.is_and(u) {
                continue;
            }
            if !shared {
                let refs = self.aig.refs(u) as usize;
                if refs == 0 || self.aig.fanouts(u).filter(|&f| self.inside(f)).count() != refs {
                    continue;
                }
            }
            let added = [self.aig.fanin0(u), self.aig.fanin1(u)]
                .iter()
                .filter(|f| !self.leaves.contains(&f.node()) && !self.inside(f.node()))
                .count();
            if self.leaves.len() - 1 + added > max_leaves {
                continue;
            }
            let key = (added, -i64::from(self.level[u.index()]), u.raw());
            if best.is_none_or(|(b, _)| key < b) {
                best = Some((key, k));
            }
        }
        best.map(|(_, k)| k)
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use eda_ir::AigLit;

    fn chain_and(g: &mut Aig, xs: &[AigLit]) -> AigLit {
        xs.iter().skip(1).fold(xs[0], |acc, &x| g.and(acc, x))
    }

    #[test]
    fn a_fanout_free_chain_is_one_window() {
        let mut g = Aig::new();
        let xs: Vec<_> = (0..6).map(|_| g.add_input()).collect();
        let r = chain_and(&mut g, &xs);
        g.add_output(r);
        let w = windows(&g, &WindowOptions::default()).unwrap();
        assert_eq!(w.len(), 1);
        assert_eq!(w[0].root, r.node());
        assert_eq!(w[0].interior.len(), 5);
        assert!(w[0].shared.is_empty());
        assert_eq!(w[0].leaves, g.inputs().to_vec());
        assert_eq!(*w[0].interior.last().unwrap(), r.node());
    }

    #[test]
    fn shared_nodes_become_leaves_and_roots() {
        let mut g = Aig::new();
        let xs: Vec<_> = (0..4).map(|_| g.add_input()).collect();
        let s = g.and(xs[0], xs[1]); // shared by two outputs
        let a = g.and(s, xs[2]);
        let b = g.and(s, xs[3]);
        let o1 = g.or(a, xs[3]);
        let o2 = g.or(b, xs[2]);
        g.add_output(o1);
        g.add_output(o2);
        let opts = WindowOptions {
            min_nodes: 1,
            shared: false,
            ..WindowOptions::default()
        };
        let w = windows(&g, &opts).unwrap();
        // Interiors {o1, a}, {o2, b} and {s}, with s a leaf of the other two.
        assert_eq!(w.len(), 3);
        assert_eq!(w[0].root, s.node());
        for x in &w[1..] {
            assert!(x.leaves.contains(&s.node()));
            assert_eq!(x.interior.len(), 2);
        }
        // With the default minimum, the single-node window is dropped.
        let opts = WindowOptions {
            shared: false,
            ..WindowOptions::default()
        };
        assert_eq!(windows(&g, &opts).unwrap().len(), 2);
        // Growing through s makes it a shared node of both cones.
        let w = windows(&g, &WindowOptions::default()).unwrap();
        assert_eq!(w.len(), 2);
        for x in &w {
            assert_eq!(x.shared, vec![s.node()]);
            assert!(!x.leaves.contains(&s.node()));
            assert_eq!(x.leaves, g.inputs().to_vec());
        }
    }

    #[test]
    fn limits_are_respected_and_checked() {
        let mut g = Aig::new();
        let xs: Vec<_> = (0..20).map(|_| g.add_input()).collect();
        let r = chain_and(&mut g, &xs);
        g.add_output(r);
        let opts = WindowOptions {
            max_leaves: 5,
            max_nodes: 3,
            min_nodes: 1,
            ..WindowOptions::default()
        };
        let w = windows(&g, &opts).unwrap();
        let mut covered = 0;
        for x in &w {
            assert!(x.leaves.len() <= 5 && x.interior.len() + x.shared.len() <= 3);
            covered += x.interior.len();
        }
        assert_eq!(covered, g.num_ands());
        for bad in [0, MAX_LEAVES + 1] {
            let o = WindowOptions {
                max_leaves: bad,
                ..WindowOptions::default()
            };
            assert!(matches!(windows(&g, &o), Err(EgraphError::Options(_))));
        }
    }
}
