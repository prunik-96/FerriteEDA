# HANDOFF A3.5 — cell-mapping area recovery

Branch `claude/a3-5-cell-area`; numbers, diagnosis and the options tried:
`docs/parallel/STATUS-A3.5.md`; decision record:
`docs/adr/ADR-022-cell-area-recovery.md`. Texts below are for the shared
documents (the coordinator owns them). No change to `ci.yml`.

## 1. README, section "eda-map: standard-cell mapping on the EPFL suite"

Replace the sentence ending the counting convention ("… on the 15 designs
124,482.0 instead of 124,459.5 (i2c +21.0, square +1.5; …)") by:

> … on the 15 designs 119,895.0 instead of 119,872.5 (i2c +21.0, square
> +1.5; delay identical, all others equal). Area / delay, default options
> (delay-optimal, all pin permutations, no supergates, area recovery from
> the area-flow cover, ADR-022); bold: the smaller area among ours and
> `&nf`.

Per-design table, column "ours" (the ABC columns are unchanged):

| Design | ours |
|---|---:|
| adder | **1,431.5** / 198.90 |
| arbiter | 13,269.5 / 68.50 (bold moves to `&nf` 13,238.0) |
| bar | 3,729.0 / 11.20 |
| cavlc | **808.0** / 13.80 |
| ctrl | 182.5 / 7.40 (`&nf` **178.5**) |
| dec | **470.0** / 4.10 |
| i2c | **1,546.0** / 15.00 |
| int2float | **284.5** / 13.00 |
| max | **3,552.5** / 203.70 |
| multiplier | 36,324.0 / 204.70 (`&nf` **34,320.0**) |
| priority | **1,214.0** / 193.10 |
| router | 357.5 / 33.90 (`&nf` **345.0**) |
| sin | **7,417.0** / 149.80 |
| square | 24,527.0 / 193.30 (`&nf` **24,148.0**) |
| voter | **24,759.5** / 54.40 |
| **total** | 119,872.5 / 1364.80 |

Operating-point table, rows "ours" (ABC rows unchanged):

| Flow | Area | Delay | Time (15 designs) |
|---|---:|---:|---:|
| ours, default | 119,872.5 | 1364.80 | 1.5 s |
| ours, `--relax 1` | 110,060.5 | 1376.40 | 1.5 s |
| ours, `--relax 1.6` | 108,801.5 | 1384.90 | 1.7 s |
| ours, `--no-perm` | 112,867.0 | 1418.00 | 1.2 s |
| ours, `--delay-start` (ABC's start cover) | 123,246.0 | 1364.80 | 1.5 s |
| ours, `--supergates` | 119,189.0 | 1206.50 | 2.7 s |
| ours, `--supergates --relax 5` | 106,359.5 | 1265.50 | 3.0 s |
| ours, `--area` | 100,429.0 | 1941.70 | 1.7 s |
| ours, `--dch` | 108,057.0 | 1097.50 | 2.5 s |
| ours, `--dch --supergates` | 110,996.0 | 944.00 | 4.0 s |

New closing paragraph (replaces "Against the goal …"):

> Against the goal "not worse than `&nf` in total area and delay": the
> default is 1.6 % faster than `&nf` at +0.3 % area (it was +4.2 % before
> A3.5); at `&nf`'s delay (`--relax 1`) it is 7.9 % smaller and still
> faster, and with supergates it is below `&nf` in both at its own
> delay-optimal point (−0.2 % area, −13.0 % delay). Area recovery starts
> from the delay round's area-flow cover rather than its delay cover (as
> ABC does, `--delay-start`): with all pin permutations the delay cover is
> heavy and its required times lock the recovery in — ABC `&nf -p` and
> our old default had non-monotone area–delay curves for that reason
> (ADR-022). Area-only mapping is below `amap` in both. The `--dch` rows
> compare flows, not mappers (our `dch` and ABC's `&dch` build different
> choice networks): ours is below `&dch; &nf` in both (−7.5 % area,
> −3.2 % delay). Mapping time: 1.5 s for all 15 designs (1.3 s before);
> with supergates 2.7 s (5.6 s before; area-flow rounds look at supergates
> only where no cell meets the required time).

## 2. README, section "eda-map: sky130 mapping with NLDM timing"

Rows "ours" of the `-G 250` table:

| Flow (`-G 250` library) | Area | NLDM delay |
|---|---:|---:|
| ours, default | **334,075.4** | **145,669.8** |
| ours, `--relax 1` | 317,026.6 | 146,966.5 |
| ours, `--supergates` | 335,304.1 | 133,183.0 |
| ours, `--supergates --relax 2` | 308,463.3 | 144,615.1 |
| ours, `--area` | 280,764.3 | 217,282.6 |
| ours, `--dch` | **310,849.4** | 115,611.6 |

Replace "with the NLDM-derived library our default is 2.6 % faster at
+1.2 % area, and with supergates or choices below `&nf` in both" by
"with the NLDM-derived library our default is below `&nf` in both
(−2.2 % area, −0.2 % NLDM delay; the whole relaxation curve dominates
`&nf -R`), with supergates 8.8 % faster at −1.8 % area; with choices 7.4 % smaller
than `&dch; &nf` and 4.5 % faster". Note for the bold marks: the old
highlighted `--supergates --relax 2` point (325,846.3 / 135,708.5) is not
dominated by a new one — the new `--supergates` is 2.9 % larger and 1.9 %
faster, the new `--supergates --relax 2` 5.3 % smaller and 6.6 % slower
in NLDM delay (the mapper's own delay is the same; NLDM depends on the
cover's loads). Likewise `--dch`: −4.6 % area, +0.6 % NLDM delay against
the old 325,704.9 / 114,911.1. ABC's `topo; stime` of our BLIFs
reproduces our area and NLDM delay on all 15 designs, and ABC `cec`
proves them. Mapping time
3.0 s for the 15 designs; supergates 5.1 s (10.8 s before).

## 3. HANDOFF.md §4 (Cell mapping invariant)

Replace "area recovery keeps the delay of the delay round (or the given
target)" by:

> area recovery keeps the delay of the delay round (or the given target,
> `CellMapStats::required`) from either start cover
> (`RecoveryStart::AreaFlow` default, `DelayCover` = ABC): the cover takes
> the first of A, D and the delay round's implementation P that meets the
> required time, and P always does (ADR-022).

## 4. HANDOFF.md §5 ADR registry row

| 022 | Cell-mapping area recovery starts from the delay round's area-flow cover (ABC: delay cover), delay-round implementation as the sound fallback, A among implementations meeting the required time, three exact-area rounds, supergates only where cells miss the required time in area-flow rounds; delay-optimal default kept |

`docs/adr/README.md` row:

| [022](ADR-022-cell-area-recovery.md) | eda-map: cell-mapping area recovery from the area-flow cover | Accepted |

## 5. docs/algorithms.md, eda-map cell-mapping row (replace)

| Cell mapping on priority cuts: both phases, best-delay and best-area-flow implementations, delay round, area recovery from the area-flow cover with the delay-round implementation as fallback, area flow under required times, exact local area by reference counting, choices; supergates only where cells miss the required time in area-flow rounds | `O(n·C·v)` per round for `v` variants per function (+ fanout-free cones in exact rounds) | `O(n·C)` cuts + `O(n)` per phase | ABC `&nf` (`giaNf.c`); Mishchenko et al. 2005, FPGA 2006; Chatterjee et al. ICCAD 2005 (choices); ADR-022 | `cell::mapper` |

## 6. docs/api-contracts.md, section `eda_map::cell`

Add to the options/stats listing:

```rust
pub struct CellMapOptions {
    // … existing fields; exact_rounds now defaults to 3 …
    pub start: RecoveryStart,        // default AreaFlow
    pub lazy_supergates: bool,       // default true
}
#[non_exhaustive]
pub enum RecoveryStart { DelayCover, #[default] AreaFlow }
pub struct CellMapStats { /* … */ pub required: f64 /* output required time; ∞ in area-only mode */ }
// RoundStats::kind: "delay" | "start" | "flow" | "exact"
impl Matcher {
    pub fn lookup_split(&self, truth: u64) -> [Range<u32>; 2]; // cells' variants, then supergates'
    pub fn num_cell_gates(&self) -> usize;
}
```

Contract: for every start, `stats.delay <= stats.required` (load-independent
delay); `stats.rounds[0]` is the delay round (its delay is the delay-optimal
one); with `AreaFlow`, `stats.rounds[1]` is the start cover (its delay may
exceed `required`).
