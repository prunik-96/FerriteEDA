# ADR-011 — External solvers behind `SatBackend`

**Decision.** All clients use the IPASIR-shaped `SatBackend` trait
(`new_var`, `add_clause`, `solve_with`, `value`, `failed`, `freeze`,
`set_conflict_limit`).
* **CaDiCaL**: feature `cadical` (crate `cadical` 0.1.16, vendored C++,
  static link). Tested for agreement with the own solver and as a CEC
  backend (`eda_verify::cec_with`).
* **Kissat**: not integrated. Kissat has no incremental interface
  (no assumptions/IPASIR), which every verification client needs; it would
  only serve one-shot `solve` and is not worth an FFI surface now.
* **Bitwuzla** (SMT, bit-vectors): belongs to word-level verification and
  synthesis (`eda-verify` word-level engines, `eda-synth` datapath), planned
  for stage 3+, behind its own `SmtBackend` trait rather than `SatBackend`.

**Consequences.** Choosing a backend is a type parameter; the default build
has no C/C++ dependency.
