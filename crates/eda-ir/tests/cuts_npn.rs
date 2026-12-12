//! Cut truth tables against exhaustive simulation; NPN classes of cut functions.
#![allow(clippy::unwrap_used, clippy::expect_used)]
mod common;

use common::random_aig;
use eda_ir::cuts::{CutParams, CutPriority, cone_truth, enumerate_cuts};
use eda_ir::sim::{Patterns, simulate};
use eda_ir::{Aig, AigNode, npn, tt};
use proptest::prelude::*;

/// All `2^n` assignments of the `n ≤ 16` combinational inputs as patterns
/// (pattern `p` sets CI `i` to bit `i` of `p`).
fn exhaustive_patterns(g: &Aig) -> Patterns {
    let cis = g.num_inputs() + g.num_latches();
    assert!(cis <= 16);
    let words = (1usize << cis).div_ceil(64);
    let mut p = Patterns::zeros(cis, words);
    for i in 0..cis {
        for (w, word) in p.ci_words_mut(i).iter_mut().enumerate() {
            *word = if i < 6 {
                tt::VAR_MASKS[i]
            } else if (w >> (i - 6)) & 1 == 1 {
                u64::MAX
            } else {
                0
            };
        }
    }
    p
}

/// Checks every cut against exhaustive simulation. A cut's truth table must
/// give the root's value for every input assignment; on leaf assignments
/// that no input produces (possible when one leaf is a function of other
/// leaves) it may differ from the cone-bounded function, so `cone_truth` is
/// compared on the realizable leaf assignments only.
fn check_cuts(g: &Aig, params: &CutParams) {
    let cuts = enumerate_cuts(g, params);
    let p = exhaustive_patterns(g);
    let num_patterns = 1usize << (g.num_inputs() + g.num_latches());
    let sim = simulate(g, &p).unwrap();
    for n in g.and_nodes() {
        let list = cuts.cuts(n);
        assert!(!list.is_empty());
        assert!(list.len() <= params.max_cuts + 1);
        for cut in list {
            assert!(cut.size() <= params.max_leaves);
            let leaves: Vec<AigNode> = cut.leaves().collect();
            assert!(leaves.windows(2).all(|w| w[0] < w[1]));
            let mut realizable = 0u64;
            for pat in 0..num_patterns {
                let mut idx = 0usize;
                for (i, &l) in leaves.iter().enumerate() {
                    if sim.bit(l.lit(), pat) {
                        idx |= 1 << i;
                    }
                }
                realizable |= 1 << idx;
                assert_eq!(
                    sim.bit(n.lit(), pat),
                    cut.truth >> idx & 1 == 1,
                    "cut {n:?} {leaves:?} at input pattern {pat}"
                );
            }
            let cone = cone_truth(g, n, &leaves).expect("the leaves form a cut");
            assert_eq!(
                (cone ^ cut.truth) & realizable,
                0,
                "cone {n:?} {leaves:?}: {cone:#x} vs {:#x}",
                cut.truth
            );
        }
    }
}

/// Regression (found by proptest): a leaf (`n24 = ¬n2 ∧ n19`) that is a
/// function of two other leaves of the same cut; the merged truth table
/// expands it and differs from `cone_truth` only on unrealizable leaf
/// assignments.
#[test]
fn cut_with_leaf_depending_on_other_leaves() {
    let g = random_aig(14_676_911_573_549_897_091, 7, 120, 5, false);
    check_cuts(
        &g,
        &CutParams {
            max_leaves: 6,
            max_cuts: 2,
            truth: true,
            priority: CutPriority::Depth,
        },
    );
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
