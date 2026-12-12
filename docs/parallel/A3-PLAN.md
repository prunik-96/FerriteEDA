# Milestone A3 in parallel: three agents

Milestone A3 of track A (`docs/parallel-plan.md` §4: `eda-map`, plus the
`dch` speed-up left over from A2) runs as three agent sessions that work
at the same time. The track A session (the *coordinator*) wrote this plan,
created the shared base of `eda-map`, merges the agents' branches into
`claude/affectionate-allen-jp861e` and owns the shared documents.

All three start from the commit that adds this file.

| Agent | Branch | Owns | Goal |
|---|---|---|---|
| **A3.1** dch speed | `claude/a3-1-dch-speed` | `eda-ir`: the choice code of `aig.rs` (`add_choice`, `in_choice_tfi`, choice handling in `compact`/`remove_dangling`/`check`) and new choice helpers; `eda-synth`: `dch.rs` | `dch` at ABC speed, choices unchanged or better |
| **A3.2** cuts + LUT mapping | `claude/a3-2-lut-map` | `eda-map`: `src/cuts*`, `src/lut*`, `examples/epfl_lut.rs`, `tests/lut*.rs`, `benches/lut*.rs` | LUT-6 mapping with choices, not worse than ABC `if -K 6` |
| **A3.3** standard-cell mapping | `claude/a3-3-cell-map` | `eda-map`: `src/cell/**`, `examples/epfl_cell.rs`, `tests/cell*.rs`, `tests/data/*.genlib`, `benches/cell*.rs`; fuzz target `genlib` | cell mapping with supergates and choices, not worse than ABC `&nf` on the same library |

## 1. Rules

1. **Ownership by file.** Edit only the files you own (table above) and
   your own status and handoff files (rule 4). Shared files take
   additions only, in your own block:
   * `crates/eda-map/src/lib.rs` and `src/error.rs`: below the comment
     `// A3.2 ...` or `// A3.3 ...`; keep the blank line between the two
     blocks so that git merges them cleanly. Prefer an error type per
     module with one `#[from]` variant in `MapError`.
   * `crates/eda-map/Cargo.toml`: add dependency lines; on a merge
     conflict take the union.
   * `fuzz/Cargo.toml`, `fuzz/fuzz_targets/`: A3.3 adds its `genlib`
     target only.
   * `Cargo.lock`: on a conflict take either side, then
     `cargo check --workspace`.
2. **Not edited by agents** (the coordinator merges your texts):
   `README.md`, `HANDOFF.md`, `docs/algorithms.md`,
   `docs/api-contracts.md`, `docs/adr/README.md`,
   `docs/parallel/STATUS-A.md`, `.github/workflows/ci.yml`, root
   `Cargo.toml`.
3. **Frozen crates** (`eda-core`, `eda-query`, `eda-ir`, `eda-sat`,
   `eda-verify`): only A3.1 changes `eda-ir`, only its choice code, and
   only additively (new functions; faster bodies with the same contract).
   A semantic change needs ADR-018 with a migration section. If A3.2 or
   A3.3 needs something in a frozen crate, write it under "Requests" in
   your status file and message the coordinator; build what you can
   inside `eda-map` meanwhile (no stubs). `eda-synth` and `eda-egraph`
   are used through their public API only (`eda-egraph` belongs to track
   C).
4. **Status and handoff.** Each agent keeps
   `docs/parallel/STATUS-A3.<n>.md` (branch, milestones done, public API
   added as signatures, test status, numbers, requests, a short progress
   log) and updates it with every push. At the end it writes
   `docs/parallel/HANDOFF-A3.<n>.md`: the README section (tables), the
   HANDOFF §3 API lines, `docs/algorithms.md` rows, `docs/api-contracts.md`
   text and the ADR registry row, ready to paste.
5. **ADR numbers**: A3.1 → **ADR-018**, A3.2 → **ADR-019**, A3.3 →
   **ADR-020** (files `docs/adr/ADR-0NN-<topic>.md`; the coordinator adds
   the registry rows). The coordinator uses 021+.
6. **Branches.** Push only to your own branch (`git push -u origin
   <branch>`, retry network errors with backoff); push at every milestone
   and at least after every few hours of work. To take another agent's
   code: `git fetch origin <branch> && git merge --no-edit FETCH_HEAD`;
   never rebase or force-push someone else's commits. Do not open pull
   requests.
7. **Quality gates**: `ci/local.sh` before every push (fmt, clippy
   pedantic with `-D warnings`, tests, docs, MSRV 1.88, deny, vet, fuzz
   build). Every new third-party dependency needs an ADR and must pass
   `cargo deny` and `cargo vet` (an exemption with a reason if no
   imported audit covers it).
