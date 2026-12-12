# A3.4 status: Liberty adapter, NLDM timing, sky130 mapping

* Branch: `claude/a3-4-sky130` (from `98fc07a`)
* Owns: `crates/eda-map/**`, ADR-021, this file, `HANDOFF-A3.4.md`.

## Plan

| Step | Content | State |
|---|---|---|
| 1 | adapter `eda_liberty::Library` → `cell::Library` (single-output combinational cells, Liberty names and pin order, `BoolExpr` → `Expr`, constants, skip counts) | in progress |
| 2 | load-independent delays derived from NLDM as ABC `read_lib` (`-S`/`-G`), function classes | planned |
| 3 | NLDM static timing of a `CellNetlist` (loads, slews, unateness, wire load optional), ABC `stime` conventions | planned |
| 4 | sky130hd mapping of the EPFL suite, CEC, matcher build time | planned |
| 5 | `epfl_cell --liberty`, tests on the excerpt, `SKY130_HD_LIB` tests | planned |
| 6 | ABC comparison, ADR-021, HANDOFF-A3.4 | planned |

## Requests

(none yet)
