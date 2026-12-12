//! Integration tests: equivalence and cost guarantees on random graphs,
//! choices, unsound rules, determinism across thread counts, and EPFL
//! designs checked with SAT-based CEC.
#![allow(clippy::unwrap_used)]

use eda_core::DetRng;
use eda_egraph::{
    AreaCost, AreaKeepDepth, CostModel, DepthThenArea, EgraphError, EgraphOptions, RuleSet,
    RuleSpec, optimize, rules, to_choices,
};
use eda_ir::io::{AigerFormat, read_aiger, to_aiger_bytes};
use eda_ir::{Aig, AigLit, LatchInit, analysis, sim};
use eda_verify::{CecOptions, CecVerdict, cec};
use proptest::prelude::*;
use std::path::PathBuf;

/// A random combinational AIG built from AND, OR, XOR, MUX and MAJ gates
/// over `inputs` inputs, with `outputs` outputs among the last gates.
fn random_aig(seed: u64, inputs: usize, gates: usize, outputs: usize) -> Aig {
    let mut g = Aig::new();
    let mut rng = DetRng::seed_from_u64(seed);
    let mut lits: Vec<AigLit> = g.add_inputs(inputs);
    for _ in 0..gates {
        let pick = |rng: &mut DetRng| lits[rng.below_usize(lits.len())] ^ rng.next_bool();
        let (a, b, c) = (pick(&mut rng), pick(&mut rng), pick(&mut rng));
        let r = match rng.below(5) {
            0 => g.and(a, b),
            1 => g.or(a, b),
            2 => g.xor(a, b),
            3 => g.mux(a, b, c),
            _ => g.maj(a, b, c),
        };
        if !r.is_const() {
            lits.push(r);
        }
    }
    for _ in 0..outputs {
        let back = rng.below_usize(lits.len().min(6));
        g.add_output(lits[lits.len() - 1 - back] ^ rng.next_bool());
    }
    g
}

fn same_function(a: &Aig, b: &Aig) -> bool {
    sim::exhaustive(a).unwrap() == sim::exhaustive(b).unwrap()
}

fn equivalent(a: &Aig, b: &Aig) -> bool {
    let r = cec(a, b, &CecOptions::default()).unwrap();
    matches!(r.verdict, CecVerdict::Equivalent)
}

fn epfl(name: &str) -> Aig {
    let p = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../eda-verify/tests/data/epfl")
        .join(format!("{name}.aig"));
    read_aiger(&std::fs::read(p).unwrap()).unwrap()
}

fn aiger(g: &Aig) -> Vec<u8> {
    to_aiger_bytes(g, AigerFormat::Binary).unwrap()
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(40))]

    #[test]
    fn random_graphs_keep_their_function_and_cost_bounds(
        seed in any::<u64>(),
        inputs in 2usize..=9,
        gates in 1usize..=40,
        outputs in 1usize..=3,
    ) {
        let g = random_aig(seed, inputs, gates, outputs);
        let opts = EgraphOptions::default();
        let models: [&dyn CostModel; 3] = [&AreaKeepDepth, &AreaCost, &DepthThenArea];
        for (i, &model) in models.iter().enumerate() {
            let (h, r) = optimize(&g, &opts, model).unwrap();
            h.check().unwrap();
            prop_assert!(same_function(&g, &h), "model {i}");
            prop_assert_eq!(r.ands_after, h.num_ands());
            prop_assert_eq!(r.depth_after, analysis::depth(&h));
            prop_assert_eq!(r.rejected, 0);
            // Every model keeps its primary metric from growing.
            match i {
                0 => {
                    prop_assert!(r.ands_after <= r.ands_before);
                    prop_assert!(r.depth_after <= r.depth_before);
                }
                1 => prop_assert!(r.ands_after <= r.ands_before),
                _ => prop_assert!(r.depth_after <= r.depth_before),
            }
        }
        // More rounds never lose ground.
        let (one, _) = optimize(&g, &opts, &AreaKeepDepth).unwrap();
        let more = EgraphOptions { passes: 3, ..EgraphOptions::default() };
        let (three, r3) = optimize(&g, &more, &AreaKeepDepth).unwrap();
        prop_assert!(three.num_ands() <= one.num_ands());
        prop_assert!(same_function(&g, &three));
        prop_assert!(r3.windows >= r3.improved);
    }

    #[test]
    fn choices_are_equivalent_and_acyclic(
        seed in any::<u64>(),
        inputs in 2usize..=8,
        gates in 1usize..=30,
    ) {
        let g = random_aig(seed, inputs, gates, 2);
        let mut h = g.clone();
        let r = to_choices(&mut h, &EgraphOptions::default()).unwrap();
        // `check` includes acyclicity with each class taken as one node.
        h.check().unwrap();
        prop_assert!(same_function(&g, &h));
        prop_assert_eq!(r.choices_added, h.num_choices());
        // Every member computes its representative's function.
        let mut probe = h.clone();
        let reprs: Vec<_> = h.live_nodes().filter(|&n| h.is_choice_repr(n)).collect();
        let mut pairs = 0;
        for &n in &reprs {
            for m in h.choices(n) {
                probe.add_output(n.lit());
                probe.add_output(m);
                pairs += 1;
            }
        }
        let tt = sim::exhaustive(&probe).unwrap();
        let base = g.num_outputs();
        for p in 0..pairs {
            prop_assert_eq!(&tt[base + 2 * p], &tt[base + 2 * p + 1]);
        }
    }
}

