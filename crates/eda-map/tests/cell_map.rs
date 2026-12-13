//! Standard-cell mapping: every result is proven equivalent to its input
//! (`eda_verify::cec`) on random graphs with and without choices and on the
//! 15 EPFL designs; delays meet the delay round's required time; results
//! are deterministic; the BLIF and netlist exports are consistent.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use eda_core::{DetRng, FileId};
use eda_ir::io::read_aiger;
use eda_ir::{Aig, AigLit};
use eda_map::cell::{
    CellMapOptions, CellNetlist, Library, Matcher, RecoveryStart, Signal, SupergateOptions,
    map_cells, read_genlib, read_mapped_blif, supergates,
};
use eda_verify::{CecOptions, CecVerdict, cec};
use proptest::prelude::*;
use std::path::PathBuf;
use std::sync::OnceLock;

fn library() -> &'static (Library, Matcher, Matcher) {
    static LIB: OnceLock<(Library, Matcher, Matcher)> = OnceLock::new();
    LIB.get_or_init(|| {
        let lib = read_genlib(include_str!("data/cells.genlib"), FileId::from_raw(0))
            .unwrap()
            .0;
        let plain = Matcher::new(&lib, Vec::new()).unwrap();
        let sg = supergates(
            &lib,
            &SupergateOptions {
                max_inputs: 4,
                ..SupergateOptions::default()
            },
        );
        let sup = Matcher::new(&lib, sg).unwrap();
        (lib, plain, sup)
    })
}

fn equivalent(a: &Aig, b: &Aig) -> bool {
    matches!(
        cec(a, b, &CecOptions::default()).unwrap().verdict,
        CecVerdict::Equivalent
    )
}

/// A random AIG with XORs, MUXes and ANDs, constant and input outputs,
/// optionally with choices from `dch`.
fn random_aig(seed: u64, ni: usize, na: usize, choices: bool) -> Aig {
    let mut rng = DetRng::seed_from_u64(seed);
    let mut g = Aig::new();
    let mut lits: Vec<AigLit> = g.add_inputs(ni);
    let pick =
        |rng: &mut DetRng, lits: &[AigLit]| lits[rng.below_usize(lits.len())] ^ rng.next_bool();
    for _ in 0..na {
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
    let outs = 1 + rng.below(4) as usize;
    for i in 0..outs.min(lits.len()) {
        g.add_output(lits[lits.len() - 1 - i] ^ (i % 2 == 1));
    }
    if rng.next_bool() {
        g.add_output(AigLit::TRUE);
        g.add_output(!lits[0]);
        g.add_output(lits[0]);
    }
    if choices {
        let mut ctx = eda_synth::PassCtx::new();
        ctx.verify = eda_synth::VerifyMode::Off;
        eda_synth::run(&mut g, "dch", &mut ctx).unwrap();
    }
    g
}

fn check_netlist(lib: &Library, g: &Aig, nl: &CellNetlist) {
    let h = nl.to_aig(lib).unwrap();
    assert!(equivalent(g, &h), "mapping is not equivalent");
    let (blif, added) = nl.to_blif(lib, "t").unwrap();
    let back = read_mapped_blif(&blif, lib).unwrap();
    if added == 0 {
        assert_eq!(&back, nl);
    }
    assert!(
        equivalent(g, &back.to_aig(lib).unwrap()),
        "BLIF is not equivalent"
    );
    let (net, top) = nl.to_netlist(lib, "t").unwrap();
    assert!(
        net.validate()
            .iter()
            .all(|d| d.severity != eda_core::Severity::Error)
    );
    assert!(net.module(top).instances().len() >= nl.num_cells());
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(64))]

    #[test]
    fn random_graphs_map_equivalently(
        seed in 0u64..1_000_000,
        ni in 1usize..8,
        na in 0usize..60,
        choices: bool,
        supergates: bool,
        area_only: bool,
        delay_start: bool,
        lazy_supergates: bool,
        relax in 0u8..3,
        k in 2usize..=6,
        c in 2usize..20,
    ) {
        let (lib, plain, sup) = library();
        let m = if supergates { sup } else { plain };
        let g = random_aig(seed, ni, na, choices);
        let start = if delay_start { RecoveryStart::DelayCover } else { RecoveryStart::AreaFlow };
        let opts = CellMapOptions {
            cut_size: k,
            cut_limit: c,
            area_only,
            start,
            lazy_supergates,
            delay_relax: f32::from(relax) * 0.05,
            ..CellMapOptions::default()
        };
        let r = map_cells(&g, m, lib, &opts).unwrap();
        check_netlist(lib, &g, &r.netlist);
        // The reported numbers are those of the network.
        prop_assert!((r.stats.area - r.netlist.area(lib)).abs() < 1e-6);
        prop_assert!((r.stats.delay - r.netlist.delay(lib)).abs() < 1e-6);
        // Area recovery keeps the delay of the delay round (relaxed), from
        // either start cover.
        if !area_only {
            let d0 = r.stats.rounds[0].delay;
            prop_assert!(r.stats.required >= d0 - 1e-3);
            prop_assert!(r.stats.required <= d0 * (1.0 + f64::from(relax) * 0.05) + 1e-3);
            prop_assert!(r.stats.delay <= r.stats.required + 1e-3, "{} > {}", r.stats.delay, r.stats.required);
        }
        // The last round's area is the network's area (constants aside).
        let last = r.stats.rounds.last().unwrap();
        prop_assert!((last.area - r.stats.area).abs() < 1e-3);
        // Deterministic.
        let again = map_cells(&g, m, lib, &opts).unwrap();
        prop_assert_eq!(&again.netlist, &r.netlist);
    }
}

