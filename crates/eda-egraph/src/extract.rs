//! Extraction: choosing one e-node per e-class, and rebuilding the choice as
//! an AIG over the window's leaves.
//!
//! Two strategies propose implementations; [`crate::cost`] then compares
//! the rebuilt AIGs exactly.
//!
//! * [`knuth`] with [`DepthProxy`] or [`AreaProxy`]: optimal for tree
//!   costs. E-classes are finalised in order of increasing cost, an e-node
//!   becoming available once all its children are final — Knuth's
//!   generalisation of Dijkstra's algorithm to superior functions (Knuth,
//!   *A generalization of Dijkstra's algorithm*, IPL 1977), the bottom-up
//!   extraction of egg (Willsey et al., *egg: Fast and extensible equality
//!   saturation*, POPL 2021) without its fixpoint iterations. The result is
//!   acyclic by construction. `O(E log E)` for `E` e-nodes.
//! * [`AreaProxy::randomized`]: the same with seeded noise on the e-node
//!   weights, a cheap way to sample further candidates (the pool
//!   extraction of E-Syn: Chen et al., *E-Syn: E-graph rewriting with
//!   technology-aware cost functions for logic synthesis*, DAC 2024).
//!
//! A selection names one e-node per e-class, so a rebuilt candidate builds
//! every e-class it uses once: logic is shared whatever the proxy, which
//! only misjudges how much sharing is worth. A greedy DAG extraction (sets
//! of used e-classes per e-class, as in the extraction-gym benchmark) was
//! the only best candidate in 1 of 3,668 improved EPFL windows while taking
//! 15 % of the run time, so it is not used (ADR-016).

use crate::cost::Metrics;
use crate::lang::{BoolLang, Leaf, Signal};
use crate::tt::TtAnalysis;
use crate::window::Window;
use eda_core::DetRng;
use eda_core::hash::FxHashMap;
use eda_ir::{Aig, AigLit, AigNode, NodeKind};
use egg::{EGraph, Id, Language};
use std::cmp::Reverse;
use std::collections::BinaryHeap;

/// "No e-node selected."
pub(crate) const NONE: u32 = u32::MAX;

/// Dense view of a rebuilt e-graph: e-classes and e-nodes numbered from 0
/// (e-classes in increasing id order, e-nodes in egg's order within each).
pub(crate) struct Index {
    class_of_id: FxHashMap<Id, u32>,
    node_op: Vec<BoolLang>,
    node_class: Vec<u32>,
    kid_start: Vec<u32>,
    kids: Vec<u32>,
    distinct: Vec<u8>,
    parent_start: Vec<u32>,
    parents: Vec<u32>,
}

impl Index {
    /// `O(E)`. The e-graph must be rebuilt (canonical children).
    pub(crate) fn new(eg: &EGraph<BoolLang, TtAnalysis>) -> Self {
        let mut ids: Vec<Id> = eg.classes().map(|c| c.id).collect();
        ids.sort_unstable();
        let class_of_id: FxHashMap<Id, u32> = ids
            .iter()
            .enumerate()
            .map(|(i, &id)| (id, i as u32))
            .collect();
        let mut ix = Self {
            class_of_id,
            node_op: Vec::new(),
            node_class: Vec::new(),
            kid_start: vec![0],
            kids: Vec::new(),
            distinct: Vec::new(),
            parent_start: Vec::new(),
            parents: Vec::new(),
        };
        for (c, &id) in ids.iter().enumerate() {
            for n in &eg[id].nodes {
                let first = ix.kids.len();
                for &k in n.children() {
                    ix.kids.push(ix.class_of_id[&eg.find(k)]);
                }
                let ks = &ix.kids[first..];
                let distinct = (0..ks.len()).filter(|&i| !ks[..i].contains(&ks[i])).count();
                ix.distinct.push(distinct as u8);
                ix.kid_start.push(ix.kids.len() as u32);
                ix.node_op.push(n.clone());
                ix.node_class.push(c as u32);
            }
        }
        // Parents: each e-node once per distinct child e-class.
        let nc = ids.len();
        let mut count = vec![0u32; nc + 1];
        for n in 0..ix.node_op.len() {
            let ks = ix.kids(n as u32);
            for (i, &k) in ks.iter().enumerate() {
                if !ks[..i].contains(&k) {
                    count[k as usize + 1] += 1;
                }
            }
        }
        for c in 0..nc {
            count[c + 1] += count[c];
        }
        let mut fill = count.clone();
        ix.parents = vec![0; count[nc] as usize];
        for n in 0..ix.node_op.len() {
            let ks = &ix.kids[ix.kid_start[n] as usize..ix.kid_start[n + 1] as usize];
            for (i, &k) in ks.iter().enumerate() {
                if !ks[..i].contains(&k) {
                    ix.parents[fill[k as usize] as usize] = n as u32;
                    fill[k as usize] += 1;
                }
            }
        }
        ix.parent_start = count;
        ix
    }