8. **Standards** (master prompt, unchanged): no stubs, `todo!`,
   `unimplemented!` or mocks; `forbid(unsafe_code)`; `thiserror`; no
   panics or `unwrap` on user input; SoA and `u32` indices; iterative
   traversals; no allocation in hot loops; parallelism only with
   deterministic reductions; the same input and seed give bit-identical
   output for any thread count (ADR-015); rustdoc on every public item
   with complexity and the original source of each algorithm; unit,
   integration, proptest; fuzz targets for every parser; criterion
   benches for hot paths.
9. **Correctness first.** Every mapping result in tests, examples and
   tables is proven equivalent to its input with `eda_verify::cec`. A
   result that fails CEC is a bug, never a number.
10. **Communication.** On finishing a milestone, on being blocked and on
    finishing the task, send a short message to the coordinator session
    (its id is in your first message) with `send_message`. Messages to
    the user in your chat are in Russian; code, docs and commit messages
    in English, as in the repository.

## 2. Shared base (in this commit)

`eda-map` exists with `MapError` and `order`: `class_order` gives the
choice classes reachable from the sinks in topological order of the
class graph (every class after the classes of the fanins of all its
members), `class_lit` maps a fanin literal to its class literal. Both
mappers visit a choice network in that order and treat a class as one
node whose cut set is the union of its members' cuts. The invariant they
may rely on is the one `Aig::check` verifies (acyclic class graph).

## 3. Contract between A3.2 and A3.3: the cut engine

A3.2 publishes the cut engine in `eda_map::cuts` as its **first**
milestone (A3.2a), documents its API in `STATUS-A3.2.md` and messages
A3.3 and the coordinator. Requirements:

* Priority cuts (Mishchenko, Cho, Chatterjee, Brayton, ICCAD 2007), at
  most `C` cuts per class (default 8) of at most `K ≤ 6` leaves, with the
  function over the leaves as a `u64` truth table (ABC
  `If_CutComputeTruth`), dominance filtering, 64-bit leaf signatures.
* Choice-aware: cuts of a class are the union of its members' cuts with
  the member's phase applied; leaves are class nodes.
* The mapper ranks and selects cuts with its own cost: the engine takes
  a ranking (delay, area flow, exact area, or a cell-matching cost) and
  is rerun per mapping pass, as ABC's `if` does.
* Storage in flat arenas (no per-node `Vec` in the hot loop);
  deterministic.

A3.3 starts with the library side (no cuts needed), may prototype its
mapper on `eda_ir::cuts::enumerate_cuts` (no choices), and moves to
`eda_map::cuts` by merging A3.2's branch once announced.

## 4. Baselines (measured by the coordinator)

ABC built from `github.com/berkeley-abc/abc` (commit `ff1075f`) with
`make ABC_USE_NO_READLINE=1`; run with explicit commands, since the
aliases live in `abc.rc` (`resyn2` = `balance; rewrite; refactor;
balance; rewrite; rewrite -z; balance; refactor -z; rewrite -z;
balance`). The 15 EPFL designs are in
`crates/eda-verify/tests/data/epfl`. Each command below runs after
`read <f>; strash`; times are wall-clock for all 15 runs on this
container, including reading.

| ABC script | LUT-6 count (total) | sum of LUT levels | time |
|---|---|---|---|
| `if -K 6` | 19,708 | 348 | 1.9 s |
| `dch; if -K 6` | 18,809 | 304 | 9.1 s |
| `resyn2; if -K 6` | 18,447 | 313 | 5.3 s |
| `resyn2; dch; if -K 6` | 18,950 | 302 | 11.8 s |
| `dch; if -K 6 -a` (area only) | 18,477 | 676 | 9.3 s |

`dch` alone: ABC 7.2 s for the 15 designs including 0.46 s for reading;
ours 28.3 s (`multiplier` 15.4 s: snapshots 2.7 s, fraig 0.8 s, the
`add_choice` loop 5 s and the final `compact` 6.3 s, both dominated by
`in_choice_tfi`'s hash-set traversals, run in both directions per member
and again on compaction). Our synthesis numbers: `README.md` and
`docs/parallel/STATUS-A.md`.

## 5. Tasks

### A3.1: `dch` at ABC speed

| Milestone | Content | Done when |
|---|---|---|
| A3.1a | Reproduce and profile `dch` per phase and design (`cargo run --release -p eda-synth --example epfl_synth -- crates/eda-verify/tests/data/epfl dch`); build ABC; findings in STATUS | profile in STATUS |
| A3.1b | Fast acyclicity checks: reusable epoch-stamped marks instead of a hash set per call; build the choice AIG in topological order (as ABC `Dch_DeriveChoiceAig`, whose representatives precede their members, so one direction of the check suffices); compaction and `remove_dangling` that carry classes over without re-checking them (they stay acyclic under renumbering: argue it in the docs, test it with `check`) | `dch` on the 15 designs no slower than ABC `dch` on the same machine, `multiplier` within 2× of ABC; same choices as before (or more), bit-identical results across runs; all tests |
| A3.1c | Choice quality: compare classes and members with ABC `dch -v`; check ABC's defaults (`Dch_ManSetDefaultParams`: words, conflicts, `fSynthesis`, `fLightSynth`) against ours; once A3.2's mapper runs, compare `dch` + our LUT mapping with ABC `dch; if -K 6` on the same input and fix what is ours to fix | numbers and findings in STATUS, ADR-018 |

