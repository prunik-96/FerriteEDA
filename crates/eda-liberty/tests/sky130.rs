//! sky130_fd_sc_hd: the checked-in excerpt (16 cells) and, when env
//! `SKY130_HD_LIB` points at the full tt corner file, all 428 cells.
#![allow(clippy::unwrap_used, clippy::float_cmp, clippy::print_stderr)]

use eda_core::{Ff, FileId, Ps};
use eda_liberty::{
    BoolExpr, Cell, ClearPresetValue, ClockEdge, Library, PinDirection, SequentialKind,
    TableVariable, TimingSense, TimingType, parse_liberty,
};

const EXCERPT: &str = include_str!("data/sky130_fd_sc_hd_excerpt.lib");
const P: &str = "sky130_fd_sc_hd__";

fn excerpt() -> Library {
    parse_liberty(EXCERPT, FileId::from_raw(0)).unwrap()
}

fn cell<'l>(lib: &'l Library, name: &str) -> &'l Cell {
    &lib.cells[lib.cell(&format!("{P}{name}")).unwrap()]
}

/// Checks `pin`'s function against `f`, which reads input values by name.
fn check_function(c: &Cell, pin: &str, f: impl Fn(&dyn Fn(&str) -> bool) -> bool) {
    let n = c.num_inputs();
    let p = &c.pins[c.pin(pin).unwrap() as usize];
    let tt = p.function.as_ref().unwrap().truth_table(n);
    for m in 0..(1usize << n) {
        let val = |name: &str| (m >> c.pin(name).unwrap()) & 1 == 1;
        assert_eq!(tt.bit(m), f(&val), "{} {pin} minterm {m}", c.name);
    }
}

#[test]
fn truth_tables() {
    let lib = excerpt();
    check_function(cell(&lib, "nand2_1"), "Y", |v| !(v("A") && v("B")));
    check_function(cell(&lib, "nor2_1"), "Y", |v| !(v("A") || v("B")));
    check_function(cell(&lib, "xor2_1"), "X", |v| v("A") ^ v("B"));
    check_function(cell(&lib, "mux2_1"), "X", |v| {
        if v("S") { v("A1") } else { v("A0") }
    });
    check_function(cell(&lib, "a21oi_1"), "Y", |v| {
        !((v("A1") && v("A2")) || v("B1"))
    });
    check_function(cell(&lib, "o21ai_1"), "Y", |v| {
        !((v("A1") || v("A2")) && v("B1"))
    });
    let maj = |a: bool, b: bool, c: bool| u8::from(a) + u8::from(b) + u8::from(c) >= 2;
    check_function(cell(&lib, "maj3_1"), "X", |v| maj(v("A"), v("B"), v("C")));
    let fa = cell(&lib, "fa_1");
    check_function(fa, "COUT", |v| maj(v("A"), v("B"), v("CIN")));
    check_function(fa, "SUM", |v| v("A") ^ v("B") ^ v("CIN"));
    let conb = cell(&lib, "conb_1");
    assert_eq!(
        conb.pins[conb.pin("HI").unwrap() as usize].function,
        Some(BoolExpr::Const(true))
    );
    assert_eq!(
        conb.pins[conb.pin("LO").unwrap() as usize].function,
        Some(BoolExpr::Const(false))
    );
}

