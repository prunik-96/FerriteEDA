# A3.4 status: Liberty adapter, NLDM timing, sky130 mapping

* Branch: `claude/a3-4-sky130` (from `98fc07a`)
* Owns: `crates/eda-map/**`, ADR-021, this file, `HANDOFF-A3.4.md`.
* Decision record: `docs/adr/ADR-021-liberty-mapping.md`.

## Plan

| Step | Content | State |
|---|---|---|
| 1 | adapter `eda_liberty::Library` → `cell::Library` | **done** (`cell::liberty`) |
| 2 | load-independent delays derived from NLDM as ABC `read_lib` (`-S`/`-G`), function classes | **done** |
| 3 | NLDM static timing of a `CellNetlist`, ABC `stime` conventions | **done** (`cell::nldm`) |
| 4 | sky130hd mapping of the EPFL suite, CEC, matcher build time | **done** (all 15 CEC-proven, all options) |
| 5 | `epfl_cell --liberty`, tests on the excerpt, `SKY130_HD_LIB` tests | **done** |
| 6 | ABC comparison (`read_lib; …; topo; stime`) | **blocked**: building ABC in this container was refused by the session's permission check; the example runs all ABC flows with `--abc PATH` once a binary is available |
| 7 | ADR-021, HANDOFF-A3.4 | **done** |

## Public API (additions to `eda_map::cell`; nothing existing changed)

```rust
// cell::liberty
pub const CONST0_NAME: &str = "_const0_";  pub const CONST1_NAME: &str = "_const1_";
pub struct DeriveOptions { pub slew: Option<f64> /*ps; None = ABC default*/, pub gain: f64 /*250 %*/, pub classes: bool /*true*/ }
pub struct SkipCounts { pub dont_use, pub multi_output, pub not_combinational, pub too_many_inputs,
                        pub no_inputs, pub missing_timing, pub class_member: usize }
pub struct CellSource { pub cell: eda_liberty::CellId, pub inputs: Vec<u32>, pub output: u32, pub class: Vec<eda_liberty::CellId> }
pub struct LibertyCells { pub library: Library, pub sources: IndexVec<CellId, Option<CellSource>>,
                          pub slew: f64, pub gain: f64, pub skipped: SkipCounts }
pub fn from_liberty(lib: &eda_liberty::Library, opts: &DeriveOptions) -> Result<LibertyCells, CellDefError>;
pub fn expr_from_liberty(e: &BoolExpr, num_vars: u32) -> Option<Expr>;
pub fn pin_caps(p: &eda_liberty::Pin) -> [f64; 2];                         // rise, fall (fF)
pub fn delay_arcs(out: &eda_liberty::Pin, pin: u32) -> impl Iterator<Item = &TimingArc>;
// cell::nldm
pub struct WireLoad { pub capacitance: f64 /*fF per length*/, pub slope: f64, pub fanout_length: Vec<(u32, f64)> }
impl WireLoad { pub fn wire_cap(&self, fanouts: usize) -> f64; }
pub struct StaOptions { pub input_slew: f64 /*0*/, pub output_load: f64 /*0*/, pub wire_load: Option<WireLoad> /*None*/ }
pub enum StaError { UnknownCell(usize), Shape(usize) }
pub struct NldmTiming { pub arrival: Vec<[f64; 2]>, pub slew: Vec<[f64; 2]>, pub load: Vec<[f64; 2]>,
                        pub delay: f64, pub critical_output: Option<usize> }   // [rise, fall], ps / fF
impl NldmTiming { pub fn signal_arrival(&self, Signal) -> f64;
                  pub fn critical_path(&self, &CellNetlist, &LibertyCells, &eda_liberty::Library) -> Vec<usize>; }
pub fn nldm_timing(net: &CellNetlist, cells: &LibertyCells, liberty: &eda_liberty::Library,
                   opts: &StaOptions) -> Result<NldmTiming, StaError>;
// cell::expr
impl Expr { pub fn constant(value: bool) -> Self; }
```

Tests: `tests/cell_liberty.rs` — on the excerpt: cell list, skip counts
(2 multi-output, 7 non-combinational), names, areas, pin order, functions
vs Liberty truth tables; derived delays vs an independent bilinear lookup
at three (slew, gain) points; proptest `BoolExpr` → `Expr` (n-ary and
empty operators, constants) vs Liberty truth tables; STA of a hand-made
3-cell netlist (fanout, repeated output, PO load, wire load) vs a hand
computation of loads, arrivals and slews by unateness; wire-load table
and extrapolation; malformed netlists rejected. With `SKY130_HD_LIB`:
counts (324 combinational, 80 classes + 2 constants, 10 multi-output,
1 without inputs), default slew 53.1329 ps, matcher build, mapping of
four EPFL designs (delay and area mode) with CEC, BLIF names and STA of
the BLIF read back. Without it the test prints a skip note.

