//! Liberty adapter, derived delays and NLDM timing (`eda_map::cell::liberty`,
//! `eda_map::cell::nldm`) on the checked-in sky130 excerpt, and on the full
//! sky130 hd library when `SKY130_HD_LIB` names it.
#![allow(clippy::unwrap_used, clippy::print_stdout, clippy::float_cmp)]

use eda_core::FileId;
use eda_ir::io::read_aiger;
use eda_liberty::{BoolExpr, Lut, PinDirection, TimingSense};
use eda_map::cell::{
    CONST0_NAME, CONST1_NAME, CellMapOptions, CellNetlist, DeriveOptions, LibertyCells, Matcher,
    Signal, StaOptions, WireLoad, expr_from_liberty, from_liberty, map_cells, nldm_timing,
    read_mapped_blif,
};
use eda_verify::{CecOptions, CecVerdict, cec};
use proptest::prelude::*;

const EXCERPT: &str = include_str!("../../eda-liberty/tests/data/sky130_fd_sc_hd_excerpt.lib");

fn excerpt() -> eda_liberty::Library {
    eda_liberty::parse_liberty(EXCERPT, FileId::from_raw(0)).unwrap()
}

/// Independent bilinear interpolation with linear extrapolation (Liberty
/// NLDM), written out for the tests.
fn hand_lookup(t: &Lut, x: f64, y: f64) -> f64 {
    fn seg(ix: &[f64], v: f64) -> (usize, f64) {
        if ix.len() < 2 {
            return (0, 0.0);
        }
        let mut i = 0;
        while i + 2 < ix.len() && v > ix[i + 1] {
            i += 1;
        }
        (i, (v - ix[i]) / (ix[i + 1] - ix[i]))
    }
    let n2 = t.index_2.len().max(1);
    let (i, u) = seg(&t.index_1, x);
    let (j, w) = seg(&t.index_2, y);
    let v = |r: usize, c: usize| t.values[r * n2 + c];
    let row = |r: usize| {
        if n2 < 2 {
            v(r, 0)
        } else {
            v(r, j) * (1.0 - w) + v(r, j + 1) * w
        }
    };
    if t.index_1.len() < 2 {
        row(0)
    } else {
        row(i) * (1.0 - u) + row(i + 1) * u
    }
}

fn replicate(t: u64, k: usize) -> u64 {
    let mut t = if k == 6 {
        t
    } else {
        t & ((1u64 << (1 << k)) - 1)
    };
    let mut w = 1usize << k;
    while w < 64 {
        t |= t << w;
        w *= 2;
    }
    t
}

/// ABC's merged arc of input `pin`, written out: element-wise maxima of
/// the tables with the first arc's indices, the first arc's sense.
fn hand_merge(out: &eda_liberty::Pin, pin: u32) -> eda_liberty::TimingArc {
    let arcs: Vec<&eda_liberty::TimingArc> = out
        .timing
        .iter()
        .filter(|a| a.related_pin == pin && a.kind.is_delay())
        .collect();
    let mut m = arcs[0].clone();
    for a in &arcs[1..] {
        for (dst, src) in [
            (&mut m.cell_rise, &a.cell_rise),
            (&mut m.cell_fall, &a.cell_fall),
            (&mut m.rise_transition, &a.rise_transition),
            (&mut m.fall_transition, &a.fall_transition),
        ] {
            let (d, s) = (dst.as_mut().unwrap(), src.as_ref().unwrap());
            if d.index_1 == s.index_1 && d.index_2 == s.index_2 {
                for (x, &y) in d.values.iter_mut().zip(&s.values) {
                    *x = x.max(y);
                }
            }
        }
    }
    m
}

#[test]
fn default_is_abc_unit_delay_library() {
    let lib = excerpt();
    let lc = from_liberty(&lib, &DeriveOptions::default()).unwrap();
    assert_eq!(lc.gain, 0.0);
    for c in lc.library.cells() {
        for p in &c.pins {
            assert_eq!((p.rise_block, p.fall_block), (1.0, 1.0), "{}", c.name);
        }
    }
}