    pub(crate) fn num_classes(&self) -> usize {
        self.parent_start.len() - 1
    }

    pub(crate) fn num_nodes(&self) -> usize {
        self.node_op.len()
    }

    /// Dense index of e-class `id` (canonical or not).
    pub(crate) fn class(&self, eg: &EGraph<BoolLang, TtAnalysis>, id: Id) -> u32 {
        self.class_of_id[&eg.find(id)]
    }

    fn kids(&self, n: u32) -> &[u32] {
        let n = n as usize;
        &self.kids[self.kid_start[n] as usize..self.kid_start[n + 1] as usize]
    }

    fn parents(&self, c: u32) -> &[u32] {
        let c = c as usize;
        &self.parents[self.parent_start[c] as usize..self.parent_start[c + 1] as usize]
    }
}

/// The inputs of a window's implementations: its `leaves` cut leaves, then
/// its shared signals; `arrival[i]` is the level of input `i`.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Inputs<'a> {
    pub(crate) arrival: &'a [u32],
    pub(crate) leaves: usize,
}

impl Inputs<'_> {
    /// The input an e-node stands for, if it is a leaf or a signal.
    fn of(self, op: &BoolLang) -> Option<usize> {
        let i = match op {
            BoolLang::Var(Leaf(i)) if (*i as usize) < self.leaves => *i as usize,
            BoolLang::Sig(Signal(j)) => self.leaves + *j as usize,
            _ => return None,
        };
        (i < self.arrival.len()).then_some(i)
    }
}

/// Depth of an operator's output from its operands' depths, matching the
/// structures [`build`] creates (MAJ with its latest input in the shallow
/// position).
fn op_depth(op: &BoolLang, kids: &[u32], inputs: Inputs<'_>) -> u32 {
    match op {
        BoolLang::Var(_) | BoolLang::Sig(_) => inputs.of(op).map_or(0, |i| inputs.arrival[i]),
        BoolLang::Const(_) => 0,
        BoolLang::Not(_) => kids[0],
        BoolLang::And(_) | BoolLang::Or(_) => kids[0].max(kids[1]) + 1,
        BoolLang::Xor(_) => kids[0].max(kids[1]) + 2,
        BoolLang::Mux(_) => kids[0].max(kids[1]).max(kids[2]) + 2,
        BoolLang::Maj(_) => {
            let mut d = [kids[0], kids[1], kids[2]];
            d.sort_unstable();
            (d[1] + 3).max(d[2] + 2)
        }
    }
}

/// A cost proxy for [`knuth`]: must be monotone and superior (an e-node
/// costs at least as much as each child).
pub(crate) trait Proxy {
    type C: Copy + Ord + Default;
    fn eval(&self, node: u32, op: &BoolLang, kids: &[Self::C]) -> Self::C;
}