#[test]
fn units_pins_and_tables() {
    let lib = excerpt();
    assert_eq!(lib.cells.len(), 16);
    assert_eq!(lib.name, "sky130_fd_sc_hd__tt_025C_1v80");
    assert_eq!(lib.nom_voltage.value(), 1.8);
    assert_eq!(lib.nom_temperature, 25.0);
    assert_eq!(lib.units.time_ps, 1000.0);
    assert_eq!(lib.units.capacitance_ff, 1000.0);
    assert_eq!(lib.default_max_transition, Some(Ps(1500.0)));
    let nand = cell(&lib, "nand2_1");
    // pg_pins are not pins; inputs come first.
    let names: Vec<_> = nand.pins.iter().map(|p| p.name.as_str()).collect();
    assert_eq!(names, ["A", "B", "Y"]);
    assert_eq!(nand.area, 3.7536);
    assert!((nand.leakage.value() - 0.002_117_96e-6).abs() < 1e-18);
    assert_eq!(nand.leakage_states.len(), 4);
    assert!((nand.pins[0].capacitance.value() - 2.315).abs() < 1e-9);
    let y = &nand.pins[2];
    assert!((y.max_capacitance.unwrap().value() - 166.636).abs() < 1e-6);
    assert_eq!(y.timing.len(), 2);
    let arc = &y.timing[0];
    assert_eq!(
        (arc.related_pin, arc.kind, arc.sense),
        (0, TimingType::Combinational, TimingSense::Negative)
    );
    let t = arc.cell_fall.as_ref().unwrap();
    assert_eq!(
        t.variables,
        [TableVariable::InputTransition, TableVariable::OutputLoad]
    );
    assert_eq!(
        (t.index_1.len(), t.index_2.len(), t.values.len()),
        (7, 7, 49)
    );
    assert!((t.index_1[0] - 10.0).abs() < 1e-9 && (t.index_2[0] - 0.5).abs() < 1e-9);
    assert!((t.values[0] - 20.6305).abs() < 1e-9);
    // Exact on grid points.
    for (i, &s) in t.index_1.iter().enumerate() {
        for (j, &l) in t.index_2.iter().enumerate() {
            assert_eq!(t.lookup(Ps(s), Ff(l)).value(), t.values[i * 7 + j]);
        }
    }
    // Internal power: one 1-D table per input edge, 2-D per output arc.
    assert_eq!(nand.pins[0].internal_power.len(), 1);
    let ip = &y.internal_power[0];
    assert_eq!(ip.related_pin, Some(0));
    assert_eq!(ip.fall_power.as_ref().unwrap().values.len(), 49);
    let ipin = nand.pins[0].internal_power[0].rise_power.as_ref().unwrap();
    assert_eq!((ipin.index_1.len(), ipin.index_2.len()), (7, 0));
    assert!((ipin.values[0] + 3.8955).abs() < 1e-9); // -0.0038955 pJ in fJ
}

#[test]
fn combinational_set() {
    let lib = excerpt();
    let names: Vec<_> = lib
        .combinational()
        .map(|c| lib.cells[c].name.trim_start_matches(P))
        .collect();
    assert_eq!(
        names,
        [
            "nand2_1", "nor2_1", "xor2_1", "mux2_1", "a21oi_1", "o21ai_1", "maj3_1"
        ]
    );
}

#[test]
fn flip_flops_latches_clock_gates_tristate() {
    let lib = excerpt();
    let d = cell(&lib, "dfrtp_1");
    let s = d.sequential.as_ref().unwrap();
    let pin = |c: &Cell, n: &str| c.pin(n).unwrap();
    assert_eq!(s.kind, SequentialKind::FlipFlop);
    assert_eq!(
        (s.clock_pin, s.data_pin, s.output_pin),
        (pin(d, "CLK"), pin(d, "D"), pin(d, "Q"))
    );
    assert_eq!(
        (s.edge, s.reset, s.set),
        (ClockEdge::Rising, Some((pin(d, "RESET_B"), false)), None)
    );
    assert_eq!(d.state_vars, ["IQ"]);
    let q = &d.pins[pin(d, "Q") as usize];
    assert!(q.function.is_none());
    assert_eq!(q.state_function, Some(BoolExpr::Pin(d.pins.len() as u32)));
    let setup: Vec<_> = d.pins[pin(d, "D") as usize]
        .timing
        .iter()
        .map(|a| a.kind)
        .collect();
    assert_eq!(setup, [TimingType::SetupRising, TimingType::HoldRising]);
    let c = d.pins[pin(d, "D") as usize].timing[0]
        .rise_constraint
        .as_ref()
        .unwrap();
    assert_eq!(
        c.variables,
        [
            TableVariable::InputTransition,
            TableVariable::ConstrainedTransition
        ]
    );
    assert_eq!(c.values.len(), 9);
    let mpw = &d.pins[pin(d, "CLK") as usize].timing[0];
    assert_eq!(mpw.kind, TimingType::MinPulseWidth);
    assert_eq!(mpw.related_output_pin, Some(pin(d, "Q")));
    assert_eq!(mpw.rise_constraint.as_ref().unwrap().index_2.len(), 0);

    let b = cell(&lib, "dfbbn_1");
    let s = b.sequential.as_ref().unwrap();
    assert_eq!(s.edge, ClockEdge::Falling);
    assert_eq!(s.inverted_output_pin, Some(pin(b, "Q_N")));
    assert_eq!(s.set, Some((pin(b, "SET_B"), false)));
    assert_eq!(
        (s.clear_preset_var1, s.clear_preset_var2),
        (Some(ClearPresetValue::High), Some(ClearPresetValue::Low))
    );

    let e = cell(&lib, "edfxtp_1");
    let s = e.sequential.as_ref().unwrap();
    assert_eq!(s.data_pin, pin(e, "D"));
    let nv = e.pins.len() as u32 + 1;
    let tt = s.next_state.as_ref().unwrap().truth_table(nv);
    let iq = e.pins.len();
    for m in 0..(1usize << nv) {
        let v = |i: u32| (m >> i) & 1 == 1;
        let (dd, de, q) = (v(pin(e, "D")), v(pin(e, "DE")), (m >> iq) & 1 == 1);
        assert_eq!(tt.bit(m), (dd && de) || (q && !de));
    }

    // Scan flop: the pins of `test_cell` are not cell pins.
    let sd = cell(&lib, "sdfrtp_1");
    assert_eq!(sd.pins.len(), 6);
    assert_eq!(sd.sequential.as_ref().unwrap().data_pin, pin(sd, "D"));

    let l = cell(&lib, "dlxtp_1");
    let s = l.sequential.as_ref().unwrap();
    assert_eq!(s.kind, SequentialKind::Latch);
    assert_eq!(
        (s.clock_pin, s.data_pin, s.edge),
        (pin(l, "GATE"), pin(l, "D"), ClockEdge::Rising)
    );

    let g = cell(&lib, "dlclkp_1");
    let s = g.sequential.as_ref().unwrap();
    assert_eq!(s.kind, SequentialKind::Statetable);
    assert_eq!(
        (s.clock_pin, s.data_pin, s.output_pin),
        (pin(g, "CLK"), pin(g, "GATE"), pin(g, "GCLK"))
    );
    assert_eq!(s.statetable.as_ref().unwrap().inputs, ["CLK", "GATE"]);
    assert_eq!(
        g.pins[pin(g, "M0") as usize].direction,
        PinDirection::Internal
    );
    let gclk = g.pins[pin(g, "GCLK") as usize]
        .state_function
        .as_ref()
        .unwrap();
    assert_eq!(
        *gclk,
        BoolExpr::And(vec![
            BoolExpr::Pin(pin(g, "CLK")),
            BoolExpr::Pin(pin(g, "M0"))
        ])
    );

    let t = cell(&lib, "ebufn_1");
    assert!(t.is_tri_state() && !t.is_combinational());
    let z = &t.pins[pin(t, "Z") as usize];
    assert_eq!(z.three_state, Some(BoolExpr::Pin(pin(t, "TE_B"))));
    assert_eq!(z.function, Some(BoolExpr::Pin(pin(t, "A"))));
    let kinds: Vec<_> = z.timing.iter().map(|a| a.kind).collect();
    assert!(
        kinds.contains(&TimingType::ThreeStateEnable)
            && kinds.contains(&TimingType::ThreeStateDisable)
    );
}

