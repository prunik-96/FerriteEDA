# A3.4 status: Liberty adapter, NLDM timing, sky130 mapping

* Branch: `claude/a3-4-sky130` (from `98fc07a`)
* Owns: `crates/eda-map/**`, ADR-021, this file, `HANDOFF-A3.4.md`.
* Decision record: `docs/adr/ADR-021-liberty-mapping.md`.

## Plan

| Step | Content | State |
|---|---|---|
| 1 | adapter `eda_liberty::Library` → `cell::Library` | **done** (`cell::liberty`) |
| 2 | load-independent delays as ABC `read_lib` (unit delay; `-S`/`-G` NLDM-derived), function classes | **done**, equal to ABC's genlib |
| 3 | NLDM static timing of a `CellNetlist`, ABC `stime` conventions | **done** (`cell::nldm`), equal to ABC's `stime` |
| 4 | sky130hd mapping of the EPFL suite, CEC, matcher build time | **done** |
| 5 | `epfl_cell --liberty`, tests on the excerpt, `SKY130_HD_LIB` tests | **done** |
| 6 | ABC comparison (`read_lib; …; topo; stime`) | **done** |
| 7 | ADR-021, HANDOFF-A3.4 | **done** |

## Public API (additions to `eda_map::cell`; nothing existing changed)

```rust
// cell::liberty
pub const CONST0_NAME: &str = "_const0_";  pub const CONST1_NAME: &str = "_const1_";
pub struct DeriveOptions { pub slew: Option<f64> /*ps; None = ABC*/, pub gain: f64 /*0 = ABC unit delay*/, pub classes: bool /*true*/ }
pub struct SkipCounts { pub dont_use, pub multi_output, pub not_combinational, pub too_many_inputs,
                        pub no_inputs, pub missing_timing, pub class_member: usize }
pub struct PinTiming { pub sense: TimingSense, pub cell_rise: Lut, pub cell_fall: Lut,
                       pub rise_transition: Lut, pub fall_transition: Lut }
impl PinTiming { pub fn from_arc(&TimingArc) -> Option<Self>; pub fn merge(&[PinTiming]) -> Option<Self>;
                 pub fn propagate(&self, a: [f64; 2], s: [f64; 2], load: [f64; 2], arr: &mut [f64; 2], slew: &mut [f64; 2]); }
pub struct CellSource { pub cell: eda_liberty::CellId, pub inputs: Vec<u32>, pub output: u32, pub class: Vec<eda_liberty::CellId>,
                        pub caps: Vec<[f64; 2]>, pub merged: Vec<PinTiming>, pub arcs: Vec<Vec<PinTiming>> }
pub struct LibertyCells { pub library: Library, pub sources: IndexVec<CellId, Option<CellSource>>,
                          pub slew: f64, pub gain: f64, pub skipped: SkipCounts }
pub fn from_liberty(lib: &eda_liberty::Library, opts: &DeriveOptions) -> Result<LibertyCells, CellDefError>;
pub fn expr_from_liberty(e: &BoolExpr, num_vars: u32) -> Option<Expr>;
pub fn pin_caps(p: &eda_liberty::Pin) -> [f64; 2];                         // rise, fall (fF)
pub fn delay_arcs(out: &eda_liberty::Pin, pin: u32) -> impl Iterator<Item = &TimingArc>;
// cell::nldm
pub struct WireLoad { pub capacitance: f64 /*fF per length*/, pub slope: f64, pub fanout_length: Vec<(u32, f64)> }
impl WireLoad { pub fn wire_cap(&self, fanouts: usize) -> f64; }
pub struct StaOptions { pub input_slew: f64 /*0*/, pub output_load: f64 /*0*/, pub wire_load: Option<WireLoad> /*None*/,
                        pub merge_arcs: bool /*true = ABC*/ }
pub enum StaError { UnknownCell(usize), Shape(usize) }
pub struct NldmTiming { pub arrival: Vec<[f64; 2]>, pub slew: Vec<[f64; 2]>, pub load: Vec<[f64; 2]>,
                        pub delay: f64, pub critical_output: Option<usize> }   // [rise, fall], ps / fF
impl NldmTiming { pub fn signal_arrival(&self, Signal) -> f64;
                  pub fn critical_path(&self, &CellNetlist, &LibertyCells, &StaOptions) -> Vec<usize>; }
pub fn nldm_timing(net: &CellNetlist, cells: &LibertyCells, opts: &StaOptions) -> Result<NldmTiming, StaError>;
// cell::expr
impl Expr { pub fn constant(value: bool) -> Self; }
```

Tests (`tests/cell_liberty.rs`, 10): on the excerpt — cell list, skip
counts (2 multi-output, 7 non-combinational), names, areas, pin order,
functions vs Liberty truth tables; default = unit delays; derived delays
(gain mode) vs an independent bilinear lookup and ABC's linear formula at
three (slew, gain) points; proptest `BoolExpr` → `Expr` (n-ary and empty
operators, constants); STA of a hand-made 4-cell netlist (fanout,
repeated output, mux select with two arcs of opposite senses, PO load,
wire load; merged and unmerged arcs) vs a hand computation of loads,
arrivals and slews; wire-load table and extrapolation; malformed
netlists rejected. With `SKY130_HD_LIB`: counts (324 combinational →
323 + 2 constants in unit mode; 80 classes + 2 constants with gain 250;
10 multi-output, 1 without inputs), default slew 53.1329 ps, matcher
build, mapping of four EPFL designs (delay and area mode) with CEC, BLIF
names, STA of the BLIF read back. Without it the test prints a skip note.
eda-map: 68 tests in all.