/// (depth, tree size): depth-optimal, smaller trees among equally deep.
pub(crate) struct DepthProxy<'a> {
    pub(crate) inputs: Inputs<'a>,
}

impl Proxy for DepthProxy<'_> {
    type C = (u32, u32);

    fn eval(&self, _node: u32, op: &BoolLang, kids: &[(u32, u32)]) -> (u32, u32) {
        let mut d = [0u32; 3];
        let mut size = op.and_cost();
        for (i, k) in kids.iter().enumerate() {
            d[i] = k.0;
            size = size.saturating_add(k.1);
        }
        (op_depth(op, &d[..kids.len()], self.inputs), size)
    }
}

/// (weighted tree size, depth): area-optimal for trees; with
/// [`AreaProxy::randomized`] the weights carry seeded noise.
pub(crate) struct AreaProxy<'a> {
    inputs: Inputs<'a>,
    noise: Vec<u32>,
}

impl<'a> AreaProxy<'a> {
    pub(crate) fn new(inputs: Inputs<'a>) -> Self {
        Self {
            inputs,
            noise: Vec::new(),
        }
    }

    /// Weights `16 · ANDs + noise`, noise uniform in `0..12` per e-node.
    pub(crate) fn randomized(inputs: Inputs<'a>, nodes: usize, rng: &mut DetRng) -> Self {
        Self {
            inputs,
            noise: (0..nodes).map(|_| rng.below(12) as u32).collect(),
        }
    }
}

impl Proxy for AreaProxy<'_> {
    type C = (u32, u32);

    fn eval(&self, node: u32, op: &BoolLang, kids: &[(u32, u32)]) -> (u32, u32) {
        let mut d = [0u32; 3];
        let mut size = 16 * op.and_cost() + self.noise.get(node as usize).copied().unwrap_or(0);
        for (i, k) in kids.iter().enumerate() {
            d[i] = k.1;
            size = size.saturating_add(k.0);
        }
        (size, op_depth(op, &d[..kids.len()], self.inputs))
    }
}

/// Knuth/Dijkstra extraction: the selected e-node of every e-class
/// reachable bottom-up from the leaves ([`NONE`] for the others).
pub(crate) fn knuth<P: Proxy>(ix: &Index, p: &P) -> Vec<u32> {
    let nc = ix.num_classes();
    let mut pending: Vec<u8> = ix.distinct.clone();
    let mut cost: Vec<P::C> = vec![P::C::default(); nc];
    let mut sel = vec![NONE; nc];
    let mut heap = BinaryHeap::new();
    for (n, _) in pending.iter().enumerate().filter(|&(_, &k)| k == 0) {
        let c = p.eval(n as u32, &ix.node_op[n], &[]);
        heap.push(Reverse((c, ix.node_class[n], n as u32)));
    }
    while let Some(Reverse((c, cls, n))) = heap.pop() {
        if sel[cls as usize] != NONE {
            continue;
        }
        sel[cls as usize] = n;
        cost[cls as usize] = c;
        for &q in ix.parents(cls) {
            pending[q as usize] -= 1;
            let qc = ix.node_class[q as usize];
            if pending[q as usize] == 0 && sel[qc as usize] == NONE {
                let ks = ix.kids(q);
                let mut buf = [P::C::default(); 3];
                for (i, &k) in ks.iter().enumerate() {
                    buf[i] = cost[k as usize];
                }
                let c = p.eval(q, &ix.node_op[q as usize], &buf[..ks.len()]);
                heap.push(Reverse((c, qc, q)));
            }
        }
    }
    sel
}

/// An implementation rebuilt as an AIG whose inputs are the window's leaves
/// and whose single output is the window's output.
#[derive(Debug)]
pub(crate) struct Built {
    pub(crate) aig: Aig,
    pub(crate) root: AigLit,
    pub(crate) metrics: Metrics,
}

