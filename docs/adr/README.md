# Architecture Decision Records

| ADR | Title | Status |
|---|---|---|
| [001](ADR-001-workspace-members.md) | Only implemented crates are workspace members | Accepted |
| [002](ADR-002-data-layout.md) | SoA storage, typed `u32` indices, arenas, iterative traversals | Accepted |
| [003](ADR-003-aig-literals.md) | AIG literal encoding and node numbering | Accepted |
| [004](ADR-004-strash.md) | Structural hashing with two-level rewriting; `replace` semantics | Accepted |
| [005](ADR-005-choices.md) | Choice nodes as virtual-reference equivalence rings | Accepted |
| [006](ADR-006-simulation.md) | Block simulation by autovectorisation, not `std::simd` | Accepted |
| [007](ADR-007-lints.md) | Lint policy: clippy pedantic with a documented allow-list | Accepted |
| [008](ADR-008-toolchain-supply-chain.md) | Toolchain pinning, MSRV, supply chain (deny, vet, SBOM) | Accepted |
| [009](ADR-009-incremental-queries.md) | In-house incremental query engine | Accepted |
| [010](ADR-010-sat-architecture.md) | CDCL solver architecture and proof logging | Accepted |
| [011](ADR-011-external-solvers.md) | External solvers behind `SatBackend` (CaDiCaL now; Kissat, Bitwuzla later) | Accepted |
| [012](ADR-012-interpolation.md) | Craig interpolation deferred until resolution proofs exist | Accepted (deferred work) |
| [013](ADR-013-verification-engines.md) | Verification engines and certificates | Accepted |
| [014](ADR-014-telemetry.md) | `tracing` in libraries, subscribers only in binaries | Accepted |
| [015](ADR-015-determinism.md) | Determinism: Fx hashing, seeded RNG streams, fixed reductions | Accepted |
| [016](ADR-016-egraph.md) | eda-egraph: equality saturation on AIG windows with egg | Accepted |
| [017](ADR-017-synth.md) | eda-synth: pass framework, ABC scripts and DAG-aware passes | Accepted |
| [018](ADR-018-dch-speed.md) | `dch` at ABC speed: topological choice graph, reusable marks, own sweep | Accepted |
| [019](ADR-019-lut-mapping.md) | eda-map: choice-aware priority cuts ranked by the mapper; LUT mapping as ABC `if` with a portfolio branch | Accepted |
| [020](ADR-020-cell-mapping.md) | eda-map: standard-cell mapping with `&nf`-style matching, supergates and choices on the shared cut engine | Accepted |
| [021](ADR-021-liberty-mapping.md) | eda-map: Liberty libraries, NLDM-derived delays and NLDM timing | Accepted |
| [022](ADR-022-cell-area-recovery.md) | eda-map: cell-mapping area recovery from the area-flow cover | Accepted |
| [030](ADR-030-liberty.md) | eda-liberty: hand-written Liberty reader with a normalised semantic model | Accepted |
| [031](ADR-031-verilog-frontend.md) | eda-frontend: token-level preprocessor, explicit-stack parser, flat AST | Accepted |
