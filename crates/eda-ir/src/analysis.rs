//! Structural and timing analysis: topological order, levels, reverse
//! levels, arrival/required/slack under unit or weighted delays, critical
//! path, the K worst paths and maximum fanout-free cones.

use crate::aig::{Aig, LatchId, OutputId};
use crate::lit::{AigLit, AigNode};
use eda_core::hash::FxHashMap;
use std::cmp::Ordering;
use std::collections::BinaryHeap;

/// Topological order of all live AND nodes (fanins before fanouts),
/// computed by iterative DFS. Ties follow node index order, so the result
/// is deterministic. `O(n)`.
#[must_use]
pub fn topo_order(aig: &Aig) -> Vec<AigNode> {
    let roots: Vec<AigNode> = aig.and_nodes().collect();
    aig.dfs_post_order(&roots)
}

/// Exact forward levels: CIs are 0, an AND is `1 + max(fanin levels)`.
/// Indexed by node. `O(n)`.
#[must_use]
pub fn levels(aig: &Aig) -> Vec<u32> {
    let mut lv = vec![0u32; aig.num_nodes()];
    for n in topo_order(aig) {
        let (a, b) = (aig.fanin0(n).node(), aig.fanin1(n).node());
        lv[n.index()] = 1 + lv[a.index()].max(lv[b.index()]);
    }
    lv
}

/// Maximum level over all sinks (the logic depth). `O(n)`.
#[must_use]
pub fn depth(aig: &Aig) -> u32 {
    let lv = levels(aig);
    let mut d = 0;
    aig.for_each_sink(|l| d = d.max(lv[l.node().index()]));
    d
}

/// Reverse levels: the number of AND nodes on the longest path from a node
/// (exclusive) to any sink. Nodes that reach no sink get 0. `O(n)`.
#[must_use]
pub fn reverse_levels(aig: &Aig) -> Vec<u32> {
    let mut rl = vec![0u32; aig.num_nodes()];
    for n in topo_order(aig).into_iter().rev() {
        let r = rl[n.index()] + 1;
        for c in [aig.fanin0(n).node(), aig.fanin1(n).node()] {
            rl[c.index()] = rl[c.index()].max(r);
        }
    }
    rl
}

/// Node delay model.
#[derive(Clone, Debug, PartialEq, Default)]
pub enum DelayModel {
    /// Every AND has delay 1; CIs have delay 0.
    #[default]
    Unit,
    /// Per-node delays indexed by node (CIs should be 0).
    Weights(Vec<f64>),
}

impl DelayModel {
    #[inline]
    fn delay(&self, aig: &Aig, n: AigNode) -> f64 {
        match self {
            Self::Unit => {
                if aig.is_and(n) {
                    1.0
                } else {
                    0.0
                }
            }
            Self::Weights(w) => w.get(n.index()).copied().unwrap_or(0.0),
        }
    }
}

/// A timing endpoint.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Endpoint {
    /// Primary output.
    Output(OutputId),
    /// Latch next-state input.
    LatchInput(LatchId),
}

/// Arrival, required time and slack of every node.
#[derive(Clone, Debug)]
pub struct Timing {
    /// Arrival time (including the node's own delay).
    pub arrival: Vec<f64>,
    /// Required time.
    pub required: Vec<f64>,
    /// Required time applied at endpoints.
    pub clock_period: f64,
    endpoints: Vec<(Endpoint, AigLit)>,
}

impl Timing {
    /// Slack of node `n` (`required − arrival`).
    #[must_use]
    pub fn slack(&self, n: AigNode) -> f64 {
        self.required[n.index()] - self.arrival[n.index()]
    }

    /// Worst arrival time over all endpoints.
    #[must_use]
    pub fn max_arrival(&self) -> f64 {
        self.endpoints
            .iter()
            .map(|&(_, l)| self.arrival[l.node().index()])
            .fold(0.0, f64::max)
    }

    /// Worst (most negative) slack over endpoints.
    #[must_use]
    pub fn worst_slack(&self) -> f64 {
        self.clock_period - self.max_arrival()
    }

    /// Endpoints and their driving literals.
    #[must_use]
    pub fn endpoints(&self) -> &[(Endpoint, AigLit)] {
        &self.endpoints
    }
}

fn endpoints(aig: &Aig) -> Vec<(Endpoint, AigLit)> {
    let mut eps: Vec<(Endpoint, AigLit)> = aig
        .outputs()
        .iter()
        .enumerate()
        .map(|(i, &l)| (Endpoint::Output(OutputId::from_raw(i as u32)), l))
        .collect();
    eps.extend(
        aig.latches()
            .iter()
            .enumerate()
            .map(|(i, l)| (Endpoint::LatchInput(LatchId::from_raw(i as u32)), l.next)),
    );
    eps
}

