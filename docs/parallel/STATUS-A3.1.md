# A3.1 status — `dch` at ABC speed

* Branch: `claude/a3-1-dch-speed` (from `888c35e`)
* Plan: `docs/parallel/A3-PLAN.md` §5 A3.1
* **Final (after the `rf` memo, see "rf"):** `dch` 4.79 s on the 15
  designs (ABC 6.9 s), `multiplier` 1.27 s (ABC 1.1–1.26 s); output
  unchanged.
* Milestones: **A3.1a done** (profile below); **A3.1b done** (15 designs
  6.77 s against ABC 6.9 s; multiplier 2.34 s against ABC 1.1–1.26 s,
  1.9–2.1×, see "A3.1b"); **A3.1c done** (choices vs ABC `dch -v`,
  parameters, LUT mapping with A3.2's mapper; ADR-018,
  `HANDOFF-A3.1.md`). A3.2's branch is merged (for the comparison).

## Public API added

`eda-ir` (frozen crate, additive; contracts unchanged):

```rust
pub struct ChoiceScratch;                       // reusable epoch-stamped visit marks; Clone gives empty marks
impl ChoiceScratch { pub fn new() -> Self; }
impl Aig { pub fn in_choice_tfi_with(&self, target: AigNode, from: AigNode, scratch: &mut ChoiceScratch) -> bool; }
```

Same contracts, faster bodies: `Aig::add_choice` (marks held by the graph,
no per-call allocation; the second direction is skipped when the member has
no references, since nothing can reach it), `Aig::compact` (classes copied
without checks when the rebuild only renumbers and the class graph is
acyclic; otherwise the old checked path), `Aig::check` (class-graph
acyclicity by Kahn's algorithm, no per-frame allocation). The choice code
moved to `crates/eda-ir/src/aig/choice.rs`.

`eda-synth`: `DchOptions { conflicts, scripts, sim_words }`, `dch_with`,
`dch_profiled`, `DchProfile` (time per phase), `SNAPSHOT_SCRIPTS`
(replaces `SNAPSHOT_SCRIPT`), `DchStats::sweep: SweepStats`
(`dch::SweepStats`, `dch::SAT_VAR_MAX`, `dch::CALLS_RECYCLE`). `dch` no
longer calls `eda_verify::fraig`: its own sweep (`src/dch/sweep.rs`, ABC
`Dch_ComputeChoices`) with cut-based truth-table proofs before SAT.

`remove_dangling` (and `replace`) now also remove a dangling class whose
representative dies after a member with a lower index (before, the
promoted member could survive unreferenced and vanish later in
`compact`; found by the new proptest). Example `examples/epfl_dch.rs`: per design
classes, members, mapper-distinct members, phase times, determinism over
repeated runs, CEC.

## Behaviour change for mappers (A3.2, A3.3)

`dch` now builds the choice graph as ABC `Dch_DeriveChoiceAig`: every node
is rebuilt over the representatives of its fanin classes. Consequences:
fanins of every node (members included) are representatives or nodes
outside classes; the graph is much smaller (multiplier 68,605 → 39,473
ANDs); members that differed only in which equivalent fanins they used are
gone (they gave a mapper no new cuts). The invariant `Aig::check` verifies
is unchanged.

## A3.1a — profile (this container, 4 vCPU)

ABC `ff1075f`, `read f; strash; dch; print_stats` per design: **6.9 s** for
the 15 designs, of which ~0.4 s reading; multiplier 1.04 s (synthesis
0.62 s, choice computation 0.39 s), arbiter 2.17 s, voter 1.69 s.

Ours before (`epfl_dch`, sum over designs, ms):

| version | snap1 | snap2 | fraig | choices | compact | total | classes | members | mapper-distinct members | ANDs out |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| A2 (`888c35e`) | 3238 | 3201 | 3071 | 7317 | 8999 | **25.8 s** | 51,100 | 75,752 | 12,353 | 177,536 |
| fast checks only (same output, bit-identical) | 3210 | 3137 | 2880 | 1549 | 17 | **10.8 s** | 51,100 | 75,752 | 12,353 | 177,536 |
| + ABC snapshots + topological derivation | 1558 | 3163 | 3507 | 83 | 12 | **8.3 s** | 15,085 | 15,981 | 15,981 | 123,688 |

Multiplier: 14.3 s → 4.0 s → **2.66 s** (snap1 567, snap2 1238, fraig 813,
choices 30, compact 4 ms). All results CEC-proven.

"Mapper-distinct members": members whose fanin classes and phases differ
from those of their representative and of earlier members of the class;
only these give a choice-aware mapper new cuts. The raw member count of A2
is not comparable (84 % were duplicates). Per design, distinct members
before → after: adder 127→130, arbiter 8→12, bar 806→602, cavlc 130→153,
ctrl 39→50, dec 0→0, i2c 245→329, int2float 41→54, max 535→749,
multiplier 2947→5551, priority 70→192, router 27→25, sin 1026→1187,
square 3070→4012, voter 3282→2935.

## A3.1b — result

| | ABC `dch` | ours `-C 1000` (ABC default) | ours `-C 100` |
|---|---:|---:|---:|
| 15 designs | 6.9 s (7.3 s incl. reading) | **6.77 s** | 5.98 s |
| multiplier | 1.1–1.26 s | 2.34 s | 1.94 s |
| classes / members | — | 16,133 / 16,655 | 16,162 / 16,689 |

After A3.1c's import order: 6.88 s, multiplier 2.32 s (4.79 s / 1.27 s after the `rf` memo below), 16,040 classes / 16,562 members, 123,198 ANDs.

Phases (ours, `-C 1000`, sum, before the order change): snap1 1581 ms, snap2 3170 ms, sweep 1904
ms, choices 88 ms, compact 12 ms. Snapshots are 70 % of the time and run
our `rw`, `rf`, `b` (not my files; on multiplier `rf` is ≈ 60 % of `resyn2`). Sweep: 17,285 nodes
proven by truth tables over a cut of ≤ 10 leaves, 1,977 by SAT (4,594
calls, 436 refutations, 21 at the limit), 66,846 merged by hashing; the rest is SAT time on hard queries (sin: 1.0 s,
16 queries at the limit), where `eda-sat` is ~3× slower per conflict than
ABC's solver. Every member is mapper-distinct (16,655 against 12,353 in
A2); results bit-identical across runs (`epfl_dch DIR 3` checks), all CEC
ok. Tests: `eda-ir/tests/choices.rs` (add_choice against a reference
search, scratch search, compact carries classes, compact repairs a cycle
after `replace`), sweep soundness and determinism, dch determinism.

