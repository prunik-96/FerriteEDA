# ADR-020 — eda-map: standard-cell mapping with Boolean matching, supergates and choices

**Context.** Milestone A3 (`docs/parallel/A3-PLAN.md`, A3.3) asks for
standard-cell mapping of AIGs with structural choices onto a cell library,
not worse than ABC `&nf` on the same library. Track B's Liberty reader
(`eda-liberty`) does not exist yet, so the mapper must work on a library
format both tools read: genlib (SIS/ABC). Mapping must reuse the shared
priority-cut engine of A3.2 (`eda_map::cuts`, ADR-019) and every result
must be proven equivalent to its input.

**Decision.**

* **Library model.** `cell::Library`: combinational single-output cells
  with area, input pins (load, max load, rise/fall block and fanout
  delays, phase) and the output function as an expression (`Expr`, a
  postfix program, so the mapped network can be rebuilt as an AIG) and as
  a 6-variable truth table (for matching). At most six inputs (the cut
  size); wider gates are skipped with a warning. The smallest inverter,
  buffer and constants are identified. Delays are **load-independent**:
  `Pin::delay` = max(rise block, fall block), the quantity ABC's `&nf`
  and `map` optimise (`Mio_PinReadDelayBlockMax`). Units are the
  library's own (genlib is unitless). A Liberty adapter fills the same
  model through `Library::push` (see "Liberty" below).
* **Genlib reader.** Hand-written, never panics, collects all problems as
  `eda_core::Diagnostic`s with spans (`GENLIB001`–`GENLIB032`), reads the
  whole file before failing. Expressions are parsed by an iterative
  shunting-yard parser (any nesting depth, `O(n)`), with ABC's syntax and
  precedence (`!`/`'` > AND (`*`, `&`, juxtaposition) > `^` > OR (`+`,
  `|`)). Latches (`LATCH` with `SEQ`/`CONTROL`/`CONSTRAINT`) are skipped
  with a warning, since the mapper is combinational. `write_genlib`
  round-trips (checked by the `genlib` fuzz target).
* **Boolean matching as ABC `&nf`.** Every gate (cell or supergate) is
  expanded once into all its variants: every permutation of its inputs
  over the cut leaves and every phase of every leaf (`k!·2^k` per
  `k`-input gate), indexed by the variant's truth table. Matching a cut
  is one hash lookup for the positive phase of the node and one for the
  complement. Within one key, variants are filtered for dominance only
  among variants that read the leaves in the *same phases* (area and every
  per-leaf delay no larger); phases are not interchangeable, because a
  leaf's two phases have different costs. (A first version compared
  across phases and silently replaced `AND(a,b)` by `NOR(!a,!b)`; the
  mapped areas were 5–20 % worse.) An option keeps only the first pin
  assignment per gate and phases, as ABC `&nf` without `-p`.
* **Supergates.** Level-wise tree compositions of library cells
  (Mishchenko et al. 2005; ABC `super`): a root cell whose pins are driven
  by distinct new inputs or by gates of lower levels, at least one of the
  previous level, within input, level, area and delay limits (defaults:
  5 inputs, 2 levels). Leaves are distinct, so every supergate has full
  support; pins of the root that are symmetric with equal delays take
  their drivers in a fixed order only. Dominated candidates are dropped
  within their NP class (functions equal up to input permutation and
  complementation): a library cell or supergate of the class with area
  and sorted input delays no larger dominates. Each class keeps at most
  `max_per_class` (4) supergates. The matcher filters their variants
  exactly. Each supergate's function is tested against the composition of
  its cells.
