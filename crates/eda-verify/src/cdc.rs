//! Structural clock- and reset-domain-crossing analysis.
//!
//! * **CDC**: for every latch, the latches in the transitive fanin of its
//!   next-state, enable and reset logic are collected; a source in another
//!   clock domain is a crossing. A crossing is *synchronised* when the
//!   receiving latch samples the source directly (no logic but an optional
//!   inversion) and is itself sampled directly by another latch of its
//!   domain (a two-flop synchroniser, Cummings, SNUG 2008); a direct
//!   crossing without the second stage is a *single-flop* crossing, and one
//!   through combinational logic is *combinational* (glitch-prone).
//!   Logic in one domain that combines several synchronised signals from the
//!   same source domain is reported as *reconvergence* (Kumar et al. 2013).
//! * **RDC**: a latch with an asynchronous reset feeding a latch of the same
//!   clock domain with a different (or no) reset is a reset-domain crossing:
//!   asserting the source reset can corrupt the sink asynchronously.
//!
//! Complexity: `O(L · |cone|)` with per-latch cone traversals.

use eda_core::BitSet;
use eda_ir::{Aig, AigLit, AigNode, ClockDomainId, LatchId, NodeKind, ResetKind};

/// Classification of a clock-domain crossing.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum CrossingKind {
    /// Direct sample followed by at least one more same-domain stage.
    Synchronized {
        /// Synchroniser length (≥ 2).
        stages: usize,
    },
    /// Direct sample without a second stage.
    SingleFlop,
    /// The crossing passes through combinational logic.
    Combinational,
}

/// One clock-domain crossing.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Crossing {
    /// Source latch.
    pub from: LatchId,
    /// Receiving latch.
    pub to: LatchId,
    /// Source domain.
    pub from_domain: ClockDomainId,
    /// Receiving domain.
    pub to_domain: ClockDomainId,
    /// Classification.
    pub kind: CrossingKind,
}

/// Reconvergence of synchronised signals.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Reconvergence {
    /// The latch whose logic combines the signals.
    pub at: LatchId,
    /// Domain of the synchronised signals' source.
    pub source_domain: ClockDomainId,
    /// The synchroniser output latches involved.
    pub synchronizers: Vec<LatchId>,
}

/// A reset-domain crossing.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ResetCrossing {
    /// Latch with an asynchronous reset.
    pub from: LatchId,
    /// Latch with a different or no reset.
    pub to: LatchId,
}

/// Result of [`cdc_analysis`].
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CdcReport {
    /// All crossings, ordered by (receiving latch, source latch).
    pub crossings: Vec<Crossing>,
    /// Reconvergence points.
    pub reconvergence: Vec<Reconvergence>,
    /// Reset-domain crossings.
    pub reset_crossings: Vec<ResetCrossing>,
}

impl CdcReport {
    /// Crossings that are not properly synchronised.
    pub fn violations(&self) -> impl Iterator<Item = &Crossing> {
        self.crossings
            .iter()
            .filter(|c| !matches!(c.kind, CrossingKind::Synchronized { .. }))
    }
}

/// Latches in the combinational fanin of `roots` (stopping at latches).
fn source_latches(aig: &Aig, roots: &[AigLit], seen: &mut BitSet) -> Vec<LatchId> {
    seen.clear();
    let mut out = Vec::new();
    let mut stack: Vec<AigNode> = roots.iter().map(|l| l.node()).collect();
    while let Some(n) = stack.pop() {
        if !seen.insert(n.index()) {
            continue;
        }
        match aig.kind(n) {
            NodeKind::Latch => {
                if let Some(id) = aig.latch_index(n) {
                    out.push(id);
                }
            }
            NodeKind::And => {
                stack.push(aig.fanin0(n).node());
                stack.push(aig.fanin1(n).node());
            }
            _ => {}
        }
    }
    out.sort_unstable();
    out
}

/// Latch directly sampled by `l` (next-state is the latch output, possibly
/// inverted, with no enable/reset logic involved).
fn direct_source(aig: &Aig, l: LatchId) -> Option<LatchId> {
    let latch = aig.latch(l);
    aig.latch_index(latch.next.node())
}

