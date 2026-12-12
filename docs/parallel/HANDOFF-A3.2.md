# HANDOFF A3.2: texts for the shared documents

Ready to paste: priority cuts with choices and LUT mapping in `eda-map`
(branch `claude/a3-2-lut-map`). Status, gaps and the progress log are in
`docs/parallel/STATUS-A3.2.md`, decisions in `docs/adr/ADR-019-lut-mapping.md`.

Files of A3.2: `crates/eda-map/src/{cuts.rs, lut.rs, lut/network.rs}`,
`examples/epfl_lut.rs`, `tests/{lut_props.rs, lut_epfl.rs}`,
`benches/lut.rs`. Shared files touched (additions only):
`src/lib.rs` and `src/error.rs` (A3.2 blocks: `MapError::Cuts`,
`MapError::Lut`), `crates/eda-map/Cargo.toml` (`eda-core`, `eda-query`
as dependencies, `criterion` as a dev-dependency, `[[bench]] lut`),
`Cargo.lock`. No new third-party dependency.

## 1. README.md: benchmark section (after the eda-synth section)

### eda-map: LUT-6 mapping of the EPFL suite (`--example epfl_lut`)

Our mapper (`eda_map::lut::map`, defaults = ABC `if -K 6`: a delay pass,
ABC's two preprocessing delay passes, one area-flow and two exact-area
passes under required times, plus a portfolio branch of area recovery
from the first delay mapping) against ABC `ff1075f`. Every mapping of
ours is proven equivalent to the design with `eda_verify::cec`; ABC's
`read_blif; cec` agrees on all 60. The `resyn2` and `dch` tables compare
each tool after its own synthesis. Time is our mapper alone; ABC
`if -K 6` takes 1.9 s for the 15 designs, reading included. Bold: the
better value.

Counting convention: our LUTs include those added for complemented
outputs (2 on the inputs) and do not count outputs driven directly by a
constant or an input. ABC's `nd` counts those outputs too (+45 over the
suite). Like for like on the inputs: ours 18,035 against ABC's final-pass
area 19,663, or ours as ABC counts it (18,080) against ABC `nd` 19,708.

Input (`read; strash`), ours vs ABC `if -K 6`:

| Design | ANDs | choices | LUTs | depth | ABC LUTs | ABC depth |
|---|---:|---:|---:|---:|---:|---:|
| adder | 1 020 | 0 | 254 | 51 | 254 | 51 |
| arbiter | 11 839 | 0 | 2 722 | 18 | 2 722 | 18 |
| bar | 3 336 | 0 | 512 | 4 | 512 | 4 |
| cavlc | 693 | 0 | 122 | 4 | 122 | 4 |
| ctrl | 172 | 0 | **28** | 2 | 29 | 2 |
| dec | 304 | 0 | **272** | 2 | 287 | 2 |
| i2c | 1 342 | 0 | **349** | 4 | 365 | 4 |
| int2float | 260 | 0 | 49 | 3 | 49 | 3 |
| max | 2 865 | 0 | **807** | 56 | 842 | 56 |
| multiplier | 27 061 | 0 | **5 624** | 53 | 5 929 | 53 |
| priority | 978 | 0 | 230 | 31 | **219** | 31 |
| router | 257 | 0 | **65** | 11 | 91 | 11 |
| sin | 5 416 | 0 | **1 370** | 42 | 1 464 | 42 |
| square | 18 484 | 0 | **3 458** | 50 | 3 997 | 50 |
| voter | 13 758 | 0 | **2 173** | 17 | 2 826 | 17 |
| **total** | | | **18 035** | 348 | 19 708 | 348 |

Our mapping time: 1.60 s.


Our `resyn2` then our mapper, vs ABC `resyn2; if -K 6`:

