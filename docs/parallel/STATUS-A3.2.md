# A3.2 status: priority cuts and LUT mapping

* Branch: `claude/a3-2-lut-map` (from `888c35e`)
* Contract: `docs/parallel/A3-PLAN.md` §3 and §5 (A3.2)
* Owns: `crates/eda-map/src/cuts*`, `src/lut*`, `examples/epfl_lut.rs`,
  `tests/lut*.rs`, `benches/lut*.rs`, this file, `HANDOFF-A3.2.md`,
  ADR-019.

## Milestones

| Milestone | Content | State |
|---|---|---|
| A3.2a | `eda_map::cuts`: choice-aware priority cuts | **done** |
| A3.2b | `eda_map::lut`: delay mapping, area flow, exact area, `LutNetwork` | — |
| A3.2c | choices (`dch` output), soundness tests | — |
| A3.2d | `examples/epfl_lut.rs` vs ABC, criterion bench | — |
| A3.2e | ADR-019, `HANDOFF-A3.2.md` | — |

## Public API

### `eda_map::cuts` (A3.2a; re-exported at the crate root)

```rust
pub const MAX_CUT_LEAVES: usize = 6;
pub enum CutError { InvalidParams(String), Cancelled }          // MapError::Cuts(#[from] CutError)
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub struct Cut;   // ≤ 6 leaves (class nodes, increasing), u64 truth (leaf i = var i, replicated), 64-bit signature
impl Cut {
    pub fn trivial(n: AigNode) -> Cut;                         // {n}, truth x0; CONST0: no leaves, truth 0
    pub fn new(leaves: &[AigNode], truth: u64) -> Option<Cut>; // validated (sorted, ≤ 6, replicated truth)
    pub fn leaves(&self) -> &[AigNode];  pub fn size(&self) -> usize;
    pub fn signature(&self) -> u64;      pub fn truth(&self) -> u64;
    pub fn is_trivial(&self) -> bool;    pub fn position(&self, n: AigNode) -> Option<usize>;
    pub fn is_subset_of(&self, other: &Cut) -> bool;
}
#[non_exhaustive] pub struct CutParams {
    pub max_leaves: usize,       // K, 1..=6, default 6
    pub max_cuts: usize,         // C, 1..=1024, default 8 (non-trivial cuts per class)
    pub minimize_support: bool,  // drop leaves the function ignores (ABC if -m), default true
    pub keep_cuts: bool,         // keep every class's cut set after a pass (default false: recycled)
}
impl CutParams { pub fn new(k: usize, c: usize) -> Self; pub fn validate(&self) -> Result<(), CutError>; }
pub trait CutRanking {                                         // the mapper's side of one pass
    type Cost: Copy;
    fn begin(&mut self, class: AigNode) -> Option<Cut> { None }  // e.g. previous pass's best cut (ABC fPreserve)
    fn evaluate(&mut self, class: AigNode, cut: &Cut) -> Option<Self::Cost>;   // None = reject
    fn compare(&self, a: &Self::Cost, b: &Self::Cost) -> Ordering;            // Less = better; ties keep first
    fn finish(&mut self, class: AigNode, cuts: &[Cut], costs: &[Self::Cost]); // final set, best first
    fn cancelled(&mut self) -> bool { false }                  // polled every 1024 classes
}
pub struct CutStats { pub classes: usize, pub merged: u64, pub evaluated: u64, pub stored: u64, pub peak_slots: usize }
pub struct CutEngine;
impl CutEngine {
    pub fn new(aig: &Aig, params: CutParams) -> Result<CutEngine, MapError>;  // class order, members, readers
    pub fn run<R: CutRanking>(&mut self, ranking: &mut R) -> Result<CutStats, MapError>; // one pass
    pub fn order(&self) -> &[AigNode];                          // classes, topological (crate::class_order)
    pub fn members(&self, i: usize) -> impl Iterator<Item = (AigNode, bool, AigLit, AigLit)>; // (member, phase, f0, f1): repr ≡ member ^ phase, fanins as class literals
    pub fn cuts(&self, class: AigNode) -> &[Cut];               // after a pass, with keep_cuts only
    pub fn params(&self) -> &CutParams;  pub fn stats(&self) -> CutStats;  pub fn num_nodes(&self) -> usize;
}
```

Semantics. A pass visits the classes in `order()`. For each class: `begin`
may return a seed cut (evaluated first); then every pair of cuts of the
two fanin classes of every member (stored cuts plus the implicit trivial
cut, fanin-0 cut major) is merged if it has ≤ K leaves and no cut already
in the set is a subset of it; its truth table is composed (fanin phases,
then the member's phase, so it is always the function of the
representative), minimized if asked, evaluated, and inserted in sorted
order (removing the cuts it dominates, keeping ≤ C). `finish` gets the
final set. Leaves are class nodes; the trivial cut of every class is
implicit and never passed to `evaluate`. Truth tables are composed, as
ABC's, so they may differ from the cone function on leaf assignments no
input produces. Deterministic: depends only on the graph, the parameters
and the ranking.

For a cell mapper (A3.3): use `keep_cuts: true` to enumerate once and
match afterwards (`cuts(class)`), or match inside `evaluate`/`finish`
during the pass; the class's negative phase is `!cut.truth()`.

## Requests

* To the user/coordinator: building ABC in the scratchpad (`git clone`
  of berkeley-abc/abc + `make`) was refused by this session's permission
  classifier; it is needed for A3.2d (ABC on our synthesized output,
  BLIF cross-checks). Until then the plan's §4 baselines are used.

## Progress log

* Started from `888c35e`; read the plan, HANDOFF, `eda-map` base,
  `eda_ir::{cuts, tt}` and the choice API of `Aig`.
* A3.2a: `eda_map::cuts` pushed. Tests: unit tests (cone functions,
  minimization, members' phases, recycling vs `keep_cuts`, cancellation)
  and a proptest on random AIGs with and without `dch` choices (every cut
  function checked by exhaustive simulation against the class, sizes,
  leaves are class nodes, no dominated cut, deterministic across passes
  and engines).
* `ci/local.sh`: fmt, clippy, test, doc, fuzz build pass; msrv, deny and
  vet are not installed in this container (installing 1.88 now).
