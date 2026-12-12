# STATUS-B — track B (front end & libraries)

* **Branches:** B1 `claude/b1-liberty` (from `claude/affectionate-allen-jp861e` @ `43ee7d2`);
  B2 `claude/b2-verilog` (from `claude/affectionate-allen-jp861e` @ `3c65678`).
* **Milestones:** B0 done (this file). **B1 ready** (`eda-liberty`).
  **B2 in progress** (`eda-frontend` core: preprocessor, lexer, parser, AST).

## B2 — `eda-frontend` core: plan

Crate `crates/eda-frontend` (deps: eda-core, eda-query, thiserror; dev:
proptest, criterion; no new third-party dependency). Decisions go to
ADR-031. Steps:

1. **Lexer** (IEEE 1364-2005 §3, IEEE 1800-2017 §5): all Verilog-2005
   tokens, sized/based numbers with x/z/?/`_`, reals, strings, escaped
   and system identifiers, `(* *)`, comments, directives; SV keywords of
   the subset below. Byte-table driven, never panics.
2. **Preprocessor** (1364-2005 §19, 1800-2017 §22) on the token stream:
   `` `define`` with (default) arguments, `` `` `` pasting, `` `undef``,
   `` `ifdef/`ifndef/`elsif/`else/`endif``, `` `include`` (include dirs,
   depth limit), `` `timescale``/`` `default_nettype``/`` `resetall``/
   `` `celldefine``/`` `line``…; every token keeps its physical span
   (macro body or file) and its call-site span, plus an expansion record.
3. **Parser → AST**: flat arenas with `u32` ids (`ExprId`, `StmtId`,
   `ItemId`, …), explicit-stack expression parser (precedence climbing,
   1364-2005 Table 5-4) and explicit-stack statement / generate-item
   parsers, so no input nesting can overflow the stack. Error recovery at
   statement and module-item level.
4. **Query**: `ParseFile` as an `eda_query` query over `SourceText`
   inputs (includes resolved through inputs), with a `Workspace` driver.
5. **Tests**: per-construct unit tests, error/recovery tests with spans,
   preprocessor tests, expression print/re-parse proptest, 100k-deep
   nesting, checked-in corpus (own designs + picorv32 excerpt, ISC),
   fuzz target `verilog`, criterion bench on picorv32.
6. **Done when**: picorv32 and yosys `tests/simple` parse without errors
   (exceptions listed with reasons).

## B1 — `eda-liberty`: B1 ready

Crate `crates/eda-liberty` (deps: eda-core, eda-ir, thiserror; dev:
proptest, criterion — no new third-party dependency). Decisions:
`docs/adr/ADR-030-liberty.md`. Texts for README/HANDOFF/algorithms/
api-contracts/adr-README/CI: `docs/parallel/HANDOFF-B.md`.

### Public API (contract §2 kept exactly; additions marked +)

```rust
pub fn parse_liberty(text: &str, file: FileId) -> Result<Library, LibertyError>;
pub struct Library { pub name: String, pub cells: IndexVec<CellId, Cell>, pub nom_voltage: Volt, pub nom_temperature: f64,
                     pub nom_process: f64, +pub units: LibraryUnits, +pub default_max_transition: Option<Ps> }
