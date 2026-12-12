# A3.1 status — `dch` at ABC speed

* Branch: `claude/a3-1-dch-speed` (from `888c35e`)
* Plan: `docs/parallel/A3-PLAN.md` §5 A3.1
* Milestones: **A3.1a done** (profile below); **A3.1b in progress**
  (fast checks and topological derivation done; remaining gap is in the
  snapshot passes and FRAIG, see "Findings"); A3.1c open.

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
(replaces `SNAPSHOT_SCRIPT`). Example `examples/epfl_dch.rs`: per design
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

## Requests

* To the coordinator (owner of `eda-synth/src/refactor.rs`): `rf` is ~15×
  slower than ABC `drf` on multiplier; it dominates `dch`'s snapshots.

## Log

* A3.1a: ABC built; reproduced 25.8 s (ours) vs 6.9 s (ABC); per-phase
  profile above.
* A3.1b (part): epoch-mark checks, unchecked class transfer in `compact`,
  ABC snapshot scripts, topological derivation: 8.3 s, multiplier 2.66 s.
