# ADR-004 — Structural hashing with two-level rewriting; `replace` semantics

**Decision.**
* `Aig::and` canonicalises fanins, applies one-level rules (`a∧0`, `a∧1`,
  `a∧a`, `a∧¬a`), then — unless `StrashConfig::two_level` is off — the
  Brummayer–Biere two-level optimisation rules (contradiction, idempotence,
  subsumption, resolution, asymmetric substitution; Brummayer & Biere,
  "Local two-level and-inverter graph minimization without blowup", 2006),
  then looks up an `FxHashMap<u64, AigNode>` keyed by the packed fanin pair.
* Levels are kept exact for every node (raised along fanouts on replace).
* `replace(old, new)` redirects all fanouts of `old` with a worklist; nodes
  whose fanins change are re-hashed and may merge with existing nodes,
  cascading. Nodes being rebuilt are marked `Pending` so no hash lookup can
  return them; dead nodes are freed only after the cascade. Cycles (new in
  the TFO of old) are rejected up front with a level-pruned TFI search.

**Consequences.** Rewriting never needs a separate "re-strash" pass; random
rewriting for tests must disable two-level rules (`StrashConfig { two_level:
false }`) or they undo the rewrites. Two-level rules can leave dangling
nodes after `compact`, which therefore repeats until clean.
