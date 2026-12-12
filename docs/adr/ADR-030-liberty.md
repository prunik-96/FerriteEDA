# ADR-030 — eda-liberty: hand-written Liberty reader with a normalised semantic model

**Context.** Milestone B1 (`docs/parallel-plan.md` §3) needs a Liberty
reader so that track A can map onto sky130_fd_sc_hd (428 cells, 12.8 MB
text) with NLDM delays. §2 fixes the minimum API. The reader must not
panic on any input, must not recurse over the input's nesting, must
report errors with spans, and should parse the full sky130 hd file in
≤ 0.3 s (ABC `read_lib`: 0.13 s). No third-party parser dependency.

**Decision.**

* **Two layers.** (1) `syntax`: a byte-table lexer (words, strings,
  punctuation; `/* */` and `//` comments; `\` + line break as
  continuation) and an iterative parser for the generic grammar
  `group := name (args) { statements }`, `simple := name : value ;?`,
  `complex := name (args) ;?`. The tree is flat (SoA): values, attributes,
  groups and child lists in four `Vec`s, each group's items contiguous
  (items of open groups wait on temporary stacks and are moved when the
  group closes), no string copies (all `Range`s into the text). (2)
  `semantic`: loops over the fixed nesting library → cell → pin →
  timing/internal_power → table and builds the model, so neither layer
  recurses over input depth. Crate-private syntax tree (not frozen API).
* **Units normalised at parse time** to `eda_core::units`: `time_unit`
  (fs…s) → ps, `capacitive_load_unit (n, ff|pf|nf|uf)` → fF,
  `leakage_power_unit` (fW…W) → mW, `voltage_unit` → V; current and
  resistance units are validated and recorded. Internal-power tables are
  energies, scaled by voltage unit² × capacitance unit to fJ. Area as
  written (µm² in sky130). Defaults when an attribute is absent: 1 ns,
  1 pF, 1 µW, 1 V, 1 mA, 1 kΩ. Unknown units → `LibertyError::Unit`.
  `Library::units` records the factors.
* **Pins.** `pin (A, B)` declares several pins; `pg_pin` and the pins of
  `test_cell` groups are not pins. Inputs first in declaration order, then
  the other pins in declaration order (so function variable `i` = input
  `i`). Missing capacitance → `default_{input,output,inout}_pin_cap`;
  missing output `max_transition` → `default_max_transition`.
* **Expressions.** Shunting-yard parser with explicit stacks, operators
  `'` (postfix) and `!` (prefix) invert, `^` XOR, `&`/`*`/space AND,
  `|`/`+` OR, constants `0`/`1`; precedence as the Liberty Reference
  Manual states it — inversion, then XOR, then AND, then OR (the same as
  OpenSTA's `LibertyExprParse.yy`). **This differs from genlib**, where
  AND binds tighter than XOR (`eda_map::cell::read_genlib`); sky130's
  functions are fully parenthesised, so the two agree there. Double
  negations and parentheses are folded; n-ary AND/OR/XOR are flattened.
  Tree height is limited to `MAX_EXPR_DEPTH` = 256 (error beyond), which
  keeps the derived recursive `Clone`/`Drop`/`PartialEq` of `BoolExpr`
  shallow on adversarial input; evaluation, truth tables, support and
  printing are iterative.
* **Variables.** `Pin::function` (§2) is `Some` only when the function
  reads input pins only (variables = input indices). All other cell
  expressions use *cell variables*: `i < pins.len()` = `pins[i]`,
  `pins.len() + k` = `Cell::state_vars[k]`. A state group `ff (IQ, IQ_N)`
  adds one state variable `IQ`; `IQ_N` resolves to `Not(IQ)`.
* **Additions to §2** (all names and meanings of §2 kept):
  * `Library`: `units: LibraryUnits`, `default_max_transition`,
    `name_map()`; `Library::cell` is a linear scan (the `cells` field is
    public and editable, so no index can go stale).
  * `Cell`: `state_vars`, `leakage_states` (`leakage_power` groups with
    `when`), `footprint`, `clock_gating`; methods `num_inputs`, `pin`,
    `outputs`, `is_tri_state`, `is_combinational`.
  * `Pin`: `state_function` (outputs reading state, e.g.
    `function : "IQ"`, or the Liberty `state_function` attribute),
    `three_state`, `rise_capacitance`, `fall_capacitance`,
    `max_transition`, `is_clock`, `internal_power`.
  * `TimingArc`: `rise_constraint`, `fall_constraint`,
    `related_output_pin`, `when`. `related_pin : "A B"` gives one arc per
    pin. A missing `timing_sense` is derived from the function's
    unateness in the related pin (non-unate without a combinational
    function). `TimingType` lists every `timing_type` of the reference
    manual; `is_delay()` separates delay from constraint arcs.
  * `Sequential`: `kind` (`FlipFlop` | `Latch` | `Statetable`), `state`,
    `inverted_output_pin`, `next_state` (`next_state`/`data_in`),
    `clocked_on` (`clocked_on`/`enable`), `clear`, `preset`,
    `clear_preset_var1/2`, `statetable` (raw text of clock-gate
    tables). The §2 summary fields: `clock_pin`/`edge` from the literal
    of `clocked_on`/`enable` (latch: `Rising` = transparent while high);
    `data_pin` = the pin with `nextstate_type : data`, else the literal of
    `next_state`, else the first input in its support (so scan/enable
    flops such as `(D&DE) | (IQ&!DE)` report `D`); `output_pin` = the
    output whose function is the state; `reset`/`set` when
    `clear`/`preset` is a literal. Clock gates (`statetable` +
    `clock_gate_*_pin`): clock, enable and gated-clock pins.
  * `Lut`: `variables: [TableVariable; 2]`, `interpolate(x1, x2)`,
    `lookup_constraint(related, constrained)`, `scalar(v)`.
    Normalisation: `index_1` is always the related-pin transition;
    `index_2` the output load, or in constraint tables the
    constrained-pin transition. Templates whose `variable_1` is the load
    are transposed. 1-D tables leave the other index empty; scalar tables
    (`scalar` template) have both empty. Indices must be strictly
    increasing; values count must match. `lookup` is bilinear inside,
    linear extrapolation from the boundary segment outside, written as
    `(1−t)·a + t·b` so that grid points are reproduced exactly.
  * `InternalPower` tables are included (cheap: the same table reader);
    power tables with three variables or unknown variables are skipped,
    such timing tables are `Unsupported` errors.
  * `BoolExpr`: `parse`, `eval`, `try_truth_table`, `support`, `depth`,
    `as_literal`, `to_liberty`, `Display`. `truth_table(n)` panics only
    for `n > 16` (the `TruthTable` limit; caller error, not input data);
    variables `≥ n` read as 0.
  * `LibertyError`: `Syntax`, `UnexpectedEof`, `Unit`, `UnknownPin`,
    `Expression`, `Number`, `Semantic`, `Unsupported`, `TooLarge`; each
    (except `TooLarge`) carries a `Span`; `span()`, `code()`,
    `to_diagnostic(file)` (as `IrError`).
* **`Library::combinational()`**: not `dont_use`, no state group,
  exactly one `Output` and no `Inout` pin, the output has `function` and
  no `three_state`. Constant cells with one output qualify; multi-output
  cells (`fa`, `ha`, `conb`) do not.
* **Not modelled** (explicit `Unsupported` errors, not silent): bus and
  bundle pins, `ff_bank`/`latch_bank`, more than one state group per
  cell, three-dimensional timing tables, more than one top-level group.
  CCS/ECSM groups, wire-load models, operating conditions and
  user-defined attributes are parsed and ignored.

**Measurements** (sky130_fd_sc_hd tt 025C 1v80 from OpenROAD-flow-scripts
`122fe36e`, 4 vCPU Xeon 2.3 GHz): all 428 cells parse in 38.9 ms
(lexing + parsing + semantic layer, release; ABC `read_lib` 0.13 s);
cell counts against ABC in `docs/parallel/STATUS-B.md`.

**Consequences.** Track A's sky130 adapter reads `combinational()` cells,
`Pin::function`, input capacitances and the NLDM tables with
`Lut::lookup(slew, load)` in ps × fF. Sequential cells are available
with full expressions for later stages. Supporting bus pins or banks
means extending the semantic layer only; the syntax layer already
accepts them.