#[test]
fn adapter_cells_functions_and_skips() {
    let lib = excerpt();
    let lc = from_liberty(&lib, &DeriveOptions::default()).unwrap();
    let names: Vec<&str> = lc.library.cells().iter().map(|c| c.name.as_str()).collect();
    assert_eq!(
        names,
        [
            CONST0_NAME,
            CONST1_NAME,
            "sky130_fd_sc_hd__nand2_1",
            "sky130_fd_sc_hd__nor2_1",
            "sky130_fd_sc_hd__xor2_1",
            "sky130_fd_sc_hd__mux2_1",
            "sky130_fd_sc_hd__a21oi_1",
            "sky130_fd_sc_hd__o21ai_1",
            "sky130_fd_sc_hd__maj3_1",
        ]
    );
    // fa and conb have two outputs; flops, latches, the clock gate and the
    // tri-state buffer are not combinational.
    assert_eq!(lc.skipped.multi_output, 2);
    assert_eq!(lc.skipped.not_combinational, 7);
    assert_eq!(
        lc.skipped.dont_use + lc.skipped.too_many_inputs + lc.skipped.no_inputs,
        0
    );
    assert_eq!(
        lc.library.const0().map(|c| lc.library.cell(c).area),
        Some(0.0)
    );
    assert!(lc.library.const1().is_some());
    // No inverter in the excerpt: the default slew is 0 and the matcher
    // refuses the library.
    assert_eq!(lc.slew, 0.0);
    assert!(Matcher::new(&lc.library, Vec::new()).is_err());
    for (id, c) in lc.library.cells().iter_enumerated() {
        let Some(src) = &lc.sources[id] else {
            assert!(c.pins.is_empty());
            continue;
        };
        let lcell = &lib.cells[src.cell];
        assert_eq!(c.name, lcell.name);
        assert_eq!(c.area, lcell.area);
        assert_eq!(c.output, lcell.pins[src.output as usize].name);
        // Pin order = Liberty input order.
        let inputs: Vec<&str> = lcell
            .pins
            .iter()
            .filter(|p| p.direction == PinDirection::Input)
            .map(|p| p.name.as_str())
            .collect();
        let ours: Vec<&str> = c.pins.iter().map(|p| p.name.as_str()).collect();
        assert_eq!(ours, inputs);
        // Function = Liberty truth table.
        let k = c.pins.len();
        let f = lcell.pins[src.output as usize].function.as_ref().unwrap();
        let t = f.truth_table(k as u32).words()[0];
        assert_eq!(c.truth, replicate(t, k), "{}", c.name);
        assert_eq!(src.class, vec![src.cell]);
    }
    // Spot checks.
    let tt = |n: &str| {
        let id = lc.library.cell_by_name(n).unwrap();
        lc.library.cell(id).truth & 0xff
    };
    assert_eq!(tt("sky130_fd_sc_hd__nand2_1") & 0xf, 0b0111);
    assert_eq!(tt("sky130_fd_sc_hd__xor2_1") & 0xf, 0b0110);
    assert_eq!(tt("sky130_fd_sc_hd__maj3_1"), 0b1110_1000);
    // mux2: X = S ? A1 : A0 over pins (A0, A1, S).
    assert_eq!(tt("sky130_fd_sc_hd__mux2_1"), 0b1100_1010);
}

