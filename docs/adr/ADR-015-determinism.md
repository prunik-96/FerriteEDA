# ADR-015 — Determinism

**Decision.** Same input + same seed ⇒ bit-identical output, independent of
thread count:
* Fx hashing everywhere (not randomly seeded); hash-map iteration order
  never reaches outputs (sorted first).
* `DetRng` (xoshiro256**) with `fork(stream)` gives every CI / worker its own
  stream (`Patterns::random` is independent of the number of CIs).
* Parallel reductions use fixed chunking and pairwise summation
  (`eda_core::par`), never "whoever finishes first".
* Solver heuristics are deterministic (seeded random decisions only when
  enabled).
