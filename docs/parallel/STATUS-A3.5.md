# STATUS A3.5 — closing the default-mode area gap of the cell mapper

Branch `claude/a3-5-cell-area`. Decisions in ADR-022; texts for the shared
docs in `HANDOFF-A3.5.md`.

Setup: 15 EPFL designs; `crates/eda-map/tests/data/cells.genlib` (37
cells) and sky130hd `sky130_fd_sc_hd__tt_025C_1v80.lib` with
`--liberty … --gain 250` (NLDM delay, ABC `stime` conventions); ABC
`ff1075f` built in the scratchpad. Every result below is CEC-proven
(`eda_verify::cec`, all 15 designs, "fail=0" in every run). Times are our
mapping time summed over the 15 designs (one thread, the same container).

## 1. Diagnosis

### Area–delay curves (totals; `multiplier` in brackets)

cells.genlib:

| relax | old, all perms | old, `--no-perm` | ABC `&nf -R` | ABC `&nf -p -R` | **new** |
|---:|---:|---:|---:|---:|---:|
| 0 | 124,459.5 / 1,364.8 (38,431.5 / 204.7) | 117,745.0 / 1,418.0 (33,118.5 / 209.9) | 119,474.0 / 1,387.2 (34,320.0 / 207.4) | 126,313.5 / 1,364.8 (39,138.5 / 204.7) | 119,872.5 / 1,364.8 (36,324.0 / 204.7) |
| 0.5 | 122,215.5 / 1,370.8 | | | | 113,790.5 / 1,370.1 (31,387.5 / 205.7) |
| 1 | 120,285.0 / 1,377.1 (36,194.0) | 113,997.5 / 1,431.2 | 117,840.0 / 1,399.5 (33,741.0) | 123,382.5 / 1,376.6 (37,699.5) | 110,060.5 / 1,376.4 (30,433.5) |
| 2 | 119,396.0 / 1,389.4 (35,266.0) | 112,463.5 / 1,445.2 | 116,737.5 / 1,412.5 (33,293.0) | 121,460.5 / 1,388.8 (36,496.5) | 108,400.5 / 1,390.4 (29,927.0) |
| 3 | 119,237.5 / 1,403.8 (35,837.5) | 112,069.5 / 1,458.9 | 114,937.5 / 1,426.9 (33,187.5) | 124,757.0 / 1,403.1 (39,413.5) | |
| 5 | 116,600.0 / 1,429.8 (34,898.0) | 112,848.0 / 1,487.1 | 115,323.0 / 1,454.3 (32,964.5) | 120,244.0 / 1,429.7 (37,049.5) | 105,175.5 / 1,430.6 (29,249.0) |
| 10 | 109,732.0 / 1,494.9 (30,997.5) | 107,735.5 / 1,554.0 | 113,215.0 / 1,521.0 (33,413.0) | 120,148.0 / 1,495.2 (37,241.5) | |

sky130hd `--gain 250` (area / NLDM delay):

| relax | old | ABC `&nf -R` | ABC `&nf -p -R` | **new** |
|---:|---:|---:|---:|---:|
| 0 | 345,642.7 / 142,240.4 | 341,592.6 / 146,018.4 | 340,673.0 / 146,165.4 | 334,075.4 / 145,669.8 |
| 0.5 | 342,200.7 / 141,551.6 | | | 325,046.7 / 147,598.6 |
| 1 | | 329,106.9 / 151,064.5 | 333,072.0 / 147,326.5 | 317,026.6 / 146,966.5 |
| 2 | 330,720.9 / 151,222.7 | 327,833.1 / 156,379.0 | 332,931.8 / 155,087.5 | 309,812.1 / 149,124.0 |
| 5 | | 327,356.5 / 156,579.9 | 328,283.6 / 150,982.2 | |

Findings:

* **The target is not the cause.** At equal delay the old default lost to
  `--no-perm` (`multiplier` 34,647.5 at 209.8 with `--relax 2.5` against
  33,118.5 at 209.9), though its variants are a superset. Its curve was not
  monotone (relax 2.5 → 117,692.5, 3 → 119,237.5); on `multiplier` alone it
  jumped ±2.5k between relax 0.0 and 1.0 in steps of 0.05–0.2. ABC
  `&nf -p` has the same defect (`-R 2` 121,460.5, `-R 3` 124,757.0).
* **At the same start our recovery is better than ABC's**, per phase
  (totals over 15 designs, cells.genlib):

  | flow | delay round | after flow rounds | after exact area |
  |---|---:|---:|---:|
  | ABC `&nf -p` (3 flow, 2 ela) | 181,276.5 | 141,077.0 (−22.2 %) | 126,291.0 (−10.5 %) |
  | ABC `&nf` (3 flow, 2 ela) | 170,605.5 | 131,451.5 (−22.9 %) | 119,451.5 (−9.1 %) |
  | ours, delay start (6 flow, 2 exact) | 180,502.5 | 134,796.0 (−25.3 %) | 123,460.0 (−8.4 %) |
  | ours, new (start 148,839.5; 6 flow, 3 exact) | 180,502.5 | 130,022.5 | 119,872.5 |

  `multiplier`: ABC `&nf -p` 60,632.5 → 45,839.5 → 39,138.5; ours (delay
  start) 62,977.0 → 42,311.0 → 37,148.5; ABC `&nf` 54,843.0 → 38,426.5 →
  34,320.0.
* **Where `multiplier` loses: near-critical paths everywhere, locked by the
  start.** In the old default's cover 7.3k of 38.4k area is on zero-slack
  phases and 11.6k more within one delay unit (0.5 % of the delay); 16.1k
  has slack above 10. With `--relax 2.5` the cover still had 14.5k within
  one unit: area recovery used the slack up, but only locally. The delay
  cover with all pin permutations is heavy (62,977 vs 54,820 with one pin
  assignment) and its required times keep the rounds near it. Starting the
  same rounds from the cover of the first pin assignments only reached
  30,419.5 at 209.9 (vs 33,118.5 with `--no-perm`): pin permutations help
  area once the start is right.
* **Cell histograms** (`multiplier`, cells.genlib): ABC `&nf` uses
  xnor2 2,283 / xor2 827 / nand2 1,050 / nand3 522 / inv1 788; `&nf -p`
  xnor2 1,754 / xor2 649 / nand2 1,901 / nand3 1,151 / aoi21 1,358; ours
  old xor2 1,636 / xnor2 541 / nand2 1,569 / nand3 1,058 / inv1 1,006;
  ours new xor2 1,817 / xnor2 717 / nand2 1,470 / nand3 792 / inv1 977.
  The delay-optimal covers decompose XORs into NAND/AOI trees; the new
  start keeps more XOR cells.
* **A soundness hole** appeared with a start that misses the target: D of
  a phase is computed with its leaves' A wherever that met the previous
  round's required time, so D can miss the new one (observed: an output's
  D 204.9 > 204.7). Fixed by the P fallback (ADR-022).

## 2. Options tried

Totals, area / delay, time; genlib first, sky130 where run. "old" = A3.4.