#[test]
fn derived_delays_match_hand_lookups() {
    let lib = excerpt();
    for (slew, gain) in [(53.0, 250.0), (10.0, 100.0), (200.0, 400.0)] {
        let lc = from_liberty(
            &lib,
            &DeriveOptions {
                slew: Some(slew),
                gain,
                classes: true,
            },
        )
        .unwrap();
        assert_eq!(lc.slew, slew);
        for (id, c) in lc.library.cells().iter_enumerated() {
            let Some(src) = &lc.sources[id] else { continue };
            let lcell = &lib.cells[src.cell];
            let caps: Vec<f64> = src
                .inputs
                .iter()
                .map(|&p| {
                    let p = &lcell.pins[p as usize];
                    let cap = p.capacitance.value();
                    let r = p.rise_capacitance.map_or(cap, eda_core::Ff::value);
                    let f = p.fall_capacitance.map_or(cap, eda_core::Ff::value);
                    0.5 * (r + f)
                })
                .collect();
            for (k, &p) in src.inputs.iter().enumerate() {
                let out = &lcell.pins[src.output as usize];
                let m = hand_merge(out, p);
                let (cr, cf) = (m.cell_rise.as_ref().unwrap(), m.cell_fall.as_ref().unwrap());
                let at = |l: f64| 0.5 * (hand_lookup(cr, slew, l) + hand_lookup(cf, slew, l));
                let ix = &cr.index_2;
                let (l1, l2) = (ix[0], ix[ix.len() - 2]);
                let d = at(0.0) + gain / 100.0 * (at(l2) - at(l1)) * caps[k] / (l2 - l1);
                let pin = &c.pins[k];
                assert!((pin.rise_block - d).abs() < 1e-9, "{} pin {k}", c.name);
                assert_eq!(pin.rise_block, pin.fall_block);
                assert_eq!(pin.rise_fanout, 0.0);
            }
        }
    }
}

#[test]
fn all_cells_keeps_every_cell() {
    let lib = excerpt();
    let g = DeriveOptions {
        gain: 250.0,
        ..DeriveOptions::default()
    };
    let a = from_liberty(&lib, &g).unwrap();
    let b = from_liberty(
        &lib,
        &DeriveOptions {
            classes: false,
            ..g.clone()
        },
    )
    .unwrap();
    // One cell per function in the excerpt: the same cells either way.
    assert_eq!(a.library.len(), b.library.len());
    assert_eq!(a.skipped.class_member, 0);
}

/// A random Liberty expression over `k` pins.
fn bool_expr(k: u32) -> impl Strategy<Value = BoolExpr> {
    let leaf = prop_oneof![
        any::<bool>().prop_map(BoolExpr::Const),
        (0..k).prop_map(BoolExpr::Pin),
    ];
    leaf.prop_recursive(5, 40, 4, |inner| {
        prop_oneof![
            inner.clone().prop_map(|x| BoolExpr::Not(Box::new(x))),
            prop::collection::vec(inner.clone(), 0..4).prop_map(BoolExpr::And),
            prop::collection::vec(inner.clone(), 0..4).prop_map(BoolExpr::Or),
            prop::collection::vec(inner, 0..4).prop_map(BoolExpr::Xor),
        ]
    })
}

proptest! {
    #[test]
    fn expr_conversion_preserves_function(k in 1u32..=6, e in bool_expr(6)) {
        // Restrict the variables to 0..k by taking them modulo k.
        fn clamp(e: &BoolExpr, k: u32) -> BoolExpr {
            match e {
                BoolExpr::Const(b) => BoolExpr::Const(*b),
                BoolExpr::Pin(i) => BoolExpr::Pin(i % k),
                BoolExpr::Not(x) => BoolExpr::Not(Box::new(clamp(x, k))),
                BoolExpr::And(xs) => BoolExpr::And(xs.iter().map(|x| clamp(x, k)).collect()),
                BoolExpr::Or(xs) => BoolExpr::Or(xs.iter().map(|x| clamp(x, k)).collect()),
                BoolExpr::Xor(xs) => BoolExpr::Xor(xs.iter().map(|x| clamp(x, k)).collect()),
            }
        }
        let e = clamp(&e, k);
        let ours = expr_from_liberty(&e, k).unwrap();
        let want = replicate(e.truth_table(k).words()[0], k as usize);
        prop_assert_eq!(ours.truth(), want);
    }
}

