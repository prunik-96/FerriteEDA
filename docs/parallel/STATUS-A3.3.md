# A3.3 status: standard-cell mapping

* Branch: `claude/a3-3-cell-map` (from `888c35e`)
* Contract: `docs/parallel/A3-PLAN.md` §1, §3 and §5 (A3.3)
* Owns: `crates/eda-map/src/cell/**`, `examples/epfl_cell.rs`,
  `tests/cell*.rs`, `tests/data/*.genlib`, `benches/cell*.rs`, the fuzz
  target `genlib`, this file, `HANDOFF-A3.3.md`, ADR-020.

## Milestones

| Milestone | Content | State |
|---|---|---|
| A3.3a | `cell::Library`, genlib reader with diagnostics, fuzz target, proptest | in progress |
| A3.3b | Boolean matching (all permutations and phases, by truth table) | — |
| A3.3c | supergates, dominance filtering | — |
| A3.3d | mapper (delay, area flow, exact area, choices), `CellNetlist`, BLIF `.gate` | — |
| A3.3e | `examples/epfl_cell.rs` vs ABC `map`/`amap`/`&nf`; criterion bench | — |
| A3.3f | ADR-020, `HANDOFF-A3.3.md` | — |

## Public API

(filled in with each milestone)

## Requests

(none yet)

## Progress log

* Started from `888c35e`; read the plan, HANDOFF, the parallel plan
  (`eda-liberty` contract), `eda-map` base, `eda_ir::{cuts, tt, npn,
  netlist}`, `eda_core::diag`. A3.2's cut engine is not announced yet;
  the mapper prototype uses `eda_ir::cuts::enumerate_cuts` until then.
