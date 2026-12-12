# STATUS A3.5 — closing the default-mode area gap of the cell mapper

Branch `claude/a3-5-cell-area`. Interim status (genlib results only; the
sky130 validation and the ABC runs are pending, see "Blocked").

## Plan

1. Diagnose: area–delay curves over the delay relaxation for ours (pin
   permutations / one assignment / supergates) on the 15 EPFL designs with
   `tests/data/cells.genlib`; per-round areas, slack and cell histograms on
   `multiplier`.
2. Improve what the data points to; validate on cells.genlib and sky130hd
   (`--liberty … --gain 250`); CEC-prove every result.
3. ADR-022, this report, HANDOFF-A3.5.

## Diagnosis so far (cells.genlib)

* At **equal delay** the default (all pin permutations) was *worse* than
  `--no-perm`, not only at a lower target: `multiplier` 34,647.5 at 209.8
  (`--relax 2.5`) against 33,118.5 at 209.9 (`--no-perm`). The relaxation
  curve was not even monotone (relax 2.5 → 117,692.5, relax 3 → 119,237.5
  total). So the loss is in area recovery, not only in the target.
* The loss is the **start of area recovery**. Area-flow rounds take their
  required times from the previous cover; the first cover is the delay
  round's (fastest everywhere). With all pin permutations that cover is
  heavy (`multiplier` 62,977 vs 54,820 without permutations), its required
  times lock the recovery in (flow rounds 49.4k → 43.4k, exact 38.4k).
  Starting the same rounds from a lighter cover recovers far more.
* Starting from a cover that misses the target exposed a hole: the D
  (best-delay) fallback of a phase is computed with the leaves' A where it
  met the *previous* required time, so it may miss the new one; the
  delay-round implementation (P) is a sound last resort.
* Area-flow rounds were also chaotic (round areas jumping 39.5k → 53.4k
  on `multiplier`) when the leaf estimates fell back to P; P belongs in the
  cover choice only.

## Changes (implemented, genlib numbers)

| option | area | delay | time (s) |
|---|---:|---:|---:|
| ABC `&nf` (A3.3) | 119,474.0 | 1,387.20 | |
| ABC `&nf -p` (A3.3) | 126,313.5 | 1,364.80 | |
| old default | 124,459.5 | 1,364.80 | 1.3 |
| old `--no-perm` | 117,745.0 | 1,418.00 | 1.0 |
| old `--relax 1.6` | 118,668.0 | 1,384.70 | 1.3 |
| old `--supergates` | 123,740.5 | 1,206.50 | 5.6 |
| + A among implementations meeting the required time | 123,647.0 | 1,364.80 | 1.3 |
| + area-flow start, P fallback, ELA odd-round A (**new default**) | **120,024.5** | **1,364.80** | 1.5 |
| new, `--relax 0.5` | 113,921.5 | 1,370.10 | 1.4 |
| new, `--relax 1` | 110,215.5 | 1,376.40 | 1.5 |
| new, `--relax 2` | 108,745.0 | 1,390.40 | 1.4 |
| new, `--no-perm` | 113,141.5 | 1,418.00 | 1.1 |
| new, `--supergates` (lazy supergates, default) | 120,462.5 | 1,206.50 | 2.0 |
| new, `--supergates --eager-supergates` | 119,339.0 | 1,206.50 | 6.0 |
| new, `--supergates --relax 2` | 111,629.5 | 1,228.80 | 2.1 |

All 15 designs CEC-proven in every row.

## Blocked

* Building ABC `ff1075f` and fetching the sky130hd Liberty file were
  refused by this session's permission policy; the sky130 validation and
  ABC's own relaxation curves (`&nf -R`, `-D`) wait for the user's
  permission.
