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
| A3.2b | `eda_map::lut`: delay mapping, area flow, exact area, `LutNetwork` | **done** |
| A3.2c | choices (`dch` output), soundness tests | **done** |
| A3.2d | `examples/epfl_lut.rs` vs ABC, criterion bench | **done** (ABC cross-check by the coordinator) |
| A3.2e | ADR-019, `HANDOFF-A3.2.md` | **done** |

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

### `eda_map::lut` (A3.2b; `LutError`, `LutMapping`, `LutNetwork`, `LutParams`, `LutStats` re-exported)

```rust
pub enum LutError { InvalidParams(String), Unsupported(String), Cancelled }   // MapError::Lut(#[from])
pub struct LutParams {            // Default = ABC `if -K 6`
    pub lut_size: usize,          // K, 2..=6 (6)
    pub cuts: usize,              // C (8)
    pub area_only: bool,          // ABC if -a (false)
    pub preprocess: bool,         // ABC fPreprocess: two extra delay passes (true)
    pub flow_passes: usize,       // area-flow passes (1)
    pub exact_passes: usize,      // exact-area passes (2)
    pub edge: bool,               // edge tie-break after area, ABC -e (false)
    pub portfolio: bool,          // second area-recovery branch (from the first delay mapping; area-only: from a delay pass), keep the smaller (true)
    pub relax_percent: u32,       // depth relaxation over the optimum (0)
    pub delay_target: Option<u32>,// depth target when above the optimum (None)
    pub minimize_support: bool,   // drop unused cut leaves (true)
    pub time_budget: Option<Duration>,
    pub cancel: eda_query::CancellationToken,
}
impl LutParams { pub fn new(k: usize) -> Self; }
pub fn map(aig: &Aig, params: &LutParams) -> Result<LutMapping, MapError>;
pub struct LutMapping { pub network: LutNetwork, pub stats: LutStats }
pub struct LutStats { pub passes: Vec<PassStats>, pub branch: usize, pub stopped: bool, pub target: Option<u32>, pub output_luts: usize, pub time: Duration }
pub struct PassStats { pub name: &'static str, pub branch: usize, pub luts: usize, pub depth: u32, pub time: Duration, pub cuts: CutStats }
pub enum Driver { Const0, Ci(u32), Lut(u32) }
pub struct Signal { pub driver: Driver, pub compl: bool }
pub struct Lut<'a> { pub fanins: &'a [Driver], pub truth: u64 }
pub struct LutLatch { pub next: Signal, pub init: LatchInit, pub name: Option<String> }
impl LutNetwork {
    pub fn num_luts(&self) -> usize;  pub fn num_inputs(&self) -> usize;  pub fn num_cis(&self) -> usize;
    pub fn lut(&self, i: usize) -> Lut<'_>;  pub fn luts(&self) -> impl ExactSizeIterator<Item = Lut<'_>>;
    pub fn num_edges(&self) -> usize;  pub fn outputs(&self) -> &[Signal];  pub fn latches(&self) -> &[LutLatch];
    pub fn size_histogram(&self) -> [usize; 7];  pub fn levels(&self) -> Vec<u32>;  pub fn depth(&self) -> u32;
    pub fn to_aig(&self) -> Aig;                       // ISOP per LUT, same interface and names
    pub fn check_equivalence(&self, aig: &Aig) -> Result<CecVerdict, MapError>;  // eda_verify::cec
    pub fn to_blif(&self) -> String;                   // .names / .latch, for ABC read_blif; cec
}
```

Complemented outputs are materialised: a LUT used only complemented takes
the complement; a LUT also used positively gets a complemented copy (same
level); a complemented input gets an inverter LUT. Outputs are therefore
never complemented except constants, and LUT counts include these LUTs.

## Results (A3.2b–d)

All numbers CEC-proven (`eda_verify::cec`), 4 vCPU container; ABC
numbers from the coordinator (ABC `ff1075f`). Time is our mapper only.
`cargo run --release -p eda-map --example epfl_lut`.

| setting | ours LUTs | ours Σdepth | ABC LUTs | ABC Σdepth | our time |
|---|---:|---:|---:|---:|---:|
| input vs `if -K 6` | **18,035** | 348 | 19,708 | 348 | 1.54 s (ABC 1.9 s incl. reading) |
| our `resyn2` vs ABC `resyn2; if -K 6` | **17,354** | **309** | 18,447 | 313 | 1.31 s |
| our `dch` vs ABC `dch; if -K 6` | **17,401** | **300** | 18,809 | 304 | 3.03 s |
| our `dch`, `-a` vs ABC `dch; if -K 6 -a` | **16,094** | **540** | 18,477 | 676 | 3.45 s |

