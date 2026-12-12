//! Semantic normalisation on a synthetic library: other units, transposed
//! templates, 1-D and scalar tables, multi-pin groups and related-pin
//! lists, latches with expression enables.
#![allow(clippy::unwrap_used, clippy::float_cmp)]

use eda_core::{Ff, FileId, Ps};
use eda_liberty::{BoolExpr, ClockEdge, SequentialKind, TableVariable, TimingSense, parse_liberty};

const LIB: &str = r#"
/* synthetic */
library (synth) {
  time_unit : "100ps";
  capacitive_load_unit (10, ff);
  leakage_power_unit : 1uW;
  voltage_unit : "1mV";
  nom_voltage : 900;
  default_input_pin_cap : 0.5;
  lu_table_template (load_slew) {
    variable_1 : total_output_net_capacitance;
    variable_2 : input_net_transition;
    index_1 ("1, 2"); index_2 ("1, 2, 3");
  }
  lu_table_template (load_only) { variable_1 : total_output_net_capacitance; index_1 ("1, 4"); }
  cell (and2) {
    area : 2;
    cell_leakage_power : 3;
    pin (A, B) { direction : input; }
    pin (Y) {
      direction : output;
      function : "A B";
      timing () {
        related_pin : "A B";
        cell_rise (load_slew) { values ("1, 2, 3", "4, 5, 6"); }
        cell_fall (load_only) { values ("1, 7"); }
        rise_transition (scalar) { values ("0.5"); }
      }
    }
  }
  cell (lat) {
    area : 4;
    dont_use : true;
    latch (S, SN) { enable : "G & !E"; data_in : "D"; }
    pin (Q) { direction : output; function : "SN'"; }
    pin (QN) { direction : output; function : "SN"; }
    pin (G) { direction : input; }
    pin (E) { direction : input; }
    pin (D) { direction : input; }
  }
  cell (tie) { pin (Y) { direction : output; function : "1"; } }
}
"#;

#[test]
fn normalisation() {
    let lib = parse_liberty(LIB, FileId::from_raw(0)).unwrap();
    assert_eq!(lib.units.time_ps, 100.0);
    assert_eq!(lib.units.capacitance_ff, 10.0);
    assert!((lib.nom_voltage.value() - 0.9).abs() < 1e-12);
    let and2 = &lib.cells[lib.cell("and2").unwrap()];
    assert_eq!(and2.leakage.value(), 3e-3);
    assert_eq!(and2.pins.len(), 3);
    assert_eq!(and2.pins[1].name, "B");
    assert_eq!(and2.pins[0].capacitance, Ff(5.0));
    let y = &and2.pins[2];
    assert_eq!(
        y.function,
        Some(BoolExpr::And(vec![BoolExpr::Pin(0), BoolExpr::Pin(1)]))
    );
    // `related_pin : "A B"`: one arc per pin; sense derived from the function.
    assert_eq!(
        y.timing.iter().map(|a| a.related_pin).collect::<Vec<_>>(),
        [0, 1]
    );
    assert!(y.timing.iter().all(|a| a.sense == TimingSense::Positive));
    // Transposed: index_1 = slew (ps), index_2 = load (fF).
    let r = y.timing[0].cell_rise.as_ref().unwrap();
    assert_eq!(r.index_1, [100.0, 200.0, 300.0]);
    assert_eq!(r.index_2, [10.0, 20.0]);
    assert_eq!(r.values, [100.0, 400.0, 200.0, 500.0, 300.0, 600.0]);
    assert_eq!(
        r.variables,
        [TableVariable::InputTransition, TableVariable::OutputLoad]
    );
    assert_eq!(r.lookup(Ps(200.0), Ff(20.0)), Ps(500.0));
    // 1-D load table: index_2 only.
    let f = y.timing[0].cell_fall.as_ref().unwrap();
    assert!(f.index_1.is_empty());
    assert_eq!(f.index_2, [10.0, 40.0]);
    assert_eq!(f.lookup(Ps(1e6), Ff(25.0)), Ps(400.0));
    assert_eq!(
        y.timing[1]
            .rise_transition
            .as_ref()
            .unwrap()
            .lookup(Ps(0.0), Ff(0.0)),
        Ps(50.0)
    );

    let lat = &lib.cells[lib.cell("lat").unwrap()];
    assert!(lat.dont_use && !lat.is_combinational());
    let names: Vec<_> = lat.pins.iter().map(|p| p.name.as_str()).collect();
    assert_eq!(names, ["G", "E", "D", "Q", "QN"]);
    let s = lat.sequential.as_ref().unwrap();
    assert_eq!(s.kind, SequentialKind::Latch);
    assert_eq!(
        (s.clock_pin, s.data_pin, s.output_pin, s.inverted_output_pin),
        (0, 2, 3, Some(4))
    );
    assert_eq!(s.edge, ClockEdge::Rising);
    assert_eq!(lat.pins[3].state_function, Some(BoolExpr::Pin(5)));

    let ids: Vec<_> = lib
        .combinational()
        .map(|c| lib.cells[c].name.as_str())
        .collect();
    assert_eq!(ids, ["and2", "tie"]);
}
