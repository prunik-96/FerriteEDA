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
| A3.3b | Boolean matching (all permutations and phases, by truth table) | in progress |
| A3.3c | supergates, dominance filtering | — |
| A3.3d | mapper (delay, area flow, exact area, choices), `CellNetlist`, BLIF `.gate` | — |
| A3.3e | `examples/epfl_cell.rs` vs ABC `map`/`amap`/`&nf`; criterion bench | — |
| A3.3f | ADR-020, `HANDOFF-A3.3.md` | — |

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