/// All 428 cells of the full file (env `SKY130_HD_LIB`).
#[test]
fn full_sky130_hd() {
    let Ok(path) = std::env::var("SKY130_HD_LIB") else {
        eprintln!("SKY130_HD_LIB not set: skipping the full sky130_fd_sc_hd test");
        return;
    };
    let text = std::fs::read_to_string(path).unwrap();
    let t0 = std::time::Instant::now();
    let lib = parse_liberty(&text, FileId::from_raw(0)).unwrap();
    let dt = t0.elapsed();
    let n = lib.cells.len();
    let comb = lib.combinational().count();
    let seq = lib.cells.iter().filter(|c| c.sequential.is_some()).count();
    let ff = lib
        .cells
        .iter()
        .filter(|c| {
            c.sequential
                .as_ref()
                .is_some_and(|s| s.kind == SequentialKind::FlipFlop)
        })
        .count();
    let latch = lib
        .cells
        .iter()
        .filter(|c| {
            c.sequential
                .as_ref()
                .is_some_and(|s| s.kind == SequentialKind::Latch)
        })
        .count();
    let tri = lib.cells.iter().filter(|c| c.is_tri_state()).count();
    let multi = lib
        .cells
        .iter()
        .filter(|c| c.sequential.is_none() && c.outputs().count() > 1)
        .count();
    let nofunc = lib
        .cells
        .iter()
        .filter(|c| {
            c.sequential.is_none()
                && !c.is_tri_state()
                && !c.pins.iter().any(|p| p.function.is_some())
        })
        .count();
    eprintln!(
        "sky130 hd: {n} cells in {dt:?}; combinational {comb}, sequential {seq} (ff {ff}, latch {latch}), \
         tri-state {tri}, multi-output {multi}, no function {nofunc}"
    );
    assert_eq!(n, 428);
    assert_eq!((ff, latch, seq, tri), (45, 18, 69, 13));
    assert_eq!(comb, 324);
    for id in lib.combinational() {
        let c = &lib.cells[id];
        let out = c.outputs().next().unwrap();
        let tt = c.pins[out as usize]
            .function
            .as_ref()
            .unwrap()
            .truth_table(c.num_inputs());
        assert_eq!(tt.num_vars(), c.num_inputs());
        assert!(c.area > 0.0, "{}", c.name);
    }
}
