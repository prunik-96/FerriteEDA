# ADR-019 — eda-map: choice-aware priority cuts and LUT mapping

**Context.** Milestone A3 (`docs/parallel/A3-PLAN.md`) asks for LUT-6
mapping with structural choices that is not worse than ABC `if -K 6` in
LUT count and depth, on the inputs, after `resyn2` and after `dch`, and
for a cut engine that the standard-cell mapper (A3.3) builds on. The
frozen `eda_ir::cuts::enumerate_cuts` ranks cuts with a fixed priority,
knows no choices and keeps every node's cuts. That suits analysis but not
a mapper that re-ranks cuts every pass with its own costs.

**Decision.**

* **One cut engine, ranked by the mapper.** `eda_map::cuts::CutEngine` is
  built once per graph (class order, members with phase and fanin class
  literals, reader counts) and run once per mapping pass with a
  `CutRanking`. The ranking evaluates candidates (`None` rejects, e.g. a
  cut that misses the required time), orders costs, may seed the set with
  the previous best cut, and receives each class's final set. This is
  ABC's `If_ObjPerformMappingAnd` split at the point where ABC calls its
  cost functions, so the LUT mapper (delay, area flow, exact area) and the
  cell mapper (matching costs) share the merge, dominance, truth-table and
  storage code. The trait is generic (monomorphised), so ranking is not a
  virtual call per candidate.
* **Choices.** Classes are visited in `class_order`; a class's candidates
  are the merges of the fanin cut sets of every member, with the member's
  phase applied to the truth table, so a class's cut set is always the
  function of its representative. Leaves are class nodes (fanins read
  through `class_lit`), so a member's structure is used only through cuts
  and the class graph's acyclicity (`Aig::check`) is all the mapper needs.
  ABC computes C cuts per member and merges them at the representative.
  Taking all members' merges into one bounded set keeps at least as many
  candidates and needs no per-member storage.
* **Cuts.** At most K ≤ 6 leaves (`u64` truth tables composed as ABC
  `If_CutComputeTruth`: fanin tables stretched to the merged leaves and
  ANDed), 64-bit leaf signatures for the size and subset pre-tests,
  ABC's order of filtering (a merged cut that is a superset of a cut
  already kept is dropped before its truth table is computed; a new cut
  removes the kept supersets once its cost is accepted), sorted insertion
  into at most C cuts (ties keep the earlier candidate, so results are
  deterministic). Support minimisation (ABC `if -m`) is on by default: a
  leaf the function ignores is removed. This is sound for mapping, since
  the LUT computes the class from the remaining leaves on every input.
* **Storage.** One flat arena of slots of C cuts. A class gets a slot when
  it finishes and returns it when its last reader is done (ABC
  `If_ManDerefNodeCutSet`), unless `keep_cuts` asks to keep all (for a
  mapper that enumerates once and matches afterwards, as `&nf`). The
  arena grows to its peak in the first pass, and later passes allocate
  nothing per node.
* **LUT flow = ABC `if`.** A delay pass (delay, leaves, area flow); with
  `preprocess` the two extra delay passes of ABC's `fPreprocess` (area
  flow before size; area-flow sorting), each keeping a class's previous
  cut unless the new best meets the class's required time; then area-flow
  passes and exact-area passes (MFFC size in the current mapping by
  iterative reference/dereference, `If_CutAreaDerefed`) under required
  times, each seeded with the class's previous best cut so the required
  times stay feasible. Required times are propagated over the mapping
  after every pass from a target fixed after the first pass: the depth it
  reached, raised by `relax_percent` or to `delay_target`. `area_only`
  drops required times (ABC `-a`). Area flow divides a leaf's flow by its
  estimated references, blended per pass as ABC (`(2·est + refs)/3`).
  Unit LUT delay and area, as ABC `if -K` without a LUT library.
* **Portfolio branch.** The extra delay passes lower the total LUT count
  on EPFL by about 10 %, but on a few designs (long chains such as
  `priority`: 263 against 229 LUTs) the mapping they produce leaves less
  slack. With `portfolio` (default) area recovery also runs from the
  first delay pass's mapping, and the smaller final mapping is kept. This
  costs about 1.5× the time (1.5 s for the 15 EPFL designs against ABC's
  1.9 s) and is deterministic. In area-only mode the second branch starts
  from a delay-ranked first pass instead of the area-flow-ranked one
  (`priority`: 258 → 221 LUTs).
* **Edge tie-breaking off.** ABC breaks area ties by edges (`-e`, its
  default) and expands/reduces mapped cuts after every pass
  (`If_ManImproveMapping`). ABC's `if -v` trace on `priority` shows the
  same three delay passes as ours (268, 307, 290 LUTs), then 272 / 221 /
  219, against our 279 / 266 / 263 on that branch. With edge tie-breaking
  (`LutParams::edge`) we reach 225 / 222 there, but the EPFL total rises
  from 18,035 to 18,829 LUTs (`multiplier`, `square`, `voter`, `sin`
  lose up to 14 %), so it is an option, off by default. Expansion and
  reduction gain 1–2 LUTs per design in ABC's trace and is not done.
* **Result.** `LutNetwork`: SoA LUTs in topological order (CSR fanins,
  replicated `u64` truth tables), outputs and latches. Complemented
  outputs are materialised, so LUT counts are what a netlist needs: a LUT
  used only complemented takes the complement, a LUT also used positively
  gets a complemented copy at the same level, and a complemented input
  gets an inverter. `to_aig` (ISOP of the function or its complement per
  LUT) feeds `eda_verify::cec`. `to_blif` writes `.names` covers for
  `read_blif; cec` in ABC; the tests read it back with eda-ir's reader.
* **Budgets.** `time_budget` and a `CancellationToken`: a pass polls them
  every 1024 classes. A run stopped after the first pass returns the
  mapping of the last finished pass (state restored from a snapshot); a
  run stopped earlier is `LutError::Cancelled`.

**Consequences.**

* Every result in tests, the example and the tables is CEC-proven.
  Proptests cover CEC on random graphs with and without choices for K =
  2..6, depth equal to FlowMap's optimum (Cong and Ding, 1994) when every
  cut is kept, the delay pass's depth kept by area recovery, relaxation
  and targets, BLIF round trips and determinism.
* EPFL (LUTs / sum of depths; ABC `ff1075f`): input 18,035/348 vs ABC
  19,708/348; our `resyn2` 17,354/309 vs ABC `resyn2` 18,447/313; our
  `dch` 17,401/300 vs ABC `dch` 18,809/304; area-only after `dch`
  16,094/540 vs 18,477/676. Remaining per-design gaps are listed in
  `docs/parallel/STATUS-A3.2.md`.
* Not done: LUT libraries with per-size area and pin delays (ABC
  `read_lut`), power recovery (`-p`), cut expansion and reduction,
  sequential mapping with retiming. The cost hooks of
  `CutRanking` admit all of them without changing the engine.
