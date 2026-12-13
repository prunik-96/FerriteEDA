# ADR-022 — eda-map: cell-mapping area recovery from the area-flow cover

**Context.** A3.3/A3.4 left the default cell mapping (delay-optimal, all pin
permutations) 4.2 % larger than ABC `&nf` on the 15 EPFL designs with
`tests/data/cells.genlib` (124,459.5 vs 119,474.0 at 1,364.8 vs 1,387.2),
almost all of it on `multiplier`, and 1.2 % larger on sky130hd
(`--gain 250`). The working explanation was that all pin permutations give
a lower delay target and tighter required times. Milestone A3.5 asked to
diagnose this with data and to close the gap without tuning constants to
EPFL, validating on both libraries.

**Diagnosis** (details and tables in `docs/parallel/STATUS-A3.5.md`).

* The target is not the cause. At *equal* delay the old default was worse
  than `--no-perm` (`multiplier` 34,647.5 at 209.8 vs 33,118.5 at 209.9),
  although its variants are a superset, and its relaxation curve was not
  monotone (relax 2.5 % → 117,692.5, 3 % → 119,237.5). ABC `&nf -p` shows
  the same non-monotonicity (`-R 2` 121,460.5, `-R 3` 124,757.0).
* The cause is the start of area recovery. Area-flow rounds take required
  times from the previous cover, and the first cover is the delay round's
  (fastest implementation everywhere). With pin permutations that cover is
  heavy (`multiplier` 62,977 vs 54,820), half of `multiplier`'s area sits
  within one delay unit of critical, and the recovery stays near the start
  (flow rounds 49.4k → 42.3k, exact 37.1k). Starting the same rounds from
  a lighter cover recovered far more (30–36k).
* At the same start our recovery is not worse than ABC's: summed over the
  15 designs, ABC `&nf -p` goes 181.3k (delay) → 141.1k (3 flow rounds) →
  126.3k (exact), ours with the delay start 180.5k → 134.8k (6 flow
  rounds) → 123.5k at the same delay.
* A start that misses the target exposed a soundness hole: a phase's D is
  computed with its leaves' A wherever that met the *previous* required
  time, so in the new cover D can miss (seen: output D 204.9 > target
  204.7). Using the delay-round implementation in the leaf estimates as
  well made the rounds chaotic (P cascades down whole cones: 39.5k → 53.4k
  in one round).

**Decision.**

* **Start cover** (`CellMapOptions::start`, `RecoveryStart`): by default
  area recovery starts from the delay round's best-area-flow cover without
  required times (`AreaFlow`); its references and the target's required
  times seed the area-flow rounds, which repair its delay.
  `RecoveryStart::DelayCover` keeps ABC's start. The statistics report
  the delay cover as round 0 and the start cover as a round `"start"`.
* **P fallback.** The delay round's best-delay implementation of every
  phase (P) is kept; the cover takes the first of A, D, P that meets the
  required time. Every arrival a forward round assumes for a leaf is that
  of one of its A, D or P, so the leaf's required time is met by one of
  them as long as its consumer meets its own, and P meets it under a P
  consumer; the cover therefore meets the target from any start (property
  test over both starts, relaxations, supergates, choices). P is used only
  in the cover choice, not in leaf estimates. With the delay start P is
  never needed (results unchanged).
* **A meets the required time first.** A is the best area flow among the
  implementations that meet the required time if any does (ABC skips the
  others in `Nf_ManCutMatchOne`), the best area flow otherwise.
* **Exact-area rounds:** odd rounds offer A instead of D for classes
  outside the cover (`Nf_ManResetMatches`); three rounds by default
  (ABC: two with an early stop; the third is −0.13 % area on genlib,
  −0.26 % on sky130, +2 % time).
* **Lazy supergates** (`CellMapOptions::lazy_supergates`, default on):
  area-flow rounds look at supergate variants only for phases that no
  library cell implements within the required time; the delay round and
  the exact-area rounds look at all of them. The matcher stores every
  function's cell variants before its supergate variants
  (`Matcher::lookup_split`). Lazy exact rounds as well were rejected
  (sky130 `--supergates --relax 2`: +2.5 % area, +2 % delay).
* **Default operating point** stays delay-optimal (no relaxation). The new
  curve has a steep knee (genlib: 0.4 % delay buys 5 % area), but a
  default relaxation would be a constant fitted to these designs; it is
  documented as an option instead.

**Rejected** (numbers in STATUS-A3.5): ABC's pruning of variants whose
leaves miss the required time (no gain); required times for classes
outside the cover from their D (ABC `Nf_ObjComputeRequired`; no gain);
D from the leaves' D only (feasible but loses the gain); re-evaluating the
previous cover's implementation as a fourth option (no stabilisation);
other fanout-estimate blending (no gain); starting from the cover of the
first pin assignments (good, superseded by the area-flow start); a
portfolio of both starts (+0.01 %, 1.6× time); more flow rounds (mixed on
sky130 delay).

**Measurements** (15 EPFL designs, every result CEC-proven; area / delay,
time of our mapping):

| flow | cells.genlib | sky130hd `--gain 250` (NLDM delay) |
|---|---:|---:|
| ABC `&nf` | 119,474.0 / 1,387.20 | 341,592.6 / 146,018.4 |
| ABC `&nf -p` | 126,313.5 / 1,364.80 | 340,673.0 / 146,165.4 |
| ABC `&nf -R 1` | 117,840.0 / 1,399.50 | 329,106.9 / 151,064.5 |
| old default | 124,459.5 / 1,364.80, 1.3 s | 345,642.7 / 142,240.4, 2.9 s |
| **new default** | **119,872.5 / 1,364.80, 1.5 s** | **334,075.4 / 145,669.8, 3.0 s** |
| new, `--relax 1` | 110,060.5 / 1,376.40 | 317,026.6 / 146,966.5 |
| new, `--delay-start` | 123,246.0 / 1,364.80 | 344,426.6 / 148,569.6 |
| old `--supergates` | 123,740.5 / 1,206.50, 5.6 s | 342,653.6 / 133,751.0, 10.8 s |
| new `--supergates` | 119,189.0 / 1,206.50, 2.7 s | 335,304.1 / 133,183.0, 5.1 s |

**Consequences.** On genlib the default is 3.7 % smaller than before at the
same delay (0.3 % above `&nf` at 1.6 % less delay; at `&nf`'s delay ours is
about 9 % smaller); on sky130 3.3 % smaller and below `&nf` in area and
NLDM delay. Our delay model is load-independent, so the mapper keeps its
own delay exactly; the NLDM delay on sky130 rose 2.4 % against the old
default (loads change with the cover). Runtime 1.15× without supergates;
supergates cost 1.8× the plain flow instead of 4×. LUT mapping and the
shared cut engine are untouched. The start cover is now an algorithmic
choice of ours that ABC does not make; `RecoveryStart::DelayCover` keeps
the ABC behaviour available for comparisons.
