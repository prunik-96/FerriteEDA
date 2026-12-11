//! Cut truth tables against global simulation; NPN classes of cut functions.
#![allow(clippy::unwrap_used)]
mod common;

use common::random_aig;
use eda_ir::cuts::{CutParams, CutPriority, cone_truth, enumerate_cuts};
use eda_ir::sim::{Patterns, simulate};
use eda_ir::{Aig, AigNode, npn};
use proptest::prelude::*;

fn check_cuts(g: &Aig, params: &CutParams) {
    let cuts = enumerate_cuts(g, params);
    let p = Patterns::random_for(g, 16, 9);
    let sim = simulate(g, &p).unwrap();
    for n in g.and_nodes() {
        let list = cuts.cuts(n);
        assert!(!list.is_empty());
        assert!(list.len() <= params.max_cuts + 1);
        for cut in list {
            assert!(cut.size() <= params.max_leaves);
            let leaves: Vec<AigNode> = cut.leaves().collect();
            assert!(leaves.windows(2).all(|w| w[0] < w[1]));
            // Independent cone evaluation.
            assert_eq!(
                cone_truth(g, n, &leaves),
                Some(cut.truth),
                "cone {n:?} {leaves:?}"
            );
            // Global simulation: f(n)[p] == truth[leaf values at p].
            for pat in 0..(16 * 64) {
                let mut idx = 0usize;
                for (i, &l) in leaves.iter().enumerate() {
                    if sim.bit(l.lit(), pat) {
                        idx |= 1 << i;
                    }
                }
                assert_eq!(sim.bit(n.lit(), pat), cut.truth >> idx & 1 == 1);
            }
        }
    }
}

#[test]
fn cuts_of_multiplier_match_simulation() {
    let mut g = Aig::new();
    let a = g.add_word_input("a", 5);
    let b = g.add_word_input("b", 5);
    let p = g.array_multiplier(&a, &b);
    g.add_word_output("p", &p);
    for priority in [CutPriority::Depth, CutPriority::Size, CutPriority::AreaFlow] {
        check_cuts(
            &g,
            &CutParams {
                priority,
                ..Default::default()
            },
        );
    }
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(24))]
    #[test]
    fn random_cut_truth_tables(seed in any::<u64>(), k in 2usize..=6, c in 1usize..10) {
        let g = random_aig(seed, 7, 120, 5, seed % 2 == 0);
        check_cuts(&g, &CutParams { max_leaves: k, max_cuts: c, truth: true, priority: CutPriority::Depth });
    }
}

#[test]
fn npn_222_classes_and_cut_functions() {
    assert_eq!(npn::class_representatives().len(), 222);
    // Every 4-input cut function of a multiplier canonicalises to a fixed point.
    let mut g = Aig::new();
    let a = g.add_word_input("a", 4);
    let b = g.add_word_input("b", 4);
    let p = g.array_multiplier(&a, &b);
    g.add_word_output("p", &p);
    let cuts = enumerate_cuts(
        &g,
        &CutParams {
            max_leaves: 4,
            ..Default::default()
        },
    );
    let mut classes = std::collections::BTreeSet::new();
    for n in g.and_nodes() {
        for cut in cuts.cuts(n) {
            let c = npn::canonicalize_word(cut.truth);
            assert_eq!(npn::canonicalize(c), c);
            let (c2, t) = npn::canonicalize_with_transform(cut.truth as u16);
            assert_eq!(npn::apply(cut.truth as u16, t), c2);
            classes.insert(c);
        }
    }
    assert!(classes.len() > 3);
}