Per-design gaps where ABC is better:
* input `priority` 230 vs 219 (same depth 31). ABC's `if -v` trace
  (from the coordinator) shows the same three delay passes as ours
  (268, 307, 290 LUTs); it then reaches flow 272, exact 221/219. Two
  defaults of ABC we do not use explain it: edge tie-breaking (`-e`,
  `LutParams::edge`: with it we reach exact 225/222, final 223) and
  expansion/reduction of the mapped cuts after every pass (the `E`
  lines, `If_ManImproveMapping`, 1–2 LUTs here). Edge tie-breaking is off
  by default because it costs 4 % overall (input total 18,829 against
  18,035: `multiplier` 5,904 vs 5,624, `square` 3,960 vs 3,458, `voter`
  2,361 vs 2,173), and adding it as a third portfolio branch would win 7
  LUTs in total.
* `resyn2` `cavlc` 131 vs 121, `i2c` 333 vs 322: synthesis, not mapping.
  ABC `if -K 6` on our `resyn2` graphs (coordinator, ABC counting):
  cavlc 132 vs ours 131, i2c 347 vs 348, priority 180 vs 178, max 797 vs
  777, so the mapping is at parity or better on identical graphs.
* `dch` `i2c` depth 4 vs 3, `max` 35 vs 34: the choices our `dch` offers
  (A3.1's work): with C = 16 or 32 cuts per class the depths stay 4 and
  35, so priority-cut pruning is not the cause; ABC `if` on our `dch`
  graph (choices dropped) gets the same depths (i2c 4, max 37).
* `dch` `router`: as ABC counts, 80 nodes against ABC `if` on our graph
  without choices 75. Our own mapping of that graph without choices is 48
  LUTs (+27 constant/PI outputs = 75); with the choices, area recovery
  ends at 53. The choices mislead area recovery here; ABC's own `dch; if`
  gives 92.
* ABC cross-check (coordinator, of 2b1eb11): `read_blif; cec` of all 60
  mappings equivalent; ABC `if` on the graphs we mapped: input 19,569 /
  348, resyn2 18,249 / 309 (mapping-only gap −7.8 % and −4.9 % at equal
  depth); dch without choices 18,221 / 302; area 18,106 / 664.
* Counting convention: our LUT counts include the LUTs added for
  complemented outputs (2 on the inputs) and exclude constant- and
  PI-driven outputs; ABC's `nd` counts those outputs too (+45 over the
  suite) and its own CO decoupling. Like for like: ours 18,035 vs ABC
  final-pass `Ar` 19,663, or ours as ABC counts it (18,080) vs ABC `nd`
  19,708.

Bench (`cargo bench -p eda-map --bench lut`): one delay-ranked cut pass on
a 32×32 array multiplier (9,792 ANDs) 13.7 ms (eda-ir's static
`enumerate_cuts` 14.6 ms, ABC `cut` 10 ms per HANDOFF); full default flow
130 ms; EPFL `multiplier` 550 ms.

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
* A3.2b/c: `eda_map::lut` (ABC `if` flow with a portfolio branch),
  `LutNetwork` (`to_aig`, `to_blif`, `check_equivalence`), tests:
  proptests (CEC on random AIGs with and without choices for K = 2..6,
  depth equal to FlowMap's optimum with all cuts, area recovery keeps the
  delay pass's depth, relaxation/target bounds, BLIF read back by eda-ir
  and CEC-checked, determinism), EPFL integration test (all 15 designs
  CEC, small designs after `dch` in delay and area mode, BLIF read back),
  `examples/epfl_lut.rs`, `benches/lut.rs`. MSRV 1.88 check passes.
* A3.2e: `docs/adr/ADR-019-lut-mapping.md` and
  `docs/parallel/HANDOFF-A3.2.md` (README tables, HANDOFF §3/§4/§5 lines,
  algorithms rows, api-contracts text, ADR registry row).
* Fix: the cut arena kept growing by one peak per pass (the free list was
  emptied instead of refilled between passes); now it is reused, tested
  by `arena_capacity()` staying equal across passes.
* Area-only mode gets a portfolio branch too: recovery from a
  delay-ranked first pass (priority input: 258 → 221 LUTs; EPFL after
  `dch`: 16,228/550 → 16,094/540, map time 1.8 → 3.5 s).
* `LutParams::edge` (ABC `-e`): edge flow and exact edges as the tie-break
  after area. Measured on and off (above); off by default.
* Final CEC-proven rerun at this commit; HANDOFF tables refreshed with the
  counting convention and the ABC cross-check.