/// Static timing over the AIG: arrival times forward, required times
/// backward from `clock_period` (default: the maximum arrival, so the
/// critical path has zero slack). `O(n)`.
#[must_use]
pub fn analyze_timing(aig: &Aig, model: &DelayModel, clock_period: Option<f64>) -> Timing {
    let order = topo_order(aig);
    let n = aig.num_nodes();
    let mut arrival = vec![0f64; n];
    for &v in &order {
        let (a, b) = (aig.fanin0(v).node(), aig.fanin1(v).node());
        arrival[v.index()] = model.delay(aig, v) + arrival[a.index()].max(arrival[b.index()]);
    }
    let eps = endpoints(aig);
    let max_arr = eps
        .iter()
        .map(|&(_, l)| arrival[l.node().index()])
        .fold(0.0, f64::max);
    let period = clock_period.unwrap_or(max_arr);
    let mut required = vec![f64::INFINITY; n];
    for &(_, l) in &eps {
        let r = &mut required[l.node().index()];
        *r = r.min(period);
    }
    for &v in order.iter().rev() {
        let r = required[v.index()] - model.delay(aig, v);
        for c in [aig.fanin0(v).node(), aig.fanin1(v).node()] {
            if r < required[c.index()] {
                required[c.index()] = r;
            }
        }
    }
    Timing {
        arrival,
        required,
        clock_period: period,
        endpoints: eps,
    }
}

/// A timing path from a combinational input to an endpoint.
#[derive(Clone, Debug, PartialEq)]
pub struct Path {
    /// Nodes from the startpoint (a CI) to the endpoint driver.
    pub nodes: Vec<AigNode>,
    /// Path delay (sum of node delays).
    pub delay: f64,
    /// The endpoint.
    pub endpoint: Endpoint,
}

/// The critical path: from the latest-arriving endpoint back along the
/// latest-arriving fanins (ties to fanin 0). `O(depth)`.
#[must_use]
pub fn critical_path(aig: &Aig, timing: &Timing) -> Option<Path> {
    let &(ep, lit) = timing.endpoints.iter().max_by(|a, b| {
        timing.arrival[a.1.node().index()]
            .total_cmp(&timing.arrival[b.1.node().index()])
            .then_with(|| b.0.cmp(&a.0))
    })?;
    let mut nodes = vec![lit.node()];
    let mut cur = lit.node();
    while let Some((a, b)) = aig.fanins(cur) {
        let (ta, tb) = (
            timing.arrival[a.node().index()],
            timing.arrival[b.node().index()],
        );
        cur = if tb > ta { b.node() } else { a.node() };
        nodes.push(cur);
    }
    nodes.reverse();
    Some(Path {
        nodes,
        delay: timing.arrival[lit.node().index()],
        endpoint: ep,
    })
}

#[derive(Copy, Clone)]
struct Partial {
    key: f64,
    seq: u64,
    head: AigNode,
    suffix: f64,
    parent: u32,
    endpoint: u32,
}

impl PartialEq for Partial {
    fn eq(&self, o: &Self) -> bool {
        self.cmp(o) == Ordering::Equal
    }
}
impl Eq for Partial {}
impl PartialOrd for Partial {
    fn partial_cmp(&self, o: &Self) -> Option<Ordering> {
        Some(self.cmp(o))
    }
}
impl Ord for Partial {
    fn cmp(&self, o: &Self) -> Ordering {
        // Max-heap on key; earlier insertion first on ties (deterministic).
        self.key
            .total_cmp(&o.key)
            .then_with(|| o.seq.cmp(&self.seq))
    }
}

/// The `k` longest CI-to-endpoint paths, longest first.
///
/// Best-first enumeration backward from the endpoints, where the arrival
/// time of the frontier node is an *exact* bound on any completion (A* with
/// a perfect heuristic), so complete paths are produced in non-increasing
/// delay order. `O(k · depth · log(k · depth))`.
#[must_use]
pub fn k_worst_paths(aig: &Aig, timing: &Timing, model: &DelayModel, k: usize) -> Vec<Path> {
    let mut heap = BinaryHeap::new();
    // Path steps arena: (node, parent index).
    let mut steps: Vec<(AigNode, u32)> = Vec::new();
    let mut seq = 0u64;
    for (ei, &(_, l)) in timing.endpoints.iter().enumerate() {
        heap.push(Partial {
            key: timing.arrival[l.node().index()],
            seq,
            head: l.node(),
            suffix: 0.0,
            parent: u32::MAX,
            endpoint: ei as u32,
        });
        seq += 1;
    }
    let mut out = Vec::with_capacity(k);
    while out.len() < k {
        let Some(p) = heap.pop() else { break };
        let step = eda_core::index::len_u32(steps.len(), "path steps");
        steps.push((p.head, p.parent));
        match aig.fanins(p.head) {
            None => {
                // Startpoint reached: unwind (head is first, parents follow).
                let mut nodes = Vec::new();
                let mut s = step;
                while s != u32::MAX {
                    let (n, parent) = steps[s as usize];
                    nodes.push(n);
                    s = parent;
                }
                out.push(Path {
                    nodes,
                    delay: p.key,
                    endpoint: timing.endpoints[p.endpoint as usize].0,
                });
            }
            Some((a, b)) => {
                let suffix = p.suffix + model.delay(aig, p.head);
                for c in [a.node(), b.node()] {
                    heap.push(Partial {
                        key: timing.arrival[c.index()] + suffix,
                        seq,
                        head: c,
                        suffix,
                        parent: step,
                        endpoint: p.endpoint,
                    });
                    seq += 1;
                }
            }
        }
    }
    out
}