#[test]
fn expr_conversion_rejects_out_of_range_pins() {
    assert!(expr_from_liberty(&BoolExpr::Pin(2), 2).is_none());
    assert!(expr_from_liberty(&BoolExpr::And(vec![]), 0).is_some());
}

/// Hand STA of one arc (positive or negative unate).
fn arc_out(
    a: &eda_liberty::TimingArc,
    arr: [f64; 2],
    slew: [f64; 2],
    load: [f64; 2],
) -> ([f64; 2], [f64; 2]) {
    let (cr, cf) = (a.cell_rise.as_ref().unwrap(), a.cell_fall.as_ref().unwrap());
    let (tr, tf) = (
        a.rise_transition.as_ref().unwrap(),
        a.fall_transition.as_ref().unwrap(),
    );
    let mut o = [f64::NEG_INFINITY; 2];
    let mut s = [f64::NEG_INFINITY; 2];
    let mut edge = |ri: usize, fi: usize| {
        o[0] = o[0].max(arr[ri] + hand_lookup(cr, slew[ri], load[0]));
        o[1] = o[1].max(arr[fi] + hand_lookup(cf, slew[fi], load[1]));
        s[0] = s[0].max(hand_lookup(tr, slew[ri], load[0]));
        s[1] = s[1].max(hand_lookup(tf, slew[fi], load[1]));
    };
    if a.sense != TimingSense::Negative {
        edge(0, 1);
    }
    if a.sense != TimingSense::Positive {
        edge(1, 0);
    }
    (o, s)
}

fn cell(lc: &LibertyCells, name: &str) -> eda_map::cell::CellId {
    lc.library
        .cell_by_name(&format!("sky130_fd_sc_hd__{name}"))
        .unwrap()
}

