# FerriteEDA

An open-source, AI-native EDA platform written in Rust. This repository
currently holds the **logic core** (stages 0–2 of the roadmap): the
workspace infrastructure, an And-Inverter Graph IR, a CDCL SAT solver with
DRAT proofs and a formal-verification crate (CEC, SEC, BMC, k-induction,
IC3/PDR, CDC/RDC); and, from stage 3, equality-saturation rewriting of
AIGs.

| Crate | Purpose |
|---|---|
| `eda-core` | typed `u32` indices, arenas, bit sets, deterministic RNG and parallel reductions, physical units, diagnostics, interning, telemetry |
| `eda-query` | incremental, memoizing query engine (red-green, early cutoff, cancellation) |
| `eda-ir` | AIG with strash + two-level rules, choices, builders, timing/MFFC/cut/NPN analysis, bit-parallel simulation, power estimates, AIGER/BLIF/DOT I/O, hierarchical netlists |
| `eda-sat` | CDCL solver (EVSIDS/LRB/CHB, Glucose/Luby restarts, BVE/subsumption/vivification inprocessing, assumptions + cores, DRAT text/binary, built-in DRAT checker), optional CaDiCaL backend, `eda-sat` CLI |
| `eda-verify` | FRAIG / SAT-sweeping CEC, product-machine SEC, BMC, k-induction, IC3/PDR with invariant certificates, VCD counterexamples, structural CDC/RDC |
| `eda-egraph` | equality saturation (egg) over AIG windows: truth-table e-class analysis, Boolean/majority rule sets, depth/area extraction, exact cost models, verified splicing, choice nodes for mapping |
| `eda-synth` | technology-independent synthesis: pass registry with stable ids (RL action space), ABC-compatible scripts, per-pass equivalence checking (simulation or SAT CEC), budgets and cancellation; passes: balance (more in progress) |

Design decisions are recorded in [`docs/adr`](docs/adr/README.md); the
algorithm/complexity/source table is [`docs/algorithms.md`](docs/algorithms.md);
API contracts for current and planned crates are in
[`docs/api-contracts.md`](docs/api-contracts.md); the RL-environment plan is
[`docs/rl-env-plan.md`](docs/rl-env-plan.md); project state for the next
development round is [`HANDOFF.md`](HANDOFF.md).

## Quick start

```sh
cargo build --release
cargo test --workspace
cargo run --release -p eda-sat -- --proof proof.drat --check problem.cnf
cargo run --release -p eda-verify --example epfl_cec      # CEC table below
cargo run --release -p eda-egraph --example epfl_egraph   # rewriting table below
cargo run --release -p eda-synth --example epfl_synth -- crates/eda-verify/tests/data/epfl "b"
cargo run --release -p eda-ir --example abc_compare -- out # files for ABC
```

Optional features: `--features cadical` on `eda-sat` / `eda-verify` links
the CaDiCaL backend (C++ toolchain required). Setting `DRAT_TRIM=/path/to/drat-trim`
makes `cargo test -p eda-sat` also verify emitted proofs with the external
checker (as CI does).

```rust
use eda_ir::io::read_aiger;
use eda_verify::{CecOptions, CecVerdict, cec};

fn equivalent(a: &[u8], b: &[u8]) -> Result<bool, Box<dyn std::error::Error>> {
    let (a, b) = (read_aiger(a)?, read_aiger(b)?);
    let report = cec(&a, &b, &CecOptions::default())?;
    Ok(matches!(report.verdict, CecVerdict::Equivalent))
}
```

```rust
use eda_sat::{Lit, SolveResult, Solver};

let mut s = Solver::new();
let (a, b) = (s.new_var().pos(), s.new_var().pos());
s.add_clause(&[a, b]);
s.add_clause(&[!a, b]);
assert_eq!(s.solve_with(&[!b]), SolveResult::Unsat);
assert_eq!(s.core(), &[!b]);            // the failed assumption
assert_eq!(s.solve(), SolveResult::Sat);
assert_eq!(s.value(b), Some(true));
assert_eq!(Lit::from_dimacs(-1), Some(!a)); // DIMACS numbering is 1-based
```

## Benchmarks

Machine: 4 vCPU Intel Xeon @ 2.30 GHz (cloud VM), Linux, Rust 1.97.0,
`--release` (fat LTO, 1 codegen unit). ABC: `berkeley-abc/abc`
commit `ff1075f` (2026-12-10) built with `make ABC_USE_NO_READLINE=1`, same
machine. Criterion numbers are medians; single-run numbers are the best of
five. Reproduce with `cargo bench -p <crate>` and the two examples above.

### eda-ir (`cargo bench -p eda-ir`)