### A3.2: priority cuts and LUT mapping

| Milestone | Content | Done when |
|---|---|---|
| A3.2a | `eda_map::cuts` as in §3 | API pushed, in STATUS, A3.3 and coordinator told |
| A3.2b | `eda_map::lut`: ABC `if` flow: delay-optimal mapping, then area recovery under required times (area flow, then exact local area by MFFC reference and dereference; Mishchenko, Chatterjee, Brayton, FPGA 2006; Mishchenko et al., ICCAD 2007), an area-only mode (`-a`), a depth relaxation option; result `LutNetwork` (≤ K-input LUTs with `u64` truth tables) with `to_aig()` and a BLIF writer for cross-checks with ABC (`read_blif; cec`); options with a time budget and cancellation | proptest (function kept on random AIGs, CEC; depth-optimal in delay mode; deterministic), CEC on the 15 EPFL designs |
| A3.2c | Choices: map `dch` output (from `eda-synth`), check soundness on random graphs | soundness tests, numbers |
| A3.2d | `examples/epfl_lut.rs`: per design LUTs, depth and time, ours vs ABC, on (1) the input (`if -K 6`), (2) after `resyn2` (ours vs ABC's), (3) after `dch` (ours vs ABC's); criterion bench | total LUTs and depth not worse than ABC in each setting, per-design gaps explained; time within 3× ABC `if` |
| A3.2e | ADR-019, `HANDOFF-A3.2.md` | pushed |

### A3.3: standard-cell mapping with supergates and choices

| Milestone | Content | Done when |
|---|---|---|
| A3.3a | Library model `eda_map::cell::Library` (cells with area, input pins with load and pin-to-pin delays, output function as a truth table over ≤ 6 inputs; inverter, buffer and constants identified) and a genlib reader (SIS/ABC format: `GATE`, `PIN`, expressions; latches rejected with a diagnostic) with spans and `eda_core::diag` diagnostics, an iterative expression parser, a fuzz target and a proptest of expressions against truth tables; a hand-written test library under `tests/data` | parser tests, fuzz target builds |
| A3.3b | Boolean matching: every input permutation and phase of every cell (and supergate) indexed by truth table, as ABC `&nf` (`Nf_ManPrepareLibrary`); both phases of each node available, inverters charged | tests against brute-force matching |
| A3.3c | Supergates (Mishchenko, Chatterjee, Brayton, Wang, Kam, Kravets, *Technology mapping with Boolean matching, supergates and choices*, 2005; ABC `super`): compositions of library gates up to the input and level limits, dominated ones dropped | tests: each supergate's function equals its composition |
| A3.3d | Mapper on A3.2's cut engine (merge its branch once announced): delay-oriented selection with load-independent delays, area recovery (area flow, exact area) under required times, choices; result `CellNetlist` with `to_aig()` (CEC), export to `eda_ir::netlist::Netlist` and a BLIF `.gate` writer for ABC cross-checks | proptest + CEC on EPFL |
| A3.3e | `examples/epfl_cell.rs`: area and delay per design, ours vs ABC on the same genlib (`read_genlib`; `map`, `amap`, `&get -n; &nf; &put`); criterion bench | not worse than ABC `&nf` in total area and delay, or the measured frontier reported honestly |
| A3.3f | ADR-020, `HANDOFF-A3.3.md`. Liberty (sky130 hd) comes after track B's `eda-liberty` (milestone B1) exists; no branch of track B exists yet, so this part is not in A3.3: write in the handoff what the Liberty adapter needs (NLDM at a nominal slew and load, as ABC's `read_lib` derives its genlib-like library) | pushed |

Gate sizing (Lagrangian relaxation) and buffering (van Ginneken, Lillis)
need Liberty timing and an STA; they come after A3.

## 6. Coordinator

Merges each milestone branch into `claude/affectionate-allen-jp861e`
(`git merge --no-edit`), runs `ci/local.sh`, integrates the handoff texts
into the shared documents and answers requests. Progress is visible in
the three sessions (titles start with `A3.1`, `A3.2`, `A3.3`) and in
the status files on each branch:
`git show origin/<branch>:docs/parallel/STATUS-A3.<n>.md`.