## Conventions (as ABC `ff1075f`, verified)

* `read_lib` without `-G` (our `gain = 0`, default): unit-delay library,
  every cell, pin delay 1. `-G g` (our `gain = g`): NLDM-derived delays,
  one gate per function class (smallest average input cap, then name),
  class-average delay `A(0) + g/100·(A(L₂)−A(L₁))·Cᵢ/(L₂−L₁)` at slew
  `index_1[n/3]` of the inverter representative (53.1329 ps). Our 82
  gates at `g = 250` equal `dump_genlib -G 250 -M 0` (names, areas, pin
  delays to two decimals). ABC's `map` ignores the `read_lib` genlib and
  always derives its own with `-G 250` (`Abc_NtkMap`).
* Multi-output cells: skipped by us; ABC's unit library lists each output
  of `fa`/`ha` as a gate of the full cell's area (dominated by the
  smaller `maj3`/`xor3`/`and2`/`xor2` with the same unit delays), its
  `-G` library skips them.
* Arcs: one merged worst-case arc per input, first arc's sense (43
  sky130hd pins have two arcs of opposite senses; `merge_arcs: false`
  times them exactly).
* STA: PI arrival 0, PI slew 0, PO load 0, no wire load (`stime` without
  `-c`; options for all); load = Σ pin rise/fall caps; worst slew over
  arcs; linear extrapolation outside tables; delay = max rise/fall
  arrival at outputs; area = Σ Liberty areas. ps, fF, µm².