#[test]
fn sta_matches_hand_computation() {
    let lib = excerpt();
    let lc = from_liberty(&lib, &DeriveOptions::default()).unwrap();
    // n0 = nand2(pi0, pi1); n1 = nor2(n0, pi2); n2 = mux2(n1, pi2, n0)
    // (select n0: two arcs of both senses); n3 = xor2(n0, n2);
    // outputs n1, n3, n3 (n3 drives two outputs).
    let mut net = CellNetlist::new(3);
    let n0 = net
        .add_cell(cell(&lc, "nand2_1"), &[Signal::Input(0), Signal::Input(1)])
        .unwrap();
    let n1 = net
        .add_cell(cell(&lc, "nor2_1"), &[n0, Signal::Input(2)])
        .unwrap();
    let n2 = net
        .add_cell(cell(&lc, "mux2_1"), &[n1, Signal::Input(2), n0])
        .unwrap();
    let n3 = net.add_cell(cell(&lc, "xor2_1"), &[n0, n2]).unwrap();
    for s in [n1, n3, n3] {
        assert!(net.add_output(s));
    }
    let wl = WireLoad {
        capacitance: 0.5,
        slope: 2.0,
        fanout_length: vec![(1, 1.0), (2, 3.0)],
    };
    for (merge_arcs, input_slew, output_load, wire_load) in [
        (true, 0.0, 0.0, None),
        (false, 0.0, 0.0, None),
        (true, 40.0, 5.0, Some(wl.clone())),
        (false, 40.0, 5.0, Some(wl.clone())),
    ] {
        let opts = StaOptions {
            input_slew,
            output_load,
            wire_load,
            merge_arcs,
        };
        let t = nldm_timing(&net, &lc, &opts).unwrap();
        let src = |i: usize| lc.sources[net.cell(i)].as_ref().unwrap();
        let lcell = |i: usize| &lib.cells[src(i).cell];
        let cap = |i: usize, k: usize| {
            let p = &lcell(i).pins[src(i).inputs[k] as usize];
            let c = p.capacitance.value();
            [
                p.rise_capacitance.map_or(c, eda_core::Ff::value),
                p.fall_capacitance.map_or(c, eda_core::Ff::value),
            ]
        };
        let w = |n: usize| opts.wire_load.as_ref().map_or(0.0, |wl| wl.wire_cap(n));
        // Loads: n0 feeds nor2.A, mux2.S and xor2.A; n1 feeds mux2.A0 and
        // one output; n2 feeds xor2.B; n3 drives two outputs.
        let l0 = [0, 1].map(|e| cap(1, 0)[e] + cap(2, 2)[e] + cap(3, 0)[e] + w(3));
        let l1 = [0, 1].map(|e| cap(2, 0)[e] + opts.output_load + w(2));
        let l2 = [0, 1].map(|e| cap(3, 1)[e] + w(1));
        let l3 = [0, 1].map(|_| 2.0 * opts.output_load + w(2));
        for (i, l) in [l0, l1, l2, l3].iter().enumerate() {
            for (got, want) in t.load[i].iter().zip(l) {
                assert!((got - want).abs() < 1e-12, "load {i}");
            }
        }
        let arcs = |i: usize, k: usize| -> Vec<eda_liberty::TimingArc> {
            let out = &lcell(i).pins[src(i).output as usize];
            let p = src(i).inputs[k];
            if opts.merge_arcs {
                vec![hand_merge(out, p)]
            } else {
                out.timing
                    .iter()
                    .filter(|a| a.related_pin == p)
                    .cloned()
                    .collect()
            }
        };
        let fold = |i: usize, ins: &[([f64; 2], [f64; 2])], load: [f64; 2]| {
            let mut o = [0.0f64; 2];
            let mut s = [0.0f64; 2];
            for (k, &(a, sl)) in ins.iter().enumerate() {
                for arc in &arcs(i, k) {
                    let (ao, so) = arc_out(arc, a, sl, load);
                    for e in 0..2 {
                        o[e] = o[e].max(ao[e]);
                        s[e] = s[e].max(so[e]);
                    }
                }
            }
            (o, s)
        };
        let pi = ([0.0; 2], [opts.input_slew; 2]);
        let r0 = fold(0, &[pi, pi], l0);
        let r1 = fold(1, &[r0, pi], l1);
        let r2 = fold(2, &[r1, pi, r0], l2);
        let r3 = fold(3, &[r0, r2], l3);
        for (i, r) in [r0, r1, r2, r3].iter().enumerate() {
            for e in 0..2 {
                assert!((t.arrival[i][e] - r.0[e]).abs() < 1e-9, "arrival {i} {e}");
                assert!((t.slew[i][e] - r.1[e]).abs() < 1e-9, "slew {i} {e}");
            }
        }
        // nand2 is negative unate: its rise follows the inputs' fall.
        assert!(arcs(0, 0).iter().all(|a| a.sense == TimingSense::Negative));
        // The mux select has two arcs of opposite senses.
        let sel = &lcell(2).pins[src(2).output as usize];
        let senses: Vec<TimingSense> = sel
            .timing
            .iter()
            .filter(|a| a.related_pin == src(2).inputs[2])
            .map(|a| a.sense)
            .collect();
        assert!(senses.len() == 2 && senses[0] != senses[1]);
        let want = r3.0[0].max(r3.0[1]).max(r1.0[0].max(r1.0[1]));
        assert!((t.delay - want).abs() < 1e-9);
        assert!(t.critical_output.is_some());
        let path = t.critical_path(&net, &lc, &opts);
        assert_eq!(path.first(), Some(&0));
        assert!(t.delay > 0.0);
    }
}

