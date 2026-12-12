# HANDOFF A3.3 — standard-cell mapping (`eda_map::cell`)

Branch `claude/a3-3-cell-map`; status and measurements:
`docs/parallel/STATUS-A3.3.md`; decision record: `docs/adr/ADR-020-cell-mapping.md`.
Texts below are ready to paste into the shared documents (the coordinator
owns them). Numbers: 15 EPFL designs, `crates/eda-map/tests/data/cells.genlib`,
ABC `ff1075f`, 4 vCPU container.

## 1. README section (under "Benchmarks", after eda-synth)

### eda-map: standard-cell mapping on the EPFL suite (`--example epfl_cell`)

The 15 EPFL designs mapped onto `crates/eda-map/tests/data/cells.genlib`
(37 cells, our own; fanout delays zero, so ABC's `print_stats` and both
mappers use the same load-independent delay model) by `eda_map::cell`
and by ABC `ff1075f` on the same genlib (`read_genlib`; `strash`; then
`&get -n; &nf; &put`, `&nf -p`, `map` or `amap`; `print_stats`). Every
result of ours is proven equivalent to its input with `eda_verify::cec`
and, as a mapped BLIF, by ABC `cec`; ABC's `print_stats` of our BLIF
reproduces our delay and, up to output buffers, our area. Counting convention: our area is the area of the cells of the `CellNetlist`; the mapped BLIF adds a buffer for each output that is an input or repeats another output's driver (and a constant cell for constant outputs), so ABC's `print_stats` of our BLIF is larger by exactly those cells: on the 15 designs 124,482.0 instead of 124,459.5 (i2c +21.0, square +1.5; delay identical, all others equal). Area / delay, default options (delay-
optimal, all pin permutations, no supergates); bold: the smaller area
among ours and `&nf`.

| Design | ANDs | ours | ABC `&nf` | `&nf -p` | `map` | `amap` |
|---|---:|---:|---:|---:|---:|---:|
| adder | 1,020 | **1,434.5** / 198.90 | 1,529.0 / 198.90 | 1,619.0 / 198.90 | 1,432.5 / 198.90 | 1,339.5 / 331.40 |
| arbiter | 11,839 | 13,238.5 / 68.50 | **13,238.0** / 68.60 | 13,238.5 / 68.50 | 12,824.0 / 68.50 | 17,463.0 / 119.90 |
| bar | 3,336 | 3,729.0 / 11.20 | 3,729.0 / 11.40 | 3,729.0 / 11.20 | 3,731.0 / 11.20 | 3,219.0 / 14.00 |
| cavlc | 693 | **805.0** / 13.80 | 815.5 / 14.10 | 819.5 / 13.80 | 827.0 / 13.80 | 787.0 / 19.60 |
| ctrl | 172 | 182.5 / 7.40 | **178.5** / 7.70 | 183.5 / 7.40 | 180.5 / 7.40 | 219.0 / 13.20 |
| dec | 304 | **470.0** / 4.10 | 474.0 / 4.10 | 470.0 / 4.10 | 470.0 / 4.10 | 480.0 / 5.50 |
| i2c | 1,342 | **1,561.5** / 15.00 | 1,572.0 / 15.40 | 1,575.5 / 15.00 | 1,627.5 / 15.00 | 1,597.0 / 23.40 |
| int2float | 260 | 286.0 / 13.00 | **285.5** / 13.10 | 286.5 / 13.00 | 285.0 / 13.00 | 280.5 / 17.80 |
| max | 2,865 | **3,605.0** / 203.70 | 3,849.5 / 208.50 | 3,718.5 / 203.70 | 3,656.0 / 203.70 | 3,306.0 / 422.90 |
| multiplier | 27,061 | 38,431.5 / 204.70 | **34,320.0** / 207.40 | 39,138.5 / 204.70 | 38,123.0 / 204.70 | 29,449.5 / 388.30 |
| priority | 978 | 1,222.0 / 193.10 | **1,217.0** / 193.10 | 1,215.0 / 193.10 | 1,273.5 / 193.10 | 1,231.0 / 261.20 |
| router | 257 | 357.0 / 33.90 | **345.0** / 36.20 | 345.0 / 33.90 | 364.5 / 33.90 | 343.0 / 65.30 |
| sin | 5,416 | **7,289.0** / 149.80 | 7,535.5 / 154.10 | 7,422.0 / 149.80 | 7,768.0 / 150.10 | 6,289.0 / 272.60 |
| square | 18,484 | 24,689.0 / 193.30 | **24,148.0** / 199.00 | 24,301.5 / 193.30 | 24,484.0 / 193.70 | 23,056.5 / 301.00 |
| voter | 13,758 | 27,159.0 / 54.40 | **26,237.5** / 55.60 | 28,251.5 / 54.40 | 27,196.5 / 55.40 | 18,268.0 / 102.30 |
| **total** | 87,785 | 124,459.5 / 1364.80 | 119,474.0 / 1387.20 | 126,313.5 / 1364.80 | 124,243.0 / 1366.50 | 107,328.0 / 2358.40 |

