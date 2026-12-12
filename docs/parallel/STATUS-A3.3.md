# A3.3 status: standard-cell mapping

* Branch: `claude/a3-3-cell-map` (from `888c35e`)
* Contract: `docs/parallel/A3-PLAN.md` §1, §3 and §5 (A3.3)
* Owns: `crates/eda-map/src/cell/**`, `examples/epfl_cell.rs`,
  `tests/cell*.rs`, `tests/data/*.genlib`, `benches/cell*.rs`, the fuzz
  target `genlib`, this file, `HANDOFF-A3.3.md`, ADR-020.

## Milestones

| Milestone | Content | State |
|---|---|---|
| A3.3a | `cell::Library`, genlib reader with diagnostics, fuzz target, proptest | **done** |
| A3.3b | Boolean matching (all permutations and phases, by truth table) | **done** |
| A3.3c | supergates, dominance filtering | **done** |
| A3.3d | mapper (delay, area flow, exact area, choices), `CellNetlist`, BLIF `.gate` | **done** (on `eda_map::cuts`, merged from A3.2 `ee21fa4`) |
| A3.3e | `examples/epfl_cell.rs` vs ABC `map`/`amap`/`&nf`; criterion bench | **done** (frontier below) |
| A3.3f | ADR-020, `HANDOFF-A3.3.md` | **done** |

## Public API

### A3.3a (`eda_map::cell`)

```rust
pub const MAX_CELL_INPUTS: usize = 6;
pub struct CellId;                                   // define_index!
pub enum PinPhase { Inv, NonInv, Unknown }
pub struct Pin { pub name: String, pub phase: PinPhase, pub load: f64, pub max_load: f64,
                 pub rise_block: f64, pub rise_fanout: f64, pub fall_block: f64, pub fall_fanout: f64 }
impl Pin { pub fn delay(&self) -> f64; }             // max(rise_block, fall_block)
pub struct Cell { pub name: String, pub area: f64, pub output: String, pub pins: Vec<Pin>,
                  pub expr: Expr, pub truth: u64 }
impl Cell { pub fn num_inputs(&self) -> usize; pub fn has_full_support(&self) -> bool; }
pub enum CellDefError { TooManyInputs(..), FunctionArity(..), BadNumber(..), Duplicate(..) }
pub struct Library { pub name: String, .. }
impl Library { pub fn new(name) -> Self; pub fn push(&mut self, Cell) -> Result<CellId, CellDefError>;
  pub fn cells(&self) -> &IndexVec<CellId, Cell>; pub fn cell(&self, CellId) -> &Cell; len; is_empty;
  pub fn cell_by_name(&self, &str) -> Option<CellId>;
  pub fn inverter/buffer/const0/const1(&self) -> Option<CellId>; }
pub enum ExprOp { Const(bool), Var(u8), Not, And, Or, Xor }
pub struct Expr;   // postfix program, well formed by construction
impl Expr { pub fn from_ops(Vec<ExprOp>, num_vars: u32) -> Option<Self>; ops; num_vars;
  pub fn remap(&self, &[u8], num_vars) -> Option<Self>; pub fn truth(&self) -> u64;
  pub fn eval_words(&self, &[u64]) -> u64; pub fn build(&self, &mut Aig, &[AigLit]) -> AigLit;
  pub fn to_genlib(&self, names: &[&str]) -> String; }
pub struct ParsedExpr { pub expr: Expr, pub vars: Vec<(String, Span)> }
pub fn parse_expr(text: &str, file: FileId, base: u32) -> Result<ParsedExpr, Diagnostic>;
pub struct GenlibError { pub diagnostics: Diagnostics }
pub fn read_genlib(text: &str, file: FileId) -> Result<(Library, Diagnostics), GenlibError>;
pub fn write_genlib(lib: &Library) -> String;
```

Tests: `src/cell/{expr,genlib}.rs` unit tests, `tests/cell_genlib.rs`
(test library `tests/data/cells.genlib`, 37 cells, own work; proptests:
random expressions in all syntax variants vs truth tables, precedence of
flat sums of products, corrupted libraries never panic). Fuzz target
`genlib` (no panic, spans inside the input, write/read round trip).

### A3.3b–d (`eda_map::cell`)

