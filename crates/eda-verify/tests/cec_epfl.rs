//! CEC on the EPFL suite after random rewrites and fault injection, plus
//! architecture-level equivalences.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::path::PathBuf;

use eda_ir::io::read_aiger;
use eda_ir::sim::{Patterns, simulate_outputs};
use eda_ir::{Aig, AigLit};
use eda_verify::mutate::{inject_fault, random_rewrite};
use eda_verify::{CecOptions, CecVerdict, FraigOptions, cec, fraig};

fn epfl(name: &str) -> Aig {
    let dir = std::env::var_os("EPFL_DIR").map_or_else(
        || PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/data/epfl"),
        PathBuf::from,
    );
    let bytes = std::fs::read(dir.join(format!("{name}.aig"))).unwrap();
    read_aiger(&bytes).unwrap()
}

const SMALL: [&str; 11] = [
    "ctrl",
    "int2float",
    "router",
    "dec",
    "cavlc",
    "priority",
    "adder",
    "i2c",
    "max",
    "bar",
    "sin",
];
const LARGE: [&str; 4] = ["arbiter", "voter", "square", "multiplier"];

fn differs_by_simulation(a: &Aig, b: &Aig) -> bool {
    let p = Patterns::random_for(a, 64, 99);
    simulate_outputs(a, &p).unwrap() != simulate_outputs(b, &p).unwrap()
}

#[test]
fn epfl_rewrites_are_equivalent() {
    for (i, name) in SMALL.iter().chain(LARGE.iter()).enumerate() {
        let g = epfl(name);
        assert!(g.check().is_ok(), "{name}");
        let h = random_rewrite(&g, 1000 + i as u64, 25);
        let r = cec(&g, &h, &CecOptions::default()).unwrap();
        assert_eq!(r.verdict, CecVerdict::Equivalent, "{name}: {:?}", r.stats);
    }
}

#[test]
fn epfl_faults_are_found() {
    let mut found = 0;
    for (i, name) in SMALL.iter().enumerate() {
        let g = epfl(name);
        for k in 0..3u64 {
            let (f, _) = inject_fault(&g, 77 * i as u64 + k);
            let r = cec(&g, &f, &CecOptions::default()).unwrap();
            match r.verdict {
                CecVerdict::NotEquivalent { .. } => found += 1,
                CecVerdict::Equivalent => {
                    assert!(
                        !differs_by_simulation(&g, &f),
                        "{name}: missed an observable fault"
                    );
                }
                CecVerdict::Undecided { .. } => panic!("{name}: undecided without limits"),
            }
        }
    }
    assert!(found >= 20, "only {found} observable faults");
}

#[test]
fn epfl_fraig_preserves_function() {
    for name in SMALL {
        let g = epfl(name);
        let r = fraig(&g, &FraigOptions::default()).unwrap();
        assert!(r.aig.check().is_ok());
        assert!(r.aig.num_ands() <= g.num_ands(), "{name}");
        let v = cec(&g, &r.aig, &CecOptions::default()).unwrap();
        assert_eq!(v.verdict, CecVerdict::Equivalent, "{name}");
    }
}

fn adder(n: usize, ks: bool) -> Aig {
    let mut g = Aig::new();
    let a = g.add_word_input("a", n);
    let b = g.add_word_input("b", n);
    let (s, c) = if ks {
        g.kogge_stone_adder(&a, &b, AigLit::FALSE)
    } else {
        g.ripple_adder(&a, &b, AigLit::FALSE)
    };
    g.add_word_output("y", &s);
    g.add_output(c);
    g
}

#[test]
fn adder_architectures_are_equivalent() {
    for n in [4, 16, 32, 64] {
        let r = cec(&adder(n, false), &adder(n, true), &CecOptions::default()).unwrap();
        assert_eq!(r.verdict, CecVerdict::Equivalent, "{n}-bit");
    }
    // A carry-in difference is caught and the counterexample validated.
    let a = adder(16, false);
    let mut b = Aig::new();
    let x = b.add_word_input("a", 16);
    let y = b.add_word_input("b", 16);
    let (s, c) = b.ripple_adder(&x, &y, AigLit::TRUE);
    b.add_word_output("y", &s);
    b.add_output(c);
    let r = cec(&a, &b, &CecOptions::default()).unwrap();
    assert!(matches!(r.verdict, CecVerdict::NotEquivalent { .. }));
}

#[test]
fn multiplier_rewrites_and_limits() {
    let mut g = Aig::new();
    let a = g.add_word_input("a", 8);
    let b = g.add_word_input("b", 8);
    let p = g.array_multiplier(&a, &b);
    g.add_word_output("y", &p);
    for seed in 0..4 {
        let h = random_rewrite(&g, seed, 50);
        let r = cec(&g, &h, &CecOptions::default()).unwrap();
        assert_eq!(r.verdict, CecVerdict::Equivalent);
    }
    // Commutativity a·b = b·a is hard for sweeping (few internal matches):
    // with tiny limits the checker may give up, but never lies.
    let mut h = Aig::new();
    let a2 = h.add_word_input("a", 8);
    let b2 = h.add_word_input("b", 8);
    let p2 = h.array_multiplier(&b2, &a2);
    h.add_word_output("y", &p2);
    let tight = CecOptions {
        fraig: FraigOptions {
            conflict_limit: Some(10),
            ..FraigOptions::default()
        },
        final_conflict_limit: Some(10),
    };
    let r = cec(&g, &h, &tight).unwrap();
    assert!(matches!(
        r.verdict,
        CecVerdict::Equivalent | CecVerdict::Undecided { .. }
    ));
    let r = cec(&g, &h, &CecOptions::default()).unwrap();
    assert_eq!(r.verdict, CecVerdict::Equivalent);
}

#[cfg(feature = "cadical")]
#[test]
fn cec_with_cadical_backend() {
    use eda_sat::backend::CadicalBackend;
    for name in ["router", "cavlc", "adder"] {
        let g = epfl(name);
        let h = random_rewrite(&g, 5, 30);
        let r =
            eda_verify::cec_with(&g, &h, &CecOptions::default(), CadicalBackend::new()).unwrap();
        assert_eq!(r.verdict, CecVerdict::Equivalent, "{name}");
    }
}