| Workload | FerriteEDA | ABC (same file) |
|---|---:|---:|
| Build 1 000 000 strashed ANDs (random graph, `and()` calls) | 124 ms | — |
| Re-strash 791 534 ANDs read from AIGER (`abc_compare` vs `&r; &st`) | 87 ms | 120 ms |
| Simulate 4096 patterns, 64×64 array multiplier (40 064 ANDs), all nodes stored | 2.0 ms (criterion), 2.4 ms single run | no combinational `&sim`; `&sim2 -W 64 -R 1` incl. file I/O: 30 ms |
| Same, outputs only (streaming) | 0.95 ms | — |
| 6-input priority cuts, C = 8, with truth tables, 32×32 multiplier (9 792 ANDs) | 14.6 ms (criterion), 16.9 ms single run; 80 156 cuts | `cut -K 6 -M 8 -a`: 10 ms (67 708 cuts); 40 ms with function recording |

Expected orders of magnitude: strash ≈ 100 ns per AND (one hash probe
plus SoA appends); simulation < 1 ns per AND-word on 4 threads
(memory-bound); cuts ≈ 1.5–2 µs per node at C = 8. ABC enumerates cuts
faster on this input (10 ms vs 14.6 ms); cut-enumeration speed will be
revisited together with the mapper (stage 5).

### eda-sat (`cargo bench -p eda-sat`)

| Instance | EVSIDS | LRB | CHB |
|---|---:|---:|---:|
| 8 random 3-SAT, 200 vars, ratio 4.26 (total) | 1.15 s | 2.77 s | 3.96 s |
| Pigeonhole PHP(9, 8) | 221 ms | 533 ms | 1.40 s |
| XOR-chain miter, 22 inputs | 7.9 ms | 11.1 ms | 29.0 ms |

All UNSAT runs in `tests/solver.rs` emit DRAT that is verified by the
built-in checker and, when `DRAT_TRIM` is set, by `drat-trim` (text and
binary formats). The `eda-sat` CLI solves 150-variable threshold 3-SAT
instances in 5–60 ms including proof checking.

### eda-verify: CEC on the EPFL suite (`--example epfl_cec`)

Each design is checked against a copy with 25 % of its AND nodes replaced
by random function-preserving rewrites (`mutate::random_rewrite`, seed 1),
and swept by FRAIG. The rewritten pairs and our FRAIG results were written
as AIGER and checked by ABC `&cec`: **all 15 rewritten pairs and all 15
FRAIG results are equivalent according to ABC**. ABC `&fraig` is shown with
its default (10⁶ conflicts per node) and with `-C 1000`, which equals our
default per-node limit.

| Design | ANDs | Rewritten | CEC ms (SAT calls) | ABC `&cec` ms | FRAIG ANDs / ms | ABC `&fraig` ANDs / ms | ABC `&fraig -C 1000` ANDs / ms |
|---|---:|---:|---:|---:|---:|---:|---:|
| adder | 1 020 | 1 502 | 4.2 (304) | 70 | 1 020 / 0.6 | 1 020 / <10 | 1 020 / <10 |
| arbiter | 11 839 | 17 385 | 165 (3 295) | 1 610 | 11 839 / 51 | 11 839 / 2 670 | 11 839 / 2 800 |
| bar | 3 336 | 4 782 | 7.0 (906) | 50 | 3 336 / 1.0 | 3 336 / <10 | 3 336 / <10 |
| cavlc | 693 | 961 | 1.1 (150) | 10 | 690 / 0.5 | 690 / <10 | 690 / <10 |
| ctrl | 172 | 227 | 0.3 (44) | 10 | 147 / 0.2 | 169 / <10 | 169 / <10 |
| dec | 304 | 423 | 0.8 (153) | 10 | 304 / 0.3 | 304 / <10 | 304 / <10 |
| i2c | 1 342 | 1 911 | 4.7 (345) | 30 | 1 321 / 1.6 | 1 321 / 10 | 1 321 / 10 |
| int2float | 260 | 345 | 0.3 (44) | 10 | 258 / 0.2 | 258 / <10 | 258 / <10 |
| max | 2 865 | 4 165 | 4.1 (528) | 140 | 2 865 / 1.0 | 2 865 / <10 | 2 865 / <10 |
| multiplier | 27 061 | 38 759 | 634 (7 023) | 28 650 | 25 764 / 309 | 27 060 / 120 570 | 27 060 / 90 |
| priority | 978 | 1 402 | 8.7 (340) | 100 | 976 / 3.2 | 978 / 150 | 978 / 150 |
| router | 257 | 345 | 1.4 (138) | 20 | 257 / 0.9 | 257 / 20 | 257 / 10 |
| sin | 5 416 | 8 066 | 822 (1 988) | 4 650 | 5 327 / 327 | 5 353 / 3 490 | 5 416 / 450 |
| square | 18 484 | 26 887 | 275 (5 134) | 1 340 | 18 460 / 96 | 18 482 / 40 | 18 482 / 40 |
| voter | 13 758 | 20 131 | 1 845 (8 080) | 6 440 | 11 927 / 1 341 | 11 925 / 2 390 | 11 962 / 1 730 |

