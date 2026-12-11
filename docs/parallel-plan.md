# Chat 2 in two parallel tracks

Stages 3–5 (synthesis) are split between two chats that work at the same
time on separate crates. They coordinate only through git: the frozen API
in `HANDOFF.md` §3, the contracts below, and one status file per track.

| Track | Chat | Crates (owned) | Depends on |
|---|---|---|---|
| **A — optimisation & mapping** | chat 1 continued (or a new chat A) | `eda-egraph`, `eda-synth`, `eda-map`; LRAT + interpolation in `eda-sat` (ADR-012) | frozen crates; `eda-liberty` from B (milestone B1) |
| **B — front end & libraries** | new chat B | `eda-liberty`, `eda-frontend` | frozen crates only |

Why this cut: the dependency graph has exactly two independent chains —
`eda-liberty → eda-frontend` (parsing, elaboration, golden tests vs Yosys)
and `eda-egraph → eda-synth → eda-map` (algorithms, EPFL vs ABC). They
meet only at standard-cell mapping (A needs B's Liberty API) and at the
final Verilog → sky130hd flow (A needs B's frontend).

## 1. Rules for both tracks

1. **Ownership.** Each chat edits only its own crates and its own status
   file. Frozen crates (`eda-core`, `eda-query`, `eda-ir`, `eda-sat`,
   `eda-verify`) are changed only by track A; if B needs a change, B writes
   it under "Requests to A" in `docs/parallel/STATUS-B.md` and implements
   what it can inside its own crates in the meantime (no stubs).
2. **Shared files.**
   * Root `Cargo.toml`: each track adds only its own `members` lines and
     its own `[workspace.dependencies]` entries, under a comment
     `# Track A` / `# Track B`.
   * `Cargo.lock`: on a merge conflict take either side, then run
     `cargo check --workspace` to fill in the rest.
   * `README.md`, `HANDOFF.md`, `.github/workflows/ci.yml`: track A only.
     B puts its README section, HANDOFF part and new CI/fuzz targets into
     `docs/parallel/HANDOFF-B.md`; A merges them at the end.
   * ADR numbers: A uses **016–029**, B uses **030–044**.
3. **Branches.** Both tracks start from the tip of
   `claude/affectionate-allen-jp861e` (or `main`, once that branch has been
   merged into it). Each chat pushes only to its own designated branch. To
   read the other track: `git fetch origin <branch>` and
   `git show origin/<branch>:docs/parallel/STATUS-<X>.md`. To take the
   other track's code: `git merge --no-edit origin/<branch>` (never rebase
   or force-push the other track's commits).
4. **Status files.** `docs/parallel/STATUS-A.md` / `STATUS-B.md`, updated
   and pushed at every milestone: branch name, finished milestones, the
   public API added (signatures), test status, requests to the other track.
5. **Quality gates, run locally** with `ci/local.sh` (GitHub Actions on
   this account currently does not start jobs): `cargo fmt --all --check`,
   `cargo clippy --workspace --all-targets -- -D warnings`,
   `cargo test --workspace`, `cargo +1.88 check --workspace --all-targets`,
   `cargo deny check`, `cargo vet --locked`. Every new third-party
   dependency needs an ADR and must pass deny + vet (add an exemption with
   a reason if no import audits it).
6. Master-prompt standards apply unchanged: no stubs/`todo!`,
   `forbid(unsafe_code)`, `thiserror` in libraries, no panics on user
   input, SoA + `u32` indices, iterative traversals, determinism, rustdoc
   with complexity + source, CHECKPOINT after each crate.

## 2. Contracts fixed now (so both tracks can code against them)

### eda-liberty (B delivers at milestone B1; A builds mapping on it)

```rust
pub struct Library {
    pub name: String,
    pub cells: IndexVec<CellId, Cell>,
    pub nom_voltage: Volt, pub nom_temperature: f64, pub nom_process: f64,
}
impl Library {
    pub fn cell(&self, name: &str) -> Option<CellId>;
    pub fn combinational(&self) -> impl Iterator<Item = CellId> + '_;  // single output, has function, not dont_use
}
pub struct Cell {
    pub name: String, pub area: f64 /* µm² */, pub dont_use: bool,
    pub pins: Vec<Pin>,                       // inputs first, in declaration order, then outputs
    pub leakage: Mw, pub sequential: Option<Sequential>,
}
pub struct Pin {
    pub name: String, pub direction: PinDirection /* Input | Output | Inout | Internal */,
    pub capacitance: Ff, pub max_capacitance: Option<Ff>,
    pub function: Option<BoolExpr>,           // over input-pin indices
    pub timing: Vec<TimingArc>,
}
pub enum BoolExpr { Const(bool), Pin(u32), Not(Box<BoolExpr>), And(Vec<BoolExpr>), Or(Vec<BoolExpr>), Xor(Vec<BoolExpr>) }
impl BoolExpr { pub fn truth_table(&self, num_inputs: u32) -> eda_ir::tt::TruthTable; }
pub struct TimingArc {
    pub related_pin: u32, pub sense: TimingSense /* Positive | Negative | NonUnate */,
    pub kind: TimingType /* Combinational | RisingEdge | FallingEdge | Setup* | Hold* | ... */,
    pub cell_rise: Option<Lut>, pub cell_fall: Option<Lut>,
    pub rise_transition: Option<Lut>, pub fall_transition: Option<Lut>,
}
pub struct Lut { pub index_1: Vec<f64>, pub index_2: Vec<f64>, pub values: Vec<f64> } // slew in ps × load in fF, row-major, values in ps
impl Lut { pub fn lookup(&self, slew: Ps, load: Ff) -> Ps; }   // bilinear, linear extrapolation outside the grid
pub struct Sequential { pub clock_pin: u32, pub data_pin: u32, pub output_pin: u32, pub edge: ClockEdge, pub reset: Option<(u32, bool)>, pub set: Option<(u32, bool)> }
pub fn parse_liberty(text: &str, file: FileId) -> Result<Library, LibertyError>; // LibertyError::to_diagnostic
```

All values are normalised at parse time to `eda_core::units`
(`Ps`, `Ff`, `KOhm`, `Mw`, `Volt`) and µm² for area, whatever the
library's `*_unit` attributes are.

### eda-frontend (B delivers at milestone B3; A uses it for the final flow)

```rust
pub struct FrontendOptions { pub top: Option<String>, pub defines: Vec<(String, String)>, pub include_dirs: Vec<PathBuf>, pub params: Vec<(String, String)> }
pub fn read_verilog(sources: &mut SourceMap, files: &[PathBuf], opts: &FrontendOptions) -> Result<Design, Diagnostics>;
impl Design {
    pub fn netlist(&self) -> &eda_ir::netlist::Netlist;          // hierarchical, generic cells
    pub fn to_aig(&self) -> Result<eda_ir::Aig, FrontendError>;  // flattened, bit-blasted
    pub fn warnings(&self) -> &Diagnostics;
}
```

AIG naming contract (needed to match against Yosys and for SEC): input
`port[i]`, output `port[i]` (no index for 1-bit ports), latch
`inst.path.reg[i]` (hierarchy joined with `.`); one clock domain per
distinct clock signal and edge; async/sync reset and enable kept as latch
attributes (`Latch::reset`, `Latch::enable`), not lowered; `LatchInit::X`
unless an `initial` value or reset value applies at time 0.

## 3. Track B — mini plan (chat B)

| Milestone | Content | Done when |
|---|---|---|
| **B0** setup | Read master prompt, `HANDOFF.md`, this file; confirm in 5–10 lines; create `docs/parallel/STATUS-B.md` with your branch name; push | status file on your branch |
| **B1** `eda-liberty` | Hand-written lexer/parser for the generic Liberty group/attribute syntax (iterative, spans, `\` line continuation, comments, quoted lists); semantic layer: units, `lu_table_template`, cells, pins, `function` expressions → `BoolExpr`, timing arcs (NLDM), `ff`/`latch` groups, leakage; `Lut::lookup`. Tests: sky130_fd_sc_hd tt corner (file downloaded from `github.com/google/skywater-pdk-libs-sky130_fd_sc_hd` into a path given by env `SKY130_HD_LIB`; a small excerpt with ~10 cells checked in under `tests/data`) — every cell parses; truth tables of nand2/nor2/xor2/mux2/a21oi/o21ai/maj3/fa match hand-written ones; `lookup` exact on grid points and bilinear between them; proptest on expression parser vs truth tables; fuzz target `liberty`; bench: full sky130 hd parse time | API exactly as in §2; push + update STATUS-B ("B1 ready") |
| **B2** frontend core | Preprocessor (`` `define``/`` `ifdef``/`` `include``/`` `timescale`` ignored), lexer, recursive-descent parser with an explicit stack for expressions (no deep recursion on long expressions), AST with spans, diagnostics via `eda_core::diag`; Verilog-2005 synthesizable subset + SV `logic`, `always_ff`, `always_comb`, `typedef enum`, packed arrays; per-file parse as an `eda_query` query | parses picorv32 and the yosys `tests/simple` designs without errors |
| **B3** elaboration → AIG | Parameters, `generate for/if`, functions/tasks (inlined), hierarchy, bit-blasting via `eda_ir` builders (`+ − * == < <<`, `case`, `if` → mux trees), `always_ff` → latches with enable/async-reset detection, small memories → registers (size limit, error above it); `Design::to_aig` per the naming contract | golden equivalence: for picorv32 and ≥ 20 small designs, `yosys -p "read_verilog …; synth -flatten -top …; aigmap; write_aiger -map …"` vs ours, latches matched by name (test helper that rebuilds the AIG with Yosys's latch order using only the public `Aig` API), checked with `eda_verify::cec` → `Equivalent` |
| **B4** coverage + handoff | ibex (SystemVerilog): report which constructs block it, implement the cheap ones; fuzz target `verilog`; parse/elaborate time of picorv32; `docs/parallel/HANDOFF-B.md` (API signatures, invariants, ADR 030+, tests, numbers, README section) | pushed; STATUS-B "done" |

Tools for B in its container: Yosys from the Ubuntu archive
(`apt-get install -y yosys`) or the OSS CAD Suite release on GitHub;
picorv32 from `github.com/YosysHQ/picorv32`; ibex from
`github.com/lowRISC/ibex`. Downloaded sources go to the scratchpad, not
into the repo (except small, licence-compatible test excerpts with their
LICENSE file).

## 4. Track A — plan (this chat)

| Milestone | Content |
|---|---|
| **A1** `eda-egraph` | `egg` integration, AIG windows, Boolean rule set, depth/area extraction, `to_choices`; windows checked with `eda_verify::cec` |
| **A2** `eda-synth` | balance, SOP balance, rewrite with an NPN-4 library of optimal structures (computed by SAT exact synthesis, checked in as a generated table), refactor, resub with SAT don't-cares, fraig, dch, MIG algebra; `resyn2`, `compress2rs`; EPFL AND/depth table vs ABC `resyn2` |
| **A3** `eda-map` | LUT-6 mapping with priority cuts and choices, area recovery (vs ABC `dch; if -K 6`); after B1: standard-cell mapping on sky130 hd (supergates from `eda-liberty` functions, delay from NLDM) vs ABC `&nf` |
| **A4** (if budget) | LRAT logging + `InterpolatingBackend` (ADR-012) |
| **A5** integration | merge B; Verilog → AIG → synth → sky130 netlist with CEC proof on picorv32; merged HANDOFF v2 incl. `HANDOFF-B.md` |

Sync points: **S1** = B1 pushed (A starts standard-cell mapping);
**S2** = B3 pushed (A starts the end-to-end flow). Before S1/S2 the tracks
do not wait for each other.