Totals of other operating points (`--relax P`: required time P % above
the delay-optimal one; `--no-perm`: one pin assignment per gate and
phases, as `&nf` without `-p`; `--supergates`: default supergates,
5 inputs, 2 levels; `--area`: no required times; `--dch`: our
`eda-synth` `dch` first, mapped with its choices):

| Flow | Area | Delay | Time (15 designs) |
|---|---:|---:|---:|
| ABC `&nf` | 119,474.0 | 1387.20 | |
| ABC `&nf -p` | 126,313.5 | 1364.80 | |
| ABC `map` | 124,243.0 | 1366.50 | |
| ABC `map` with `super -I 5 -L 2` | 141,298.0 | 975.40 | |
| ABC `amap` | 107,328.0 | 2358.40 | |
| ours, default | 124,459.5 | 1364.80 | 1.3 s |
| ours, `--relax 1.6` | 118,668.0 | 1384.70 | 1.4 s |
| ours, `--no-perm` | 117,745.0 | 1418.00 | 1.1 s |
| ours, `--supergates` | 123,740.5 | 1206.50 | 5.6 s |
| ours, `--supergates --relax 5` | 115,586.5 | 1264.20 | 5.9 s |
| ours, `--supergates --relax 14` | 108,376.0 | 1366.70 | 6.4 s |
| ours, `--area` | 100,729.0 | 1942.40 | 1.7 s |
| ABC `&dch; &nf` | 116,818.0 | 1134.00 | |
| ABC `&dch; &nf -p` | 119,593.0 | 1095.10 | |
| ours, `--dch` | 118,639.0 | 1162.80 | 2.5 s |
| ours, `--dch --supergates` | 119,176.5 | 1073.70 | 7.4 s |

Against the goal "not worse than `&nf` in total area and delay": the
default dominates `&nf -p` (the same set of matches) and is 1.6 % faster
but 4.2 % larger than default `&nf`, which keeps one pin assignment per
gate and so trades delay for area; at `&nf`'s delay (`--relax 1.6`) ours
is below `&nf` in both, and with supergates far below (`--supergates
--relax 5`: −3.3 % area, −8.9 % delay). Area-only mapping is below
`amap` in both. Most of the default's remaining area gap is `multiplier`.
The `--dch` rows compare flows (our `dch` and ABC's `&dch` build
different choice networks), not mappers. Mapping time: 0.44 s for
`multiplier` (27k ANDs), 1.3 s for all 15 designs (`cargo bench -p eda-map`:
`map_multiplier` 436 ms, `map_sin` 123 ms, `matcher_cells` 12 ms,
`supergates` 35 ms).

## 2. HANDOFF.md §3 — public API lines (eda-map, cell part)