ABC times are its own `Time =` / `time` reports (10 ms resolution). Caveat:
the rewrites (reassociation of AND chains, distribution of AND over OR,
Shannon expansion around a random earlier signal, double-rail XOR
re-encoding) leave many internal equivalences, which favours
sweeping-based CEC in general; CEC after deep restructuring by real
synthesis scripts is a stage-5 measurement. Our FRAIG only merges
SAT-proven pairs (sound by construction, and confirmed by ABC above). We
have not yet profiled why it merges more nodes than ABC `&fraig` on `ctrl`,
`multiplier` and `sin`; candidate selection and per-node budgets differ
between the two implementations.

Other `eda-verify` benchmarks (`cargo bench -p eda-verify`): CEC of 64-bit
ripple-carry vs Kogge–Stone adders 16.5 ms; CEC of a 10×10 multiplier vs its
rewrite 1.7 ms; PDR proof of an 8-bit counter property 348 ms.

### eda-egraph: rewriting the EPFL suite (`--example epfl_egraph`)

`optimize` with default options (windows of ≤ 8 leaves and ≤ 32 nodes,
Boolean rules, 3 iterations, 4,000 e-nodes per window) and the
`AreaKeepDepth` model, against ABC `strash; rewrite`. Every result is
proven equivalent to its input with `eda_verify::cec`.

| Design | ANDs | Depth | eda-egraph ANDs | Depth | ABC `rewrite` ANDs | Depth |
|---|---:|---:|---:|---:|---:|---:|
| adder | 1 020 | 255 | 1 020 | 255 | 1 020 | 255 |
| arbiter | 11 839 | 87 | 11 839 | 87 | 11 839 | 87 |
| bar | 3 336 | 12 | **2 952** | 12 | 3 141 | 12 |
| cavlc | 693 | 16 | **690** | 16 | 691 | 16 |
| ctrl | 172 | 10 | **125** | 9 | 137 | 10 |
| dec | 304 | 3 | 304 | 3 | 304 | 3 |
| i2c | 1 342 | 20 | **1 294** | 16 | 1 311 | 20 |
| int2float | 260 | 16 | 244 | 15 | **225** | 15 |
| max | 2 865 | 287 | 2 865 | 239 | 2 865 | 287 |
| multiplier | 27 061 | 264 | **25 536** | 262 | 26 906 | 274 |
| priority | 978 | 249 | 893 | 243 | **845** | 248 |
| router | 257 | 54 | 254 | 30 | 254 | 52 |
| sin | 5 416 | 220 | **5 310** | 200 | 5 337 | 223 |
| square | 18 484 | 250 | **18 163** | 248 | 18 363 | 250 |
| voter | 13 758 | 70 | 11 924 | 68 | **11 408** | 62 |
| **total** | 87 785 | | **83 413 (−4.98 %)** | | 84 646 (−3.58 %) | |

Time: 4.9 s on 4 threads (about 19 CPU seconds) for all 15 designs; ABC:
1.0 s for 15 single-threaded runs including file I/O. Two passes
(`passes = 2`) give 83 082 ANDs (−5.36 %) in 9.5 s. Limits, extraction
choices and the measurements behind them: ADR-016.

## Quality gates

* `#![forbid(unsafe_code)]` in every crate; no `todo!`/`unimplemented!`;
  libraries return `thiserror` errors and never panic on user input
  (parsers are fuzzed: `fuzz/` has AIGER ASCII/binary, BLIF, DIMACS and DRAT
  targets).
* `cargo clippy --workspace --all-targets -- -D warnings` with
  `clippy::pedantic` enabled and a documented allow-list (ADR-007); rustdoc
  builds with `-D warnings`.
* Property tests (`proptest`) for strash/compaction/replace invariants, SAT
  vs brute force over 18 solver configurations, model-checking engines vs
  explicit-state BFS on random circuits, e-graph rewriting and choices vs
  exhaustive simulation on random circuits.
* MSRV 1.88 checked in CI; development toolchain pinned to 1.97.0.
* CI (`.github/workflows/ci.yml`): fmt, clippy (+ `cadical`), tests on
  Linux/macOS/Windows with `drat-trim`, MSRV, Miri, 60 s fuzz smoke per
  target, `cargo deny`, `cargo vet`, CycloneDX SBOM, criterion regression
  check on pull requests (`ci/bench-compare.sh`, 10 % threshold).
* Supply chain: `deny.toml` (licenses, advisories, bans, sources) and
  `supply-chain/` (cargo-vet with Mozilla, Google, Bytecode Alliance and
  Zcash audit imports).

## License

Licensed under either of [Apache License, Version 2.0](LICENSE-APACHE) or
[MIT license](LICENSE-MIT) at your option. The EPFL benchmark files in
`crates/eda-verify/tests/data/epfl` are MIT-licensed by EPFL (see the
`LICENSE` file there).
