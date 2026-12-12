# ADR-013 — Verification engines and certificates

**Decision.**
* **CEC** uses one joint AIG over shared CIs (strash merges identical logic
  before any SAT call), SAT sweeping in topological order on a freshly
  rebuilt graph, simulation-based candidate classes refined by each
  counterexample plus 63 distance-1 neighbours, per-query conflict limits,
  and a final check of compared points. Every counterexample is re-simulated
  on both designs before it is reported (`VerifyError::Internal` otherwise).
* **SEC** builds a product machine and runs a portfolio: BMC (shallow bugs),
  k-induction with lazy simple-path constraints, IC3/PDR.
* **PDR** uses one incremental solver with activation literals per frame
  (delta encoding), ternary-simulation lifting, core-based + literal-dropping
  generalisation, obligation re-queuing and lemma propagation. Safe results
  carry an inductive invariant that `check_invariant` validates with three
  SAT calls; unsafe results carry a `Trace` that `Trace::violates` replays.
* Latch enables/resets are lowered (async treated as sync, cycle-based
  semantics) before model checking; traces replay on the original design.
* CDC/RDC is structural (no formal metastability model) and reports
  synchronised, single-flop and combinational crossings, reconvergence, and
  reset-domain crossings.

**Consequences.** No engine's answer is trusted without an independently
checkable artefact in tests; cross-checks against explicit-state search on
random circuits guard all three model-checking engines.
