# Chat 2 in parallel tracks

Stages 3–5 (synthesis) are split between chats that work at the same
time on separate crates. They coordinate only through git: the frozen API
in `HANDOFF.md` §3, the contracts below, and one status file per track.

| Track | Chat | Crates (owned) | Depends on |
|---|---|---|---|
| **A — optimisation & mapping** | chat 1 continued (or a new chat A) | `eda-synth`, `eda-map`; LRAT + interpolation in `eda-sat` (ADR-012); `eda-egraph` up to milestone A1 | frozen crates; `eda-liberty` from B (milestone B1) |
| **B — front end & libraries** | new chat B | `eda-liberty`, `eda-frontend` | frozen crates only |
| **C — e-graph quality & speed** | new chat C (from A1 on) | `eda-egraph` | frozen crates only |

Why this cut: the dependency graph has exactly two independent chains —
`eda-liberty → eda-frontend` (parsing, elaboration, golden tests vs Yosys)
and `eda-egraph → eda-synth → eda-map` (algorithms, EPFL vs ABC). They
meet only at standard-cell mapping (A needs B's Liberty API) and at the
final Verilog → sky130hd flow (A needs B's frontend).

## 1. Rules for both tracks

1. **Ownership.** Each chat edits only its own crates and its own status
   file. Frozen crates (`eda-core`, `eda-query`, `eda-ir`, `eda-sat`,
   `eda-verify`) are changed only by track A; if B or C needs a change, it
   writes it under "Requests to A" in its status file and implements what
   it can inside its own crates in the meantime (no stubs).
2. **Shared files.**
   * Root `Cargo.toml`: each track adds only its own `members` lines and
     its own `[workspace.dependencies]` entries, under a comment
     `# Track A` / `# Track B`.
   * `Cargo.lock`: on a merge conflict take either side, then run
     `cargo check --workspace` to fill in the rest.
   * `README.md`, `HANDOFF.md`, `.github/workflows/ci.yml`: track A only.
     B and C put their README sections, HANDOFF parts and new CI/fuzz
     targets into `docs/parallel/HANDOFF-B.md` / `HANDOFF-C.md`; A merges
     them.
   * ADR numbers: A uses **016–029**, B uses **030–044**, C uses
     **045–059** (C supersedes parts of ADR-016 with its own ADRs and
     marks the superseded points in them; ADR-016 itself stays as is).
3. **Branches.** Both tracks start from the tip of
   `claude/affectionate-allen-jp861e` (or `main`, once that branch has been
   merged into it). Each chat pushes only to its own designated branch. To
   read the other track: `git fetch origin <branch>` and
   `git show origin/<branch>:docs/parallel/STATUS-<X>.md`. To take the
   other track's code: `git merge --no-edit origin/<branch>` (never rebase
   or force-push the other track's commits).
4. **Status files.** `docs/parallel/STATUS-A.md` / `STATUS-B.md` /
   `STATUS-C.md`, updated
   and pushed at every milestone: branch name, finished milestones, the
   public API added (signatures), test status, requests to the other track.
5. **Quality gates, run locally** with `ci/local.sh` before every push
   (GitHub Actions also runs them on push): `cargo fmt --all --check`,
   `cargo clippy --workspace --all-targets -- -D warnings`,
   `cargo test --workspace`, `cargo +1.88 check --workspace --all-targets`,
   `cargo deny check`, `cargo vet --locked`. Every new third-party
   dependency needs an ADR and must pass deny + vet (add an exemption with
   a reason if no import audits it).
6. Master-prompt standards apply unchanged: no stubs/`todo!`,
   `forbid(unsafe_code)`, `thiserror` in libraries, no panics on user
   input, SoA + `u32` indices, iterative traversals, determinism, rustdoc
   with complexity + source, CHECKPOINT after each crate.
7. **Agent sessions.** One agent session runs at a time; the next one
   starts only after the previous one has reported and been merged. A
   track's next milestone goes to the session that did its last one (it
   keeps its context), not to a new session. The coordinator re-runs
   `ci/local.sh` and the agent's headline numbers before every merge and
   pushes only when `ci/local.sh` exits 0.
8. **Cloud environment.** Agent sessions run in the personal cloud
   environment "FerriteEDA", whose setup script installs, once per
   container, everything the gates and the reference comparisons need:

   | What | Where | Environment variable |
   |---|---|---|
   | Rust 1.97.0 (pinned), 1.88 (MSRV), nightly (fuzz) | rustup | — |
   | `cargo-deny` 0.22.3, `cargo-vet` 0.10.5, `cargo-fuzz` 0.13.2 | `/usr/local/bin` | — |
   | Yosys 0.33 (Ubuntu package): golden reference for B3 | `PATH` | — |
   | ABC `ff1075f` | `/opt/ferrite/abc/abc`, `abc` on `PATH` | — |
   | drat-trim `2e3b2dc` | `/opt/ferrite/drat-trim/drat-trim` | `DRAT_TRIM` |
   | sky130_fd_sc_hd tt Liberty (ORFS `122fe36`, checked by SHA-256) | `/opt/ferrite/sky130hd/` | `SKY130_HD_LIB` |
   | picorv32 `ef203c2` | `/opt/ferrite/picorv32` | `PICORV32_DIR`, `PICORV32_V` |
   | yosys `tests/simple` (`f67048a`) | `/opt/ferrite/yosys-tests/tests/simple` | `YOSYS_SIMPLE_DIR` |

   None of these files is ever committed (the repository is public; the
   Liberty file alone is 12.8 MB).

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
| **A1** `eda-egraph` | done (ADR-016): `egg` integration, AIG windows, Boolean rule set, depth/area extraction, `to_choices`; further quality and speed work is track C (§5) |
| **A2** `eda-synth` | balance, SOP balance, rewrite with an NPN-4 library of optimal structures (computed by SAT exact synthesis, checked in as a generated table in `eda_ir::npn` so that C can use it too), refactor, resub with SAT don't-cares, fraig, dch, MIG algebra; `resyn2`, `compress2rs`; the e-graph pass (`eda_egraph::optimize`) in the pass registry; EPFL AND/depth table vs ABC `resyn2` |
| **A3** `eda-map` | LUT-6 mapping with priority cuts and choices, area recovery (vs ABC `dch; if -K 6`); after B1: standard-cell mapping on sky130 hd (supergates from `eda-liberty` functions, delay from NLDM) vs ABC `&nf` |
| **A4** (if budget) | LRAT logging + `InterpolatingBackend` (ADR-012) |
| **A5** integration | merge B; Verilog → AIG → synth → sky130 netlist with CEC proof on picorv32; merged HANDOFF v2 incl. `HANDOFF-B.md` |

Sync points: **S1** = B1 pushed (A starts standard-cell mapping);
**S2** = B3 pushed (A starts the end-to-end flow). Before S1/S2 the tracks
do not wait for each other.

## 5. Track C — e-graph quality and speed (chat C)

Starting point (A1, commit `220b0e6`, ADR-016): on the 15 EPFL designs in
`crates/eda-verify/tests/data/epfl`, `optimize` with defaults and
`AreaKeepDepth` takes 87,785 ANDs to 83,413 (−4.98 %) in 4.9 s on 4
threads, about 19 CPU seconds. ABC `strash; rewrite` gives 84,646
(−3.58 %) in about 1 CPU second, and beats us on `int2float` (225 vs
244), `priority` (845 vs 893) and `voter` (11,408 vs 11,924). Per-design
table: `README.md`; measurements and what was tried: ADR-016;
reproduce with `cargo run --release -p eda-egraph --example epfl_egraph`.

**Goal.** With default options: no design worse than ABC `strash;
rewrite` in ANDs, depth never increased (`AreaKeepDepth`), total AND
reduction at least as good as now (≤ 83,413), and CPU time (`time`,
user) at most 3× ABC `rewrite` on the same 15 designs. A second, slower
preset (e.g. `EgraphOptions::high_effort()`) may trade time for
quality. If a goal turns out to be out of reach, report the measured
frontier honestly instead.

**API stability (A2 builds on it).** `optimize`, `to_choices`, `windows`,
the `CostModel` trait and the built-in models keep their signatures and
guarantees (equivalence; the metric each model protects never grows;
results independent of the thread count). Fields may be added to
`EgraphOptions`/`EgraphReport` and defaults may change (callers use
`..Default::default()`); anything else goes through "Requests to A".

| Milestone | Content | Done when |
|---|---|---|
| **C0** setup | Read the master prompt, `HANDOFF.md`, this file, ADR-016, `docs/parallel/STATUS-A.md`; confirm in 5–10 lines; create `docs/parallel/STATUS-C.md` with your branch name; build ABC (`github.com/berkeley-abc/abc`, `make ABC_USE_NO_READLINE=1`) in the scratchpad; reproduce the numbers above | status file pushed |
| **C1** profile and diagnose | Where the time goes (per phase: saturation ≈ 75 %, extraction, index, verification) and per design; for `int2float`, `priority`, `voter`: which ABC replacements we miss (e.g. compare ABC `rewrite -v` output and our windows), and why (window shape, one cut per root, rules, extraction) | findings in STATUS-C |
| **C2** speed | Candidates: memoise results by NPN class of the window function plus arrival pattern (many windows repeat in `multiplier`, `square`, `voter`); skip windows that cannot gain (lower bounds from support size, cone already minimal); stop saturation early once a candidate reaches a lower bound (egg hooks); prune or schedule rules better; reuse allocations | CPU-time goal, quality not worse |
| **C3** quality | Candidates: several cuts per root (as ABC `rewrite` enumerates all 4-cuts of a node), overlapping windows, majority rules where they pay (`voter`), seeding windows with optimal ≤ 4-input structures from the NPN-4 library once A publishes it in `eda_ir::npn` (announced in STATUS-A), better leaf choice | quality goals |
| **C4** handoff | ADRs (045+), tests (property tests for the guarantees, determinism across thread counts, EPFL regression thresholds), bench numbers; `docs/parallel/HANDOFF-C.md` with the new README table and HANDOFF text | pushed; STATUS-C "done" |

Tools: the full EPFL suite is at `github.com/lsils/benchmarks`; keep
downloads and ABC in the scratchpad, not in the repository.

