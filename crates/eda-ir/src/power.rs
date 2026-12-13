//! Signal probabilities, switching activity and a fanout-weighted dynamic
//! power estimate for technology-independent optimisation.
//!
//! * **Probabilistic** activity assumes spatially independent signals
//!   (exact on trees, an approximation with reconvergence; Najm, *A survey
//!   of power estimation techniques in VLSI circuits*, IEEE TVLSI 1994):
//!   `p(a∧b) = p(a)·p(b)` and, for temporally independent inputs,
//!   `α = 2p(1−p)`.
//! * **Simulation** activity counts toggles between consecutive patterns
//!   and captures reconvergence and correlated inputs exactly for the
//!   given stimulus.
//! * Power: `P = Σ_n ½·α_n·C_n·V²·f` with
//!   `C_n = C_wire + C_pin·fanout(n) + C_load·sinks(n)`.

use crate::aig::{Aig, NodeKind};
use crate::analysis::topo_order;
use crate::error::IrError;
use crate::lit::AigNode;
use crate::sim::{Patterns, simulate};
use eda_core::units::{Ff, Ghz, Mw, Volt};

/// Signal probabilities `P(node = 1)` under input independence.
/// `ci_prob(i)` gives the probability of CI `i` (inputs then latches).
/// `O(n)`.
#[must_use]
pub fn signal_probabilities(aig: &Aig, ci_prob: impl Fn(usize) -> f64) -> Vec<f64> {
    let mut p = vec![0.0f64; aig.num_nodes()];
    for (i, &n) in aig.inputs().iter().enumerate() {
        p[n.index()] = ci_prob(i).clamp(0.0, 1.0);
    }
    for (i, l) in aig.latches().iter().enumerate() {
        p[l.node.index()] = ci_prob(aig.num_inputs() + i).clamp(0.0, 1.0);
    }
    for n in topo_order(aig) {
        let (a, b) = (aig.fanin0(n), aig.fanin1(n));
        let pa = if a.is_compl() {
            1.0 - p[a.node().index()]
        } else {
            p[a.node().index()]
        };
        let pb = if b.is_compl() {
            1.0 - p[b.node().index()]
        } else {
            p[b.node().index()]
        };
        p[n.index()] = pa * pb;
    }
    p
}

/// Switching activity `α = 2p(1−p)` (toggles per cycle) from probabilities.
#[must_use]
pub fn activity_from_probabilities(p: &[f64]) -> Vec<f64> {
    p.iter().map(|&x| 2.0 * x * (1.0 - x)).collect()
}

/// Toggle rate per node from simulation, treating pattern `k` and `k+1`
/// as consecutive clock cycles (`64·words − 1` transitions).
///
/// # Errors
/// [`IrError::Shape`] if `patterns` does not match the graph.
pub fn simulated_activity(aig: &Aig, patterns: &Patterns) -> Result<Vec<f64>, IrError> {
    let sim = simulate(aig, patterns)?;
    let words = sim.words();
    let transitions = (64 * words).saturating_sub(1).max(1) as f64;
    Ok((0..aig.num_nodes())
        .map(|i| {
            let n = AigNode::from_raw(i as u32);
            if !aig.is_live(n) || words == 0 {
                return 0.0;
            }
            let mut toggles = 0u64;
            let mut prev_msb = sim.word(n, 0) & 1;
            for w in 0..words {
                let x = sim.word(n, w);
                // Bit k toggles relative to bit k-1 (within the word), plus
                // the boundary with the previous word's last bit.
                let shifted = (x << 1) | prev_msb;
                let mut diff = x ^ shifted;
                if w == 0 {
                    diff &= !1;
                }
                toggles += u64::from(diff.count_ones());
                prev_msb = x >> 63;
            }
            toggles as f64 / transitions
        })
        .collect())
}

/// Electrical parameters for the dynamic power estimate.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct PowerModel {
    /// Supply voltage.
    pub vdd: Volt,
    /// Clock frequency.
    pub freq: Ghz,
    /// Capacitance per fanout pin.
    pub pin_cap: Ff,
    /// Fixed wire capacitance per driven net.
    pub wire_cap: Ff,
    /// Load per sink (output / latch input).
    pub sink_cap: Ff,
}