| Design | ANDs | choices | LUTs | depth | ABC LUTs | ABC depth |
|---|---:|---:|---:|---:|---:|---:|
| adder | 1 019 | 0 | **254** | 51 | 257 | 51 |
| arbiter | 11 839 | 0 | 2 722 | 18 | 2 722 | 18 |
| bar | 3 141 | 0 | 512 | 4 | 512 | 4 |
| cavlc | 664 | 0 | 131 | 4 | **121** | 4 |
| ctrl | 106 | 0 | **28** | 2 | 29 | 2 |
| dec | 304 | 0 | **272** | 2 | 287 | 2 |
| i2c | 1 200 | 0 | 333 | 4 | **322** | 4 |
| int2float | 211 | 0 | **44** | 3 | 48 | 3 |
| max | 2 833 | 0 | 777 | **39** | 777 | 41 |
| multiplier | 24 429 | 0 | **5 675** | 53 | 5 917 | 53 |
| priority | 680 | 0 | **178** | 27 | 182 | 27 |
| router | 193 | 0 | **60** | 5 | 84 | 5 |
| sin | 5 053 | 0 | **1 448** | **35** | 1 454 | 36 |
| square | 16 551 | 0 | **3 476** | 50 | 3 950 | 50 |
| voter | 9 429 | 0 | **1 444** | **12** | 1 785 | 13 |
| **total** | | | **17 354** | **309** | 18 447 | 313 |

Our mapping time: 1.32 s.


Our `dch` then our mapper, vs ABC `dch; if -K 6`:

| Design | ANDs | choices | LUTs | depth | ABC LUTs | ABC depth |
|---|---:|---:|---:|---:|---:|---:|
| adder | 1 400 | 127 | **254** | 51 | 273 | 51 |
| arbiter | 11 897 | 18 | 2 722 | 18 | 2 722 | 18 |
| bar | 8 504 | 3 747 | 512 | 4 | 512 | 4 |
| cavlc | 1 396 | 332 | 117 | 4 | **116** | 4 |
| ctrl | 252 | 63 | **28** | 2 | 29 | 2 |
| dec | 304 | 0 | **272** | 2 | 287 | 2 |
| i2c | 2 449 | 655 | **327** | 4 | 340 | **3** |
| int2float | 454 | 91 | **44** | 3 | 47 | 3 |
| max | 7 202 | 3 275 | **809** | 35 | 820 | **34** |
| multiplier | 68 605 | 39 920 | **5 712** | 53 | 6 092 | 53 |
| priority | 1 738 | 461 | **162** | **22** | 184 | 27 |
| router | 542 | 64 | **53** | **5** | 92 | 6 |
| sin | 14 706 | 7 193 | **1 430** | 35 | 1 481 | 35 |
| square | 32 665 | 11 254 | **3 512** | 50 | 4 287 | 50 |
| voter | 25 422 | 8 552 | **1 447** | 12 | 1 527 | 12 |
| **total** | | | **17 401** | **300** | 18 809 | 304 |

Our mapping time: 3.06 s.


Our `dch` then our mapper with `area_only`, vs ABC `dch; if -K 6 -a`:

| Design | ANDs | choices | LUTs | depth | ABC LUTs | ABC depth |
|---|---:|---:|---:|---:|---:|---:|
| adder | 1 400 | 127 | **192** | **64** | 252 | 124 |
| arbiter | 11 897 | 18 | **2 594** | **19** | 2 599 | 20 |
| bar | 8 504 | 3 747 | 512 | 4 | 512 | 4 |
| cavlc | 1 396 | 332 | **113** | 7 | 117 | 7 |
| ctrl | 252 | 63 | **28** | 2 | 29 | 2 |
| dec | 304 | 0 | **272** | 2 | 287 | 2 |
| i2c | 2 449 | 655 | 322 | **7** | **305** | 8 |
| int2float | 454 | 91 | **41** | **4** | 45 | 5 |
| max | 7 202 | 3 275 | **695** | 124 | 703 | **105** |
| multiplier | 68 605 | 39 920 | **4 816** | **114** | 5 719 | 126 |
| priority | 1 738 | 461 | **164** | **22** | 182 | 40 |
| router | 542 | 64 | **47** | **8** | 77 | 15 |
| sin | 14 706 | 7 193 | **1 295** | **68** | 1 436 | 75 |
| square | 32 665 | 11 254 | **3 441** | **80** | 4 372 | 123 |
| voter | 25 422 | 8 552 | **1 562** | **15** | 1 842 | 20 |
| **total** | | | **16 094** | **540** | 18 477 | 676 |

Our mapping time: 3.43 s.