```rust
// Gates (cells and supergates)
pub enum GateInput { Input(u8), Node(u8) }
pub struct GateNode { pub cell: CellId, pub fanins: Vec<GateInput> }
pub struct Gate { pub num_inputs: u8, pub truth: u64, pub area: f32, pub delay: [f32; 6], pub nodes: Vec<GateNode> }
impl Gate { pub fn from_cell(&Library, CellId) -> Option<Self>; root; is_cell;
  pub fn eval_words(&self, &Library, &[u64]) -> u64; pub fn compose_truth(&self, &Library) -> u64; }
// Matching (ABC &nf: every permutation and phase, by truth table)
pub struct Match { pub gate: u32, pub perm: [u8; 6], pub phase: u8, pub num_leaves: u8, pub area: f32, pub delay: [f32; 6] }
impl Match { pub fn dominates(&self, &Match) -> bool; }   // same leaf phases, area and per-leaf delays ≤
pub enum LibraryError { NoInverter, NoAnd2 }
pub struct Matcher;
impl Matcher { pub fn new(&Library, extra: Vec<Gate>) -> Result<Self, LibraryError>;
  pub fn with_pin_permutations(&Library, Vec<Gate>, bool) -> Result<Self, LibraryError>;  // false = ABC &nf without -p
  pub fn lookup(&self, truth: u64) -> &[Match]; pub fn lookup_range(&self, u64) -> Range<u32>; pub fn matches(&self) -> &[Match];
  gates; gate(&Match); num_matches; num_functions; inverter; inverter_area; inverter_delay; buffer; constants; }
pub fn permute(t: u64, perm: &[u8]) -> u64;  pub fn shrink_support(t: u64) -> (u64, [u8; 6], usize);
// Supergates (Mishchenko et al. 2005; ABC super)
pub struct SupergateOptions { pub max_inputs: u8 /*5*/, pub max_levels: u8 /*2*/, pub max_area: f32, pub max_delay: f32,
                              pub max_per_class: usize /*4*/, pub max_candidates: usize /*200k*/ }
pub fn supergates(&Library, &SupergateOptions) -> Vec<Gate>;   pub fn np_canonical(t: u64, k: usize) -> u64;
// Mapper (ABC &nf flow on eda_map::cuts)
pub struct CellMapOptions { pub cut_size: usize /*6*/, pub cut_limit: usize /*16*/, pub flow_rounds: usize /*6*/,
  pub exact_rounds: usize /*2*/, pub area_only: bool, pub delay_target: Option<f32>, pub delay_relax: f32 /*0*/ }
pub enum CellError { Library(LibraryError), Sequential, Unmapped(AigNode), Netlist(NetlistError) }  // MapError::Cell(#[from])
pub struct RoundStats { pub kind: &'static str, pub area: f64, pub delay: f64 }
pub struct CellMapStats { pub area: f64, pub delay: f64, pub cells: usize, pub inverters: usize, pub classes: usize, pub cuts: usize, pub rounds: Vec<RoundStats> }
pub struct CellMapping { pub netlist: CellNetlist, pub stats: CellMapStats }
pub fn map_cells(aig: &Aig, matcher: &Matcher, lib: &Library, opts: &CellMapOptions) -> Result<CellMapping, MapError>;
// Result
pub enum Signal { Const(bool), Input(u32), Cell(u32) }
pub enum NetlistError { MissingCell(usize, &'static str), Shape(usize) }
pub struct CellNetlist;
impl CellNetlist { pub fn new(num_inputs: u32) -> Self; pub fn add_cell(&mut self, CellId, &[Signal]) -> Option<Signal>;
  pub fn add_output(&mut self, Signal) -> bool; num_inputs; num_cells; cell(i); fanins(i); outputs;
  pub fn area(&self, &Library) -> f64; pub fn arrivals(&self, &Library) -> Vec<f64>; pub fn delay(&self, &Library) -> f64;
  pub fn cell_counts(&self, &Library) -> Vec<usize>;
  pub fn to_aig(&self, &Library) -> Result<Aig, NetlistError>;                     // for eda_verify::cec
  pub fn to_blif(&self, &Library, model: &str) -> Result<(String, usize), NetlistError>;  // mapped BLIF (.gate)
  pub fn to_netlist(&self, &Library, module: &str) -> Result<(Netlist, ModuleId), IrError>; }
pub fn read_mapped_blif(text: &str, lib: &Library) -> Option<CellNetlist>;
```

Tests: `tests/cell_match.rs` (table vs brute-force matching, 6-input
gates, incomplete libraries), `tests/cell_supergate.rs` (function =
composition of the cells, tree shape, path delays, area, not dominated by
a cell of its class, limits, determinism), `tests/cell_map.rs` (proptest:
random graphs with and without `dch` choices, with and without
supergates, area-only, K 2..6, C 2..20 — CEC of the network and of its
BLIF read back, netlist export, delay ≤ delay round, determinism; CEC of
all 15 EPFL designs; trivial networks; regressions), unit tests in the
modules. Bench `benches/cell_map.rs`.