## Conventions (ABC `read_lib` / `stime`, as implemented)

* Delays for the mapper: `(worst cell_rise + worst cell_fall)/2` at slew
  `S` and load `gain/100 · C̄` (cell's average input cap), class average;
  `S` default = `index_1[n/3]` of the smallest inverter (`clkinv_1`):
  53.1329 ps; gain 250 %.
* One cell per function class (smallest area, then name); class members
  counted in `SkipCounts::class_member` (243 on sky130hd).
* STA: PI arrival 0, PI slew 0, PO load 0, no wire load (all options);
  load = Σ pin rise/fall caps; unateness per arc; worst slew over arcs;
  linear extrapolation outside tables; delay = max rise/fall arrival at
  outputs; area = Σ Liberty areas. Times ps, caps fF.
* The mapped BLIF adds a buffer per output that repeats another output's
  driver or is an input (as in A3.3); `epfl_cell` times that BLIF
  netlist (`read_mapped_blif`) separately, which is what ABC's `stime` of
  the BLIF must reproduce.

Points to confirm against ABC when it runs: the slew index (`n/3`), the
load definition (`gain · C̄`), `stime`'s wire-load default (we default to
none), and whether ABC keeps one or all arcs per input pin (sky130's
arcs are unconditional per input, so this should not matter).

## Results (ours; sky130_fd_sc_hd tt 025C 1v80, ORFS 122fe36e)

`cargo run --release -p eda-map --example epfl_cell -- --liberty LIB
[options]`, 15 EPFL designs, 4 vCPU. Area µm², NLDM delay ps (sum over
the designs); every result CEC-proven with `eda_verify::cec`.

| flow | area | NLDM delay | time |
|---|---:|---:|---:|
| ours, default (delay-optimal, all pin permutations) | 365,184.0 | 162,516.4 | 3.9 s |
| ours, `--no-perm` (one pin assignment, as `&nf`) | 355,450.9 | 157,048.4 | 2.1 s |
| ours, `--relax 5` | 344,995.9 | 159,488.1 | 3.8 s |
| ours, `--area` | 282,267.0 | 227,213.5 | 7.4 s |
| ours, `--supergates` | 367,540.0 | 144,966.9 | 13.8 s |
| ours, `--dch` (our `dch` choices) | 344,606.8 | 119,032.3 | 5.9 s |
| ours, `--all-cells` (every drive strength) | 377,339.4 | 143,073.4 | 4.6 s |
| ours, default, STA with the `Small` wire load | 365,184.0 | 171,456.3 | 3.6 s |
| ABC `&nf`, `&nf -p`, `map`, `amap`, `&dch; &nf` | pending | pending | |

Per design (default): adder 5,255.0 / 23,981.5; arbiter 47,056.4 /
5,508.0; bar 11,229.5 / 4,994.4; cavlc 2,188.3 / 1,292.9; ctrl 503.0 /
642.9; dec 1,208.7 / 632.6; i2c 4,256.6 / 1,377.0; int2float 760.7 /
1,000.3; max 11,105.7 / 25,679.1; multiplier 111,483.2 / 31,116.4;
priority 5,288.8 / 18,099.9; router 939.7 / 3,263.4; sin 21,430.6 /
19,655.3; square 69,207.6 / 18,753.1; voter 73,270.3 / 6,519.7.

Observations: the load-independent optimum is not the NLDM optimum —
`--relax 5` and `--no-perm` are smaller *and* faster in NLDM than the
default, and `--all-cells` is 12 % faster (larger drives on loaded nets)
at +3 % area. Load-unaware mapping with minimum-size cells leaves large
fanout delays (e.g. `priority`, `max`); a load-aware pass (sizing or
re-mapping with loads from the first mapping) is the natural next step.

Matcher (sky130hd, 80 classes): 179,256 variants, 25–30 ms; with all 323
cells 275,040 variants, 45 ms; with supergates 1.83 M variants, 0.7 s.

## Requests

* `eda-liberty`: model `wire_load` groups (`capacitance`, `resistance`,
  `slope`, `fanout_length`), `default_wire_load`, `default_wire_load_mode`
  and `wire_load_selection`. Workaround: `eda_map::cell::WireLoad` is
  filled by the caller; `epfl_cell --wire-load` reads the default model
  from the Liberty text.
* Coordinator: an ABC `ff1075f` binary (or permission to build it here)
  to fill the ABC rows and to cross-check `stime` on our BLIFs.

## Open points

* ABC comparison and `stime` cross-check (step 6).
* Load-aware improvement (sizing among `CellSource::class`, buffering).
* Multi-output cells (`fa`, `ha`) not used.