/// A maximum fanout-free cone.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Mffc {
    /// The root.
    pub root: AigNode,
    /// AND nodes of the cone (root included), in reverse discovery order.
    pub nodes: Vec<AigNode>,
    /// Boundary nodes feeding the cone, sorted.
    pub leaves: Vec<AigNode>,
}

/// Maximum fanout-free cone of `root`: the AND nodes that would become
/// dangling if `root` were removed (computed by simulated dereferencing,
/// without mutating the graph). `O(|MFFC|)` expected.
#[must_use]
pub fn mffc(aig: &Aig, root: AigNode) -> Mffc {
    let mut remaining: FxHashMap<AigNode, u32> = FxHashMap::default();
    let mut nodes = Vec::new();
    let mut leaves = Vec::new();
    if !aig.is_and(root) {
        return Mffc {
            root,
            nodes,
            leaves: vec![root],
        };
    }
    let mut stack = vec![root];
    while let Some(n) = stack.pop() {
        nodes.push(n);
        for c in [aig.fanin0(n).node(), aig.fanin1(n).node()] {
            let r = remaining.entry(c).or_insert_with(|| aig.refs(c));
            *r -= 1;
            if *r == 0 && aig.is_and(c) {
                stack.push(c);
            }
        }
    }
    let inside: eda_core::hash::FxHashSet<AigNode> = nodes.iter().copied().collect();
    for (&c, &r) in &remaining {
        if !inside.contains(&c) && (r > 0 || !aig.is_and(c)) {
            leaves.push(c);
        }
    }
    leaves.sort_unstable();
    Mffc {
        root,
        nodes,
        leaves,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn chain(n: usize) -> (Aig, Vec<AigLit>) {
        let mut g = Aig::new();
        let ins = g.add_inputs(n);
        let mut acc = ins[0];
        for &x in &ins[1..] {
            acc = g.and(acc, x);
        }
        g.add_output(acc);
        (g, ins)
    }

    #[test]
    fn levels_and_depth_of_chain() {
        let (g, _) = chain(5);
        assert_eq!(depth(&g), 4);
        let rl = reverse_levels(&g);
        assert_eq!(rl[g.inputs()[0].index()], 4);
        assert_eq!(rl[g.inputs()[4].index()], 1);
    }

    #[test]
    fn timing_and_paths() {
        let (mut g, ins) = chain(4);
        let side = g.and(ins[0], !ins[3]);
        g.add_output(side);
        let t = analyze_timing(&g, &DelayModel::Unit, None);
        assert_eq!(t.max_arrival(), 3.0);
        assert_eq!(t.worst_slack(), 0.0);
        let cp = critical_path(&g, &t).unwrap();
        assert_eq!(cp.nodes.len(), 4);
        assert_eq!(cp.delay, 3.0);
        let ks = k_worst_paths(&g, &t, &DelayModel::Unit, 10);
        // Paths: in0->...->o0 (3), in1->...->o0 (3), in2 (2), in3 (1), side x2 (1).
        let delays: Vec<f64> = ks.iter().map(|p| p.delay).collect();
        assert_eq!(delays, vec![3.0, 3.0, 2.0, 1.0, 1.0, 1.0]);
        for p in &ks {
            assert!(!g.is_and(p.nodes[0]));
            assert_eq!(p.nodes.len() as f64 - 1.0, p.delay);
        }
        // Slack of the side node is positive.
        assert!(t.slack(side.node()) > 0.0);
    }

    #[test]
    fn mffc_shared_logic() {
        let mut g = Aig::new();
        let (a, b, c) = (g.add_input(), g.add_input(), g.add_input());
        let ab = g.and(a, b);
        let shared = g.and(b, c);
        let x = g.and(ab, shared);
        g.add_output(x);
        g.add_output(shared);
        let m = mffc(&g, x.node());
        let mut nodes = m.nodes.clone();
        nodes.sort();
        assert_eq!(nodes, vec![ab.node(), x.node()]);
        assert!(m.leaves.contains(&shared.node()));
        assert!(m.leaves.contains(&a.node()));
    }
}