```rust
// eda_map::cell — library model and genlib (A3.3a)
pub const MAX_CELL_INPUTS: usize = 6;   pub struct CellId;   pub enum PinPhase { Inv, NonInv, Unknown }
pub struct Pin { name, phase, load, max_load, rise_block, rise_fanout, fall_block, fall_fanout }  // delay() = max(rise_block, fall_block)
pub struct Cell { name, area, output, pins: Vec<Pin>, expr: Expr, truth: u64 }       // num_inputs, has_full_support
pub struct Library;  // new(name), push(Cell)->Result<CellId, CellDefError>, cells, cell, len, cell_by_name, inverter/buffer/const0/const1
pub enum ExprOp { Const(bool), Var(u8), Not, And, Or, Xor }   pub struct Expr;  // from_ops, ops, num_vars, remap, truth, eval_words, build(aig, inputs), to_genlib
pub fn parse_expr(text, file, base) -> Result<ParsedExpr, Diagnostic>;              // iterative shunting-yard, GENLIB010
pub fn read_genlib(text: &str, file: FileId) -> Result<(Library, Diagnostics), GenlibError>;  // GENLIB0xx diagnostics with spans
pub fn write_genlib(lib: &Library) -> String;
// matching and supergates (A3.3b, A3.3c)
pub struct Gate { num_inputs, truth, area, delay: [f32; 6], nodes: Vec<GateNode> }   // from_cell, root, is_cell, eval_words, compose_truth
pub struct Match { gate, perm: [u8; 6], phase, num_leaves, area, delay: [f32; 6] }   // dominates (same leaf phases)
pub struct Matcher;  // new(lib, extra_gates), with_pin_permutations(lib, extra, bool), lookup(truth)->&[Match], lookup_range, matches,
                     // gates, gate, num_matches, num_functions, inverter(_area/_delay), buffer, constants
pub enum LibraryError { NoInverter, NoAnd2 }
pub struct SupergateOptions { max_inputs: 5, max_levels: 2, max_area, max_delay, max_per_class: 4, max_candidates }
pub fn supergates(lib, &SupergateOptions) -> Vec<Gate>;   pub fn np_canonical(t, k) -> u64;   pub fn permute(t, perm) -> u64;
// mapping (A3.3d)
pub struct CellMapOptions { cut_size: 6, cut_limit: 16, flow_rounds: 6, exact_rounds: 2, area_only: false, delay_target: None, delay_relax: 0.0 }
pub fn map_cells(aig: &Aig, matcher: &Matcher, lib: &Library, opts: &CellMapOptions) -> Result<CellMapping, MapError>;
pub struct CellMapping { netlist: CellNetlist, stats: CellMapStats { area, delay, cells, inverters, classes, cuts, rounds: Vec<RoundStats> } }
pub enum CellError { Library(LibraryError), Sequential, Unmapped(AigNode), Netlist(NetlistError) }   // MapError::Cell(#[from])
pub enum Signal { Const(bool), Input(u32), Cell(u32) }
pub struct CellNetlist;  // new, add_cell, add_output, num_inputs, num_cells, cell, fanins, outputs, area, arrivals, delay, cell_counts,
                         // to_aig(lib) (for eda_verify::cec), to_blif(lib, model) (mapped BLIF, .gate), to_netlist(lib, module)
pub fn read_mapped_blif(text: &str, lib: &Library) -> Option<CellNetlist>;
```

Invariants to add to HANDOFF §4:

* **Cell mapping.** `map_cells` maps a combinational AIG with or without
  choices (latches: `CellError::Sequential`); every result in tests and
  tables is proven equivalent with `eda_verify::cec` on
  `CellNetlist::to_aig`. Delays are load-independent
  (`Pin::delay` = max block delay); area recovery keeps the delay of the
  delay round (or the given target). Deterministic, single-threaded.
  `to_blif` output is read by ABC after `read_genlib` (`.gate` lines,
  inputs `pi<i>`, outputs `po<i>`).

## 3. docs/algorithms.md rows (new section "eda-map — cell mapping")

| Algorithm | Time | Memory | Source | Module |
|---|---|---|---|---|
| Genlib reader; Boolean expressions by shunting-yard (`!`/`'` > AND > XOR > OR), diagnostics with spans | `O(n)` for `n` bytes, any nesting | `O(n)` | SIS genlib; ABC `mioRead.c`, `mioParse.c`; Dijkstra 1961 | `cell::genlib`, `cell::expr` |
| Boolean matching: every gate expanded into all `k!·2^k` input permutations and leaf phases, hashed by truth table; dominance among variants with equal leaf phases | build `O(Σ_g k_g!·2^k_g·k_g)`; lookup `O(1)` expected | one entry per non-dominated variant | ABC `&nf` (`Nf_StoDeriveMatches`) | `cell::matching` |
| Supergates: level-wise tree compositions of cells, dominance by area and sorted pin delays within an NP class | bounded by `max_candidates`; `k!·2^k` per NP canonical form | `O(supergates)` | Mishchenko, Chatterjee, Brayton, Wang, Kam, Kravets, IWLS/ICCAD 2005; ABC `super` | `cell::supergate` |
| Cell mapping on priority cuts: both phases, best-delay and best-area-flow implementations, delay round, area flow under required times, exact local area by reference counting, choices | `O(n·C·v)` per round for `v` variants per function (+ fanout-free cones in exact rounds) | `O(n·C)` cuts + `O(n)` per phase | ABC `&nf` (`giaNf.c`); Mishchenko et al. 2005, FPGA 2006; Chatterjee et al. ICCAD 2005 (choices) | `cell::mapper` |
| Mapped network: AIG rebuild from cell expressions, mapped BLIF (`.gate`), netlist export | `O(cells + fanins)` | `O(cells + fanins)` | — | `cell::netlist` |

## 4. docs/api-contracts.md text (section "eda-map — cell mapping")

Standard-cell mapping of `eda_ir::Aig` (with choices) onto a library of
combinational cells (`eda_map::cell`). Implemented (A3.3):

* `Library` is built from genlib (`read_genlib`) or, later, from Liberty
  (`Library::push`). Cells: ≤ 6 inputs, single output, function as `Expr`
  and `truth`; inverter, buffer, constants identified. `read_genlib`
  never panics; all problems are diagnostics with spans (errors make it
  fail after the whole file was read; latches, wide gates, unused pins and
  repeated gates are warnings and skipped).