Mapping alone, on identical graphs (ABC `if -K 6` run on the graphs we
mapped): inputs 19,569 / 348 against our 18,035 / 348 (−7.8 %); our
`resyn2` graphs 18,249 / 309 against 17,354 / 309 (−4.9 %).

`cargo bench -p eda-map --bench lut`: one delay-ranked pass of the cut
engine (K = 6, C = 8, truth tables) on a 32×32 array multiplier (9,792
ANDs) takes 13.7 ms (static `eda_ir::cuts`: 14.6 ms). The whole default
flow takes 130 ms there, and 550 ms on EPFL `multiplier`.

Where ABC is better, and why:
* input `priority` (230 vs 219 LUTs, same depth). ABC breaks area ties by
  edges (`-e`) and expands/reduces mapped cuts after every pass. Our
  `LutParams::edge` reaches 223, but it costs 4 % over the suite, so it
  is off by default.
* after `resyn2`, `cavlc` (131 vs 121) and `i2c` (333 vs 322). These come
  from synthesis: on our graphs ABC maps 132 and 347.
* after `dch`, the depth of `i2c` (4 vs 3) and `max` (35 vs 34). These
  come from the choices our `dch` builds: ABC on our graph gets the same
  depths, and more cuts do not help.
* after `dch`, `router` (53 + 27 trivial outputs = 80 as ABC counts it,
  against 75 for ABC on our graph without choices). Without the choices
  we map it in 48 LUTs; here the choices mislead area recovery.

## 2. HANDOFF.md §3: API lines (new section `### eda-map`)

```rust
pub enum MapError { CyclicChoices(AigNode), Ir(IrError), Verify(VerifyError), Cuts(CutError), Lut(LutError), /* A3.3 */ }
pub fn class_order(aig) -> Result<Vec<AigNode>, MapError>;  pub fn class_lit(aig, AigLit) -> AigLit;
// cuts (choice-aware priority cuts, ranked by the mapper)
pub const MAX_CUT_LEAVES: usize = 6;  pub enum CutError { InvalidParams(String), Cancelled }
pub struct Cut;  // trivial(n), new(leaves, truth) -> Option, leaves() -> &[AigNode], size, signature, truth, is_trivial, position, is_subset_of
pub struct CutParams { pub max_leaves /*6*/, pub max_cuts /*8*/, pub minimize_support /*true*/, pub keep_cuts /*false*/ }  // new(k, c), validate
pub trait CutRanking { type Cost: Copy; fn begin(&mut self, class) -> Option<Cut>; fn evaluate(&mut self, class, &Cut) -> Option<Cost>;
    fn compare(&self, &Cost, &Cost) -> Ordering; fn finish(&mut self, class, &[Cut], &[Cost]); fn cancelled(&mut self) -> bool; }
pub struct CutEngine;  // new(aig, CutParams) -> Result, run(&mut impl CutRanking) -> Result<CutStats>, order, members(i), cuts(class), params, stats
pub struct CutStats { classes, merged, evaluated, stored, peak_slots }
// lut
pub enum LutError { InvalidParams(String), Unsupported(String), Cancelled }
pub struct LutParams { lut_size /*6*/, cuts /*8*/, area_only, preprocess /*true*/, flow_passes /*1*/, exact_passes /*2*/, edge /*false*/, portfolio /*true*/,
    relax_percent, delay_target: Option<u32>, minimize_support /*true*/, time_budget: Option<Duration>, cancel: CancellationToken }  // new(k)
pub fn lut::map(aig, &LutParams) -> Result<LutMapping, MapError>;  pub struct LutMapping { pub network: LutNetwork, pub stats: LutStats }
pub struct LutStats { passes: Vec<PassStats{name, branch, luts, depth, time, cuts}>, branch, stopped, target, output_luts, time }
pub enum Driver { Const0, Ci(u32), Lut(u32) }  pub struct Signal { driver, compl }  pub struct Lut<'a> { fanins: &[Driver], truth: u64 }  pub struct LutLatch { next, init, name }
pub struct LutNetwork;  // num_luts, num_inputs, num_cis, lut(i), luts(), num_edges, outputs, latches, size_histogram, levels, depth,
                        // to_aig() -> Aig, check_equivalence(aig) -> Result<CecVerdict>, to_blif() -> String
```