* ABC reads our BLIF (`read_lib; read_blif`): outputs that repeat a
  driver or are inputs get a buffer in the BLIF (A3.3); `epfl_cell`
  times that BLIF netlist separately. ABC's `topo; stime` of our BLIF
  equals our STA on all 15 designs in all four runs below (delay to
  0.01 ps, area to ABC's two decimals), and ABC `cec -n` proves every
  BLIF equivalent.

## Results (sky130_fd_sc_hd tt 025C 1v80, ORFS 122fe36e; ABC ff1075f)

`cargo run --release -p eda-map --example epfl_cell -- --liberty LIB
[--gain 250] [options] --abc PATH/abc`; 15 EPFL designs, 4 vCPU. Area
µm², NLDM delay ps (`topo; stime`), sums over the designs; every result
CEC-proven (ours and ABC's `cec`).

### NLDM-derived library (`--gain 250` / `read_lib -G 250`; `map`'s own library)

| flow | area | NLDM delay | vs `&nf` |
|---|---:|---:|---|
| ABC `&nf` | 341,592.6 | 146,018.4 | |
| ABC `&nf -p` | 340,673.0 | 146,165.4 | |
| ABC `map` | 342,606.1 | 145,515.9 | |
| ABC `amap` | 292,671.9 | 208,726.4 | |
| ours, default | 345,642.7 | 142,240.4 | +1.2 % / −2.6 % |
| ours, `--relax 0.5` | 342,200.7 | 141,551.6 | +0.2 % / −3.1 % |
| ours, `--relax 1` | 334,067.9 | 146,265.1 | −2.2 % / +0.2 % |
| ours, `--relax 3` | 327,116.2 | 150,615.1 | −4.2 % / +3.1 % |
| ours, `--no-perm` | 337,951.6 | 154,887.3 | −1.1 % / +6.1 % |
| ours, `--supergates` | 342,653.6 | 133,751.0 | +0.3 % / −8.4 % |
| **ours, `--supergates --relax 2`** | **325,846.3** | **135,708.5** | **−4.6 % / −7.1 %** |
| ours, `--area` | 286,957.7 | 226,864.1 | (vs `amap`: −2.0 % / +8.7 %) |
| ABC `&dch; &nf` | 335,654.4 | 121,114.8 | |
| ABC `&dch; &nf -p` | 329,207.0 | 119,610.1 | |
| ABC `dch; map` | 327,923.2 | 119,115.5 | |
| **ours, `--dch`** | **325,704.9** | **114,911.1** | −3.0 % / −5.1 % vs `&dch; &nf` |

Per design (`--gain 250`, default options; area / NLDM delay):

| design | ANDs | ours | ABC `&nf` | `&nf -p` | `map` | `amap` |
|---|---:|---:|---:|---:|---:|---:|
| adder | 1020 | 4097.7 / 16225.76 | 4539.4 / 16219.67 | 4101.4 / 15963.61 | 4082.7 / 16195.51 | 3349.5 / 30578.67 |
| arbiter | 11839 | 40332.4 / 5837.48 | 40332.4 / 6295.95 | 40332.4 / 5837.48 | 39769.4 / 7797.47 | 47534.3 / 12012.69 |
| bar | 3336 | 10908.0 / 4724.62 | 10812.9 / 4940.08 | 10903.0 / 4816.15 | 10896.7 / 4816.15 | 8623.3 / 5538.31 |
| cavlc | 693 | 2114.5 / 1327.20 | 2142.1 / 1301.56 | 2108.3 / 1346.44 | 2099.5 / 1527.28 | 2099.5 / 1947.27 |
| ctrl | 172 | 465.4 / 776.14 | 493.0 / 695.87 | 484.2 / 589.56 | 479.2 / 603.73 | 554.3 / 982.92 |
| dec | 304 | 1186.1 / 635.01 | 1203.7 / 642.70 | 1198.7 / 635.01 | 1186.1 / 635.01 | 1214.9 / 804.38 |
| i2c | 1342 | 4232.8 / 1669.04 | 4300.4 / 1352.23 | 4297.9 / 1449.02 | 4408.0 / 1464.26 | 4307.9 / 1815.49 |
| int2float | 260 | 728.2 / 948.86 | 739.5 / 953.83 | 730.7 / 956.84 | 730.7 / 963.89 | 708.2 / 1374.67 |
| max | 2865 | 11345.9 / 24616.97 | 10906.7 / 27766.09 | 11031.8 / 24360.75 | 11596.1 / 25239.10 | 9218.8 / 40544.62 |
| multiplier | 27061 | 102721.0 / 25364.16 | 98127.9 / 24576.96 | 98011.5 / 30698.98 | 99859.5 / 24887.12 | 81394.3 / 30628.33 |
| priority | 978 | 4286.6 / 14675.20 | 4241.6 / 14554.69 | 4271.6 / 14626.36 | 4433.0 / 16868.82 | 3364.5 / 17971.22 |
| router | 257 | 939.7 / 3093.08 | 1019.7 / 3336.20 | 928.4 / 3199.77 | 1017.2 / 3139.05 | 955.9 / 4734.73 |
| sin | 5416 | 21257.9 / 18670.84 | 21099.0 / 18927.44 | 21252.9 / 18341.91 | 21080.2 / 17998.08 | 17359.2 / 26479.96 |
| square | 18484 | 68076.5 / 17482.18 | 66522.6 / 17557.10 | 65686.8 / 17049.08 | 67840.1 / 16658.66 | 61169.9 / 24953.00 |
| voter | 13758 | 72950.0 / 6193.90 | 75112.0 / 6898.00 | 75333.5 / 6294.39 | 73127.6 / 6721.81 | 50817.5 / 8360.12 |

### Unit-delay library (ABC `read_lib` default; our default)

| flow | area | NLDM delay |
|---|---:|---:|
| ABC `&nf` | 279,513.1 | 253,207.9 |
| ABC `&nf -p` | 279,672.0 | 252,843.1 |
| ABC `amap` | 287,832.3 | 214,158.0 |
| ours, default | 278,255.6 | 275,163.0 |
| ABC `&dch; &nf` | 268,555.1 | 196,012.5 |
| ABC `&dch; &nf -p` | 268,294.8 | 194,412.4 |
| ours, `--dch` | 262,749.5 | 182,722.1 |

Verdict ("not worse than `&nf` in total area and NLDM delay at some
documented operating point"): met with the NLDM-derived library — the
default is 2.6 % faster and 1.2 % larger than `&nf`; `--relax 0.5` is
3.1 % faster at +0.2 % area; with supergates (`--supergates --relax 2`)
we are below `&nf` in both (−4.6 % area, −7.1 % delay), and with choices
our `dch` flow is below ABC's `&dch; &nf` in both (−3.0 %, −5.1 %). Not
met with the unit-delay library: −0.4 % area but +8.7 % NLDM delay
(both mappers minimise cell levels; among the many level-equal choices
ABC's tie-breaking happens to give lower NLDM delay — the unit library
says nothing about real delay, so this is not a mapper quality signal);
with choices in unit mode ours is below in both (−2.2 %, −6.8 %). Worst
designs (`-G 250`, default): `multiplier` (+4.7 % area, +3.2 % delay vs
`&nf`), `i2c` and `ctrl` (delay).

Times: our mapping 3.8 s for the 15 designs (`--gain 250`), 1.8 s unit
delay; supergates 13–14 s. Matcher (gain 250, 80 classes): 179,256
variants in 25–30 ms; unit library 32,416 variants; all cells with
derived delays 275,040 variants, 45 ms; supergates 1.83 M variants,
0.7 s.

## Requests

* `eda-liberty`: model `wire_load` groups (`capacitance`, `resistance`,
  `slope`, `fanout_length`), `default_wire_load`, `default_wire_load_mode`
  and `wire_load_selection`. Workaround: `eda_map::cell::WireLoad` is
  filled by the caller; `epfl_cell --wire-load` reads the default model
  from the Liberty text.

## Open points

* Load-aware improvement (sizing among `CellSource::class`, buffering):
  not done; the mapping is load-independent like ABC's.
* Multi-output cells (`fa`, `ha`) not used.
* Wire loads not cross-checked with ABC `stime -c` (off by default in
  both).
