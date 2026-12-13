# ADR-003 — AIG literal encoding and node numbering

**Decision.** `AigLit = 2·node + complement` (AIGER convention); node 0 is
constant false, so `AigLit::FALSE = 0`, `TRUE = 1`. `MAX_NODE = 2³¹ − 2`.
Complement is free (`!lit`), so the graph has only AND nodes; inputs and
latch outputs are leaf kinds. `Aig::compact` renumbers nodes in DFS order
from the sinks so indices become topological (inputs, then latches, then
ANDs) and returns a `Remap` (composed across internal re-compactions).

**Rationale.** Matches AIGER and ABC exactly (zero-cost I/O), keeps
literals in one `u32`, makes canonical ordering of AND fanins
(`fanin0 < fanin1` on raw literals) trivial for hashing.
