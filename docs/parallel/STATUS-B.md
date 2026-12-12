# STATUS-B — track B (front end & libraries)

* **Branches:** B1 `claude/b1-liberty` (from `claude/affectionate-allen-jp861e` @ `43ee7d2`);
  B2 `claude/b2-verilog` (from `claude/affectionate-allen-jp861e` @ `3c65678`).
* **Milestones:** B0 done (this file). **B1 ready** (`eda-liberty`).
  **B2 ready** (`eda-frontend` core: preprocessor, lexer, parser, AST). Next: B3
  (elaboration) after the coordinator's go.

## B2 — `eda-frontend` core: B2 ready

Crate `crates/eda-frontend` (deps: eda-core, eda-query, thiserror; dev:
proptest, criterion — no new third-party dependency). Decisions:
`docs/adr/ADR-031-verilog-frontend.md`. Texts for README/HANDOFF/
algorithms/api-contracts/adr-README/CI: `docs/parallel/HANDOFF-B.md`,
part B2. B3 (elaboration, `read_verilog`, `Design`) not started.

### Public API (additive to `docs/parallel-plan.md` §2, which B3 completes)

```rust
pub struct PreprocessOptions { pub defines: Vec<(String, String)>, pub include_dirs: Vec<PathBuf>, pub language: Option<Language> }
pub fn parse_text(sources: &mut SourceMap, name: &str, text: &str, opts: &PreprocessOptions) -> (SourceUnit, Diagnostics);
pub fn parse_file(sources: &mut SourceMap, path: &Path, opts: &PreprocessOptions) -> (Option<SourceUnit>, Diagnostics);
pub fn parse_source(file: FileId, name: &str, text: &str, opts: &PreprocessOptions, resolver: &mut dyn IncludeResolver) -> ParsedFile;
pub trait IncludeResolver { fn resolve(&mut self, name: &str, from: FileId) -> Option<(FileId, Arc<str>)>; }   // NoIncludes, FsIncludeResolver
pub struct ParsedFile { pub unit: SourceUnit, pub diagnostics: Vec<Diagnostic>, pub expansions: Vec<Expansion>, pub includes: Vec<FileId>, pub missing_includes: Vec<(String, FileId)> }
pub struct Workspace;   // new, set_options, set_file(path, text) -> FileId, load, file_id, parse(FileId) -> Result<Arc<ParsedFile>, FrontendError>, sources, stats
// eda_query: inputs SourceText, Options, IncludeLookup; query ParseFile (FileId -> Arc<ParsedFile>)
pub mod ast;    // SourceUnit { ast: Ast, items, file, language }; Ast = 18 IndexVec arenas (ExprId, StmtId, ItemId, ModuleId, TypeId, ...), List<T> pools
pub mod print;  // expr_to_string(ast, e): fully parenthesised Verilog
pub mod diag;   // codes V0001 … V0401
pub mod token;  // Language, Kw, P, Token { kind, text, span, site, expansion, flags }, TokenKind
pub struct Expansion { name, call_site, definition, parent }; pub struct DirectiveState { default_nettype, timescale, celldefine, unconnected_drive };
pub enum FrontendError { Io { path, source }, Query(QueryError) }
```

Full AST listing: HANDOFF-B part B2, §3 block.

### Tests and numbers

* `cargo test -p eda-frontend`: **48 tests** (5 unit, 17 constructs,
  8 preprocessor, 7 errors/recovery, 5 property/deep-nesting, 3 query,
  2 corpus, 1 doctest), all pass; workspace **372**. `ci/local.sh`: all
  gates pass (fmt, clippy, test, doc, MSRV 1.88, deny, vet, fuzz build).
* Constructs: ANSI/non-ANSI modules, header and body parameters, nets
  (all 12 net types, delays, strengths), variables, `assign`, `always`
  with edge/`@*`/`@(*)`/comma event lists, `initial`, functions/tasks
  (both port styles, `automatic`, `return`), generate (`for`/`if`/`case`,
  named blocks, with and without `generate`), module instances (named,
  ordered, implicit `.a`, `.*`, empty, `#(…)`/`#5`, arrays), gate and
  switch primitives, all statements, full expression grammar with
  precedence checked, SV subset (`logic`, `bit/byte/int/shortint/longint`,
  `always_ff/comb/latch`, `typedef enum`, packed multi-dim arrays, `'0/'1`,
  casts, `++`/`+=`, `unique/priority`, end labels), attributes, directives.
* Proptest: 512 random expression trees printed with minimal
  parentheses re-parse to the same tree (and print∘parse is a fixpoint);
  512 random token soups never panic, spans stay in the file.
* Deep nesting (100 000 levels): parentheses, unary chain, concatenation,
  conditional chain, `begin`/`end`, `if`/`else` chain, generate blocks,
  `` `ifdef `` — parse on the 2 MiB test stack; AST clone/compare/drop and
  printing are iterative.
* Error tests: exact code and span for several errors in one file with
  recovery; missing `end`/`endcase`/`endgenerate`/`endmodule` (secondary
  label at the opener); end labels; lexical errors; unsupported SV
  constructs; error cap; every 7th prefix of a corpus file and four
  garblings never panic and keep spans in range. A local mutation stress
  run (48,000 mutated corpus inputs × both languages, hang watchdog)
  found one infinite loop (`module end`), fixed with a regression input.
* Fuzz target `verilog` (`fuzz/fuzz_targets/verilog.rs`): build-checked
  (no nightly/cargo-fuzz in this container, so not run).
* **Parse time, picorv32.v (94.7 KB, 3,049 lines, 8 modules):
  2.24 ms** (criterion `parse/picorv32_full`, release, 4 vCPU Xeon
  2.3 GHz; reproduce: `PICORV32_V=<path> cargo bench -p eda-frontend
  --bench frontend`). Checked-in excerpt (396 lines): 0.25 ms.

### Corpus results

| Corpus | Files | Parse with 0 errors | Notes |
|---|---|---|---|
| picorv32 `ef203c2b` (`picorv32.v`, `testbench*.v`) | 4 | **4** | also with each of `FORMAL`, `RISCV_FORMAL`, `RISCV_FORMAL_ALTOPS`, `DEBUG`, `DEBUGNETS`, `DEBUGREGS`, `DEBUGASM`, `PICORV32_REGS` defined |
| yosys `tests/simple` (`*.v`, `*.sv`; `.DISABLED`, `.py` and `xfirrtl` excluded) | 102 | **102** | `specify.v`: 3 warnings (specify blocks skipped); no other warnings |
| checked-in `tests/data` | 5 | 5 | `legacy.v`: 2 intended warnings (UDP, specify) |

No exceptions. Reproduce: `PICORV32_DIR=<picorv32> YOSYS_SIMPLE_DIR=<yosys>/tests/simple
cargo test -p eda-frontend --test corpus`, or
`cargo run --release -p eda-frontend --example parse_corpus -- <files>`.

### Requests to A

* None blocking. Merge texts are in HANDOFF-B part B2 (README row and
  bench section, HANDOFF §2–§7, algorithms.md, api-contracts.md,
  adr/README.md, ci.yml fuzz matrix `verilog`).
* Note for `eda_core::diag` (no change needed): `SourceMap` is
  append-only, so `Workspace` gives a changed file a new `FileId`. An
  in-place `SourceMap::replace_file(FileId, text)` would let edited files
  keep their id; not needed for B2/B3.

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
