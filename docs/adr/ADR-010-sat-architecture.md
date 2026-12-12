# ADR-010 — CDCL solver architecture and proof logging

**Decision.** `eda-sat` is an own CDCL solver in safe Rust:
* Clause arena `Vec<Lit>` with headers (size, flags/LBD/tier, activity);
  holes compacted when > ¼ wasted. Watches carry a blocker; binary clauses
  are flagged and never touch the arena during propagation.
* 1-UIP learning + recursive minimisation; LBD; three tiers (core ≤ 2 kept,
  tier-2 ≤ 6 kept while used, local halved by activity every
  2000 + 300·k conflicts).
* Heuristics: EVSIDS (default), LRB, CHB; phase saving. Restarts: Glucose
  EMA with blocking (default), Luby, hybrid stable/focused.
* Inprocessing at level 0 after restarts (first round before the first
  search): root strengthening, subsumption + self-subsuming resolution and
  bounded variable elimination on **detached** watches (simplest correct way
  to shorten clauses in place), then vivification of tier-1/2 learnt
  clauses with ordinary propagation.
* Elimination keeps all removed clauses on an extension stack (pivot first).
  Models are extended in reverse; a clause or assumption mentioning an
  eliminated variable *reactivates* it (and transitively the variables of its
  stored clauses), re-adding clauses latest-first so each is RAT on its
  pivot. Frozen variables (and assumption variables during a call) are never
  eliminated.
* DRAT proofs (text/binary). Root units derived by propagation are logged
  before their reasons can be deleted. An independent forward RUP/RAT
  checker in the crate validates proofs in tests; `drat-trim` re-checks them
  in CI.

**Consequences / limits.** DRAT refutations are complete for single `solve`
calls; proofs across reactivation are RAT-valid by construction but proofs
under assumptions certify only the formula-level part (as in other
incremental solvers). XOR-heavy formulas are exponential without Gaussian
elimination (documented in `generate::xor_chain_miter`); adding it is a
candidate for a later stage.
