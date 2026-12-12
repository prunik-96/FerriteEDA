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
* **Delay models** (`DeriveOptions::gain`), both ABC's (checked against
  ABC `ff1075f`):
  * `gain = 0` (default; ABC `read_lib` without `-G`,
    `Abc_SclProduceGenlibStrSimple`): every taken cell, every pin delay
    1 — the mappers minimise cell levels; `&nf` and `amap` use this
    library after a plain `read_lib`.
  * `gain > 0` (ABC `read_lib -G g`, and what ABC's `map` always derives
    for itself with its `-G 250` default, `Abc_NtkMap` →
    `Abc_SclDeriveGenlib`): per pin, with `A(L)` the mean of `cell_rise`
    and `cell_fall` of the merged arc (below) at slew `S` and load `L`,
    `L₁, L₂` the first and second-to-last load index and `Cᵢ` the pin's
    capacitance, delay `= A(0) + g/100 · (A(L₂) − A(L₁)) · Cᵢ/(L₂ − L₁)`
    (`Abc_SclComputeParametersPin`, `Abc_SclComputeDelayCellPin`), stored
    as both block delays; `S` default = `index_1[n/3]` of the inverter
    class representative's `cell_rise` (`Abc_SclComputeAverageSlew`):
    53.13 ps on sky130hd. With `g = 250` all 82 gates (names, areas, pin
    delays) agree with ABC's `dump_genlib -G 250 -M 0` to its printed two
    decimals.
* **Function classes** (with `gain > 0`, `DeriveOptions::classes`,
  default on): cells with the same number of inputs and the same function
  in pin order form a class; the mapper sees only its representative —
  ABC's choice (`Abc_SclLinkCells`/`Abc_SclCompareCells`): the smallest
  average input capacitance, then the name — with the class-average pin
  delays (`Abc_SclComputeDelayClassPin`) and its own area. This prunes the
  drive strengths, which a load-independent mapper cannot tell apart.
  sky130hd: 323 usable cells → 80 classes; the matcher holds 179,256
  variants and builds in 25–30 ms (unit-delay library with all cells:
  32,416 variants; all cells with derived delays: 275,040, 45 ms — the
  `k!·2^k` expansion is harmless with dominance pruning per bucket).
* **Arcs** (`PinTiming`): as ABC's Liberty reader, all combinational arcs
  from one input are merged into one worst-case arc (element-wise maxima
  of the tables with the first arc's indices, `Scl_LibertyComputeWorstCase`)
  with the **first arc's** `timing_sense`; missing tables are replaced
  (`cell_rise` ↔ `cell_fall`, `rise_transition` ↔ `fall_transition`). On
  sky130hd 43 input pins (mux selects and similar) have two arcs of
  opposite senses; ABC times them with one sense only. The unmerged arcs
  are kept (`CellSource::arcs`) for Liberty-exact timing
  (`StaOptions::merge_arcs = false`).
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
(ours and ABC's `cec`) and its BLIF names real cells; ABC's `stime`
agrees with our STA. The derived library equals ABC's, so ABC's flows and
ours optimise the same numbers. Wire loads and driving cells are options,
not read from the Liberty file by `eda-liberty` (request in
`STATUS-A3.4.md`). The merged-arc convention understates the select
delay of muxes; it is the default only to agree with ABC.

**Sources.** ABC `src/map/scl/` (`sclLibUtil.c`: `Abc_SclDeriveGenlib`,
`Abc_SclProduceGenlibStr`, `Abc_SclComputeDelayClassPin`,
`Abc_SclComputeAverageSlew`, `Abc_SclComputeParametersPin`,
`Abc_SclProduceGenlibStrSimple`, `Abc_SclLinkCells`; `sclLiberty.c`:
`Scl_LibertyComputeWorstCase`; `abcMap.c`: `Abc_NtkMap`; `sclLib.h`: `Scl_LibLookup`,
`Scl_LibPinArrival`; `sclLoad.c`: `Abc_SclComputeLoad`,
`Abc_SclFindWireCaps`; `sclSize.c`: `Abc_SclTimeNtkRecompute`). Liberty
User Guide, "Nonlinear Delay Model" and "Wire load models".