## Results (A3.3e)

`cargo run --release -p eda-map --example epfl_cell -- [--supergates]
[--dch] [--relax PERCENT] [--no-perm] --abc PATH/abc` on the 15 EPFL
designs with `tests/data/cells.genlib` (own library, 37 cells, fanout
delays zero so that ABC's `print_stats` uses the load-independent model
both mappers optimise). ABC `ff1075f`. Every result is CEC-proven by
`eda_verify::cec` and by ABC (`read_blif` of our BLIF; `cec -n`), and
ABC's `print_stats` of our BLIF reproduces our area and delay (coordinator's independent check: 124,482.0 / 1364.80, i.e. +21.0 on i2c and +1.5 on square from output buffers; differences
only where outputs need buffers that the BLIF writer adds).

Totals (area, delay = sum over the 15 designs):

| flow | area | delay | time |
|---|---:|---:|---:|
| ABC `&nf` | 119,474.0 | 1,387.20 | |
| ABC `&nf -p` (all pin permutations) | 126,313.5 | 1,364.80 | |
| ABC `map` | 124,243.0 | 1,366.50 | |
| ABC `amap` | 107,328.0 | 2,358.40 | |
| ABC `map` with `super -I 5 -L 2` | 141,298.0 | 975.40 | |
| **ours**, default | 124,459.5 | 1,364.80 | 1.3 s |
| ours, `--relax 1.6` | 118,668.0 | 1,384.70 | 1.4 s |
| ours, `--no-perm` (as `&nf`) | 117,745.0 | 1,418.00 | 1.1 s |
| ours, `--area` (no required times) | 100,729.0 | 1,942.40 | 1.7 s |
| ours, `--supergates` | 123,740.5 | 1,206.50 | 5.8 s |
| ours, `--supergates --relax 5` | 115,586.5 | 1,264.20 | 6.3 s |
| ours, `--supergates --relax 14` | 108,376.0 | 1,366.70 | 6.4 s |
| with choices: ABC `&dch; &nf` | 116,818.0 | 1,134.00 | |
| with choices: ABC `&dch; &nf -p` | 119,593.0 | 1,095.10 | |
| with choices: ours, `eda-synth` `dch` + map | 118,639.0 | 1,162.80 | 2.6 s |
| with choices: ours, `dch` + map with supergates | 119,176.5 | 1,073.70 | 6.9 s |

