//! Integration tests: function preservation and cost bounds of every pass
//! on random graphs, sequential graphs under SAT-based verification,
//! scripts, budgets, determinism and the stable pass numbering.
#![allow(clippy::unwrap_used)]

use eda_core::DetRng;
use eda_ir::io::{AigerFormat, read_aiger, to_aiger_bytes};
use eda_ir::{Aig, AigLit, LatchInit, analysis, sim};
use eda_synth::{
    PassCtx, PassId, PassOptions, Step, SynthError, VerifyMode, parse_script, registry, run,
    run_pass, run_script,
};
use proptest::prelude::*;
use std::path::PathBuf;
use std::time::Duration;

/// A random combinational AIG built from AND chains, OR, XOR, MUX and MAJ
/// gates over `inputs` inputs, with `outputs` outputs among the last gates.
fn random_aig(seed: u64, inputs: usize, gates: usize, outputs: usize) -> Aig {
    let mut g = Aig::new();
    let mut rng = DetRng::seed_from_u64(seed);
    let mut lits: Vec<AigLit> = g.add_inputs(inputs);
    for _ in 0..gates {
        let pick = |rng: &mut DetRng| lits[rng.below_usize(lits.len())] ^ rng.next_bool();
        let (a, b, c) = (pick(&mut rng), pick(&mut rng), pick(&mut rng));
        let r = match rng.below(6) {
            0 => g.and(a, b),
            1 => {
                // A chain: a supergate with late and early leaves.
                let mut acc = a;
                for _ in 0..rng.below_usize(6) {
                    let x = pick(&mut rng);
                    acc = g.and(acc, x);
                }
                acc
            }
            2 => g.or(a, b),
            3 => g.xor(a, b),
            4 => g.mux(a, b, c),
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

fn compacted(g: &Aig) -> Aig {
    let mut c = g.clone();
    let _ = c.compact();
    c
}

fn quiet() -> PassCtx {
    let mut ctx = PassCtx::new();
    ctx.verify = VerifyMode::Off;
    ctx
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
    #![proptest_config(ProptestConfig::with_cases(64))]

    #[test]
    fn balance_keeps_the_function_and_never_grows(
        seed in any::<u64>(),
        inputs in 2usize..=9,
        gates in 1usize..=50,
        outputs in 1usize..=4,
        keep_levels in any::<bool>(),
    ) {
        let g = random_aig(seed, inputs, gates, outputs);
        let c = compacted(&g);
        let mut h = g.clone();
        let step = Step {
            pass: PassId::Balance,
            options: PassOptions { keep_levels, ..PassOptions::default() },
        };
        let r = run_pass(&mut h, &step, &mut quiet()).unwrap();
        h.check().unwrap();
        prop_assert!(same_function(&g, &h));
        prop_assert!(h.num_ands() <= c.num_ands(), "{} > {}", h.num_ands(), c.num_ands());
        if keep_levels {
            prop_assert!(analysis::depth(&h) <= analysis::depth(&c));
        }
        prop_assert_eq!(r.ands.1, h.num_ands());
        prop_assert_eq!(r.depth.1, analysis::depth(&h));
        prop_assert!(!r.stopped);
        // Deterministic and stable under re-runs.
        let mut h2 = g.clone();
        run_pass(&mut h2, &step, &mut quiet()).unwrap();
        prop_assert_eq!(aiger(&h), aiger(&h2));
    }
}

/// Balancing an AND chain over late-arriving and early inputs puts the late
/// ones on top: depth drops to the optimum for the arrival times.
#[test]
fn balance_rebuilds_chains_as_trees() {
    let mut g = Aig::new();
    let x = g.add_inputs(16);
    let mut acc = x[0];
    for &l in &x[1..] {
        acc = g.and(acc, l);
    }
    g.add_output(acc);
    assert_eq!(analysis::depth(&g), 15);
    run(&mut g, "b", &mut PassCtx::new()).unwrap();
    assert_eq!((g.num_ands(), analysis::depth(&g)), (15, 4));
}

/// Latches, enables and resets survive a script under SAT-based checking:
/// the next-state functions are balanced, the latch interface is kept.
#[test]
fn sequential_graphs_keep_their_latches() {
    let mut g = Aig::new();
    let x = g.add_inputs(6);
    let (l0, q0) = g.add_latch(LatchInit::Zero);
    let (l1, q1) = g.add_latch(LatchInit::One);
    let (l2, q2) = g.add_latch(LatchInit::X);
    let mut acc = q0;
    for &l in &x {
        acc = g.and(acc, l);
    }
    let n1 = g.and(acc, !q1);
    let n2 = g.xor(q2, n1);
    g.set_latch_next(l0, n1);
    g.set_latch_next(l1, !acc);
    g.set_latch_next(l2, n2);
    let e12 = g.and(x[1], x[2]);
    let en = g.and(x[0], e12);
    g.set_latch_enable(l2, Some(en));
    g.add_output(n2);
    let q12 = g.and(q1, q2);
    let bad = g.and(q0, q12);
    g.add_bad(bad);
    let before = (
        g.num_latches(),
        g.latches().iter().map(|l| l.init).collect::<Vec<_>>(),
    );
    let mut ctx = PassCtx::new();
    ctx.verify = VerifyMode::Full;
    let reports = run(&mut g, "b; b -l\nb # again", &mut ctx).unwrap();
    assert_eq!(reports.len(), 3);
    g.check().unwrap();
    let after = (
        g.num_latches(),
        g.latches().iter().map(|l| l.init).collect::<Vec<_>>(),
    );
    assert_eq!(before, after);
    assert!(g.latch(l2).enable.is_some());
    assert!(analysis::depth(&g) < 8);
    assert_eq!(ctx.stats.entries().iter().map(|e| e.2).sum::<u64>(), 3);
}

/// EPFL designs keep their function (SAT-based CEC after every pass) and
/// never grow.
#[test]
fn epfl_designs_balance_soundly() {
    for name in ["cavlc", "ctrl", "i2c", "int2float", "router"] {
        let g = epfl(name);
        let mut h = g.clone();
        let mut ctx = PassCtx::new();
        ctx.verify = VerifyMode::Full;
        let r = run(&mut h, "b; b -l; b", &mut ctx).unwrap();
        assert!(h.num_ands() <= compacted(&g).num_ands(), "{name}");
        assert!(r[0].depth.1 <= r[0].depth.0, "{name}");
    }
}

#[test]
fn cancellation_and_budgets_stop_scripts() {
    let g = random_aig(7, 8, 40, 3);
    let steps = parse_script("b; b; b").unwrap();

    let mut h = g.clone();
    let mut ctx = PassCtx::new();
    ctx.cancel.cancel();
    assert!(run_script(&mut h, &steps, &mut ctx).unwrap().is_empty());
    assert_eq!(aiger(&h), aiger(&g));

    let mut ctx = PassCtx::new();
    ctx.budget.time = Some(Duration::ZERO);
    assert!(run_script(&mut h, &steps, &mut ctx).unwrap().is_empty());
    assert!(
        ctx.deadline.is_none(),
        "the deadline is cleared after the run"
    );

    let mut ctx = PassCtx::new();
    ctx.budget.time = Some(Duration::from_secs(3600));
    assert_eq!(run_script(&mut h, &steps, &mut ctx).unwrap().len(), 3);
}

#[test]
fn malformed_scripts_are_rejected() {
    let mut g = random_aig(1, 4, 8, 1);
    for bad in ["frobnicate", "b -K", "b -q", "b -K 6", "b;; -l"] {
        let e = run(&mut g, bad, &mut PassCtx::new()).unwrap_err();
        assert!(matches!(e, SynthError::Script { .. }), "{bad}: {e}");
    }
    assert!(run(&mut g, "", &mut PassCtx::new()).unwrap().is_empty());
}

/// The numbering is append-only: this list may only grow at the end.
#[test]
fn pass_numbering_is_stable() {
    let pinned = ["b"];
    assert_eq!(PassId::ALL.len(), pinned.len());
    assert_eq!(registry().len(), pinned.len());
    for (i, (&id, name)) in PassId::ALL.iter().zip(pinned).enumerate() {
        let i = u16::try_from(i).unwrap();
        assert_eq!(id.index(), i);
        assert_eq!(PassId::from_index(i), Some(id));
        assert_eq!(id.pass().id(), id);
        assert_eq!(id.pass().name(), name);
    }
    assert_eq!(
        PassId::from_index(u16::try_from(pinned.len()).unwrap()),
        None
    );
}