## A3.1c — choice quality

Snapshots imported in ABC's order (snapshot 3, 2, input). Totals over the
15 designs, ours (`epfl_dch`) vs ABC `dch -v` (classes = `Choices`,
members = `Reprs` after derivation):

| | ours | ABC |
|---|---:|---:|
| union ANDs | 193,276 | 217,669 |
| choice graph ANDs | 123,198 | 123,530 |
| classes | 16,040 | 15,607 |
| members | 16,562 | 17,758 |

Per design (classes ours / ABC): adder 130/255, arbiter 15/259, bar
602/516, cavlc 147/212, ctrl 48/56, dec 0/0, i2c 288/356, int2float
57/69, max 760/750, multiplier 5,483/4,611, priority 239/254, router
30/25, sin 993/834, square 4,240/4,178, voter 3,008/3,232. Where ABC has
many more (arbiter, adder), its union is much larger (arbiter 34,042 vs
11,901 ANDs): our snapshot passes barely change those designs.

Parameters (ABC `Dch_ManSetDefaultParams` → ours): `nWords` 8 → 8;
`nBTLimit` 1000 → 1000; `nSatVarMax` 5000 / `nCallsRecycle` 100 → same;
`fSynthesis` 1 → snapshots on; `fLightSynth` 0 → full `resyn2`;
`fSkipRedSupp` 0 → no filter; `fPolarFlip` → phases from simulation, as
ABC; `fSimulateTfo` → whole-graph one-word resimulation per
counterexample.

LUT-6 mapping (A3.2's `eda_map::lut`, `epfl_lut … dch area`, every result
CEC-proven):

| | ours | ABC |
|---|---:|---:|
| `dch; if -K 6` | **17,415** / Σdepth 304 | 18,809 / 304 |
| `dch; if -K 6 -a` | **15,974** / **544** | 18,477 / 676 |

Variants (scratch bench, our mapper, no CEC — exploration only):