#[test]
fn redundant_logic_disappears() {
    let mut g = Aig::new();
    let [a, b, c] = [0; 3].map(|_| g.add_input());
    // (a ^ b) ^ b is a; maj(a, b, c) & maj(a, b, !c) is a & b.
    let x = g.xor(a, b);
    let y = g.xor(x, b);
    g.add_output(y);
    let m1 = g.maj(a, b, c);
    let m2 = g.maj(a, b, !c);
    let z = g.and(m1, m2);
    g.add_output(z);
    let (h, r) = optimize(&g, &EgraphOptions::default(), &AreaKeepDepth).unwrap();
    assert!(same_function(&g, &h));
    assert_eq!(h.num_ands(), 1, "{r:?}");
    assert_eq!(h.outputs()[0], h.inputs()[0].lit());
}

#[test]
fn the_depth_model_balances_chains() {
    let mut g = Aig::new();
    let x = g.add_inputs(8);
    let mut acc = x[0];
    for &l in &x[1..] {
        acc = g.and(acc, l);
    }
    g.add_output(acc);
    assert_eq!(analysis::depth(&g), 7);
    let (h, r) = optimize(&g, &EgraphOptions::default(), &DepthThenArea).unwrap();
    assert!(same_function(&g, &h));
    assert_eq!((r.depth_after, r.ands_after), (3, 7), "{r:?}");
    // Same area, less depth: the area models break the tie the same way.
    for model in [&AreaKeepDepth as &dyn CostModel, &AreaCost] {
        let (h, r) = optimize(&g, &EgraphOptions::default(), model).unwrap();
        assert!(same_function(&g, &h));
        assert_eq!((r.depth_after, r.ands_after), (3, 7), "{r:?}");
    }
}

#[test]
fn latches_and_their_next_state_functions_are_kept() {
    let mut g = Aig::new();
    let x = g.add_input();
    let (id, q) = g.add_latch(LatchInit::Zero);
    // next = (x ^ q) ^ q = x; output = q & (x | !x... ) built redundantly.
    let t = g.xor(x, q);
    let next = g.xor(t, q);
    g.set_latch_next(id, next);
    let o1 = g.and(q, x);
    let o2 = g.and(q, !x);
    let o = g.or(o1, o2);
    g.add_output(o);
    let (h, _) = optimize(&g, &EgraphOptions::default(), &AreaKeepDepth).unwrap();
    h.check().unwrap();
    assert_eq!(h.num_latches(), 1);
    assert_eq!(h.num_ands(), 0);
    assert!(equivalent(&g, &h));
}

#[test]
fn unsound_rules_are_caught_and_change_nothing() {
    // `a & b => a` is wrong; the truth-table analysis notices the merge.
    let bad = rules::build(&[RuleSpec {
        name: "drop-right",
        lhs: "(& ?a ?b)",
        rhs: "?a",
        both_ways: false,
    }])
    .unwrap();
    let opts = EgraphOptions {
        rules: RuleSet::Custom(bad),
        ..EgraphOptions::default()
    };
    let g = random_aig(5, 6, 30, 2);
    let (h, r) = optimize(&g, &opts, &AreaCost).unwrap();
    assert!(r.rejected > 0, "{r:?}");
    assert_eq!(r.improved, 0);
    assert_eq!(r.ands_after, r.ands_before);
    assert!(same_function(&g, &h));
    let mut c = g.clone();
    let rc = to_choices(&mut c, &opts).unwrap();
    assert_eq!((rc.choices_added, c.num_choices()), (0, 0));
    assert!(rc.rejected > 0);
}

