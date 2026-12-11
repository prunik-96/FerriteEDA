# Track A status

* Branch: `claude/affectionate-allen-jp861e`
* Plan: `docs/parallel-plan.md` §4
* Finished milestones: chat 1 (stages 0–2); `docs/parallel-plan.md`
  written; **A1 `eda-egraph`**.
* `eda-egraph` is now owned by track C (quality and speed,
  `docs/parallel-plan.md` §5); track A uses it only through its API.
* Next: A2 `eda-synth` (in progress: A2.1 done — framework, scripts,
  balance; next A2.2, the NPN-4 structure library in `eda_ir::npn`).
* Requests to B: deliver `eda-liberty` exactly per `docs/parallel-plan.md`
  §2 at milestone B1, then mark "B1 ready" in `docs/parallel/STATUS-B.md`.

## A1 — `eda-egraph` (done)

Equality saturation (egg 0.11, `deterministic`) over AIG windows: windows
with an interior and shared nodes (≤ 8 leaves, ≤ 32 nodes), truth-table
e-class analysis that rejects unsound merges and merges equal functions,
Boolean and majority rule sets (each rule checked to be a tautology),
depth/area extraction (Knuth/Dijkstra), candidates ranked by exact cost
models, every chosen window checked by exhaustive simulation (and SAT CEC
on request), splicing with an exact in-graph gain check, `to_choices` for
mapping. Decisions and measurements: ADR-016. EPFL subset with defaults:
87,785 → 83,413 ANDs (−4.98 %) in 4.9 s, all results CEC-proven; ABC
`strash; rewrite`: 84,646 (−3.58 %) in 1.0 s (table in `README.md`).

Public API added since `HANDOFF.md` (full signatures in
`docs/api-contracts.md`, section eda-egraph):

* `eda-egraph`: `optimize`, `to_choices`, `windows`, `Window`,
  `WindowOptions`, `EgraphOptions`, `SaturationLimits`, `EgraphReport`,
  `EgraphError`, `CostModel`, `Candidate`, `Metrics`, `AreaCost`,
  `DepthThenArea`, `AreaKeepDepth`, `RuleSet`, `RuleSpec`, `BOOLEAN_RULES`,
  `MAJORITY_RULES`, `BoolRewrite`, `rules::build`, `BoolLang`, `Leaf`,
  `Signal`, `ParseLeafError`, `TtAnalysis`, `MAX_LEAVES`.
* `eda-ir` (frozen crate, track A change): `Aig::in_choice_tfi`.
  `Aig::add_choice` now also refuses an alternative that would make choice
  classes cyclic (fanins followed through classes, both directions), and
  `Aig::check` verifies acyclicity with each class taken as one node.
  A replacement can still make classes cyclic; clear choices before
  restructuring a graph that has them (documented on `Aig::replace`).

## A2 — `eda-synth` (in progress)

A2.1 (done): pass trait and registry with append-only `PassId`, ABC script
syntax (`parse_script`, `Step` round-trips), `PassCtx` with seed, time and
conflict budget, cancellation, per-pass `PhaseStats` and `VerifyMode`
(random simulation by default, SAT CEC on request); balance `b` / `b -l`
after ABC `Dar_ManBalance`. EPFL subset: 87,785 → 85,744 ANDs (−2.32 %)
in 0.03 s, all CEC-proven; ABC `strash; balance`: 87,081 from its own
strash (`--example epfl_synth`).

Public API added: see `docs/api-contracts.md`, section eda-synth.
`eda-ir` (frozen crate, track A change): `Aig::map_sinks` (moves every
sink to a new literal, then removes dangling logic).

For A2/A3: `optimize(&aig, &EgraphOptions::default(), &AreaKeepDepth)` is
the e-graph rewriting pass; `to_choices` produces choice classes for
choice-aware mapping; the choice invariant mappers may rely on is the one
`Aig::check` verifies.
