//! Cost models: how implementations of a window are compared.
//!
//! Extraction proposes several implementations of each
//! window; every one is rebuilt as a small AIG over the window's leaves
//! (structurally hashed exactly like the final graph) and then judged by a
//! [`CostModel`]. Judging rebuilt AIGs instead of summing per-e-node costs
//! keeps sharing exact (an e-node cost function counts shared logic once
//! per use) and lets a model look at the whole structure, as a learned
//! model (stage 13, `eda-ml`) will.

use eda_ir::{Aig, AigLit};

/// Size and depth of one implementation of a window.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash, Default)]
pub struct Metrics {
    /// AND nodes reachable from the window's output.
    pub ands: u32,
    /// Arrival level of the output, counting each leaf at its level in the
    /// whole graph.
    pub depth: u32,
}

/// One implementation of a window, as a cost model sees it.
#[derive(Clone, Copy, Debug)]
pub struct Candidate<'a> {
    /// The implementation: inputs are the window's leaves in order.
    pub aig: &'a Aig,
    /// Its output.
    pub root: AigLit,
    /// Level of each leaf in the whole graph.
    pub leaf_arrival: &'a [u32],
    /// Size and depth of this implementation.
    pub metrics: Metrics,
    /// Size and depth of the window as it is in the graph.
    pub original: Metrics,
}

/// Ranks implementations of a window; lower is better. A window is
/// replaced only by an implementation strictly cheaper than the original,
/// so extraction never increases the cost of a window.
pub trait CostModel: Sync {
    /// The cost of `c`. `u64::MAX` rejects it.
    fn cost(&self, c: &Candidate<'_>) -> u64;
}

fn key(hi: u32, lo: u32) -> u64 {
    (u64::from(hi) << 32) | u64::from(lo)
}

/// Fewest ANDs, then lowest depth; depth may grow.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
pub struct AreaCost;

impl CostModel for AreaCost {
    fn cost(&self, c: &Candidate<'_>) -> u64 {
        key(c.metrics.ands, c.metrics.depth)
    }
}

/// Lowest depth, then fewest ANDs.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
pub struct DepthThenArea;

impl CostModel for DepthThenArea {
    fn cost(&self, c: &Candidate<'_>) -> u64 {
        key(c.metrics.depth, c.metrics.ands)
    }
}

/// Fewest ANDs, then lowest depth, never deeper than the original window:
/// with every window kept at or below its depth, the depth of the graph
/// cannot grow (the counterpart of level-preserving rewriting in ABC).
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
pub struct AreaKeepDepth;

impl CostModel for AreaKeepDepth {
    fn cost(&self, c: &Candidate<'_>) -> u64 {
        if c.metrics.depth > c.original.depth {
            u64::MAX
        } else {
            key(c.metrics.ands, c.metrics.depth)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn built_in_models_order_candidates() {
        let g = Aig::new();
        let orig = Metrics { ands: 5, depth: 3 };
        let c = |ands, depth| Candidate {
            aig: &g,
            root: AigLit::FALSE,
            leaf_arrival: &[],
            metrics: Metrics { ands, depth },
            original: orig,
        };
        assert!(AreaCost.cost(&c(4, 9)) < AreaCost.cost(&c(5, 1)));
        assert!(DepthThenArea.cost(&c(9, 2)) < DepthThenArea.cost(&c(1, 3)));
        assert_eq!(AreaKeepDepth.cost(&c(1, 4)), u64::MAX);
        assert!(AreaKeepDepth.cost(&c(4, 3)) < AreaKeepDepth.cost(&c(5, 3)));
    }
}
