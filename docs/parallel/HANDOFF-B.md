# HANDOFF-B — texts for track A to merge (track B, milestone B1)

Each section below is ready to paste into the file it names. Source of
truth for decisions: `docs/adr/ADR-030-liberty.md`; status and numbers:
`docs/parallel/STATUS-B.md`.

## README.md

Crate table row:

```markdown
| `eda-liberty` | Liberty (`.lib`) reader: hand-written iterative lexer/parser with spans, units normalised to ps/fF/mW/V/µm², cells, pins, Boolean functions, NLDM delay/transition/constraint and internal-power tables (bilinear lookup with extrapolation), flip-flops, latches, clock gates, tri-state outputs |
```

Benchmark section (after the eda-map sections):

```markdown
### eda-liberty: reading sky130_fd_sc_hd (`cargo bench -p eda-liberty --bench liberty`)

sky130_fd_sc_hd typical corner (`sky130_fd_sc_hd__tt_025C_1v80.lib` from
OpenROAD-flow-scripts `122fe36e`, 12.8 MB, 428 cells; path in env
`SKY130_HD_LIB`), lexing + parsing + semantic layer, 4 vCPU Xeon 2.3 GHz:

| Reader | Time | Cells |
|---|---|---|
| `eda_liberty::parse_liberty` | **38.9 ms** | 428 parsed; 324 single-output combinational, 10 multi-output, 45 flip-flops, 18 latches, 6 clock gates, 13 tri-state, 12 without function |
| ABC `read_lib` | 130 ms | 334 kept (single-output view of combinational cells); skips 63 sequential, 13 tri-state, 18 without function |

The checked-in excerpt (16 cells, `crates/eda-liberty/tests/data`, SkyWater
PDK, Apache-2.0) parses in 1.19 ms.
```

## HANDOFF.md

§2 file tree, add:

```
crates/eda-liberty/src/{lib,error,syntax,expr,lut,model,semantic}.rs
crates/eda-liberty/tests/{sky130,errors,props,semantic}.rs  tests/data/{sky130_fd_sc_hd_excerpt.lib,LICENSE,NOTICE}
crates/eda-liberty/benches/liberty.rs   fuzz/fuzz_targets/liberty.rs
```

§3 Public API, new block:

```markdown
### eda-liberty
```rust
pub fn parse_liberty(text: &str, file: FileId) -> Result<Library, LibertyError>;
pub struct Library { pub name, pub cells: IndexVec<CellId, Cell>, pub nom_voltage: Volt, pub nom_temperature: f64, pub nom_process: f64,
                     pub units: LibraryUnits, pub default_max_transition: Option<Ps> }   // cell(name), combinational(), name_map()
pub struct Cell { pub name, pub area /* µm² */, pub dont_use, pub pins: Vec<Pin> /* inputs first */, pub leakage: Mw, pub sequential: Option<Sequential>,
                  pub state_vars, pub leakage_states: Vec<LeakageState>, pub footprint, pub clock_gating }  // num_inputs, pin, outputs, is_tri_state, is_combinational
pub struct Pin { pub name, pub direction: PinDirection{Input,Output,Inout,Internal}, pub capacitance: Ff, pub max_capacitance: Option<Ff>,
                 pub function: Option<BoolExpr> /* over inputs */, pub timing: Vec<TimingArc>, pub state_function, pub three_state: Option<BoolExpr>,
                 pub rise_capacitance, pub fall_capacitance: Option<Ff>, pub max_transition: Option<Ps>, pub is_clock: bool, pub internal_power: Vec<InternalPower> }
pub enum BoolExpr { Const(bool), Pin(u32), Not(Box<_>), And(Vec<_>), Or(Vec<_>), Xor(Vec<_>) }
  // truth_table(n) -> TruthTable, try_truth_table, parse(text, resolve) -> Result<_, ExprError>, eval, support, depth, as_literal, to_liberty; MAX_EXPR_DEPTH = 256
pub struct TimingArc { pub related_pin: u32, pub sense: TimingSense{Positive,Negative,NonUnate}, pub kind: TimingType /* all Liberty timing_types */,
                       pub cell_rise, cell_fall, rise_transition, fall_transition, rise_constraint, fall_constraint: Option<Lut>,
                       pub related_output_pin: Option<u32>, pub when: Option<BoolExpr> }
pub struct Lut { pub index_1 /* slew ps */, pub index_2 /* load fF | constrained slew ps */, pub values /* row-major; ps or fJ */, pub variables: [TableVariable; 2] }
  // lookup(slew: Ps, load: Ff) -> Ps, lookup_constraint(related: Ps, constrained: Ps) -> Ps, interpolate(x1, x2) -> f64, scalar(v)
pub struct Sequential { pub clock_pin, data_pin, output_pin: u32, pub edge: ClockEdge, pub reset, set: Option<(u32, bool)>, pub kind: SequentialKind{FlipFlop,Latch,Statetable},
                        pub state: Option<u32>, pub inverted_output_pin: Option<u32>, pub next_state, clocked_on, clear, preset: Option<BoolExpr>,
                        pub clear_preset_var1/2: Option<ClearPresetValue>, pub statetable: Option<Statetable> }
