//! Properties of the LUT mapper on random AIGs: the function is kept
//! (CEC), the delay pass is depth-optimal, area recovery keeps the depth,
//! results are deterministic; also with `dch` choices.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use eda_core::DetRng;
use eda_ir::{Aig, AigLit, AigNode};
use eda_map::lut::{self, LutParams};
use eda_verify::CecVerdict;
use proptest::prelude::*;

fn random_aig(seed: u64, ni: usize, na: usize, choices: bool) -> Aig {
    let mut rng = DetRng::seed_from_u64(seed);
    let mut g = Aig::new();
    let mut lits = g.add_inputs(ni);
    for _ in 0..na {
        let pick = |rng: &mut DetRng, lits: &[AigLit]| {
            lits[rng.below(lits.len() as u64) as usize] ^ rng.next_bool()
        };
        let a = pick(&mut rng, &lits);
        let b = pick(&mut rng, &lits);
        let y = match rng.below(4) {
            0 => g.xor(a, b),
            1 => {
                let c = pick(&mut rng, &lits);
                g.mux(a, b, c)
            }
            _ => g.and(a, b),
        };
        if !y.is_const() {
            lits.push(y);
        }
    }
    let outs = 1 + rng.below(5) as usize;
    for i in 0..outs.min(lits.len()) {
        g.add_output(lits[lits.len() - 1 - i] ^ (i % 2 == 1));
    }
    if choices {
        let mut ctx = eda_synth::PassCtx::new();
        ctx.verify = eda_synth::VerifyMode::Off;
        eda_synth::run(&mut g, "dch", &mut ctx).unwrap();
    }
    g
}

/// FlowMap labels with every K-feasible cut (Cong and Ding, 1994): the
/// optimal LUT depth of a graph without choices.
fn optimal_depth(g: &Aig, k: usize) -> u32 {
    let n = g.num_nodes();
    let mut cuts: Vec<Vec<Vec<u32>>> = vec![Vec::new(); n];
    let mut label = vec![0u32; n];
    for x in g.live_nodes() {
        if g.is_ci(x) {
            cuts[x.index()] = vec![vec![x.raw()]];
        }
    }
    for x in g.and_nodes() {
        let (a, b) = g.fanins(x).unwrap();
        let mut set: Vec<Vec<u32>> = Vec::new();
        for ca in &cuts[a.node().index()] {
            for cb in &cuts[b.node().index()] {
                let mut u: Vec<u32> = ca.iter().chain(cb).copied().collect();
                u.sort_unstable();
                u.dedup();
                if u.len() <= k && !set.contains(&u) {
                    set.push(u);
                }
            }
        }
        label[x.index()] = set
            .iter()
            .map(|c| 1 + c.iter().map(|&l| label[l as usize]).max().unwrap_or(0))
            .min()
            .unwrap();
        set.push(vec![x.raw()]);
        cuts[x.index()] = set;
    }
    // A complemented input at an output needs an inverter LUT.
    g.outputs()
        .iter()
        .map(|o| label[o.node().index()].max(u32::from(o.is_compl() && g.is_ci(o.node()))))
        .max()
        .unwrap_or(0)
}

fn equivalent(g: &Aig, m: &lut::LutMapping) -> bool {
    m.network.check_equivalence(g).unwrap() == CecVerdict::Equivalent
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(64))]

    #[test]
    fn mapping_keeps_the_function(
        seed in 0u64..1_000_000,
        ni in 2usize..10,
        na in 1usize..80,
        choices: bool,
        k in 2usize..=6,
        cuts in 1usize..12,
        area_only: bool,
        minimize_support: bool,
    ) {
        let g = random_aig(seed, ni, na, choices);
        let p = LutParams { cuts, area_only, minimize_support, ..LutParams::new(k) };
        let m = lut::map(&g, &p).unwrap();
        for l in m.network.luts() {
            prop_assert!(l.fanins.len() <= k);
        }
        prop_assert!(equivalent(&g, &m));
        // The delay pass sets the target and area recovery never exceeds
        // it. The result can be shallower: support minimisation drops
        // inputs a LUT does not depend on, which can beat the structural
        // optimum (seed 753684 in the regression file: depth 2, target 3).
        if !area_only {
            let first = m.stats.passes[0].depth;
            prop_assert_eq!(Some(first), m.stats.target);
            prop_assert!(m.network.depth() <= first);
        }
        // The BLIF text reads back (eda-ir's reader) as the same function.
        let back = eda_ir::io::read_blif(&m.network.to_blif()).unwrap();
        let v = eda_verify::cec(&g, &back, &eda_verify::CecOptions::default()).unwrap();
        prop_assert_eq!(v.verdict, CecVerdict::Equivalent);
        // Deterministic.
        let again = lut::map(&g.clone(), &p).unwrap();
        prop_assert_eq!(&m.network, &again.network);
    }

    #[test]
    fn delay_mapping_is_depth_optimal(
        seed in 0u64..1_000_000,
        ni in 2usize..8,
        na in 1usize..40,
        k in 2usize..=5,
    ) {
        let g = random_aig(seed, ni, na, false);
        let opt = optimal_depth(&g, k);
        // With every cut kept and no support minimisation the labels are
        // exactly FlowMap's.
        let p = LutParams { cuts: 1024, minimize_support: false, ..LutParams::new(k) };
        let m = lut::map(&g, &p).unwrap();
        prop_assert_eq!(m.network.depth(), opt);
        prop_assert!(equivalent(&g, &m));
        // Support minimisation can only help.
        let p = LutParams { cuts: 1024, ..LutParams::new(k) };
        prop_assert!(lut::map(&g, &p).unwrap().network.depth() <= opt);
    }

    #[test]
    fn relaxation_and_targets_bound_the_depth(
        seed in 0u64..1_000_000,
        na in 10usize..80,
        relax in 0u32..60,
    ) {
        let g = random_aig(seed, 8, na, seed % 2 == 0);
        let base = lut::map(&g, &LutParams::default()).unwrap();
        let d = base.network.depth();
        let p = LutParams { relax_percent: relax, ..LutParams::default() };
        let m = lut::map(&g, &p).unwrap();
        prop_assert!(m.network.depth() <= d * (100 + relax) / 100);
        prop_assert!(equivalent(&g, &m));
        let p = LutParams { delay_target: Some(d + 2), ..LutParams::default() };
        let m = lut::map(&g, &p).unwrap();
        prop_assert!(m.network.depth() <= d + 2);
        prop_assert!(equivalent(&g, &m));
    }
}

#[test]
fn choices_are_used_and_sound_on_an_adder() {
    let mut g = Aig::new();
    let a = g.add_inputs(12);
    let b = g.add_inputs(12);
    let (s, c) = g.ripple_adder(&a, &b, AigLit::FALSE);
    for l in s {
        g.add_output(l);
    }
    g.add_output(c);
    let plain = lut::map(&g, &LutParams::default()).unwrap();
    let mut h = g.clone();
    let mut ctx = eda_synth::PassCtx::new();
    eda_synth::run(&mut h, "dch", &mut ctx).unwrap();
    assert!(h.num_choices() > 0);
    let m = lut::map(&h, &LutParams::default()).unwrap();
    assert!(equivalent(&g, &m));
    assert!(m.network.depth() <= plain.network.depth());
    let _ = AigNode::CONST0;
}