/// Arrival levels of the scratch graph's nodes created since the last call.
fn sync_arrival(g: &Aig, arr: &mut Vec<u32>) {
    for i in arr.len()..g.num_nodes() {
        let n = AigNode::from_raw(i as u32);
        let a = if g.kind(n) == NodeKind::And {
            let (x, y) = (g.fanin0(n), g.fanin1(n));
            arr[x.node().index()].max(arr[y.node().index()]) + 1
        } else {
            0
        };
        arr.push(a);
    }
}

/// An empty implementation graph: one input per window input.
fn scratch(arrival: &[u32]) -> (Aig, Vec<AigLit>, Vec<u32>) {
    let mut g = Aig::new();
    let inputs: Vec<AigLit> = arrival.iter().map(|_| g.add_input()).collect();
    let mut arr = vec![0u32; g.num_nodes()];
    for (l, &a) in inputs.iter().zip(arrival) {
        arr[l.node().index()] = a;
    }
    (g, inputs, arr)
}

/// Copies the cone of `root` in `src` into `dst`, input `i` of `src`
/// becoming `inputs[i]`; returns the copy of `root`.
pub(crate) fn copy_into(dst: &mut Aig, src: &Aig, root: AigLit, inputs: &[AigLit]) -> AigLit {
    let mut map = vec![AigLit::INVALID; src.num_nodes()];
    map[0] = AigLit::FALSE;
    for (&n, &l) in src.inputs().iter().zip(inputs) {
        map[n.index()] = l;
    }
    for n in src.dfs_post_order(&[root.node()]) {
        let (x, y) = (src.fanin0(n), src.fanin1(n));
        let a = map[x.node().index()] ^ x.is_compl();
        let b = map[y.node().index()] ^ y.is_compl();
        map[n.index()] = dst.and(a, b);
    }
    map[root.node().index()] ^ root.is_compl()
}

fn finish(mut g: Aig, root: AigLit, arr: &[u32]) -> Built {
    let ands = if g.is_and(root.node()) {
        g.dfs_post_order(&[root.node()]).len() as u32
    } else {
        0
    };
    let depth = arr[root.node().index()];
    g.add_output(root);
    Built {
        aig: g,
        root,
        metrics: Metrics { ands, depth },
    }
}

/// Rebuilds the selection rooted at e-class `root` with structural hashing.
/// `None` if the selection is incomplete or cyclic below `root`, or uses a
/// leaf or signal the window does not have.
pub(crate) fn build(ix: &Index, sel: &[u32], root: u32, ins: Inputs<'_>) -> Option<Built> {
    let (mut g, inputs, mut arr) = scratch(ins.arrival);
    let nc = ix.num_classes();
    let mut lit = vec![AigLit::INVALID; nc];
    let mut state = vec![0u8; nc]; // 0 new, 1 on the DFS path, 2 built
    let mut stack = vec![(root, false)];
    while let Some((c, expanded)) = stack.pop() {
        let n = sel[c as usize];
        if expanded {
            let ks = ix.kids(n);
            let k = |i: usize| lit[ks[i] as usize];
            let op = &ix.node_op[n as usize];
            let l = match op {
                BoolLang::Var(_) | BoolLang::Sig(_) => inputs[ins.of(op)?],
                BoolLang::Const(b) => {
                    if *b {
                        AigLit::TRUE
                    } else {
                        AigLit::FALSE
                    }
                }
                BoolLang::Not(_) => !k(0),
                BoolLang::And(_) => g.and(k(0), k(1)),
                BoolLang::Or(_) => g.or(k(0), k(1)),
                BoolLang::Xor(_) => g.xor(k(0), k(1)),
                BoolLang::Mux(_) => g.mux(k(0), k(1), k(2)),
                BoolLang::Maj(_) => {
                    let mut v = [k(0), k(1), k(2)];
                    v.sort_by_key(|l| arr[l.node().index()]);
                    g.maj(v[0], v[1], v[2])
                }
            };
            sync_arrival(&g, &mut arr);
            lit[c as usize] = l;
            state[c as usize] = 2;
            continue;
        }
        match state[c as usize] {
            2 => continue,
            1 => return None,
            _ => {}
        }
        if n == NONE {
            return None;
        }
        state[c as usize] = 1;
        stack.push((c, true));
        for &k in ix.kids(n) {
            match state[k as usize] {
                0 => stack.push((k, false)),
                1 => return None,
                _ => {}
            }
        }
    }
    let r = lit[root as usize];
    Some(finish(g, r, &arr))
}