* **Mapper: ABC `&nf`'s flow on the shared cut engine.** Cuts are
  enumerated once (`keep_cuts`, K = 6, C = 16, support minimised) and
  ranked as `Nf_CutCompareArea` (cuts without a match last, then unit area
  flow with the fanout estimate of both phases, unit depth, size); fanout
  estimates as `Mf_ManSetFlowRefs` (AND fanouts, XOR/MUX control
  discounted). Both phases of every choice class are mapped; a phase can
  be an inverter on the other phase; inputs have their negative phase as
  an inverter. Per phase the mapper keeps the best-delay (D) and the
  best-area-flow (A) implementation; when a candidate is evaluated, each
  leaf contributes its A if that meets the node's required time through
  this variant, its D otherwise (`Nf_ManCutMatchOne`). Rounds: one delay
  round, area-flow rounds under required times (the cover takes A where
  it meets the required time, D otherwise; fanout estimates blended with
  the cover's references, `Nf_ManSetMapRefs`), exact-area rounds that
  dereference each used phase in reverse topological order and take the
  variant with the smallest exact area of its fanout-free cone that meets
  the required time (`Nf_ManComputeMappingEla`). The global required time
  is the delay of the delay round (or a target, or a relaxation of it);
  area-only mode drops required times. Default rounds: 1 + 6 + 2 (ABC:
  1 + 3 + 2); more flow rounds kept reducing area at little cost.
* **Choices.** The cut engine merges the cuts of all members of a choice
  class (with the member's phase) and its leaves are class nodes, so the
  mapper works on classes without further change; outputs read
  `class_lit`.
* **Result.** `CellNetlist`: instances in topological order with fanins
  as signals (constant, input, instance); `to_aig` rebuilds it from the
  cell expressions for `eda_verify::cec`; `to_blif` writes a mapped BLIF
  (`.gate`) that ABC reads after `read_genlib` (buffers or constant cells
  are added for outputs that repeat a signal, are inputs or constants, and
  counted); `read_mapped_blif` reads it back; `to_netlist` exports to
  `eda_ir::netlist::Netlist`.
* **Determinism and structure.** One thread; per-node state is SoA over
  literal indices `2·node + phase`; traversals (reference counting,
  derivation) are iterative with explicit stacks; the matching loops
  allocate nothing. Results depend only on the graph, the library and the
  options (tested).

**Measurements** (15 EPFL designs, `tests/data/cells.genlib`, 37 cells,
fanout delays zero so that ABC's `print_stats` uses the same
load-independent model; ABC `ff1075f`; every result CEC-proven by
`eda_verify::cec` and by ABC `cec`; ABC's own evaluation of our BLIF
reproduces our delay and, up to the buffers below, our area). Counting convention: our area is the area of the cells of the `CellNetlist`; the mapped BLIF adds a buffer for each output that is an input or repeats another output's driver (and a constant cell for constant outputs), so ABC's `print_stats` of our BLIF is larger by exactly those cells: on the 15 designs 124,482.0 instead of 124,459.5 (i2c +21.0, square +1.5; delay identical, all others equal).
Totals over the 15 designs:

| flow | area | delay |
|---|---:|---:|
| ABC `&nf` | 119,474.0 | 1,387.20 |
| ABC `&nf -p` (all pin permutations) | 126,313.5 | 1,364.80 |
| ABC `map` | 124,243.0 | 1,366.50 |
| ABC `amap` | 107,328.0 | 2,358.40 |
| ABC `map` with `super -I 5 -L 2` supergates | 141,298.0 | 975.40 |
| ours, default (delay-optimal, all pin permutations) | 124,459.5 | 1,364.80 |
| ours, delay relaxed 1.6 % | 118,668.0 | 1,384.70 |
| ours, without pin permutations (as `&nf`) | 117,745.0 | 1,418.00 |
| ours, area only (no required times; ABC `amap` 107,328.0 / 2,358.40) | 100,729.0 | 1,942.40 |
| ours, supergates | 123,740.5 | 1,206.50 |
| ours, supergates, delay relaxed 5 % | 115,586.5 | 1,264.20 |
| ours, supergates, delay relaxed 14 % | 108,376.0 | 1,366.70 |

Ours dominates `&nf -p` (same matches) at its delay; against default
`&nf` (which keeps one pin assignment per gate and therefore trades 1.6 %
delay for area) the default is 4.2 % larger and 1.6 % faster, and with
the delay relaxed to `&nf`'s level both area and delay are below `&nf`.
With supergates the mapper is 13 % faster than `&nf` at 3.6 % more area,
or below `&nf` in both by a wide margin when relaxed. Area-only mapping is
below `amap` in both (−6.1 % area, −17.6 % delay). ABC's `map` with its
own, much larger supergate library is faster still (975 vs 1,207) at 14 %
more area than ours with supergates; our supergate generator keeps far
fewer supergates (383 vs a 25 MB `.super` file). Mapping time:
1.3 s for the 15 designs without supergates, 5.6 s with them.

**Liberty.** A Liberty adapter (after track B's `eda-liberty`, milestone
B1) builds `cell::Library` from `eda_liberty::Library`: every
combinational, single-output, non-`dont_use` cell with at most six inputs;
`Cell::expr` from the pin's `function` (`BoolExpr` → `ExprOp` program in
pin order), area in µm²; per input pin the load from `capacitance` and the
pin-to-pin delay from the NLDM tables of the timing arc to the output at a
nominal input slew and output load, as ABC's `read_lib` / `Abc_SclDeriveGenlib`
derives a genlib-like library (`max(cell_rise, cell_fall)` at the
library's default slew and a load of a few typical input capacitances;
`rise_block`/`fall_block` from the two tables, fanout delays from the
table slopes if a load-dependent model is wanted later). Gate sizing and
buffering need the full NLDM model and an STA; they come after A3.

**Consequences.** The mapper is ABC-compatible in input (genlib) and output
(mapped BLIF), and its numbers can be checked by ABC itself. The genlib
delay model is load-independent; load-dependent delays and slews wait for
Liberty and an STA. Supergates are an option of the matcher (the caller
builds them), not of the mapper. Mapping is single-threaded.
