//! Property tests for strash, replace, compaction, choices and AIGER I/O.
#![allow(clippy::unwrap_used)]
mod common;

use common::{random_aig, random_seq_aig};
use eda_core::DetRng;
use eda_ir::io::{AigerFormat, read_aiger, to_aiger_bytes};
use eda_ir::sim::{Patterns, XPolicy, simulate, simulate_outputs, simulate_sequential};
use eda_ir::{Aig, AigLit, AigNode, StrashConfig};
use proptest::prelude::*;

fn outputs_signature(g: &Aig, words: usize) -> Vec<u64> {
    let p = Patterns::random_for(g, words, 42);
    simulate_outputs(g, &p).unwrap()
}

#[test]
fn strash_identities_and_idempotence() {
    for two_level in [false, true] {
        let mut g = Aig::with_config(StrashConfig { two_level });
        let (a, b) = (g.add_input(), g.add_input());
        assert_eq!(g.and(a, AigLit::FALSE), AigLit::FALSE);
        assert_eq!(g.and(AigLit::FALSE, a), AigLit::FALSE);
        assert_eq!(g.and(a, AigLit::TRUE), a);
        assert_eq!(g.and(a, a), a);
        assert_eq!(g.and(a, !a), AigLit::FALSE);
        let x = g.and(a, b);
        assert_eq!(g.and(b, a), x);
        assert_eq!(g.and(x, x), x);
        assert_eq!(g.or(a, a), a);
        assert_eq!(g.or(a, !a), AigLit::TRUE);
        assert_eq!(g.find_and(a, b), Some(x));
        let n = g.num_ands();
        // Rebuilding the same structure creates nothing new.
        let y = g.and(a, b);
        assert_eq!((y, g.num_ands()), (x, n));
        g.check().unwrap();
    }
}

#[test]
fn compaction_is_idempotent() {
    let mut g = random_aig(3, 12, 300, 8, true);
    g.compact();
    let once = to_aiger_bytes(&g, AigerFormat::Ascii).unwrap();
    g.compact();
    assert_eq!(to_aiger_bytes(&g, AigerFormat::Ascii).unwrap(), once);
}

/// Shannon expansion of a replicated truth table over `leaves[..var]`.
fn shannon(g: &mut Aig, tt: u64, leaves: &[AigLit], var: usize) -> AigLit {
    if var == 0 {
        return if tt & 1 == 1 {
            AigLit::TRUE
        } else {
            AigLit::FALSE
        };
    }
    let v = var - 1;
    let hi = eda_ir::tt::cofactor1(tt, v);
    let lo = eda_ir::tt::cofactor0(tt, v);
    let t = shannon(g, hi, leaves, v);
    let e = shannon(g, lo, leaves, v);
    g.mux(leaves[v], t, e)
}

