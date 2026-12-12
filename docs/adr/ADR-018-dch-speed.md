# ADR-018 — `dch` at ABC speed: topological choice graph, reusable marks, own sweep

**Context.** A2's `dch` took 28 s on the 15 EPFL designs, ABC's `dch` 7 s.
The profile (`docs/parallel/STATUS-A3.1.md`) put 63 % of the time into
cycle checks: `Aig::add_choice` searched the choice-closed fanin cone in
both directions per member, with a fresh hash set and stack each time, and
`Aig::compact` re-added every member through `add_choice`. A2 also kept
every equivalent node as a member over its own fanins, so 84 % of its
75,752 members differed from another member of their class only in which
equivalent fanins they used: a choice-aware mapper merges a class's cuts
over fanin *classes*, so such members give it no new cuts and only make the
graph (177,536 ANDs) and the mapping larger. Finally A2's snapshots were
`resyn2` twice, not ABC's sequence.

**Decision.**

* **Choice graph in topological order (ABC `Dch_DeriveChoiceAig`).** `dch`
  builds its result afresh by walking the union of the snapshots in
  topological order: a node equivalent to an input or the constant becomes
  that literal; every other node is rebuilt over the *representatives* of
  its fanins' classes; the first node of a class is its representative, a
  later node whose rebuilt copy is new joins the class, and every later
  fanout uses the representative. Members that differ only in equivalent
  fanins collapse by structural hashing; every member left is
  mapper-distinct (different fanin classes or phase). On EPFL: 16,562
  members, all distinct (A2: 12,353 distinct among 75,752), 123,198 ANDs
  (A2: 177,536), ABC: 17,758 members, 123,530 ANDs.
* **One direction suffices for fresh members.** A member added in that
  order has no fanouts yet, so nothing can reach it and only the
  representative's class in the member's choice-closed fanin cone can
  close a cycle. `add_choice` keeps its contract (both directions) but
  skips the second search when the member has no references — exactly the
  case ABC relies on.
* **Reusable epoch-stamped marks.** The searches use `ChoiceScratch`
  (stamp per node, bumped epoch, reused stack), held by the graph for
  `add_choice` and offered to callers through `Aig::in_choice_tfi_with`;
  `in_choice_tfi` keeps its local hash set (cheapest for a single search
  in a big graph). No allocation per call once the marks have grown.
* **Compaction carries classes unchecked when it only renumbers.**
  `compact` tracks whether every AND became a fresh node over the images of
  its old fanins (no strash hit, no one- or two-level simplification). Then
  the class graph of the result is the old one with renamed vertices, so it
  is acyclic exactly when the old one is; `compact` checks that in `O(n)`
  (Kahn's algorithm over classes, also used by `Aig::check` now) and links
  the rings directly. Otherwise — nodes merged, or classes made cyclic by
  `Aig::replace` — every member goes through `add_choice` as before.
  `remove_dangling` needs no checks: removing nodes only removes vertices
  and edges of the class graph.
* **ABC's snapshots and order.** `Dar_NewChoiceSynthesis`: the input,
  `rw; rf; b; rwz` of it (`Dar_NewCompress`) and `resyn2` of that
  (`Dar_NewCompress2`), imported as snapshot 3, 2, input (ABC swaps first
  and last), so the most optimised one provides the representatives.
  `DchOptions::scripts` allows others (`resyn2|resyn2`, A2's: 17,277 LUTs
  / Σdepth 300 instead of 17,415 / 304, but 8.4 s instead of 6.9 s).
* **Own equivalence sweep (ABC `Dch_ComputeChoices`) instead of
  `eda_verify::fraig`.** `fraig` rebuilds its classes from a full
  simulation with fresh buffers after every counterexample and keeps one
  solver for the whole run. The `dch` sweep keeps flat reusable simulation
  buffers, splits only open classes (a representative plus its unprocessed
  members) per counterexample, recycles the solver as ABC does (more than
  5,000 variables and 100 calls since the last recycle), and first tries to
  prove each candidate by truth tables over a common reconvergence-driven
  cut of at most 10 leaves of both nodes (ABC `Abc_NodeFindCut` style):
  equal functions over any cut prove equivalence, unequal ones are left to
  SAT. On EPFL 17,285 nodes are proven this way, 1,977 by SAT (4,594
  calls, 436 refutations, 21 queries at the limit); 66,846 merge by
  hashing in the reduced graph. Every reported equivalence is proven (property-tested
  against exhaustive simulation).
* **Parameters** as ABC `Dch_ManSetDefaultParams`: 8 simulation words,
  1,000 conflicts per query, synthesis on, light synthesis off, no
  redundant-support filter.

* **Factoring memo in `rf`.** Factoring was ~75 % of `rf` and so of
  `dch`'s snapshots; `refactor` now memoises the factored gate lists of
  both polarities per (cut size, truth table) for the pass (at most 65,536
  entries, then cleared). Results are identical; `rf` 1.10 → 0.49 s,
  `resyn2` 3.37 → 1.88 s on EPFL. ABC `drf`'s cheaper cut (MFFC support)
  was measured and rejected: better `rf` alone, worse `resyn2` (+700
  ANDs).

**Migration.** No signature of a frozen crate changed. Semantics:
(1) `remove_dangling` and `replace` now also delete a dangling class whose
representative dies after a lower-index member was promoted (before, that
member could survive unreferenced and vanish in a later `compact`);
(2) the error message of `check` for cyclic classes now reads "choice
classes are cyclic (at the class of …)". In `eda-synth` (not frozen),
`SNAPSHOT_SCRIPT` became `SNAPSHOT_SCRIPTS`, `DchStats` gained `sweep`,
`dch_with`/`DchOptions`/`dch_profiled`/`DchProfile` were added, and `dch`'s
output changed as described: mappers keep relying on the invariant
`Aig::check` verifies (acyclic class graph), which is unchanged.

**Consequences.** `dch` on the 15 designs: 25.8 s → 4.8 s, ABC 6.9 s
(7.3 s with reading) on the same machine; `multiplier` 14.3 s → 1.27 s,
ABC 1.1–1.26 s. Of the remaining time 56 % is the snapshot passes and
41 % the sweep, mostly SAT time on hard queries in `eda-sat` (sin: 16
queries at the conflict limit take most of its 1.0 s). `dch -C 100` saves ~0.9 s more for +22 LUTs
(+0.1 %) after mapping. LUT-6 mapping of the result by A3.2's mapper:
17,415 LUTs / Σdepth 304 against ABC `dch; if -K 6` 18,809 / 304; area
mode 15,974 / 544 against 18,477 / 676; every mapping CEC-proven. Results
are bit-identical across runs. Remaining depth gaps (i2c 4 vs 3, max 36 vs
34) come from the structure of our snapshots (synthesis passes), not from
the choice construction: extra snapshots fix `max` but cost time.
