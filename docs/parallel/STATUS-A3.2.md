# A3.2 status: priority cuts and LUT mapping

* Branch: `claude/a3-2-lut-map` (from `888c35e`)
* Contract: `docs/parallel/A3-PLAN.md` §3 and §5 (A3.2)
* Owns: `crates/eda-map/src/cuts*`, `src/lut*`, `examples/epfl_lut.rs`,
  `tests/lut*.rs`, `benches/lut*.rs`, this file, `HANDOFF-A3.2.md`,
  ADR-019.

## Milestones

| Milestone | Content | State |
|---|---|---|
| A3.2a | `eda_map::cuts`: choice-aware priority cuts | in progress |
| A3.2b | `eda_map::lut`: delay mapping, area flow, exact area, `LutNetwork` | — |
| A3.2c | choices (`dch` output), soundness tests | — |
| A3.2d | `examples/epfl_lut.rs` vs ABC, criterion bench | — |
| A3.2e | ADR-019, `HANDOFF-A3.2.md` | — |

## Public API

(filled in at A3.2a)

## Requests

(none yet)

## Progress log

* Started from `888c35e`; read the plan, HANDOFF, `eda-map` base,
  `eda_ir::{cuts, tt}` and the choice API of `Aig`.
