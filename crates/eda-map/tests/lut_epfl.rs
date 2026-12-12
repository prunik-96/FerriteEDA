//! LUT-6 mapping of the 15 EPFL designs, every result proven equivalent
//! with `eda_verify::cec`; small designs also after `dch` (choices) and in
//! area-only mode.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use eda_ir::Aig;
use eda_ir::io::read_aiger;
use eda_map::lut::{self, LutParams};
use eda_verify::CecVerdict;
use std::path::PathBuf;

fn epfl(name: &str) -> Aig {
    let dir = std::env::var_os("EPFL_DIR").map_or_else(
        || PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../eda-verify/tests/data/epfl"),
        PathBuf::from,
    );
    read_aiger(&std::fs::read(dir.join(format!("{name}.aig"))).unwrap()).unwrap()
}

const ALL: [&str; 15] = [
    "adder",
    "arbiter",
    "bar",
    "cavlc",
    "ctrl",
    "dec",
    "i2c",
    "int2float",
    "max",
    "multiplier",
    "priority",
    "router",
    "sin",
    "square",
    "voter",
];
const SMALL: [&str; 8] = [
    "adder",
    "cavlc",
    "ctrl",
    "dec",
    "i2c",
    "int2float",
    "priority",
    "router",
];

fn check(name: &str, reference: &Aig, mapped: &Aig, p: &LutParams) -> lut::LutMapping {
    let m = lut::map(mapped, p).unwrap();
    for l in m.network.luts() {
        assert!(l.fanins.len() <= p.lut_size, "{name}");
    }
    assert_eq!(
        m.network.check_equivalence(reference).unwrap(),
        CecVerdict::Equivalent,
        "{name}"
    );
    m
}

#[test]
fn all_designs_map_equivalently() {
    for name in ALL {
        let g = epfl(name);
        let m = check(name, &g, &g, &LutParams::default());
        assert_eq!(Some(m.network.depth()), m.stats.target, "{name}");
    }
}

#[test]
fn choices_and_area_mode_on_small_designs() {
    for name in SMALL {
        let g = epfl(name);
        let mut h = g.clone();
        let mut ctx = eda_synth::PassCtx::new();
        ctx.verify = eda_synth::VerifyMode::Off;
        eda_synth::run(&mut h, "dch", &mut ctx).unwrap();
        let d = check(name, &g, &h, &LutParams::default());
        // The BLIF of the mapping reads back as the design.
        let back = eda_ir::io::read_blif(&d.network.to_blif()).unwrap();
        let v = eda_verify::cec(&g, &back, &eda_verify::CecOptions::default()).unwrap();
        assert_eq!(v.verdict, CecVerdict::Equivalent, "{name}: BLIF");
        let a = check(
            name,
            &g,
            &h,
            &LutParams {
                area_only: true,
                ..LutParams::default()
            },
        );
        assert!(a.stats.target.is_none());
    }
}

#[test]
fn mapping_is_deterministic() {
    let g = epfl("sin");
    let a = lut::map(&g, &LutParams::default()).unwrap();
    let b = lut::map(&g.clone(), &LutParams::default()).unwrap();
    assert_eq!(a.network, b.network);
    assert_eq!(a.network.to_blif(), b.network.to_blif());
}