| option | cells.genlib | sky130 `--gain 250` | verdict |
|---|---:|---:|---|
| old default | 124,459.5 / 1,364.8, 1.3 s | 345,642.7 / 142,240.4, 2.9 s | baseline |
| A = best flow among implementations meeting the required time | 123,647.0 / 1,364.8 | | kept |
| ABC pruning of variants with a leaf missing the required time | 123,964.5 / 1,364.8 | | rejected (no gain over the above) |
| odd exact rounds offer A for unused classes (ABC) | 123,460.0 / 1,364.8 (with the above) | | kept |
| required times for classes outside the cover from their D (ABC `Nf_ObjComputeRequired`) | 124,629.5 / 1,364.8 | | rejected |
| more rounds with the delay start (`--flow 12`, `--exact 4`) | 124,020.0 / 124,014.0 | | rejected (small) |
| start from the first pin assignments' delay cover | 109,258.5 / 1,415.4 (its own target) | | superseded |
| same, at the all-permutation target, without P | 119,850.0 / 1,366.4 (misses target) | | unsound → P fallback |
| D from the leaves' D only (sound) | 123,843.0 / 1,364.8 | | rejected (loses the gain) |
| P also in leaf estimates | 121,036.5 / 1,364.8; chaotic curve (relax 2 → 121,233) | | rejected |
| previous cover's implementation as a 4th option | 120,887.0 / 1,364.8; still chaotic | | rejected |
| other fanout-estimate blending (fixed 0.5 / none) | 121,010.5 / 127,148.5 | | rejected |
| first-assignment start + P in the cover only | 120,849.0 / 1,364.8; relax 1 → 111,861.5 | | superseded |
| **area-flow start + P in the cover only** | 120,186.5 / 1,364.8 | 334,967.5 / 145,740.0 | **kept** |
| portfolio of delay start and new start (best per design) | 121,022 (first-assignment variant) | | rejected (+0.01 %, 1.6× time) |
| `--flow 8` | 119,719.0 / 1,364.8, 1.65 s | 334,646.0 / 146,127.0, 3.5 s | rejected (sky130 delay +0.3 %, time) |
| **`--exact 3`** | 119,872.5 / 1,364.8, 1.5 s | 334,075.4 / 145,669.8, 3.0 s | **kept as default** |
| `--exact 4` | 119,831.5 / 1,364.8 | 333,806.4 / 145,669.5 | rejected (−0.03 %, more time) |
| supergates, eager (old behaviour, new start) | 119,339.0 / 1,206.5, 6.0 s | relax 2: 306,884.3 / 142,483.3, 11.2 s | option `lazy_supergates: false` |
| supergates lazy in flow and exact rounds | 120,462.5 / 1,206.5, 2.0 s | relax 2: 314,459.1 / 145,321.8, 4.0 s | rejected (sky130 +2.5 %) |
| **supergates lazy in flow rounds only** | 119,189.0 / 1,206.5, 2.7 s | 335,304.1 / 133,183.0, 5.1 s | **kept (default with supergates)** |

## 3. New numbers