/// The window's interior as it is in `aig`, rebuilt over the window's
/// inputs (leaves, then shared nodes).
pub(crate) fn window_aig(aig: &Aig, w: &Window, arrival: &[u32]) -> Built {
    let (mut g, inputs, mut arr) = scratch(arrival);
    let mut map: FxHashMap<AigNode, AigLit> = w
        .leaves
        .iter()
        .chain(&w.shared)
        .copied()
        .zip(inputs)
        .collect();
    for &n in &w.interior {
        let (a, b) = (aig.fanin0(n), aig.fanin1(n));
        let la = map[&a.node()] ^ a.is_compl();
        let lb = map[&b.node()] ^ b.is_compl();
        let l = g.and(la, lb);
        map.insert(n, l);
    }
    sync_arrival(&g, &mut arr);
    let r = map[&w.root];
    finish(g, r, &arr)
}

/// A graph over the window's leaves only, containing its shared nodes;
/// returns it with the literals of the window's inputs (the leaves, then
/// the shared nodes) and the node map.
fn cone_base(aig: &Aig, w: &Window) -> (Aig, Vec<AigLit>, FxHashMap<AigNode, AigLit>) {
    let mut g = Aig::new();
    let mut map: FxHashMap<AigNode, AigLit> = FxHashMap::default();
    let mut inputs = Vec::with_capacity(w.leaves.len() + w.shared.len());
    for &l in &w.leaves {
        let x = g.add_input();
        map.insert(l, x);
        inputs.push(x);
    }
    for &n in w.shared.iter().chain(&w.interior) {
        let (a, b) = (aig.fanin0(n), aig.fanin1(n));
        let la = map[&a.node()] ^ a.is_compl();
        let lb = map[&b.node()] ^ b.is_compl();
        let l = g.and(la, lb);
        map.insert(n, l);
    }
    for &n in &w.shared {
        inputs.push(map[&n]);
    }
    (g, inputs, map)
}

/// The window's cone over its leaves, with the root as the only output:
/// the reference function of the window.
pub(crate) fn cone_aig(aig: &Aig, w: &Window) -> Aig {
    let (mut g, _, map) = cone_base(aig, w);
    g.add_output(map[&w.root]);
    g
}

