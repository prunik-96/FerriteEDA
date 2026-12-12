# HANDOFF A3.1 — `dch` at ABC speed

Texts for the coordinator to paste. Decisions: `docs/adr/ADR-018-dch-speed.md`;
numbers and log: `docs/parallel/STATUS-A3.1.md`.

## README.md (section eda-synth, replace the `dch` sentence after the pass table)

> `dch` (structural choices for mapping, ADR-018) takes 4.8 s on the 15
> designs against 6.9 s for ABC `dch` (7.3 s with reading); `multiplier`
> 1.27 s against 1.1–1.3 s. It forms 16,040 classes with 16,562 members
> (ABC: 15,607 / 17,758) in 123,198 ANDs (ABC: 123,530); every result is
> CEC-proven and bit-identical across runs. Its snapshots are ABC's
> (`rw; rf; b; rwz`, then `resyn2`).

Pass table, new times (AND counts unchanged; `rf` memoises factored
forms, ADR-018):

| Pass | ours | time | ABC | time |
|---|---:|---:|---:|---:|
| `rf` | **84 829** | 0.49 s | 85 808 | 0.71 s |
| `resyn2` | **77 652** | 1.88 s | 78 110 | 3.60 s |
| `resyn2rs` | **74 832** | 5.15 s | 74 845 | 6.03 s |
| `compress2rs` | 74 838 | 5.26 s | **74 828** | 6.14 s |

Table row for the A3 mapping section, if wanted:

| Flow | ours | ABC |
|---|---:|---:|
| `dch` time (15 designs) | **4.8 s** | 6.9 s |
| `dch; if -K 6` LUTs / Σdepth | **17,415** / 304 | 18,809 / 304 |
| `dch; if -K 6 -a` LUTs / Σdepth | **15,974** / **544** | 18,477 / 676 |

## HANDOFF.md §3 (eda-ir line, additions)

```rust
pub struct ChoiceScratch;  // reusable epoch-stamped marks: new(); Clone gives empty marks
impl Aig { in_choice_tfi_with(target, from, &mut ChoiceScratch) -> bool }
```

## HANDOFF.md §4 (invariants, append to "Ownership")

> Choice classes: `add_choice` keeps the class graph acyclic (one search
> per member when the member has no references, two otherwise);
> `compact` carries classes over unchecked when it only renumbers, and
> re-adds them with checks otherwise; `remove_dangling` drops a class
> whose nodes are all unreferenced.

## docs/algorithms.md

Replace the eda-ir row "Choice classes …" with:

| Choice classes (union of functionally equal nodes); cycle check with fanins followed through classes (second direction skipped for unreferenced members), epoch-stamped reusable marks; compaction carries classes unchecked when it only renumbers | `O(choice-closed fanin cone)` per `add_choice`; `O(n)` per `compact`/`check` | 2 × `u32` per node + marks | Chatterjee, Mishchenko, Brayton et al., ICCAD 2005; ABC `Dch_ObjCheckTfi`, `Dch_DeriveChoiceAig` | `aig` |

Replace the eda-synth row "Structural choices …" with:

| Structural choices: snapshots (input, `rw; rf; b; rwz`, `resyn2` of that), union over shared CIs, equivalence sweep (simulation, truth tables over a common ≤ 10-leaf cut, SAT with solver recycling), choice graph rebuilt in topological order over class representatives | snapshot scripts + sweep of ~3n nodes + `O(cone)` per member | `O(n)` | Chatterjee, Mishchenko, Brayton, Wang, Kam, ICCAD 2005; ABC `Dar_NewChoiceSynthesis`, `Dch_ComputeChoices`, `Dch_DeriveChoiceAig` | `dch` |

## docs/api-contracts.md (section eda-synth, replace the two `Dch` lines)

```rust
pub struct Dch;      pub fn dch(aig: &mut Aig, conflicts: u64, ctx: &PassCtx) -> Result<DchStats, SynthError>;   // keeps choices
pub struct DchOptions { pub conflicts: u64 /*1000*/, pub scripts: Vec<String> /*SNAPSHOT_SCRIPTS*/, pub sim_words: usize /*8*/ }
pub fn dch_with(aig: &mut Aig, opts: &DchOptions, ctx: &PassCtx) -> Result<(DchStats, DchProfile), SynthError>;
pub fn dch_profiled(aig: &mut Aig, conflicts: u64, ctx: &PassCtx) -> Result<(DchStats, DchProfile), SynthError>;
pub const SNAPSHOT_SCRIPTS: [&str; 2] = ["rw; rf; b; rwz", "resyn2"];
pub struct DchStats { pub union_ands: usize, pub classes: usize, pub choices: usize, pub rejected: usize, pub sweep: SweepStats }
pub struct DchProfile { pub snapshot1, snapshot2, union, sweep, choices, compact: Duration }
pub struct dch::SweepStats { initial_classes, sat_calls, proved, structural, disproved, undecided, recycles, cut_proved }
```

Contract text: "`dch`'s result is rebuilt in topological order over class
representatives (ABC `Dch_DeriveChoiceAig`): every fanin of every node is
a class representative or outside any class, and every member is
mapper-distinct. Mappers rely only on the invariant `Aig::check` verifies."

## docs/adr/README.md (registry row)

| [018](ADR-018-dch-speed.md) | `dch` at ABC speed: topological choice graph, reusable marks, own sweep | Accepted |

HANDOFF.md §5 row: `| 018 | dch: choice graph rebuilt in topological order over representatives (one cycle-check direction), epoch-stamped marks, unchecked class transfer in compact, own equivalence sweep with cut-based proofs; ABC's snapshots |`