/// Runs CDC and RDC analysis.
#[must_use]
pub fn cdc_analysis(aig: &Aig) -> CdcReport {
    let nl = aig.num_latches();
    let mut seen = BitSet::new(aig.num_nodes());
    let ids: Vec<LatchId> = (0..nl).map(|i| LatchId::from_raw(i as u32)).collect();
    let mut fanin: Vec<Vec<LatchId>> = Vec::with_capacity(nl);
    for &id in &ids {
        let l = aig.latch(id);
        let mut roots = vec![l.next];
        roots.extend(l.enable);
        roots.extend(l.reset.map(|r| r.signal));
        fanin.push(source_latches(aig, &roots, &mut seen));
    }
    // Same-domain direct samplers of each latch (for synchroniser depth).
    let mut samplers: Vec<Vec<LatchId>> = vec![Vec::new(); nl];
    for &id in &ids {
        if let Some(src) = direct_source(aig, id)
            && aig.latch(src).domain == aig.latch(id).domain
        {
            samplers[src.index()].push(id);
        }
    }
    let chain_len = |start: LatchId| {
        let mut len = 1;
        let mut cur = start;
        let mut guard = 0;
        while let Some(&n) = samplers[cur.index()].first() {
            len += 1;
            cur = n;
            guard += 1;
            if guard > nl {
                break;
            }
        }
        len
    };
    let mut report = CdcReport::default();
    let mut sync_source: Vec<Option<ClockDomainId>> = vec![None; nl];
    for &to in &ids {
        let td = aig.latch(to).domain;
        for &from in &fanin[to.index()] {
            let fd = aig.latch(from).domain;
            if fd == td {
                continue;
            }
            let kind = if direct_source(aig, to) == Some(from) {
                let stages = chain_len(to);
                if stages >= 2 {
                    sync_source[to.index()] = Some(fd);
                    CrossingKind::Synchronized { stages }
                } else {
                    CrossingKind::SingleFlop
                }
            } else {
                CrossingKind::Combinational
            };
            report.crossings.push(Crossing {
                from,
                to,
                from_domain: fd,
                to_domain: td,
                kind,
            });
        }
    }
    // Synchroniser outputs: last stage of each synchroniser chain.
    let mut sync_out: Vec<Option<ClockDomainId>> = vec![None; nl];
    for &id in &ids {
        if let Some(d) = sync_source[id.index()] {
            let mut cur = id;
            let mut guard = 0;
            while let Some(&n) = samplers[cur.index()].first() {
                cur = n;
                guard += 1;
                if guard > nl {
                    break;
                }
            }
            sync_out[cur.index()] = Some(d);
        }
    }
    for &at in &ids {
        let mut by_domain: Vec<(ClockDomainId, Vec<LatchId>)> = Vec::new();
        for &src in &fanin[at.index()] {
            if direct_source(aig, at) == Some(src) {
                continue;
            }
            if let Some(d) = sync_out[src.index()] {
                match by_domain.iter_mut().find(|(k, _)| *k == d) {
                    Some((_, v)) => v.push(src),
                    None => by_domain.push((d, vec![src])),
                }
            }
        }
        for (d, v) in by_domain {
            if v.len() > 1 {
                report.reconvergence.push(Reconvergence {
                    at,
                    source_domain: d,
                    synchronizers: v,
                });
            }
        }
    }
    for &to in &ids {
        let tl = aig.latch(to);
        for &from in &fanin[to.index()] {
            let fl = aig.latch(from);
            if fl.domain != tl.domain {
                continue;
            }
            if let Some(r) = fl.reset
                && r.kind == ResetKind::Async
                && tl.reset.map(|x| x.signal) != Some(r.signal)
            {
                report.reset_crossings.push(ResetCrossing { from, to });
            }
        }
    }
    report
}

#[cfg(test)]
mod tests {
    use super::*;
    use eda_ir::{ClockEdge, LatchInit, Reset};

    #[test]
    fn classifies_crossings() {
        let mut g = Aig::new();
        let fast = ClockDomainId::from_raw(0);
        let slow = g.add_clock_domain("slow", ClockEdge::Rising);
        let d = g.add_input();
        // Source register in the fast domain.
        let (src, q) = g.add_latch_in(LatchInit::Zero, fast);
        g.set_latch_next(src, d);
        // Proper 2-flop synchroniser into the slow domain.
        let (s1, q1) = g.add_latch_in(LatchInit::Zero, slow);
        g.set_latch_next(s1, q);
        let (s2, q2) = g.add_latch_in(LatchInit::Zero, slow);
        g.set_latch_next(s2, q1);
        // Single-flop crossing.
        let (sf, _) = g.add_latch_in(LatchInit::Zero, slow);
        g.set_latch_next(sf, !q);
        // Combinational crossing.
        let (cb, _) = g.add_latch_in(LatchInit::Zero, slow);
        let x = g.and(q, d);
        g.set_latch_next(cb, x);
        // Second synchroniser and reconvergence of both in the slow domain.
        let (src2, q_b) = g.add_latch_in(LatchInit::Zero, fast);
        g.set_latch_next(src2, !d);
        let (t1, qt1) = g.add_latch_in(LatchInit::Zero, slow);
        g.set_latch_next(t1, q_b);
        let (t2, qt2) = g.add_latch_in(LatchInit::Zero, slow);
        g.set_latch_next(t2, qt1);
        let (rc, _) = g.add_latch_in(LatchInit::Zero, slow);
        let y = g.xor(q2, qt2);
        g.set_latch_next(rc, y);
        // RDC: async-reset register feeding an unreset one.
        let rst = g.add_input();
        let (ra, qa) = g.add_latch_in(LatchInit::Zero, fast);
        g.set_latch_next(ra, d);
        g.set_latch_reset(
            ra,
            Some(Reset {
                signal: rst,
                kind: ResetKind::Async,
                value: false,
            }),
        );
        let (rb, _) = g.add_latch_in(LatchInit::Zero, fast);
        g.set_latch_next(rb, qa);

        let r = cdc_analysis(&g);
        let kind = |to: LatchId| r.crossings.iter().find(|c| c.to == to).map(|c| c.kind);
        assert_eq!(kind(s1), Some(CrossingKind::Synchronized { stages: 2 }));
        assert_eq!(kind(sf), Some(CrossingKind::SingleFlop));
        assert_eq!(kind(cb), Some(CrossingKind::Combinational));
        assert_eq!(kind(t1), Some(CrossingKind::Synchronized { stages: 2 }));
        assert_eq!(kind(s2), None, "same-domain stage is not a crossing");
        assert_eq!(r.violations().count(), 2);
        assert_eq!(r.reconvergence.len(), 1);
        assert_eq!(r.reconvergence[0].at, rc);
        assert_eq!(r.reset_crossings, vec![ResetCrossing { from: ra, to: rb }]);
    }
}