HANDOFF §4 (invariants), new bullet:

* **Mapping.** Mappers visit choice classes in `class_order`; cut leaves
  are class nodes and cut truth tables are functions of the class
  representative (members' phases applied). A `LutNetwork` lists LUTs in
  topological order. Its outputs are complemented only for constants,
  since complements are materialised as LUTs and counted. Every mapping
  in tests, examples and tables is CEC-proven.

HANDOFF §5 (ADR registry), new row:

| 019 | `eda-map`: one priority-cut engine with choices ranked by the mapper (`CutRanking`), flat recycled arena; LUT flow = ABC `if` (delay, preprocessing, area flow, exact area under required times) plus a portfolio branch; complemented outputs materialised |

## 3. docs/algorithms.md: new section `## eda-map`

| Algorithm | Time | Memory | Source | Module |
|---|---|---|---|---|
| Choice-aware priority cuts: members' merges into one class set, phase applied, dominance, signatures, support minimisation, ranking supplied by the mapper | `O(Σ_members (C+1)² · (K + C))` per pass plus `O(K²)` per evaluated candidate | `C` cuts per live slot (frontier only, unless `keep_cuts`) | Mishchenko, Cho, Chatterjee, Brayton, ICCAD 2007; Chatterjee et al., ICCAD 2005; ABC `if` (`If_ObjPerformMappingAnd`/`Choice`, `If_CutComputeTruth`) | `cuts` |
| Delay-optimal LUT mapping (unit delay) | one cut pass | `O(n)` | Cong and Ding, FlowMap, TCAD 1994 (labels); ABC `if` | `lut` |
| Area recovery: area flow, exact local area by MFFC reference/dereference, under required times | one cut pass each, plus the MFFC of each evaluated cut | `O(n)` | Cong, Wu, Ding, FPGA 1999; Mishchenko, Chatterjee, Brayton, FPGA 2006; ABC `If_CutAreaFlow`, `If_CutAreaDerefed` | `lut` |
| Required-time propagation over the mapping | `O(edges of the mapping)` | `O(n)` | ABC `If_ManComputeRequired` | `lut` |
| LUT → AIG (ISOP of the function or its complement), BLIF `.names` writer | `O(Σ cubes · K)` | `O(cubes)` | Minato, 1992; Morreale, 1970 | `lut::network` |

## 4. docs/api-contracts.md: section `## eda-map — implemented (track A, milestone A3)`

Technology mapping of `eda_ir::Aig` with structural choices. Shared base:
`class_order` and `class_lit` (classes visited as one node each, in a
topological order of the class graph). A3.2 adds the cut engine and the
LUT mapper:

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
    pub portfolio: bool,          // also recover area from the first delay mapping, keep the smaller (true)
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

Contract.

* Inputs are borrowed, results owned; deterministic for equal inputs and
  parameters (no time budget). A time budget makes results depend on
  machine speed.
* `CutEngine::run` visits `order()`, calls `begin`, then `evaluate` on
  every merged candidate that survives the dominance test, keeps the C
  best by `compare` (ties: earlier candidate), and calls `finish`. Leaves
  are class nodes; the trivial cut is implicit; truth tables are composed,
  so they may differ from the cone function on leaf assignments no input
  produces.
* `lut::map` supports outputs and latches without enables and resets
  (`Aig::lower_latch_controls` first); bad, constraint, justice and
  fairness properties are `LutError::Unsupported`. In delay mode the final
  depth equals `stats.target` (the delay pass's depth, relaxed or raised to
  `delay_target`); `area_only` has no target. Cancelled before the first
  pass: `LutError::Cancelled`; later: the last finished mapping with
  `stats.stopped`.
* `LutNetwork::to_aig` keeps the input, latch and output order and names;
  `check_equivalence` runs `eda_verify::cec` against the choice-free
  original; `to_blif` reads back with `eda_ir::io::read_blif` and in ABC.

## 5. docs/adr/README.md: registry row

| [019](ADR-019-lut-mapping.md) | eda-map: choice-aware priority cuts ranked by the mapper; LUT mapping as ABC `if` with a portfolio branch | Accepted |