pub struct LibraryUnits; pub struct LeakageState { when, power: Mw }; pub struct InternalPower { related_pin, when, rise_power, fall_power, power };
pub enum LibertyError { Syntax, UnexpectedEof, Unit, UnknownPin, Expression, Number, Semantic, Unsupported, TooLarge }  // span(), code(), to_diagnostic(file)
```
```

§4 Invariants, new bullet:

```markdown
* **Liberty.** `parse_liberty` never panics and never recurses over the
  input's nesting (flat SoA syntax tree; shunting-yard expressions with a
  height limit of 256). All values are normalised at parse time: ps, fF,
  mW, V, fJ (internal power), area as written (µm²). `Cell::pins` lists
  inputs first in declaration order, then the other pins; `pg_pin` and
  `test_cell` pins are not pins. `Pin::function` is over input indices and
  set only for functions of inputs; other expressions use cell variables
  (`i < pins.len()` = pin, `pins.len() + k` = state variable `k`).
  `Lut` is normalised so `index_1` is the related-pin transition and
  `index_2` the load (or constrained transition); `lookup` is exact on
  grid points, bilinear inside, linear extrapolation outside.
  `related_pin : "A B"` gives one arc per pin. Every error carries a span.
  Liberty expression precedence is `!`/`'` > `^` > AND > OR (unlike
  genlib).
```

§5 ADR registry row:

```markdown
| 030 | `eda-liberty`: hand-written iterative lexer/parser (flat SoA tree, spans), semantic model normalised to ps/fF/mW at parse time, Liberty precedence, cell variables for state expressions, transposed NLDM tables, explicit `Unsupported` for buses/banks/3-D tables |
```

§6 dependencies: no new entries. §7: add the eda-liberty test count (23)
and the parse time (38.9 ms for sky130 hd).

## docs/algorithms.md

```markdown
## eda-liberty

`n` = bytes of the Liberty text.

| Algorithm | Time | Memory | Source | Module |
|---|---|---|---|---|
| Byte-class lexer (words, strings, comments, `\` continuations) and iterative group/attribute parser into a flat SoA tree | `O(n)` | `O(n)` | Liberty Reference Manual, "Library Description Syntax" | `syntax` |
| Boolean expressions by shunting-yard with implicit AND (juxtaposition) and postfix `'`; precedence `!`/`'` > `^` > AND > OR; height limit | `O(len)` | `O(len)` | Liberty Reference Manual, "function" attribute; Dijkstra 1961; OpenSTA `LibertyExprParse.yy` | `expr` |
| Truth tables / evaluation of `BoolExpr` by iterative post-order over word vectors | `O(size · 2^max(0,k−6))` | `O(depth · 2^max(0,k−6))` | — | `expr` |
| Unit normalisation, template resolution, table transposition, pin reordering, sense from unateness | `O(n + cells · pins²)` | `O(n)` | Liberty Reference Manual, "library group", "lu_table_template" | `semantic` |
| NLDM lookup: bilinear interpolation, linear extrapolation from the boundary segment, exact on grid points | `O(log |index_1| + log |index_2|)` | `O(1)` | Liberty User Guide, "Nonlinear Delay Model" | `lut` |
```

## docs/api-contracts.md

```markdown
## eda-liberty — implemented (track B, milestone B1)

Contract of `docs/parallel-plan.md` §2, kept exactly; additions and
normalisation rules in ADR-030.

* `parse_liberty(text, file) -> Result<Library, LibertyError>`: whole
  library or one error with a span; no panics; O(n).
* Units: every time ps, capacitance fF, power mW, voltage V, internal
  power energy fJ, area µm² (as written), whatever the `*_unit`
  attributes are (`Library::units` records the factors).
* `Library::combinational()`: cells that are not `dont_use`, have no state
  group, exactly one `Output` and no `Inout` pin, and whose output has a
  `function` and no `three_state`; declaration order.
* `Cell::pins`: inputs first (declaration order), then the rest.
  `Pin::function` is over input-pin indices; `BoolExpr::truth_table(n)`
  with `n = Cell::num_inputs()` is the cell function (variables `≥ n` read
  as 0; panics only for `n > 16`).
* `Lut::lookup(slew, load)`: `index_1` slew (ps), `index_2` load (fF),
  bilinear, linear extrapolation outside, exact on grid points; empty
  index = independent of that variable. Constraint tables:
  `lookup_constraint(related, constrained)`.
* `Sequential`: §2 summary fields plus the full Liberty expressions over
  cell variables (`pins.len() + k` = `Cell::state_vars[k]`).
* `LibertyError::to_diagnostic(file)`: primary label at the error span.
```

## docs/adr/README.md

```markdown
| [030](ADR-030-liberty.md) | eda-liberty: hand-written Liberty reader with a normalised semantic model | Accepted |
```

## .github/workflows/ci.yml

Fuzz smoke matrix: add `liberty`:

```yaml
        target: [aiger_ascii, aiger_binary, blif, dimacs_solve, drat_parse, genlib, liberty]
```

(`fuzz/Cargo.toml` already has the `[[bin]] liberty` entry and the
`eda-liberty` path dependency.)