| `dch` variant | LUTs | Σdepth | members | `dch` time |
|---|---:|---:|---:|---:|
| default (ABC scripts and order) | 17,415 | 304 | 16,562 | 7.0 s |
| ABC scripts, A2 import order | 17,429 | 304 | 16,655 | 7.0 s |
| `-C 100` | 17,451 | 304 | 16,689 | 6.1 s |
| `-W 16` | 17,429 | 304 | 16,655 | 7.0 s |
| `resyn2 \| resyn2` (A2's snapshots) | 17,277 | 300 | 11,375 | 8.4 s |
| + third snapshot `resyn2` | 17,431 | 297 | 17,211 | 10.6 s |
| `b \| rw; rf; b; rwz \| resyn2` | 17,458 | 304 | 17,611 | 7.6 s |
| + third snapshot `b; rw; rwz; b; rwz; b` | 17,465 | 300 | 16,904 | 7.9 s |

Old `dch` (A2) with the same mapper: 17,401 / 300 (A3.2's numbers). The
default stays ABC's: A2's snapshots map 0.8 % smaller and 4 levels
shallower in total but take 20 % longer than ABC's `dch`. Depth gaps
against ABC (i2c 4 vs 3, max 36 vs 34) come from our snapshot structure
(A3.2: ABC `if` on our graph without choices gets the same depths); an
extra snapshot fixes max (33) at +1 s.

## Findings

1. ABC's `dch` snapshots are not `resyn2` twice (as our A2 docs said):
   `Dar_NewChoiceSynthesis` runs `Dar_NewCompress` (`rw; rf; b; rwz`) and
   then `Dar_NewCompress2` (`resyn2`) on that, with the fast `Dar` passes
   (`drw`, `drf`). Fixed in `SNAPSHOT_SCRIPTS`.
2. `Dch_ManSetDefaultParams`: 8 simulation words, 1000 conflicts,
   `fSynthesis` 1, `fLightSynth` 0, `fSkipRedSupp` 0, solver recycling
   every 100 calls. Ours: 8 words, 1000 conflicts, synthesis on.
3. The remaining time is outside my files: our `rf` takes 0.39 s on
   multiplier against ABC `drf` 0.025 s (three `rf` runs per `dch`), and
   `eda_verify::fraig` 3.5 s in total (ABC's `Dch_ComputeChoices` ~0.4 s on
   multiplier) — it re-simulates the whole graph for every counterexample.

## rf (owned since A3.1c, by the coordinator's assignment)

`refactor` memoises the factored gate lists of both polarities per (cut
size, truth table) for the whole pass (bounded at 65,536 entries):
factoring was ~75 % of `rf`, and regular designs repeat cone functions.
Results are identical (same AND counts, all CEC ok):

| script | ANDs (unchanged) | before | after | ABC (README) |
|---|---:|---:|---:|---:|
| `rf` | 84,829 | 1.10 s | **0.49 s** | 0.71 s |
| `rfz` | 84,886 | — | 0.50 s | — |
| `resyn2` | 77,652 | 3.37 s | **1.88 s** | 3.60 s |
| `resyn2rs` | 74,832 | 6.94 s | **5.15 s** | 6.03 s |
| `compress2rs` | 74,838 | 6.82 s | **5.26 s** | 6.14 s |

`rf` on multiplier: 0.39 s → 0.12 s (ABC `drf` 0.025 s, ABC `refactor`
0.345 s). `dch`: 6.88 s → 4.79 s (snap1 962 ms, snap2 1731 ms, sweep
1983 ms), multiplier 2.32 s → 1.27 s.

Tried and rejected: ABC `drf`'s cut (MFFC support ≤ 10 levels, then a
reconvergent cut): `rf` alone 80,604 ANDs in 0.19 s, but `resyn2` 78,352
(+700) and `compress2rs` 74,890 (+52), so the README totals would get
worse.

## Requests

* (Resolved) `rf` speed: memo above; the coordinator handed
  `refactor.rs` to A3.1.

## Log

* A3.1a: ABC built; reproduced 25.8 s (ours) vs 6.9 s (ABC); per-phase
  profile above.
* A3.1b (part): epoch-mark checks, unchecked class transfer in `compact`,
  ABC snapshot scripts, topological derivation: 8.3 s, multiplier 2.66 s.
* A3.1b: own sweep with cut proofs: 6.77 s, multiplier 2.34 s; dangling
  class fix in `remove_dangling`.
* A3.1c: merged A3.2 (`claude/a3-2-lut-map`); ABC import order; LUT
  comparison and variants; ADR-018; `HANDOFF-A3.1.md`.
* Merged the coordinator branch (A3.2 + A3.3); `epfl_lut` unchanged
  (17,415 / 304, area 15,974 / 544). `rf` factoring memo: `dch` 4.79 s.
