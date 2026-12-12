# ADR-009 — In-house incremental query engine

**Context.** Incremental re-computation across flow steps (an ECO touches a
few nets; timing/power re-use the rest) is a core requirement. `salsa` is
powerful but macro-heavy, changes API often and stores data behind
interior mutability.

**Decision.** `eda-query` implements the red-green algorithm (Matsakis et
al., rustc/salsa): inputs carry the revision of their last change; derived
queries memoise value + dependency list + `verified_at` + `changed_at`.
Re-validation walks dependencies (deep verification) and re-executes only
when one changed; equal results keep the old `changed_at` (**early
cutoff**). Cycles are detected with an active-query stack and reported as
`QueryError::Cycle`; cancellation is cooperative (`CancellationToken`).
Typed queries are `Query`/`InputQuery` traits; storage is type-erased per
query (`Box<dyn Any>`) without `RefCell`.

**Consequences.** Single-threaded evaluation per engine (parallel fan-out
happens inside queries with rayon). A property test checks incremental
results against from-scratch evaluation on random DAGs.