#[test]
fn trivial_networks() {
    let (lib, m, _) = library();
    let mut g = Aig::new();
    let x = g.add_inputs(2);
    g.add_output(AigLit::FALSE);
    g.add_output(AigLit::TRUE);
    g.add_output(x[0]);
    g.add_output(!x[1]);
    g.add_output(!x[1]);
    let r = map_cells(&g, m, lib, &CellMapOptions::default()).unwrap();
    assert_eq!(r.netlist.num_cells(), 1, "one inverter");
    assert_eq!(r.netlist.outputs()[0], Signal::Const(false));
    assert_eq!(r.netlist.outputs()[2], Signal::Input(0));
    check_netlist(lib, &g, &r.netlist);
    let mut s = Aig::new();
    let (_, q) = s.add_latch(eda_ir::LatchInit::Zero);
    s.add_output(q);
    assert!(map_cells(&s, m, lib, &CellMapOptions::default()).is_err());
}

#[test]
fn small_functions_use_single_cells() {
    let (lib, m, _) = library();
    let mut g = Aig::new();
    let x = g.add_inputs(3);
    let y = g.maj(x[0], x[1], x[2]);
    g.add_output(y);
    let r = map_cells(&g, m, lib, &CellMapOptions::default()).unwrap();
    assert_eq!(r.netlist.num_cells(), 1);
    assert_eq!(lib.cell(r.netlist.cell(0)).name, "maj3");
    let mut g = Aig::new();
    let x = g.add_inputs(2);
    let y = g.and(x[0], x[1]);
    g.add_output(y);
    let r = map_cells(
        &g,
        m,
        lib,
        &CellMapOptions {
            area_only: true,
            ..CellMapOptions::default()
        },
    )
    .unwrap();
    assert_eq!(lib.cell(r.netlist.cell(0)).name, "and2");
}

#[test]
fn epfl_designs_map_equivalently() {
    let (lib, m, _) = library();
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../eda-verify/tests/data/epfl");
    let mut files: Vec<PathBuf> = std::fs::read_dir(&dir)
        .unwrap()
        .filter_map(Result::ok)
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|e| e == "aig"))
        .collect();
    files.sort();
    assert_eq!(files.len(), 15);
    for f in files {
        let g = read_aiger(&std::fs::read(&f).unwrap()).unwrap();
        for start in [RecoveryStart::AreaFlow, RecoveryStart::DelayCover] {
            let opts = CellMapOptions {
                start,
                ..CellMapOptions::default()
            };
            let r = map_cells(&g, m, lib, &opts).unwrap();
            let h = r.netlist.to_aig(lib).unwrap();
            assert!(equivalent(&g, &h), "{}", f.display());
            assert!(
                r.stats.delay <= r.stats.rounds[0].delay + 1e-3,
                "{}",
                f.display()
            );
            // The area-flow start reports its cover as a round of its own.
            let kinds: Vec<&str> = r.stats.rounds.iter().map(|x| x.kind).collect();
            assert_eq!(kinds[1] == "start", start == RecoveryStart::AreaFlow);
        }
    }
}

#[test]
fn area_flow_start_keeps_the_target_and_saves_area() {
    // `multiplier` is the design where the start matters most (ADR-022):
    // the delay cover's required times lock area recovery in.
    let (lib, m, _) = library();
    let f = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../eda-verify/tests/data/epfl/multiplier.aig");
    let g = read_aiger(&std::fs::read(&f).unwrap()).unwrap();
    let run = |start| {
        let opts = CellMapOptions {
            start,
            ..CellMapOptions::default()
        };
        map_cells(&g, m, lib, &opts).unwrap()
    };
    let (a, d) = (run(RecoveryStart::AreaFlow), run(RecoveryStart::DelayCover));
    assert!((a.stats.required - d.stats.required).abs() < 1e-6);
    assert!(a.stats.delay <= a.stats.required + 1e-3);
    // The start cover misses the target; the flow rounds repair it.
    assert!(a.stats.rounds[1].delay > a.stats.required);
    assert!(
        a.stats.area < 0.99 * d.stats.area,
        "{} vs {}",
        a.stats.area,
        d.stats.area
    );
}

#[test]
fn constant_cuts_with_leaves_are_constants() {
    // Found by `random_graphs_map_equivalently`: a node whose function is
    // constant has a one-leaf cut with a constant truth table (the cut
    // engine keeps the leaves of constant cuts); it is not a wire.
    let (lib, m, _) = library();
    let g = random_aig(209_636, 3, 27, false);
    let opts = CellMapOptions {
        cut_size: 3,
        cut_limit: 2,
        ..CellMapOptions::default()
    };
    let r = map_cells(&g, m, lib, &opts).unwrap();
    check_netlist(lib, &g, &r.netlist);
}
