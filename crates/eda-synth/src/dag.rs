//! Shared machinery of the DAG-aware passes: MFFC sizes above a cut,
//! in-place evaluation of a candidate structure against the structural
//! hash table, required levels, and building.
//!
//! A candidate is a gate list over `k` inputs: literal `2 · node +
//! complement`, node 0 = constant false, nodes `1..=k` = inputs, node
//! `k + 1 + g` = gate `g` (gates in topological order).
//!
//! Source: DAG-aware gain accounting of Mishchenko, Chatterjee, Brayton,
//! DAC 2006 (ABC `Dar_LibEval`, `Dec_GraphToNetworkCount`).

use eda_ir::{Aig, AigLit, AigNode, analysis};

/// Scratch state for MFFC sizes and candidate evaluation (buffers reused
/// across calls).
#[derive(Default)]
pub(crate) struct Scratch {
    /// Temporary reference decrements, valid where `stamp == epoch`.
    deref: Vec<u32>,
    stamp: Vec<u32>,
    /// Nodes of the current MFFC (`mark == epoch`).
    mark: Vec<u32>,
    epoch: u32,
    stack: Vec<AigNode>,
    /// Per candidate node of [`evaluate`]: existing literal and level.
    lit: Vec<Option<AigLit>>,
    level: Vec<u32>,
}

impl Scratch {
    pub(crate) fn new() -> Self {
        Self::default()
    }

    /// Size of the MFFC of AND node `root` above `leaves` (the root
    /// included); marks its nodes for [`Self::in_mffc`]. `O(|MFFC|)`.
    pub(crate) fn mffc(&mut self, aig: &Aig, root: AigNode, leaves: &[AigNode]) -> usize {
        let n = aig.num_nodes();
        if self.deref.len() < n {
            self.deref.resize(n, 0);
            self.stamp.resize(n, 0);
            self.mark.resize(n, 0);
        }
        self.epoch = self.epoch.wrapping_add(1);
        if self.epoch == 0 {
            self.stamp.fill(0);
            self.mark.fill(0);
            self.epoch = 1;
        }
        let e = self.epoch;
        let mut count = 0;
        let mut stack = std::mem::take(&mut self.stack);
        stack.clear();
        stack.push(root);
        self.mark[root.index()] = e;
        while let Some(m) = stack.pop() {
            count += 1;
            for f in [aig.fanin0(m), aig.fanin1(m)] {
                let x = f.node();
                if !aig.is_and(x) || leaves.contains(&x) {
                    continue;
                }
                let i = x.index();
                if self.stamp[i] != e {
                    self.stamp[i] = e;
                    self.deref[i] = 0;
                }
                self.deref[i] += 1;
                if self.deref[i] == aig.refs(x) {
                    self.mark[i] = e;
                    stack.push(x);
                }
            }
        }
        self.stack = stack;
        count
    }

    /// `n` is in the MFFC computed last.
    pub(crate) fn in_mffc(&self, n: AigNode) -> bool {
        self.mark.get(n.index()) == Some(&self.epoch)
    }
}

/// Required levels: `depth − reverse level`, for nodes existing when it
/// is computed (later nodes: unconstrained).
pub(crate) struct Required {
    depth: u32,
    rev: Vec<u32>,
}

impl Required {
    pub(crate) fn new(aig: &Aig) -> Self {
        Self {
            depth: analysis::depth(aig),
            rev: analysis::reverse_levels(aig),
        }
    }

    pub(crate) fn of(&self, n: AigNode) -> u32 {
        self.rev
            .get(n.index())
            .map_or(u32::MAX, |&r| self.depth.saturating_sub(r))
    }
}

/// Gates the candidate would add over `inputs` (existing gates outside the
/// current MFFC are free) and its output level; `None` if it would reuse
/// `root` or add more than `limit` gates. `O(gates)` hash lookups.
pub(crate) fn evaluate<L: Copy + Into<u32>>(
    aig: &Aig,
    scratch: &mut Scratch,
    gates: &[[L; 2]],
    output: L,
    inputs: &[AigLit],
    root: AigNode,
    limit: usize,
) -> Option<(usize, u32)> {
    // Per candidate node: the existing literal, if any, and the level.
    let (mut lit, mut level) = (
        std::mem::take(&mut scratch.lit),
        std::mem::take(&mut scratch.level),
    );
    lit.clear();
    level.clear();
    let r = evaluate_into(
        aig, scratch, gates, output, inputs, root, limit, &mut lit, &mut level,
    );
    scratch.lit = lit;
    scratch.level = level;
    r
}

#[allow(clippy::too_many_arguments)]
fn evaluate_into<L: Copy + Into<u32>>(
    aig: &Aig,
    scratch: &Scratch,
    gates: &[[L; 2]],
    output: L,
    inputs: &[AigLit],
    root: AigNode,
    limit: usize,
    lit: &mut Vec<Option<AigLit>>,
    level: &mut Vec<u32>,
) -> Option<(usize, u32)> {
    lit.push(Some(AigLit::FALSE));
    level.push(0);
    for &l in inputs {
        lit.push(Some(l));
        level.push(aig.level(l.node()));
    }
    let mut added = 0usize;
    for f in gates {
        let get = |x: L| {
            let x: u32 = x.into();
            let k = (x >> 1) as usize;
            (lit[k].map(|l| l ^ (x & 1 == 1)), level[k])
        };
        let ((a, la), (b, lb)) = (get(f[0]), get(f[1]));
        let found = match (a, b) {
            (Some(a), Some(b)) => aig.find_and(a, b),
            _ => None,
        };
        match found {
            Some(l) if l.node() == root => return None,
            Some(l) => {
                lit.push(Some(l));
                level.push(aig.level(l.node()));
                if scratch.in_mffc(l.node()) {
                    added += 1;
                }
            }
            None => {
                added += 1;
                lit.push(None);
                level.push(1 + la.max(lb));
            }
        }
        if added > limit {
            return None;
        }
    }
    let o: u32 = output.into();
    let k = (o >> 1) as usize;
    if lit[k].is_some_and(|l| l.node() == root) {
        return None;
    }
    Some((added, level[k]))
}

/// Builds the candidate over `inputs` with structural hashing; returns the
/// output literal. `O(gates)`.
pub(crate) fn build<L: Copy + Into<u32>>(
    aig: &mut Aig,
    gates: &[[L; 2]],
    output: L,
    inputs: &[AigLit],
) -> AigLit {
    let mut lit: Vec<AigLit> = Vec::with_capacity(1 + inputs.len() + gates.len());
    lit.push(AigLit::FALSE);
    lit.extend_from_slice(inputs);
    let get = |lit: &[AigLit], x: L| {
        let x: u32 = x.into();
        lit[(x >> 1) as usize] ^ (x & 1 == 1)
    };
    for f in gates {
        let (a, b) = (get(&lit, f[0]), get(&lit, f[1]));
        let l = aig.and(a, b);
        lit.push(l);
    }
    get(&lit, output)
}