/// Reference: output words of `g` where node `n` is forced to the value of
/// literal `new` (evaluated in the original graph).
fn reference_with_override(g: &Aig, n: AigNode, new: AigLit, words: usize) -> Vec<u64> {
    let p = Patterns::random_for(g, words, 42);
    let sim = simulate(g, &p).unwrap();
    let mut val: Vec<Vec<u64>> = (0..g.num_nodes())
        .map(|i| {
            let node = AigNode::from_raw(i as u32);
            if g.is_live(node) {
                (0..words).map(|w| sim.word(node, w)).collect()
            } else {
                vec![0; words]
            }
        })
        .collect();
    let newv: Vec<u64> = (0..words).map(|w| sim.lit_word(new, w)).collect();
    val[n.index()] = newv;
    for v in eda_ir::analysis::topo_order(g) {
        if v == n {
            continue;
        }
        let (a, b) = (g.fanin0(v), g.fanin1(v));
        val[v.index()] = (0..words)
            .map(|w| {
                let x = val[a.node().index()][w] ^ if a.is_compl() { u64::MAX } else { 0 };
                let y = val[b.node().index()][w] ^ if b.is_compl() { u64::MAX } else { 0 };
                x & y
            })
            .collect();
    }
    g.outputs()
        .iter()
        .flat_map(|&o| {
            let v = &val[o.node().index()];
            v.iter()
                .map(move |&x| x ^ if o.is_compl() { u64::MAX } else { 0 })
                .collect::<Vec<_>>()
        })
        .collect()
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(64))]

    #[test]
    fn random_graphs_satisfy_invariants(seed in any::<u64>(), two_level in any::<bool>()) {
        let g = random_aig(seed, 8, 200, 6, two_level);
        prop_assert!(g.check().is_ok(), "{:?}", g.check());
    }

    #[test]
    fn compaction_preserves_function(seed in any::<u64>()) {
        let mut g = random_aig(seed, 10, 250, 8, true);
        let before = outputs_signature(&g, 8);
        let ands = g.num_ands();
        let old_outputs: Vec<AigLit> = g.outputs().to_vec();
        let map = g.compact();
        prop_assert!(g.check().is_ok());
        // The remap refers to the final graph even if compaction re-ran.
        for (i, &o) in old_outputs.iter().enumerate() {
            prop_assert_eq!(map.lit(o), Some(g.outputs()[i]));
        }
        prop_assert!(g.num_ands() <= ands);
        prop_assert_eq!(outputs_signature(&g, 8), before);
        prop_assert!(!map.is_empty());
        // Indices are topological after compaction.
        for n in g.and_nodes() {
            prop_assert!(g.fanin0(n).node() < n && g.fanin1(n).node() < n);
        }
    }

    #[test]
    fn replace_matches_reference(seed in any::<u64>(), pick in any::<u64>(), compl in any::<bool>()) {
        let mut g = random_aig(seed, 8, 150, 6, true);
        let ands: Vec<AigNode> = g.and_nodes().collect();
        prop_assume!(!ands.is_empty());
        let mut rng = DetRng::seed_from_u64(pick);
        let old = ands[rng.below_usize(ands.len())];
        // Candidate replacements outside the TFO of `old`.
        let cands: Vec<AigNode> = g.live_nodes().filter(|&c| c != old && !g.in_tfi(old, c)).collect();
        let new = cands[rng.below_usize(cands.len())].lit_with(compl);
        let want = reference_with_override(&g, old, new, 4);
        g.replace(old, new).unwrap();
        prop_assert!(g.check().is_ok(), "{:?}", g.check());
        prop_assert_eq!(outputs_signature(&g, 4), want);
    }

    #[test]
    fn replace_by_equivalent_structure_keeps_function(seed in any::<u64>(), pick in any::<u64>()) {
        // Re-synthesise a node from its truth table over a 4-cut as a
        // Shannon mux tree and substitute it.
        let mut g = random_aig(seed, 6, 120, 6, false);
        let before = outputs_signature(&g, 8);
        let cuts = eda_ir::cuts::enumerate_cuts(&g, &eda_ir::cuts::CutParams { max_leaves: 4, ..Default::default() });
        let ands: Vec<AigNode> = g.and_nodes().collect();
        prop_assume!(!ands.is_empty());
        let mut rng = DetRng::seed_from_u64(pick);
        let old = ands[rng.below_usize(ands.len())];
        let cut = cuts.cuts(old).iter().find(|c| c.size() > 1).copied();
        prop_assume!(cut.is_some());
        let cut = cut.unwrap();
        let leaves: Vec<AigLit> = cut.leaves().map(AigNode::lit).collect();
        let new = shannon(&mut g, cut.truth, &leaves, leaves.len());
        if new.node() != old {
            g.replace(old, new).unwrap();
        }
        prop_assert!(g.check().is_ok(), "{:?}", g.check());
        prop_assert_eq!(outputs_signature(&g, 8), before);
    }

    #[test]
    fn aiger_roundtrip(seed in any::<u64>(), binary in any::<bool>()) {
        let g = random_seq_aig(seed, 6, 3, 120, 5);
        let fmt = if binary { AigerFormat::Binary } else { AigerFormat::Ascii };
        let bytes = to_aiger_bytes(&g, fmt).unwrap();
        let h = read_aiger(&bytes).unwrap();
        prop_assert!(h.check().is_ok());
        prop_assert_eq!(to_aiger_bytes(&h, fmt).unwrap(), bytes.clone());
        // Same sequential behaviour for 8 frames.
        let mut rng = DetRng::seed_from_u64(seed ^ 1);
        let frames: Vec<Vec<u64>> = (0..8).map(|_| (0..6).map(|_| rng.next_u64()).collect()).collect();
        let a = simulate_sequential(&g, &frames, 1, XPolicy::Random(3)).unwrap();
        let b = simulate_sequential(&h, &frames, 1, XPolicy::Random(3)).unwrap();
        prop_assert_eq!(a.outputs, b.outputs);
        // ASCII and binary encode the same graph.
        let other = if binary { AigerFormat::Ascii } else { AigerFormat::Binary };
        let h2 = read_aiger(&to_aiger_bytes(&g, other).unwrap()).unwrap();
        prop_assert_eq!(to_aiger_bytes(&h2, fmt).unwrap(), bytes);
    }

    #[test]
    fn levels_stay_consistent_after_replacements(seed in any::<u64>()) {
        let mut g = random_aig(seed, 8, 200, 6, true);
        let mut rng = DetRng::seed_from_u64(seed);
        for _ in 0..10 {
            let ands: Vec<AigNode> = g.and_nodes().collect();
            if ands.is_empty() { break; }
            let old = ands[rng.below_usize(ands.len())];
            let cands: Vec<AigNode> = g.live_nodes().filter(|&c| c != old && !g.in_tfi(old, c)).collect();
            let new = cands[rng.below_usize(cands.len())].lit_with(rng.next_bool());
            g.replace(old, new).unwrap();
            prop_assert!(g.check().is_ok(), "{:?}", g.check());
        }
        let exact = eda_ir::analysis::levels(&g);
        for n in g.live_nodes() {
            prop_assert!(g.level(n) >= exact[n.index()]);
        }
    }
}

#[test]
fn replace_rejects_cycle_in_random_graph() {
    let mut g = random_aig(77, 6, 100, 4, true);
    let ands: Vec<AigNode> = g.and_nodes().collect();
    let top = *ands.last().unwrap();
    let (a, _) = g.fanins(top).unwrap();
    if g.is_and(a.node()) {
        assert!(g.replace(a.node(), top.lit()).is_err());
    }
    g.check().unwrap();
}