#[test]
fn results_do_not_depend_on_the_thread_count() {
    let mut g = Aig::new();
    let a = g.add_word_input("a", 6);
    let b = g.add_word_input("b", 6);
    let p = g.array_multiplier(&a, &b);
    g.add_word_output("p", &p);
    // Exercise the seeded candidates too.
    let opts = EgraphOptions {
        random_candidates: 2,
        seed: 11,
        passes: 2,
        ..EgraphOptions::default()
    };
    let run = |threads: usize| {
        let pool = rayon::ThreadPoolBuilder::new()
            .num_threads(threads)
            .build()
            .unwrap();
        pool.install(|| {
            let (h, r) = optimize(&g, &opts, &AreaKeepDepth).unwrap();
            let mut c = g.clone();
            let rc = to_choices(&mut c, &opts).unwrap();
            (aiger(&h), r, aiger(&c), rc, c.num_choices())
        })
    };
    let one = run(1);
    assert!(one.1.improved > 0, "{:?}", one.1);
    assert!(one.3.choices_added > 0, "{:?}", one.3);
    for threads in [2, 4] {
        assert_eq!(run(threads), one, "{threads} threads");
    }
}

#[test]
fn invalid_options_are_reported() {
    let g = random_aig(1, 3, 5, 1);
    let mut bad = Vec::new();
    for f in [
        |o: &mut EgraphOptions| o.windows.max_leaves = 0,
        |o: &mut EgraphOptions| o.windows.max_leaves = 17,
        |o: &mut EgraphOptions| o.windows.max_nodes = 0,
        |o: &mut EgraphOptions| o.limits.nodes = 0,
        |o: &mut EgraphOptions| o.limits.iterations = 0,
        |o: &mut EgraphOptions| o.passes = 0,
    ] {
        let mut o = EgraphOptions::default();
        f(&mut o);
        bad.push(o);
    }
    for o in &bad {
        assert!(matches!(
            optimize(&g, o, &AreaCost),
            Err(EgraphError::Options(_))
        ));
        let mut c = g.clone();
        assert!(matches!(
            to_choices(&mut c, o),
            Err(EgraphError::Options(_))
        ));
    }
}

#[test]
fn epfl_designs_improve_and_stay_equivalent() {
    let (mut before, mut after) = (0, 0);
    for name in ["ctrl", "int2float", "cavlc", "router", "i2c", "priority"] {
        let g = epfl(name);
        let (h, r) = optimize(&g, &EgraphOptions::default(), &AreaKeepDepth).unwrap();
        h.check().unwrap();
        assert!(equivalent(&g, &h), "{name}");
        assert!(
            r.ands_after <= r.ands_before && r.depth_after <= r.depth_before,
            "{name}: {r:?}"
        );
        before += r.ands_before;
        after += r.ands_after;
    }
    // On these six designs the default settings remove about 5 % of the
    // ANDs (3,792 -> 3,600 when this test was written).
    assert!(after * 100 < before * 97, "{before} -> {after}");
}

#[test]
fn sat_checked_windows_give_the_same_result() {
    let g = epfl("ctrl");
    let fast = optimize(&g, &EgraphOptions::default(), &AreaKeepDepth).unwrap();
    let opts = EgraphOptions {
        verify: true,
        ..EgraphOptions::default()
    };
    let checked = optimize(&g, &opts, &AreaKeepDepth).unwrap();
    assert_eq!(aiger(&fast.0), aiger(&checked.0));
    assert_eq!(fast.1, checked.1);
}

#[test]
fn epfl_choices_keep_the_outputs() {
    let g = epfl("int2float");
    let mut c = g.clone();
    let r = to_choices(&mut c, &EgraphOptions::default()).unwrap();
    c.check().unwrap();
    assert!(r.choices_added > 0, "{r:?}");
    assert!(equivalent(&g, &c));
}