| flow | cells.genlib | sky130hd `--gain 250` |
|---|---:|---:|
| ABC `&nf` | 119,474.0 / 1,387.20 | 341,592.6 / 146,018.4 |
| ABC `&nf -p` | 126,313.5 / 1,364.80 | 340,673.0 / 146,165.4 |
| **ours, default** | **119,872.5 / 1,364.80, 1.5 s** | **334,075.4 / 145,669.8, 3.0 s** |
| ours, `--relax 0.5` | 113,790.5 / 1,370.10 | 325,046.7 / 147,598.6 |
| ours, `--relax 1` | 110,060.5 / 1,376.40 | 317,026.6 / 146,966.5 |
| ours, `--relax 2` | 108,400.5 / 1,390.40 | 309,812.1 / 149,124.0 |
| ours, `--no-perm` | 112,867.0 / 1,418.00, 1.2 s (old 117,745.0) | 327,127.5 / 152,162.1 (old 337,951.6 / 154,887.3) |
| ours, `--delay-start` (ABC's start) | 123,246.0 / 1,364.80 | 344,426.6 / 148,569.6 |
| ours, `--supergates` | 119,189.0 / 1,206.50, 2.7 s (old 123,740.5, 5.6 s) | 335,304.1 / 133,183.0, 5.1 s (old 342,653.6 / 133,751.0, 10.8 s) |
| ours, `--supergates --relax 2` | 110,743.0 / 1,228.70 | 308,463.3 / 144,615.1, 5.6 s (old 325,846.3 / 135,708.5) |
| ours, `--supergates --relax 5` | 106,359.5 / 1,265.50 (old 115,586.5 / 1,264.2) | |
| ours, `--area` | 100,429.0 / 1,941.70 (old 100,729.0 / 1,942.4) | 280,764.3 / 217,282.6 (old 286,957.7 / 226,864.1) |
| ours, `--dch` | 108,057.0 / 1,097.50 (old 114,816.5 / 1,097.5) | 310,849.4 / 115,611.6 (old 325,704.9 / 114,911.1; ABC `&dch; &nf` 335,654.4 / 121,114.8) |
| ours, `--dch --supergates` | 110,996.0 / 944.00, 4.0 s (old 113,904.5 / 944.0, 7.7 s) | |

Verdict:

* cells.genlib: the default is 3.7 % smaller than before at the same delay;
  against `&nf` +0.3 % area at −1.6 % delay (gap 4.2 % → 0.3 %); at about
  `&nf`'s delay (`--relax 1`–`2`) 8–9 % smaller. `multiplier` 36,324.0 /
  204.7 (old 38,431.5; `&nf` 34,320.0 / 207.4; `--relax 1` 30,433.5 /
  206.7).
* sky130: the default is 3.3 % smaller than before and below `&nf` in both
  (−2.2 % area, −0.2 % NLDM delay); the whole new curve dominates ABC's.
  The NLDM delay is 2.4 % above the old default's: the mapper keeps its
  own load-independent delay exactly, NLDM depends on the loads of the
  cover.
* Runtime: 1.15× (genlib 1.3 → 1.5 s; sky130 2.9 → 3.0 s); supergates
  5.6 → 2.7 s and 10.8 → 5.1 s.
* The default operating point stays delay-optimal; see ADR-022.

## 4. Changes

* `cell::CellMapOptions`: `start: RecoveryStart` (`AreaFlow` default,
  `DelayCover` = ABC), `lazy_supergates` (default true), `exact_rounds`
  default 3. `CellMapStats::required` (the output required time).
  `RoundStats::kind` may be `"start"`.
* `cell::Matcher::lookup_split`, `num_cell_gates` (cells' variants come
  before supergates' per function).
* Mapper: P fallback in the cover, A constrained to the required time,
  odd exact rounds with A for unused classes, lazy supergates in flow
  rounds.
* `epfl_cell`: `--delay-start`, `--eager-supergates`.
* Tests: the property test covers both starts, lazy/eager supergates and
  relaxations and checks `delay <= required`; EPFL test for both starts;
  `multiplier` start test; matcher split test.
* Untouched: `cuts.rs`, `lut*` (LUT results identical).

On sky130 one old point is not dominated: `--supergates --relax 2`
(325,846.3 / 135,708.5) against the new `--supergates` (+2.9 % area,
−1.9 % delay) and the new `--supergates --relax 2` (−5.3 % area, +6.6 %
NLDM delay); the mapper's own load-independent delay is kept in all
cases, NLDM moves with the cover's loads. ABC's evaluation of our BLIFs
(`print_stats` / `topo; stime`) reproduces our numbers on all 15 designs
on both libraries (genlib: up to the known output buffers of i2c and
square) and ABC `cec` proves them.

## 5. Gates

`ci/local.sh`: fmt, fmt-fuzz, clippy (pedantic, `-D warnings`), tests,
doc and fuzz build pass; msrv, cargo-deny and cargo-vet are skipped (the
1.88 toolchain and the two tools are not installed in this container).

## 6. Notes

* Building ABC and fetching the sky130 Liberty file were first refused by
  the session's permission policy; the user allowed both.
* Open: a principled automatic delay target (the knee at 0.5–1 % on both
  libraries is tempting but would be a fitted constant); load-aware
  recovery for NLDM delay.