#[test]
fn wire_load_table_and_extrapolation() {
    let wl = WireLoad {
        capacitance: 2.0,
        slope: 10.0,
        fanout_length: vec![(1, 1.0), (2, 3.0), (4, 4.0)],
    };
    assert_eq!(wl.wire_cap(0), 0.0);
    assert_eq!(wl.wire_cap(1), 2.0);
    assert_eq!(wl.wire_cap(2), 6.0);
    assert_eq!(wl.wire_cap(3), 26.0); // 3 + 1·10, ×2
    assert_eq!(wl.wire_cap(4), 8.0);
    assert_eq!(wl.wire_cap(6), 48.0); // 4 + 2·10, ×2
}

#[test]
fn sta_rejects_foreign_netlists() {
    let lib = excerpt();
    let lc = from_liberty(&lib, &DeriveOptions::default()).unwrap();
    let mut net = CellNetlist::new(1);
    // A constant pseudo cell with a fanin does not fit.
    let c0 = lc.library.const0().unwrap();
    net.add_cell(c0, &[Signal::Input(0)]);
    assert!(nldm_timing(&net, &lc, &StaOptions::default()).is_err());
}

/// Full sky130 hd library from `SKY130_HD_LIB`, if set.
fn sky130() -> Option<eda_liberty::Library> {
    let Some(p) = std::env::var_os("SKY130_HD_LIB") else {
        println!("SKY130_HD_LIB is not set: skipping the full-library test");
        return None;
    };
    let text = std::fs::read_to_string(p).unwrap();
    Some(eda_liberty::parse_liberty(&text, FileId::from_raw(0)).unwrap())
}

#[test]
fn sky130_full_library_maps_epfl() {
    let Some(lib) = sky130() else { return };
    let unit = from_liberty(&lib, &DeriveOptions::default()).unwrap();
    // ABC's unit-delay library: every taken cell plus the constants.
    assert_eq!(unit.library.len(), 325);
    let lc = from_liberty(
        &lib,
        &DeriveOptions {
            gain: 250.0,
            ..DeriveOptions::default()
        },
    )
    .unwrap();
    // 324 single-output combinational cells: one has no inputs; 80
    // function classes remain, plus the two pseudo constants.
    assert_eq!(lib.combinational().count(), 324);
    assert_eq!(lc.skipped.no_inputs, 1);
    assert_eq!(lc.skipped.multi_output, 10);
    assert_eq!(lc.library.len(), 82);
    assert_eq!(lc.skipped.class_member, 243);
    // ABC's default slew: index_1[7/3] of the inverter class representative.
    assert!((lc.slew - 53.1329).abs() < 1e-6, "slew {}", lc.slew);
    let t = std::time::Instant::now();
    let m = Matcher::new(&lc.library, Vec::new()).unwrap();
    println!("matcher: {} variants in {:?}", m.num_matches(), t.elapsed());
    let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/../eda-verify/tests/data/epfl");
    for d in ["ctrl", "int2float", "router", "cavlc"] {
        let g = read_aiger(&std::fs::read(format!("{dir}/{d}.aig")).unwrap()).unwrap();
        for opts in [
            CellMapOptions::default(),
            CellMapOptions {
                area_only: true,
                ..CellMapOptions::default()
            },
        ] {
            let r = map_cells(&g, &m, &lc.library, &opts).unwrap();
            let mapped = r.netlist.to_aig(&lc.library).unwrap();
            let v = cec(&g, &mapped, &CecOptions::default()).unwrap().verdict;
            assert!(matches!(v, CecVerdict::Equivalent), "{d}");
            let t = nldm_timing(&r.netlist, &lc, &StaOptions::default()).unwrap();
            assert!(t.delay > 0.0);
            // The BLIF names Liberty cells and pins and reads back.
            let (blif, _) = r.netlist.to_blif(&lc.library, d).unwrap();
            assert!(blif.contains(".gate sky130_fd_sc_hd__"));
            let back = read_mapped_blif(&blif, &lc.library).unwrap();
            assert!(nldm_timing(&back, &lc, &StaOptions::default()).is_ok());
            println!("{d}: area {:.1} NLDM delay {:.1} ps", r.stats.area, t.delay);
        }
    }
}