* `Matcher::new(&lib, supergates)` expands cells (full support, ≥ 2
  inputs) and the given gates into all variants. It fails without an
  inverter or without an AND-like two-input gate.
* `map_cells(&aig, &matcher, &lib, &opts)` returns a `CellNetlist` with the
  AIG's inputs and outputs in order and `CellMapStats` (area and delay of
  the netlist, rounds). Contract: the netlist is equivalent to the AIG
  (outputs read the class literal of choice networks); its delay is at
  most the delay of the delay round (or `delay_target`, or the relaxed
  delay); the result is deterministic.
* `CellNetlist::to_aig` rebuilds the network for CEC; `to_blif` writes a
  mapped BLIF that ABC reads after `read_genlib` (outputs that are
  constants, inputs or repeated signals get a constant or buffer cell,
  counted in the second return value); `read_mapped_blif` reads it back;
  `to_netlist` exports to `eda_ir::netlist::Netlist` (leaf cells with the
  library's pin names).

## 5. ADR registry row (docs/adr/README.md)

| 020 | `eda-map` cell mapping: genlib library model (load-independent pin delays), `&nf`-style Boolean matching of all pin permutations and phases with phase-aware dominance, supergates, ABC `&nf` flow (D/A per phase, area flow, exact area) on the shared cut engine, mapped BLIF for ABC cross-checks |

## 6. CI

Add `genlib` to the `fuzz-smoke` matrix in `.github/workflows/ci.yml`
(`target: [aiger_ascii, aiger_binary, blif, dimacs_solve, drat_parse, genlib]`).
Locally: `cargo +nightly fuzz run genlib` for 300 s from the test
library as seed: 1,282,893 runs, no crash, 1,246 coverage points.

## 7. What a Liberty adapter needs (after `eda-liberty`, milestone B1)

`eda-liberty` delivers `Library { cells: IndexVec<CellId, Cell> }` with
pins, `function: Option<BoolExpr>`, NLDM `TimingArc`s and units
normalised to `Ps`/`Ff`/µm² (`docs/parallel-plan.md` §2). An adapter
`eda_map::cell::Library::from_liberty(&eda_liberty::Library, &LibertyOptions)`
(a new function in `cell/`, A3.3's ownership) needs:

1. **Cell selection**: `Library::combinational()` (single output, has a
   function, not `dont_use`), at most 6 inputs; tie cells as constants;
   skip cells whose output function has internal pins or three-state.
2. **Function**: `BoolExpr` → `ExprOp` postfix program over input-pin
   indices (`Pin(i)` → `Var(i)`; `And`/`Or`/`Xor` with n operands → n−1
   binary ops; `Not`; `Const`). The input pins become `Pin`s in
   declaration order.
3. **Delays at a nominal operating point**, as ABC `read_lib` derives its
   genlib-like library (`Abc_SclDeriveGenlib`): for each input pin, the
   timing arc to the output pin (`related_pin`), `cell_rise` and
   `cell_fall` looked up (`Lut::lookup`) at a nominal input slew (the
   library's default or a typical inverter output slew) and a nominal load
   (a few typical input capacitances, e.g. the inverter's input
   capacitance times a fanout gain); `rise_block`/`fall_block` = those
   values in ps; `rise_fanout`/`fall_fanout` = the tables' slope in load
   (ps/fF) at that point, for a later load-dependent model; `load` = the
   pin's `capacitance` in fF; phase from `timing_sense`.
4. **Area** in µm²; `PinPhase` from `timing_sense` (`negative_unate` →
   `Inv`, `positive_unate` → `NonInv`, else `Unknown`).
5. With that, `Matcher`, `supergates` and `map_cells` work unchanged.
   Sizing (choosing drive strengths with real loads) and buffering need
   the full NLDM model and an STA, after A3; the load-independent mapper
   should then see only one drive strength per function (the smallest, or
   a mid-size one), as ABC's `Abc_SclDeriveGenlib` keeps a subset of
   sizes, and sizing restores the rest.

sky130 hd itself is not part of A3.3.

## 8. Known limitations

* Default mode (delay-optimal, all pin permutations) is 4.2 % larger than
  ABC `&nf` at 1.6 % less delay; `--relax 1.6` (delay still below
  `&nf`'s) is below `&nf` in both; most of the remaining gap is
  `multiplier`. See the frontier in §1.
* Supergate dominance compares sorted pin delays within an NP class,
  which is conservative only up to permutation; more supergates per class
  or six-input supergates did not pay off on EPFL (measured in
  STATUS-A3.3).
* Mapping is single-threaded; load-independent delays only; combinational
  only (latch boundaries would need CI/CO handling, as ABC maps the
  combinational part between latches).