impl Default for PowerModel {
    /// Representative 130 nm values (sky130hd-like): 1.8 V, 100 MHz,
    /// 2 fF per pin, 1 fF wire, 5 fF per sink.
    fn default() -> Self {
        Self {
            vdd: Volt(1.8),
            freq: Ghz(0.1),
            pin_cap: Ff(2.0),
            wire_cap: Ff(1.0),
            sink_cap: Ff(5.0),
        }
    }
}

/// Result of [`estimate_dynamic_power`].
#[derive(Clone, Debug, PartialEq)]
pub struct PowerReport {
    /// Total switching power.
    pub total: Mw,
    /// Per-node power (indexed by node).
    pub per_node: Vec<Mw>,
}

impl PowerReport {
    /// The `k` highest-power nodes, highest first (ties by index).
    #[must_use]
    pub fn top(&self, k: usize) -> Vec<(AigNode, Mw)> {
        let mut v: Vec<(AigNode, Mw)> = self
            .per_node
            .iter()
            .enumerate()
            .map(|(i, &p)| (AigNode::from_raw(i as u32), p))
            .filter(|(_, p)| p.value() > 0.0)
            .collect();
        v.sort_by(|a, b| b.1.total_cmp(&a.1).then(a.0.cmp(&b.0)));
        v.truncate(k);
        v
    }
}

/// Fanout-weighted dynamic power. `activity` is indexed by node.
/// `O(n)`; the total is a deterministic pairwise sum.
#[must_use]
pub fn estimate_dynamic_power(aig: &Aig, activity: &[f64], model: &PowerModel) -> PowerReport {
    let mut sinks = vec![0u32; aig.num_nodes()];
    aig.for_each_sink(|l| sinks[l.node().index()] += 1);
    let per_node: Vec<Mw> = (0..aig.num_nodes())
        .map(|i| {
            let n = AigNode::from_raw(i as u32);
            if !aig.is_live(n) || aig.kind(n) == NodeKind::Const0 {
                return Mw::ZERO;
            }
            let fanout = aig.fanout_count(n) as f64;
            let load = f64::from(sinks[i]);
            if fanout == 0.0 && load == 0.0 {
                return Mw::ZERO;
            }
            let cap = model.wire_cap + model.pin_cap * fanout + model.sink_cap * load;
            Mw::switching(
                activity.get(i).copied().unwrap_or(0.0),
                cap,
                model.vdd,
                model.freq,
            )
        })
        .collect();
    let values: Vec<f64> = per_node.iter().map(|p| p.value()).collect();
    PowerReport {
        total: Mw(eda_core::par::pairwise_sum(&values)),
        per_node,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn probabilities_of_gates() {
        let mut g = Aig::new();
        let (a, b) = (g.add_input(), g.add_input());
        let x = g.and(a, b);
        let o = g.or(a, b);
        g.add_output(x);
        g.add_output(o);
        let p = signal_probabilities(&g, |_| 0.5);
        assert!((p[x.node().index()] - 0.25).abs() < 1e-12);
        // OR is a complemented AND of complements: node prob 0.25, lit prob 0.75.
        assert!((p[o.node().index()] - 0.25).abs() < 1e-12);
        let act = activity_from_probabilities(&p);
        assert!((act[a.node().index()] - 0.5).abs() < 1e-12);
    }

    #[test]
    fn simulated_activity_matches_probability() {
        let mut g = Aig::new();
        let (a, b) = (g.add_input(), g.add_input());
        let x = g.and(a, b);
        g.add_output(x);
        let pats = Patterns::random_for(&g, 1024, 17);
        let act = simulated_activity(&g, &pats).unwrap();
        // α(AND of independent fair bits) = 2·0.25·0.75 = 0.375.
        assert!(
            (act[x.node().index()] - 0.375).abs() < 0.01,
            "{}",
            act[x.node().index()]
        );
        assert!((act[a.node().index()] - 0.5).abs() < 0.01);
        let rep = estimate_dynamic_power(&g, &act, &PowerModel::default());
        assert!(rep.total.value() > 0.0);
        // x: 0.375·(1 fF wire + 5 fF sink) beats an input: 0.5·(1 fF + 2 fF).
        assert_eq!(rep.top(1)[0].0, x.node());
    }
}
