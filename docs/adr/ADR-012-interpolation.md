# ADR-012 — Craig interpolation deferred until resolution proofs exist

**Context.** Interpolation-based model checking (McMillan, CAV 2003) and
interpolant-based synthesis need a resolution proof of `A ∧ B ⊨ ⊥`. DRAT is
not enough: RAT steps and deletion-based reasoning have no direct
interpolation system; LRAT/TraceCheck-style antecedent logging is needed.

**Decision.** Not implemented in stage 2. Interface to implement next
(stage 3, together with LRAT logging in the solver):

```rust
/// Clause partition for interpolation.
pub enum Part { A, B }
pub trait InterpolatingBackend: SatBackend {
    /// Adds a clause belonging to partition `part`.
    fn add_clause_in(&mut self, part: Part, lits: &[Lit]) -> bool;
    /// After `Unsat`: an interpolant over the shared variables as an AIG
    /// (McMillan's system), with `shared[i]` mapped to input `i`.
    fn interpolant(&self, shared: &[Var]) -> Result<eda_ir::Aig, InterpolationError>;
}
```
Implementation plan: antecedent IDs per learnt clause (LRAT chain), proof
trimming from the empty clause, McMillan/Pudlák labelling, AIG construction
with structural hashing. The PDR engine already covers unbounded proofs, so
nothing in stage 2 depends on interpolation.