Verdict against the goal ("not worse than `&nf` in total area and
delay"): the default (delay-optimal) mapping dominates `&nf -p` (same
match set) and is 1.6 % faster but 4.2 % larger than default `&nf`, which
keeps one pin assignment per gate and so trades delay for area; with the
delay relaxed to `&nf`'s level (`--relax 1.6`) ours is below `&nf` in both
(−0.7 % area, −0.2 % delay), and with supergates far below (e.g. −3.3 %
area and −8.9 % delay at `--relax 5`). Per design, the default loses area
mainly on `multiplier` (38,431.5 vs 34,320.0 at 204.7 vs 207.4) and
`voter`; all others are within ±3 % or better. With choices the inputs
differ (our `dch` vs ABC's `&dch`), so those rows compare flows, not
mappers.

Per design, default options (area / delay):

| design | ANDs | ours | ABC `&nf` | ABC `&nf -p` | ABC `map` | ABC `amap` |
|---|---:|---:|---:|---:|---:|---:|
| adder | 1,020 | 1,434.5 / 198.90 | 1,529.0 / 198.90 | 1,619.0 / 198.90 | 1,432.5 / 198.90 | 1,339.5 / 331.40 |
| arbiter | 11,839 | 13,238.5 / 68.50 | 13,238.0 / 68.60 | 13,238.5 / 68.50 | 12,824.0 / 68.50 | 17,463.0 / 119.90 |
| bar | 3,336 | 3,729.0 / 11.20 | 3,729.0 / 11.40 | 3,729.0 / 11.20 | 3,731.0 / 11.20 | 3,219.0 / 14.00 |
| cavlc | 693 | 805.0 / 13.80 | 815.5 / 14.10 | 819.5 / 13.80 | 827.0 / 13.80 | 787.0 / 19.60 |
| ctrl | 172 | 182.5 / 7.40 | 178.5 / 7.70 | 183.5 / 7.40 | 180.5 / 7.40 | 219.0 / 13.20 |
| dec | 304 | 470.0 / 4.10 | 474.0 / 4.10 | 470.0 / 4.10 | 470.0 / 4.10 | 480.0 / 5.50 |
| i2c | 1,342 | 1,561.5 / 15.00 | 1,572.0 / 15.40 | 1,575.5 / 15.00 | 1,627.5 / 15.00 | 1,597.0 / 23.40 |
| int2float | 260 | 286.0 / 13.00 | 285.5 / 13.10 | 286.5 / 13.00 | 285.0 / 13.00 | 280.5 / 17.80 |
| max | 2,865 | 3,605.0 / 203.70 | 3,849.5 / 208.50 | 3,718.5 / 203.70 | 3,656.0 / 203.70 | 3,306.0 / 422.90 |
| multiplier | 27,061 | 38,431.5 / 204.70 | 34,320.0 / 207.40 | 39,138.5 / 204.70 | 38,123.0 / 204.70 | 29,449.5 / 388.30 |
| priority | 978 | 1,222.0 / 193.10 | 1,217.0 / 193.10 | 1,215.0 / 193.10 | 1,273.5 / 193.10 | 1,231.0 / 261.20 |
| router | 257 | 357.0 / 33.90 | 345.0 / 36.20 | 345.0 / 33.90 | 364.5 / 33.90 | 343.0 / 65.30 |
| sin | 5,416 | 7,291.5 / 149.80 | 7,535.5 / 154.10 | 7,422.0 / 149.80 | 7,768.0 / 150.10 | 6,289.0 / 272.60 |
| square | 18,484 | 24,689.0 / 193.30 | 24,148.0 / 199.00 | 24,301.5 / 193.30 | 24,484.0 / 193.70 | 23,056.5 / 301.00 |
| voter | 13,758 | 27,159.0 / 54.40 | 26,237.5 / 55.60 | 28,251.5 / 54.40 | 27,196.5 / 55.40 | 18,268.0 / 102.30 |

(The per-design "ours" column is the run before the constant-cut fix;
totals above are after it: 124,459.5 instead of 124,462.0.)

Criterion (`cargo bench -p eda-map --bench cell_map`, 4 vCPU):
`matcher_cells` 12.0 ms, `supergates` 34.9 ms, `map_multiplier` 436 ms,
`map_sin` 123 ms.

## Requests

(none yet)

## Progress log

* Started from `888c35e`; read the plan, HANDOFF, the parallel plan
  (`eda-liberty` contract), `eda-map` base, `eda_ir::{cuts, tt, npn,
  netlist}`, `eda_core::diag`. A3.2's cut engine is not announced yet;
  the mapper prototype uses `eda_ir::cuts::enumerate_cuts` until then.
* A3.3a done: genlib reader (iterative shunting-yard expressions,
  diagnostics `GENLIB0xx` with spans, latches and >6-input gates skipped
  with warnings), library model, writer, fuzz target, proptests.
  `ci/local.sh` passes (incl. MSRV 1.88, deny, vet).
* A3.3b, A3.3c done: matcher (all permutations and phases by truth
  table, dominance), supergates (NP-class dominance), tests vs brute
  force and vs cell compositions.
* Merged A3.2's cut engine (`ee21fa4`), no conflicts.
* A3.3d: mapper on `eda_map::cuts`, `CellNetlist`, BLIF writer/reader,
  netlist export. Found and fixed on the way: (1) dominance across leaf
  phases dropped `AND(a,b)` in favour of `NOR(!a,!b)` (5–20 % area);
  (2) a one-leaf cut with a constant function was taken as a wire (found
  by the proptest; regression test added); (3) unused phases pulled into
  the cover by exact-area rounds had no implementation (they keep their
  best-delay one now).
* A3.3e: example and bench; ABC built in the scratchpad; results above.
  ABC's `print_stats` includes fanout delays, so the test library has
  zero fanout delays (then ABC's evaluation of our BLIF equals ours).
* A3.3f: ADR-020 and `HANDOFF-A3.3.md` (README section, HANDOFF §3/§4
  lines, algorithms rows, api-contracts text, ADR registry row, CI fuzz
  matrix line, Liberty adapter needs). Final runs on the final code:
  totals in the README section of the handoff. `genlib` fuzzed locally
  for 300 s (1.28 M runs, no crash).
* Checked against A3.1's new `dch` (`claude/a3-1-dch-speed` at
  `044afd7`, merged into a scratch worktree only, not into this branch):
  `tests/cell_map.rs` passes; `epfl_cell --dch` gives 114,795.0 / 1,097.50
  (was 118,639.0 / 1,162.80; ABC `&dch; &nf` 116,818.0 / 1,134.00) and
  `--dch --supergates` 114,865.5 / 944.00 (ABC `&dch; &nf -p` 119,593.0 /
  1,095.10); all 15 CEC-proven. With that `dch`, the choice flow is below
  ABC's in both area and delay.
