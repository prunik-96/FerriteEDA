# ADR-021 — eda-map: Liberty libraries, NLDM-derived delays and NLDM timing

**Context.** Milestone A3 closes with standard-cell mapping onto a real
Liberty library (sky130_fd_sc_hd, 428 cells) with NLDM timing, compared
with ABC. The mapper (ADR-020) works on a library model with
load-independent pin delays and genlib-like cells; the Liberty reader
(`eda-liberty`, ADR-030) gives cells, pin functions as `BoolExpr` and NLDM
tables in ps/fF. Results must be checkable by ABC with the same `.lib`.

**Decision.**

* **Adapter** `cell::from_liberty(&eda_liberty::Library, &DeriveOptions)
  -> LibertyCells` (module `cell::liberty`). Takes the single-output
  combinational cells (`Cell::is_combinational`: not `dont_use`, not
  sequential, not tri-state, one output with a function) with 1 to 6
  inputs and a combinational delay arc from every input. Names, pin names
  and pin order (Liberty input order) are kept, so `CellNetlist::to_blif`
  names real cells and pins. The function is converted from `BoolExpr`
  directly (`expr_from_liberty`, iterative; n-ary operators to left-deep
  binary chains), never through genlib text, whose `^`/AND precedence is
  the reverse of Liberty's. Every skipped cell is counted by reason
  (`SkipCounts`). `LibertyCells::sources` maps each mapper cell back to
  its Liberty cell and pins.
* **Multi-output cells** (`fa`, `ha`, `conb`, …) are skipped, as ABC does
  (`Abc_SclProduceGenlibStr` drops cells with `n_outputs > 1`): the
  matcher, the cut-based mapper and `CellNetlist` are single-output, and
  using a full adder needs multi-output matching (two cuts sharing
  leaves, ABC `&if -K` with `&st`-style structural matching or
  `ifDec`-style macro cells), which is beyond A3. They are reported in
  `SkipCounts::multi_output` (10 on sky130hd).
* **Constants** are two pseudo cells `_const0_`/`_const1_` of area 0 with
  output `z`, ABC's names, so ABC reads our BLIF after `read_lib`. sky130
  has no single-output tie cell (`conb` has `HI` and `LO`); a physical
  flow replaces the pseudo cells by `conb` (one per value). 0-input
  Liberty cells are skipped (`no_inputs`), as in ABC.
* **Delays** (as ABC `read_lib`, `Abc_SclComputeDelayCellPin`): for pin
  `i`, the arcs related to `i` are looked up at input slew `S` and output
  load `L = gain/100 · C̄` (`C̄` = the cell's average input capacitance);
  the delay is the mean of the worst `cell_rise` and the worst
  `cell_fall`, stored as both block delays (fanout delays 0). Default
  `gain` = 250 % (`-G 250`), default `S` = `index_1[n/3]` of the smallest
  inverter's `cell_rise` table (`-S 0`, `Abc_SclComputeAverageSlew`):
  53.13 ps on sky130hd. Both are `DeriveOptions` fields.
* **Function classes** (`DeriveOptions::classes`, default on): cells with
  the same number of inputs and the same function in pin order form a
  class; the mapper sees only its representative (smallest area, then
  name) with the class-average pin delays (`Abc_SclComputeDelayClassPin`).
  This is ABC's genlib and it prunes the drive strengths, which a
  load-independent mapper cannot tell apart (a gain-based load makes the
  delays of all sizes of a cell almost equal, so a larger size is
  dominated by area). sky130hd: 324 combinational cells → 80 classes;
  the matcher holds 179,256 variants and builds in 25–30 ms (all cells:
  275,040 variants, 45 ms — the `k!·2^k` expansion is not a problem with
  dominance pruning in each bucket).
* **NLDM timing** `cell::nldm_timing(&CellNetlist, &LibertyCells,
  &eda_liberty::Library, &StaOptions) -> NldmTiming` (module
  `cell::nldm`), ABC `stime` conventions: net load = Σ fanout pin
  `rise_/fall_capacitance` (else `capacitance`) + `output_load` per
  driven output (ABC `set_load`, default 0) + optional wire load
  (`WireLoad`, Liberty `fanout_length`/`slope`/`capacitance`, as
  `Abc_SclFindWireCaps`; off by default); primary inputs arrive at 0 with
  slew `input_slew` (ABC without `set_driving_cell`: 0); constants at 0
  with slew 0; arcs propagate by unateness (`Scl_LibPinArrival`), arrival
  and slew are maxima over arcs (slew = worst slew); tables interpolate
  bilinearly and extrapolate linearly (`Scl_LibLookup`); delay = latest
  rise or fall arrival at an output. Several arcs for one input pin
  (conditional `when` arcs) all count (worst case). Area = Σ Liberty
  areas.
* **No sizing or buffering.** The mapping is the load-independent
  mapper's (as ABC's `&nf`/`map` before `upsize`/`buffer`); NLDM is used
  to evaluate it. A load-aware pass is left open.

**Alternatives.** (1) Writing a genlib file from the Liberty library and
reading it with `read_genlib` — rejected: the expression precedence
differs and pin data (caps, sources) would be lost. (2) Offering every
drive strength with its own delays (`classes: false`) — kept as an option;
with load-independent delays it mostly adds dominated variants and costs
area. (3) Load-dependent delays in the mapper (fanout estimates in area
flow, as ABC `&nf -a`-style or `map -D` with fanout delays) — later work
with sizing.

**Consequences.** sky130hd maps end to end; every result is CEC-proven
and its BLIF names real cells. Our STA and ABC's `stime` must agree on our
BLIF up to the conventions above (checked with ABC when it is available;
see `STATUS-A3.4.md`). Wire loads and driving cells are options, not read
from the Liberty file by `eda-liberty` (request in `STATUS-A3.4.md`).

**Sources.** ABC `src/map/scl/` (`sclLibUtil.c`: `Abc_SclDeriveGenlib`,
`Abc_SclProduceGenlibStr`, `Abc_SclComputeDelayClassPin`,
`Abc_SclComputeAverageSlew`; `sclLib.h`: `Scl_LibLookup`,
`Scl_LibPinArrival`; `sclLoad.c`: `Abc_SclComputeLoad`,
`Abc_SclFindWireCaps`; `sclSize.c`: `Abc_SclTimeNtkRecompute`). Liberty
User Guide, "Nonlinear Delay Model" and "Wire load models".