impl Library { fn cell(&self, &str) -> Option<CellId>; fn combinational(&self) -> impl Iterator<Item = CellId> + '_; +fn name_map(&self) -> FxHashMap<&str, CellId> }
pub struct Cell { pub name, pub area: f64, pub dont_use: bool, pub pins: Vec<Pin>, pub leakage: Mw, pub sequential: Option<Sequential>,
                  +pub state_vars: Vec<String>, +pub leakage_states: Vec<LeakageState>, +pub footprint: Option<String>, +pub clock_gating: Option<String> }
impl Cell { +num_inputs, +pin(name), +outputs(), +is_tri_state(), +is_combinational() }
pub struct Pin { pub name, pub direction: PinDirection /* Input|Output|Inout|Internal */, pub capacitance: Ff, pub max_capacitance: Option<Ff>,
                 pub function: Option<BoolExpr>, pub timing: Vec<TimingArc>, +pub state_function: Option<BoolExpr>, +pub three_state: Option<BoolExpr>,
                 +pub rise_capacitance/fall_capacitance: Option<Ff>, +pub max_transition: Option<Ps>, +pub is_clock: bool, +pub internal_power: Vec<InternalPower> }
pub enum BoolExpr { Const(bool), Pin(u32), Not(Box<BoolExpr>), And(Vec<_>), Or(Vec<_>), Xor(Vec<_>) }
impl BoolExpr { fn truth_table(&self, num_inputs: u32) -> TruthTable; +try_truth_table, +parse(text, resolve) -> Result<_, ExprError>, +eval, +support, +depth, +as_literal, +to_liberty }
pub struct TimingArc { pub related_pin: u32, pub sense: TimingSense, pub kind: TimingType, pub cell_rise/cell_fall/rise_transition/fall_transition: Option<Lut>,
                       +pub rise_constraint/fall_constraint: Option<Lut>, +pub related_output_pin: Option<u32>, +pub when: Option<BoolExpr> }
pub enum TimingSense { Positive, Negative, NonUnate }
pub enum TimingType { Combinational, CombinationalRise/Fall, ThreeStateEnable(Rise/Fall), ThreeStateDisable(Rise/Fall), RisingEdge, FallingEdge, Preset, Clear,
                      SetupRising/Falling, HoldRising/Falling, RecoveryRising/Falling, RemovalRising/Falling, SkewRising/Falling, NonSeqSetup*/NonSeqHold*,
                      Nochange*, MinPulseWidth, MinimumPeriod, Max/MinClockTreePath }  // +from_liberty, +is_delay
pub struct Lut { pub index_1: Vec<f64>, pub index_2: Vec<f64>, pub values: Vec<f64>, +pub variables: [TableVariable; 2] }
impl Lut { fn lookup(&self, slew: Ps, load: Ff) -> Ps; +interpolate(x1, x2) -> f64; +lookup_constraint(related: Ps, constrained: Ps) -> Ps; +scalar(v) }
pub struct Sequential { pub clock_pin: u32, pub data_pin: u32, pub output_pin: u32, pub edge: ClockEdge /* = eda_ir::ClockEdge */,
                        pub reset: Option<(u32, bool)>, pub set: Option<(u32, bool)>, +pub kind: SequentialKind /* FlipFlop|Latch|Statetable */,
                        +pub state: Option<u32>, +pub inverted_output_pin: Option<u32>, +pub next_state, +clocked_on, +clear, +preset: Option<BoolExpr>,
                        +pub clear_preset_var1/2: Option<ClearPresetValue>, +pub statetable: Option<Statetable> }
+pub struct LibraryUnits { time_ps, capacitance_ff, leakage_mw, voltage_v, current_ma, resistance_kohm, energy_fj }
+pub struct LeakageState { when: Option<BoolExpr>, power: Mw }   +pub struct InternalPower { related_pin, when, rise_power, fall_power, power }
pub enum LibertyError { Syntax, UnexpectedEof, Unit, UnknownPin, Expression, Number, Semantic, Unsupported, TooLarge }
impl LibertyError { fn to_diagnostic(&self, file: FileId) -> Diagnostic; +span(); +code() }
+pub const MAX_EXPR_DEPTH: u32 = 256;  +pub struct ExprError;  +pub enum TableVariable { None, InputTransition, OutputLoad, ConstrainedTransition }
```

Meaning of the additions and normalisation rules: ADR-030. Key points
for track A: `Pin::function` is over input-pin indices (inputs come
first); `Lut::lookup(slew ps, load fF) -> ps` after transposition, so
`index_1` is always slew; values already in ps/fF/mW/µm².

### Differences from §2 (none in names/types; documented meanings)

* `Pin::function` is `None` for outputs whose Liberty `function` reads a
  state variable or a non-input pin (`function : "IQ"`); that function is
  in `Pin::state_function` over cell variables.
* `Sequential::data_pin` for expression next states (`(D&DE)|(IQ&!DE)`,
  `(D&!SCE)|(SCD&SCE)`) is the `nextstate_type : data` pin (else the
  first input of the support); the full expression is in `next_state`.
  Latches: `clock_pin` = enable pin, `edge` = active level.
  Clock gates (`statetable`): `kind = Statetable`, clock/enable/gated
  clock pins from `clock_gate_*_pin`.
* Constraint tables: `index_2` is the constrained-pin transition (ps),
  use `lookup_constraint`.
* `combinational()` also excludes tri-state outputs.
* `BoolExpr::truth_table(n)` panics for `n > 16` (caller error);
  `try_truth_table` returns `None`.

### Tests and numbers

* `cargo test -p eda-liberty`: **23 tests** (6 unit, 8 error/span, 2
  proptest with 512 cases each, 5 sky130, 1 synthetic semantic, 1
  doctest), all pass; with `SKY130_HD_LIB` set the full-file test runs
  (skip note otherwise).
* Truth tables of nand2, nor2, xor2, mux2, a21oi, o21ai, maj3, fa (SUM
  and COUT) and conb match hand-written functions; flip-flop, latch,
  clock-gate and tri-state cells checked field by field.
* `Lut::lookup`: exact on grid points (unit test, sky130 7×7 tables,
  proptest), bilinear between, linear extrapolation outside (proptest:
  any bilinear function is reproduced everywhere).
* Error tests: every prefix of a small library (truncation), bad units,
  unknown pins (function and `related_pin`), unbalanced braces, bad
  numbers, table size, unknown template, unsorted index, bus pins —
  correct variant and exact span; 2,000 random token soups never panic.
* Fuzz target `liberty` (`fuzz/fuzz_targets/liberty.rs`): build-checked.
* **Parse time, full sky130_fd_sc_hd tt (12.8 MB, 428 cells), lexing +
  parsing + semantic layer: 38.9 ms** (criterion `full/parse_sky130_hd`,
  release, 4 vCPU Xeon 2.3 GHz; goal ≤ 0.3 s; ABC `read_lib` 0.13 s).
  Excerpt (16 cells, 439 KB): 1.19 ms. Reproduce:
  `SKY130_HD_LIB=<path> cargo bench -p eda-liberty --bench liberty`.

### Cell counts (full file) against ABC `read_lib`

| | ours | ABC |
|---|---|---|
| cells | 428 | 428 |
| `combinational()` (single output, function, not tri-state, not dont_use) | **324** | — |
| multi-output combinational (fa ×3, fah, fahcin, fahcon, ha ×3, conb) | 10 | 9 multi-output (+ conb) |
| ABC "kept" | 324 + 10 = 334 | 334 |
| flip-flops (`ff`) | 45 | 63 sequential = 45 ff + 18 latch |
| latches | 18 | |
| clock gates (`statetable`, no `function`) | 6 | counted among ABC's 18 "no function" |
| no output function (decap, diode, tap, probe, ...) | 12 | 12 + 6 clock gates = 18 |
| tri-state | 13 | 13 |

428 = 324 + 10 + 45 + 18 + 6 + 12 + 13. ABC keeps the 10 multi-output
cells (as one gate per output); `combinational()` leaves them out by §2's
"single output" rule — they are in `cells` with both functions.

## Requests to A

* None blocking. Suggestion: the genlib reader in `eda-map` uses
  SIS precedence (AND binds tighter than XOR); Liberty's is XOR over AND
  (ADR-030). Use `eda_liberty::BoolExpr` (or its truth tables) when
  converting Liberty cells, not a re-print through the genlib parser,
  unless the printer parenthesises every operand (`BoolExpr::to_liberty`
  does).