/// An implementation composed with the window's shared nodes, over the
/// leaves only, comparable with [`cone_aig`].
pub(crate) fn compose(aig: &Aig, w: &Window, b: &Built) -> Aig {
    let (mut g, inputs, _) = cone_base(aig, w);
    let r = copy_into(&mut g, &b.aig, b.root, &inputs);
    g.add_output(r);
    g
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use egg::RecExpr;

    fn egraph(exprs: &[&str], vars: u32) -> (EGraph<BoolLang, TtAnalysis>, Vec<Id>) {
        let mut eg = EGraph::new(TtAnalysis::new(vars, true));
        let ids = exprs
            .iter()
            .map(|e| eg.add_expr(&e.parse::<RecExpr<BoolLang>>().unwrap()))
            .collect();
        eg.rebuild();
        (eg, ids)
    }

    #[test]
    fn depth_extraction_prefers_balanced_trees() {
        // Two equivalent forms of x0&x1&x2&x3; x3 arrives late.
        let (eg, ids) = egraph(&["(& (& (& x0 x1) x2) x3)", "(& (& x0 x1) (& x2 x3))"], 4);
        assert_eq!(eg.find(ids[0]), eg.find(ids[1]));
        let ix = Index::new(&eg);
        let root = ix.class(&eg, ids[0]);
        let arrival = [0, 0, 0, 5];
        let ins = Inputs {
            arrival: &arrival,
            leaves: 4,
        };
        let sel = knuth(&ix, &DepthProxy { inputs: ins });
        let b = build(&ix, &sel, root, ins).unwrap();
        // The chain puts x3 last: depth 6; the balanced tree gives 7.
        assert_eq!(b.metrics, Metrics { ands: 3, depth: 6 });
        let ins = Inputs {
            arrival: &[0; 4],
            leaves: 4,
        };
        let sel = knuth(&ix, &DepthProxy { inputs: ins });
        let b = build(&ix, &sel, root, ins).unwrap();
        assert_eq!(b.metrics, Metrics { ands: 3, depth: 2 });
    }

    #[test]
    fn area_extractions_find_the_factored_form() {
        // x0&x1 | x0&x2  ==  x0 & (x1|x2)
        let (eg, ids) = egraph(&["(| (& x0 x1) (& x0 x2))", "(& x0 (| x1 x2))"], 3);
        let ix = Index::new(&eg);
        let root = ix.class(&eg, ids[0]);
        let ins = Inputs {
            arrival: &[0; 3],
            leaves: 3,
        };
        for sel in [
            knuth(&ix, &AreaProxy::new(ins)),
            knuth(
                &ix,
                &AreaProxy::randomized(ins, ix.num_nodes(), &mut DetRng::seed_from_u64(7)),
            ),
        ] {
            let b = build(&ix, &sel, root, ins).unwrap();
            assert_eq!(b.metrics.ands, 2);
        }
    }

    #[test]
    fn selections_share_e_classes() {
        // (x0&x1)&x2 | (x0&x1)&x3: tree cost 5, but x0&x1 is one e-class,
        // built once.
        let (eg, ids) = egraph(&["(| (& (& x0 x1) x2) (& (& x0 x1) x3))"], 4);
        let ix = Index::new(&eg);
        let root = ix.class(&eg, ids[0]);
        let ins = Inputs {
            arrival: &[0; 4],
            leaves: 4,
        };
        let sel = knuth(&ix, &AreaProxy::new(ins));
        let b = build(&ix, &sel, root, ins).unwrap();
        assert_eq!(b.metrics.ands, 4);
    }

    #[test]
    fn incomplete_or_cyclic_selections_are_refused() {
        let (eg, ids) = egraph(&["(& x0 x1)"], 2);
        let ix = Index::new(&eg);
        let root = ix.class(&eg, ids[0]);
        let ins = Inputs {
            arrival: &[0, 0],
            leaves: 2,
        };
        assert!(build(&ix, &vec![NONE; ix.num_classes()], root, ins).is_none());
        // Select, in x0's class, the e-node !(!x0) after adding it: a cycle.
        let mut eg = eg;
        let x0 = eg.add(BoolLang::Var(Leaf(0)));
        let n1 = eg.add(BoolLang::Not(x0));
        let n2 = eg.add(BoolLang::Not(n1));
        eg.rebuild();
        assert_eq!(eg.find(n2), eg.find(x0));
        let ix = Index::new(&eg);
        let mut sel = knuth(&ix, &DepthProxy { inputs: ins });
        let cx = ix.class(&eg, x0);
        let not_not = (0..ix.num_nodes() as u32)
            .find(|&n| {
                ix.node_class[n as usize] == cx
                    && matches!(ix.node_op[n as usize], BoolLang::Not(_))
            })
            .unwrap();
        sel[cx as usize] = not_not;
        assert!(build(&ix, &sel, cx, ins).is_none());
    }
}
