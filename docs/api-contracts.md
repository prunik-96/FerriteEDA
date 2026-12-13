# Public API contracts

Status legend: **frozen** — implemented, changes need an ADR with a
migration section; **planned** — the contract later chats implement. Planned
signatures may gain fields/variants (all option structs and enums are
`#[non_exhaustive]` or have `Default`), but the shapes below are binding.

Common rules for every crate:

* Inputs are borrowed (`&Aig`), results are owned; no global state; no
  `Rc`/`RefCell`/`Arc<Mutex<_>>` in data structures.
* Fallible operations return `Result<_, CrateError>` (`thiserror`); panics
  only on violated documented preconditions (`# Panics` sections), never
  on user data.
* Determinism: equal inputs + options (including `seed`) give bit-identical
  results for any thread count (ADR-015).
* Every long-running call has a resource bound in its options and reports
  "unknown"/partial results instead of running unbounded.

## eda-sat — frozen

```rust
// Literals: Var(u32) 0-based; Lit = 2·var + negated. MAX_VARS = 2^30.
pub struct Var(u32);   impl Var { pub const fn new(i: u32) -> Self; pub const fn pos(self) -> Lit; pub const fn neg(self) -> Lit; pub const fn lit(self, positive: bool) -> Lit; pub const fn index(self) -> usize; }
pub struct Lit(u32);   impl Lit { pub const fn new(v: Var, negated: bool) -> Self; pub const fn var(self) -> Var; pub const fn is_negated(self) -> bool; pub const fn code(self) -> u32; pub fn from_dimacs(d: i64) -> Option<Self>; pub fn to_dimacs(self) -> i64; }  // impl Not
pub enum SolveResult { Sat, Unsat, Unknown }
pub enum SatError { UnknownVariable{..}, Parse{..}, Io(io::Error), Backend(String) }

pub struct SolverConfig { pub heuristic: Heuristic /* Vsids|Lrb|Chb */, pub restarts: RestartPolicy /* Glucose | Luby{unit} | Hybrid */,
    pub seed: u64, pub inprocessing: bool, pub subsumption: bool, pub elimination: bool, pub vivification: bool, /* … */ }
impl Solver {
    pub fn new() -> Self;                         pub fn with_config(cfg: SolverConfig) -> Self;
    pub fn new_var(&mut self) -> Var;             pub fn ensure_vars(&mut self, n: usize);  // # Panics if n > MAX_VARS
    pub fn add_clause(&mut self, lits: &[Lit]) -> bool;   // creates variables on demand; false ⇒ formula UNSAT
    pub fn freeze(&mut self, v: Var);  pub fn melt(&mut self, v: Var);  pub fn is_eliminated(&self, v: Var) -> bool;
    pub fn solve(&mut self) -> SolveResult;       pub fn solve_with(&mut self, assumptions: &[Lit]) -> SolveResult;
    pub fn value(&self, l: Lit) -> Option<bool>;  pub fn model(&self) -> Option<&[bool]>;  pub fn fixed(&self, l: Lit) -> Option<bool>;
    pub fn core(&self) -> &[Lit];                 pub fn failed(&self, l: Lit) -> bool;
    pub fn set_proof(&mut self, p: Proof);        pub fn take_proof(&mut self) -> Option<Proof>;
    pub fn set_conflict_limit(&mut self, l: Option<u64>);  pub fn set_propagation_limit(&mut self, l: Option<u64>);
    pub fn interrupt_handle(&self) -> Arc<AtomicBool>;     pub fn stats(&self) -> &SolverStats;
    pub fn num_vars(&self) -> usize; pub fn num_clauses(&self) -> usize; pub fn num_learnts(&self) -> usize; pub fn is_ok(&self) -> bool;
}
pub trait SatBackend {   // implemented by Solver and (feature "cadical") CadicalBackend
    fn name(&self) -> &'static str;  fn new_var(&mut self) -> Var;  fn num_vars(&self) -> usize;
    fn add_clause(&mut self, lits: &[Lit]) -> bool;  fn solve_with(&mut self, assumptions: &[Lit]) -> SolveResult;
    fn value(&self, lit: Lit) -> Option<bool>;  fn failed(&self, lit: Lit) -> bool;  fn freeze(&mut self, var: Var);
    fn set_conflict_limit(&mut self, limit: Option<u64>);  fn solve(&mut self) -> SolveResult { self.solve_with(&[]) }
}
pub fn parse_dimacs(text: &str, strict: bool) -> Result<Cnf, SatError>;  pub fn write_dimacs(cnf: &Cnf) -> String;
pub fn check_drat(cnf: &Cnf, steps: &[ProofStep]) -> Result<(), DratError>;  pub fn parse_drat(bytes: &[u8]) -> Result<Vec<ProofStep>, SatError>;
impl Proof { pub fn to_writer(w: Box<dyn Write + Send>, f: ProofFormat /* Text|Binary */) -> Self; pub fn in_memory() -> Self; pub fn steps(&self) -> &[ProofStep]; }
pub mod generate { random_ksat, pigeonhole, xor_gate, xor_chain_miter }
```

Contract:

1. **Incrementality.** Clauses may be added between calls; assumptions hold
   for one call only. Learnt clauses are kept across calls.
2. **Models.** After `Sat`, `value`/`model` describe a total assignment
   satisfying every added clause (eliminated variables are reconstructed).
   They are invalidated by the next `add_clause`/`solve*`.
3. **Cores.** After `Unsat` from `solve_with(A)`, `core() ⊆ A` and
   `formula ∧ core()` is unsatisfiable; `failed(l) ⇔ l ∈ core()`. If the
   formula alone is unsatisfiable, `core()` is empty and `is_ok()` is false.
4. **Elimination.** Variables that occur in assumptions are frozen
   automatically for that call; variables used across calls by a client
   (e.g. an encoder's frame variables) must be `freeze`d, or they may be
   eliminated (and are reactivated if they reappear in a clause).
5. **Limits.** Conflict/propagation limits and the interrupt flag yield
   `Unknown`; the solver remains usable.
6. **Proofs.** With a proof attached, every derived clause and deletion is
   logged; for UNSAT without assumptions the proof ends with the empty
   clause and is accepted by `check_drat` and `drat-trim`. Inprocessing is
   proof-producing (BVE logs resolvents and deletions; RAT reactivation is
   valid DRAT).
7. **Thread model.** `Solver: Send`, not shared; parallel portfolios use one
   solver per thread.

## eda-egraph — implemented (track A, milestone A1)

Equality saturation over AIG windows with `egg` (ADR-016), returning a
rewritten AIG or choice nodes (ADR-005).

```rust
pub struct Leaf(pub u32);                 // `x3` in rule and expression text
pub struct Signal(pub u32);               // `s0`: a shared node of the window, free to use
egg::define_language! { pub enum BoolLang { "!" = Not(Id), "&" = And([Id; 2]), "|" = Or([Id; 2]), "^" = Xor([Id; 2]),
    "maj" = Maj([Id; 3]), "mux" = Mux([Id; 3]), Const(bool), Var(Leaf), Sig(Signal) } }

pub const MAX_LEAVES: usize = 16;
pub struct TtAnalysis { .. }              // egg::Analysis, Data = truth table over the leaves
impl TtAnalysis { pub fn new(leaves: u32, functional: bool) -> Self; pub fn add_signal(&mut self, table: Box<[u64]>) -> Signal;
                  pub fn leaves(&self) -> u32; pub fn is_unsound(&self) -> bool; }

pub struct WindowOptions { pub max_leaves: usize /* 8, ≤ 16 */, pub max_nodes: usize /* 32 */, pub max_windows: usize,
                           pub min_nodes: usize /* 2 */, pub shared: bool /* true */ }
pub struct Window { pub root: AigNode, pub leaves: Vec<AigNode>, pub interior: Vec<AigNode> /* root last */, pub shared: Vec<AigNode> }
pub fn windows(aig: &Aig, opts: &WindowOptions) -> Result<Vec<Window>, EgraphError>; // disjoint interiors, topological

pub struct RuleSpec { pub name: &'static str, pub lhs: &'static str, pub rhs: &'static str, pub both_ways: bool }
pub const BOOLEAN_RULES: &[RuleSpec]; pub const MAJORITY_RULES: &[RuleSpec];
pub type BoolRewrite = egg::Rewrite<BoolLang, TtAnalysis>;
pub fn rules::build(specs: &[RuleSpec]) -> Result<Vec<BoolRewrite>, EgraphError>;
pub enum RuleSet { Boolean, BooleanMajority, Custom(Vec<BoolRewrite>) }

pub struct Metrics { pub ands: u32, pub depth: u32 }
pub struct Candidate<'a> { pub aig: &'a Aig, pub root: AigLit, pub leaf_arrival: &'a [u32], pub metrics: Metrics, pub original: Metrics }
pub trait CostModel: Sync { fn cost(&self, c: &Candidate<'_>) -> u64; }   // lower is better
pub struct AreaCost; pub struct DepthThenArea; pub struct AreaKeepDepth;  // built-ins

pub struct SaturationLimits { pub nodes: usize /* 4000 */, pub iterations: usize /* 3 */, pub time: Option<Duration> /* None */ }
pub struct EgraphOptions { pub windows: WindowOptions, pub rules: RuleSet, pub limits: SaturationLimits, pub functional: bool,
                           pub random_candidates: usize /* 0 */, pub seed: u64, pub passes: usize /* 1 */, pub verify: bool }
pub struct EgraphReport { pub ands_before: usize, pub ands_after: usize, pub depth_before: u32, pub depth_after: u32, pub windows: usize,
                          pub saturated: usize, pub improved: usize, pub choices_added: usize, pub rejected: usize,
                          pub egraph_nodes: usize, pub egraph_classes: usize }
pub enum EgraphError { Options(String), Rule { name: String, message: String }, Ir(IrError), Verify(VerifyError) }
pub fn optimize(aig: &Aig, opts: &EgraphOptions, cost: &dyn CostModel) -> Result<(Aig, EgraphReport), EgraphError>;
pub fn to_choices(aig: &mut Aig, opts: &EgraphOptions) -> Result<EgraphReport, EgraphError>;
```

Contract: windows are deterministic and topologically ordered; the
interior of a window (nodes only it uses) is freed by a replacement, its
shared nodes stay and are offered to saturation as free signals. Every
merge is checked by the truth-table analysis, so `RuleSet::Custom` rules
need not be sound: a window whose e-graph saw an unsound merge is left
unchanged and counted in `rejected`. Every chosen candidate is checked
against the window's cone by exhaustive simulation over the leaves (and
by `eda_verify::cec` with `verify`). `optimize` clears choices, compacts,
splices from the outputs towards the inputs, and replaces a root only if
the cost model prefers the candidate as measured in the graph at that
moment (new ANDs vs the root's MFFC, exact levels): `AreaCost` and
`AreaKeepDepth` never increase the AND count, `AreaKeepDepth` and
`DepthThenArea` never increase depth. `to_choices` keeps the outputs and
adds the best candidates under `AreaCost` and `DepthThenArea` as choices;
`Aig::check` holds afterwards, including acyclicity with each class taken
as one node. Results are identical for any number of threads.

Differences from the plan: `CostModel` ranks rebuilt candidates rather
than summing e-node costs (sharing and strash make sums inexact);
`LearnedCost` moves to `eda-ml`; `egglog` and `RuleSet::BooleanArith` are
not provided (`BooleanMajority` adds the MIG axioms instead); `windows`
returns a `Result` and windows have `shared` nodes; `SaturationLimits`
fields are `nodes`, `iterations`, `time: Option<Duration>`; no `Emit`
option (two functions instead).

## eda-synth — implemented (track A, milestone A2)

Technology-independent optimisation passes over `eda_ir::Aig` with an
ABC-compatible script language; the pass registry is the action space of
the synthesis RL agent.

Implemented (A2):

```rust
pub enum SynthError { Script { position: usize, message: String }, Verification { pass: &'static str, message: String },
                      InvalidArgument(String), Ir(IrError), Verify(VerifyError), Egraph(EgraphError) }
#[repr(u16)] #[non_exhaustive]
pub enum PassId { Balance = 0, Rewrite = 1, Refactor = 2, Resub = 3, Fraig = 4, Egraph = 5, Dch = 6 }   // append-only; ALL, index(), from_index(), pass()
pub struct Budget { pub time: Option<Duration>, pub conflicts: Option<u64> }
pub enum VerifyMode { Off, Sampled { words: usize } /* default, 16 */, Full }   // Full: eda_verify::cec (latch controls lowered on both sides)
pub struct PassCtx { pub seed: u64, pub budget: Budget, pub verify: VerifyMode, pub stats: PhaseStats, pub cancel: CancellationToken, pub deadline: Option<Instant> }
impl PassCtx { pub fn new() -> Self; pub fn should_stop(&self) -> bool }
pub trait Pass: Send + Sync + Debug {
    fn id(&self) -> PassId;
    fn name(&self) -> &'static str;                                 // "b", "rw", "rf", "rs", "fraig", "eg", "dch"
    fn flags(&self) -> &'static str;                                // accepted option letters: "l", "lz", "lzK", "lKN", "C", "l", "C"
    fn run(&self, aig: &mut Aig, opts: &PassOptions, ctx: &mut PassCtx) -> Result<(), SynthError>;
}
pub struct PassOptions { pub keep_levels: bool /* true */, pub zero_cost: bool, pub cut_size: Option<u32>, pub max_nodes: Option<u32>, pub conflicts: Option<u64> }
pub struct Step { pub pass: PassId, pub options: PassOptions }      // Display prints script syntax, round-trips through parse_script
pub struct PassReport { pub pass: PassId, pub ands: (usize, usize), pub depth: (u32, u32), pub time: Duration, pub stopped: bool }
pub const ALIASES: &[(&str, &str)];                                 // resyn, resyn2, resyn2rs, compress2rs (ABC's text)
pub fn registry() -> &'static [&'static dyn Pass];
pub fn parse_script(text: &str) -> Result<Vec<Step>, SynthError>;   // "b; rw -l; rs -K 6 -N 2; resyn2", `;`/newlines, `#` comments
pub fn run_pass(aig: &mut Aig, step: &Step, ctx: &mut PassCtx) -> Result<PassReport, SynthError>;
pub fn run_script(aig: &mut Aig, steps: &[Step], ctx: &mut PassCtx) -> Result<Vec<PassReport>, SynthError>;
pub fn run(aig: &mut Aig, script: &str, ctx: &mut PassCtx) -> Result<Vec<PassReport>, SynthError>;

// Passes (unit structs implementing Pass) and their functions:
pub struct Balance;  pub fn balance(aig: &mut Aig, min_levels: bool) -> Result<(), SynthError>;
pub struct Rewrite;  pub fn rewrite(aig: &mut Aig, keep_levels: bool, zero_cost: bool, ctx: &PassCtx) -> Result<RewriteStats, SynthError>;
pub struct Refactor; pub fn refactor(aig: &mut Aig, k: usize, keep_levels: bool, zero_cost: bool, ctx: &PassCtx) -> Result<RefactorStats, SynthError>;
pub struct Resub;    pub fn resub(aig: &mut Aig, k: usize, n: usize, keep_levels: bool, ctx: &PassCtx) -> Result<ResubStats, SynthError>;
pub struct Fraig;    pub struct Egraph;
pub struct Dch;      pub fn dch(aig: &mut Aig, conflicts: u64, ctx: &PassCtx) -> Result<DchStats, SynthError>;   // keeps choices
pub struct DchOptions { pub conflicts: u64 /*1000*/, pub scripts: Vec<String> /*SNAPSHOT_SCRIPTS*/, pub sim_words: usize /*8*/ }
pub fn dch_with(aig: &mut Aig, opts: &DchOptions, ctx: &PassCtx) -> Result<(DchStats, DchProfile), SynthError>;
pub fn dch_profiled(aig: &mut Aig, conflicts: u64, ctx: &PassCtx) -> Result<(DchStats, DchProfile), SynthError>;
pub const SNAPSHOT_SCRIPTS: [&str; 2] = ["rw; rf; b; rwz", "resyn2"];
pub struct DchStats { pub union_ands: usize, pub classes: usize, pub choices: usize, pub rejected: usize, pub sweep: SweepStats }
pub struct DchProfile { pub snapshot1, snapshot2, union, sweep, choices, compact: Duration }
pub struct dch::SweepStats { initial_classes, sat_calls, proved, structural, disproved, undecided, recycles, cut_proved }

// Exact synthesis (≤ 6 inputs):
pub struct SmallAig { pub inputs: u8, pub ands: Vec<[u8; 2]>, pub output: u8 }   // num_ands(), depth(), truth()
pub struct ExactOptions { pub max_gates: usize, pub min_gates: usize, pub max_depth: Option<u32>, pub conflicts: Option<u64>,
                          pub solutions: usize, pub enumeration_conflicts: Option<u64> }
pub struct ExactResult { pub gates: usize, pub optimal: bool, pub structures: Vec<SmallAig> }
pub fn exact_aig(tt: u64, inputs: usize, opts: &ExactOptions) -> Result<Option<ExactResult>, SynthError>;
```

`eda-ir` additions used here (frozen crate, track A): `Aig::map_sinks`;
`npn::{transform_from_canonical, NpnTransform::{inverse, place_leaves},
Structure { ands, output } (num_ands, depth, truth, build,
build_transformed), NpnClass { function, min_ands, proven, structures },
library(), class_of}`; `canonicalize_with_transform` is now `O(1)`.
Added for `dch` (A3.1, ADR-018): `ChoiceScratch` (reusable epoch-stamped
marks; `Clone` gives empty marks) and
`Aig::in_choice_tfi_with(target, from, &mut ChoiceScratch) -> bool`.

`dch`'s result is rebuilt in topological order over class
representatives (ABC `Dch_DeriveChoiceAig`): every fanin of every node is
a class representative or outside any class, and every member is
mapper-distinct. Mappers rely only on the invariant `Aig::check` verifies.

Differences from the plan below: `PassCtx` owns its `PhaseStats` (no
lifetime); options travel in `PassOptions` per `Step` (ABC flags) instead
of per-pass structs, so one `PassId` covers `rw`/`rwz` etc.; `run` returns
`()` and `run_pass` builds the report; `parse_script` returns steps and
`resyn2()`/`compress2rs()` are script aliases; the `Dch` pass has a
conflict limit only (snapshots fixed to ABC's), `dch_with` takes
`DchOptions`; `SopBalance`, `ExactSynthesis` (as a pass), `MigAlgebra`
and `Retime` are not provided yet (ADR-017).

Plan:

```rust
pub struct Budget { pub time: Option<Duration>, pub conflicts: Option<u64> }
pub enum VerifyMode { Off, Sampled { words: usize }, Full }          // Full = eda_verify::cec after each pass
pub struct PassCtx<'a> { pub seed: u64, pub budget: Budget, pub verify: VerifyMode, pub stats: &'a mut PhaseStats, pub cancel: CancellationToken }
pub trait Pass: Send + Sync {
    fn id(&self) -> PassId;                                         // stable across versions (RL action ids)
    fn name(&self) -> &'static str;                                 // ABC-style mnemonic: "b", "rw", "rwz", "rf", "rs", "fraig", "dch", …
    fn run(&self, aig: &mut Aig, ctx: &mut PassCtx<'_>) -> Result<PassReport, SynthError>;
}
pub struct PassReport { pub pass: PassId, pub ands: (usize, usize), pub depth: (u32, u32), pub time: Duration }

// Passes (each also a struct with options + Default):
pub struct Balance;       pub struct SopBalance { pub cut_size: usize };
pub struct Rewrite { pub zero_cost: bool, pub use_choices: bool };    // NPN-4 library, cuts from eda_ir::cuts
pub struct Refactor { pub max_inputs: usize, pub zero_cost: bool };
pub struct Resub { pub cut_size: usize, pub max_divisors: usize, pub odc_levels: u32 };   // windows + SAT don't cares
pub struct Fraig(pub eda_verify::FraigOptions);
pub struct Dch { pub sim_words: usize, pub conflicts: u64 };          // choice network via Aig::add_choice
pub struct ExactSynthesis { pub max_inputs: usize /* ≤ 6 */ };        // SAT-based, eda_sat::SatBackend
pub struct MigAlgebra;    pub struct Retime { pub mode: RetimeMode /* MinPeriod | MinArea */ };

pub fn registry() -> &'static [&'static dyn Pass];
pub fn parse_script(text: &str) -> Result<Vec<PassId>, SynthError>;   // "b; rw; rf; b; rw; rwz; b; rfz; rwz; b"
pub fn resyn2() -> Vec<PassId>;  pub fn compress2rs() -> Vec<PassId>;
pub fn run_script(aig: &mut Aig, script: &[PassId], ctx: &mut PassCtx<'_>) -> Result<Vec<PassReport>, SynthError>;
```

Contract: every pass preserves the combinational function of all outputs
and next-state functions (latch count and order unchanged except `Retime`,
which preserves sequential behaviour from the reset state); passes leave
the AIG `check()`-clean and compacted; `PassId` numbering is append-only.
Quality targets (from the master prompt): AND count and depth on EPFL not
worse than ABC `resyn2` / `dch; if`.

## eda-map — implemented (track A, milestone A3)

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

### `eda_map::cell` (A3.3)

Standard-cell mapping of `eda_ir::Aig` (with choices) onto a library of
combinational cells (`eda_map::cell`). Implemented (A3.3):

* `Library` is built from genlib (`read_genlib`) or, later, from Liberty
  (`Library::push`). Cells: ≤ 6 inputs, single output, function as `Expr`
  and `truth`; inverter, buffer, constants identified. `read_genlib`
  never panics; all problems are diagnostics with spans (errors make it
  fail after the whole file was read; latches, wide gates, unused pins and
  repeated gates are warnings and skipped).
* `Matcher::new(&lib, supergates)` expands cells (full support, ≥ 2
  inputs) and the given gates into all variants. It fails without an
  inverter or without an AND-like two-input gate.
* `map_cells(&aig, &matcher, &lib, &opts)` returns a `CellNetlist` with the
  AIG's inputs and outputs in order and `CellMapStats` (area and delay of
  the netlist, rounds). Contract: the netlist is equivalent to the AIG
  (outputs read the class literal of choice networks); its delay is at
  most the delay of the delay round (or `delay_target`, or the relaxed
  delay); the result is deterministic.
* `CellNetlist::to_aig` rebuilds the network for CEC; `to_blif` writes a
  mapped BLIF that ABC reads after `read_genlib` (outputs that are
  constants, inputs or repeated signals get a constant or buffer cell,
  counted in the second return value); `read_mapped_blif` reads it back;
  `to_netlist` exports to `eda_ir::netlist::Netlist` (leaf cells with the
  library's pin names).

```rust
// eda_map::cell — library model and genlib (A3.3a)
pub const MAX_CELL_INPUTS: usize = 6;   pub struct CellId;   pub enum PinPhase { Inv, NonInv, Unknown }
pub struct Pin { name, phase, load, max_load, rise_block, rise_fanout, fall_block, fall_fanout }  // delay() = max(rise_block, fall_block)
pub struct Cell { name, area, output, pins: Vec<Pin>, expr: Expr, truth: u64 }       // num_inputs, has_full_support
pub struct Library;  // new(name), push(Cell)->Result<CellId, CellDefError>, cells, cell, len, cell_by_name, inverter/buffer/const0/const1
pub enum ExprOp { Const(bool), Var(u8), Not, And, Or, Xor }   pub struct Expr;  // from_ops, ops, num_vars, remap, truth, eval_words, build(aig, inputs), to_genlib
pub fn parse_expr(text, file, base) -> Result<ParsedExpr, Diagnostic>;              // iterative shunting-yard, GENLIB010
pub fn read_genlib(text: &str, file: FileId) -> Result<(Library, Diagnostics), GenlibError>;  // GENLIB0xx diagnostics with spans
pub fn write_genlib(lib: &Library) -> String;
// matching and supergates (A3.3b, A3.3c)
pub struct Gate { num_inputs, truth, area, delay: [f32; 6], nodes: Vec<GateNode> }   // from_cell, root, is_cell, eval_words, compose_truth
pub struct Match { gate, perm: [u8; 6], phase, num_leaves, area, delay: [f32; 6] }   // dominates (same leaf phases)
pub struct Matcher;  // new(lib, extra_gates), with_pin_permutations(lib, extra, bool), lookup(truth)->&[Match], lookup_range, matches,
                     // gates, gate, num_matches, num_functions, inverter(_area/_delay), buffer, constants
pub enum LibraryError { NoInverter, NoAnd2 }
pub struct SupergateOptions { max_inputs: 5, max_levels: 2, max_area, max_delay, max_per_class: 4, max_candidates }
pub fn supergates(lib, &SupergateOptions) -> Vec<Gate>;   pub fn np_canonical(t, k) -> u64;   pub fn permute(t, perm) -> u64;
// mapping (A3.3d)
pub struct CellMapOptions { cut_size: 6, cut_limit: 16, flow_rounds: 6, exact_rounds: 3, area_only: false, delay_target: None, delay_relax: 0.0,
                         start: RecoveryStart::AreaFlow, lazy_supergates: true }   // A3.5, ADR-022
#[non_exhaustive] pub enum RecoveryStart { DelayCover /* ABC */, #[default] AreaFlow }
pub fn map_cells(aig: &Aig, matcher: &Matcher, lib: &Library, opts: &CellMapOptions) -> Result<CellMapping, MapError>;
pub struct CellMapping { netlist: CellNetlist, stats: CellMapStats { area, delay, required /* ∞ in area-only mode */, cells, inverters, classes, cuts, rounds: Vec<RoundStats> } }
// RoundStats::kind: "delay" | "start" | "flow" | "exact";  Matcher::lookup_split(truth) -> [Range<u32>; 2] (cells' variants, then supergates'), num_cell_gates()
// Contract (A3.5): for every start, stats.delay <= stats.required; rounds[0] is the delay round (delay-optimal delay);
// with AreaFlow, rounds[1] is the start cover (its delay may exceed required).
pub enum CellError { Library(LibraryError), Sequential, Unmapped(AigNode), Netlist(NetlistError) }   // MapError::Cell(#[from])
pub enum Signal { Const(bool), Input(u32), Cell(u32) }
pub struct CellNetlist;  // new, add_cell, add_output, num_inputs, num_cells, cell, fanins, outputs, area, arrivals, delay, cell_counts,
                         // to_aig(lib) (for eda_verify::cec), to_blif(lib, model) (mapped BLIF, .gate), to_netlist(lib, module)
pub fn read_mapped_blif(text: &str, lib: &Library) -> Option<CellNetlist>;
```

### `eda_map::cell` Liberty libraries and NLDM timing (A3.4, ADR-021)

```rust
// eda_map::cell — Liberty (A3.4)
pub struct DeriveOptions { slew: Option<f64> /*None = ABC*/, gain: f64 /*0 = ABC unit delay; 250 = read_lib -G 250*/, classes: bool /*true*/ }
pub fn from_liberty(&eda_liberty::Library, &DeriveOptions) -> Result<LibertyCells, CellDefError>;
pub struct LibertyCells { library: Library, sources: IndexVec<CellId, Option<CellSource>>, slew, gain, skipped: SkipCounts }
pub struct CellSource { cell, inputs: Vec<u32>, output: u32, class: Vec<eda_liberty::CellId>, caps, merged: Vec<PinTiming>, arcs: Vec<Vec<PinTiming>> }
pub struct PinTiming { sense, cell_rise, cell_fall, rise_transition, fall_transition: Lut }   // from_arc, merge (ABC worst case), propagate
pub fn expr_from_liberty(&BoolExpr, num_vars) -> Option<Expr>;   pub const CONST0_NAME / CONST1_NAME ("_const0_"/"_const1_")
pub struct StaOptions { input_slew: 0.0, output_load: 0.0, wire_load: Option<WireLoad>, merge_arcs: true }   pub struct WireLoad { capacitance, slope, fanout_length }
pub fn nldm_timing(&CellNetlist, &LibertyCells, &StaOptions) -> Result<NldmTiming, StaError>;
pub struct NldmTiming { arrival, slew, load: Vec<[f64; 2]>, delay, critical_output }   // critical_path(net, cells, opts)
```

* `from_liberty(&lib, &opts)` builds the mapper library from an
  `eda_liberty::Library` (ADR-021): single-output combinational cells
  with 1–6 inputs and an arc from every input; Liberty names and input
  order; ABC's unit-delay library by default, or with `gain > 0` one cell
  per function class with ABC's derived delays; pseudo constants
  `_const0_`/`_const1_`; `skipped` counts every cell left out. It fails
  only on a negative or non-finite derived number.
* `nldm_timing(&net, &cells, &opts)` requires `net` to use the cells of
  `cells.library`; it returns `StaError` (never panics) on unknown cells
  or shapes. Conventions: ADR-021 (ABC `stime`): merged worst-case arc
  per input unless `merge_arcs` is off, PI arrival 0 / slew `input_slew`,
  PO load `output_load`, optional wire load.

## eda-liberty — implemented (track B, milestone B1)

Contract of `docs/parallel-plan.md` §2, kept exactly; additions and
normalisation rules in ADR-030.

* `parse_liberty(text, file) -> Result<Library, LibertyError>`: whole
  library or one error with a span; no panics; O(n).
* Units: every time ps, capacitance fF, power mW, voltage V, internal
  power energy fJ, area µm² (as written), whatever the `*_unit`
  attributes are (`Library::units` records the factors).
* `Library::combinational()`: cells that are not `dont_use`, have no state
  group, exactly one `Output` and no `Inout` pin, and whose output has a
  `function` and no `three_state`; declaration order.
* `Cell::pins`: inputs first (declaration order), then the rest.
  `Pin::function` is over input-pin indices; `BoolExpr::truth_table(n)`
  with `n = Cell::num_inputs()` is the cell function (variables `≥ n` read
  as 0; panics only for `n > 16`).
* `Lut::lookup(slew, load)`: `index_1` slew (ps), `index_2` load (fF),
  bilinear, linear extrapolation outside, exact on grid points; empty
  index = independent of that variable. Constraint tables:
  `lookup_constraint(related, constrained)`.
* `Sequential`: §2 summary fields plus the full Liberty expressions over
  cell variables (`pins.len() + k` = `Cell::state_vars[k]`).
* `LibertyError::to_diagnostic(file)`: primary label at the error span.

```rust
pub fn parse_liberty(text: &str, file: FileId) -> Result<Library, LibertyError>;
pub struct Library { pub name, pub cells: IndexVec<CellId, Cell>, pub nom_voltage: Volt, pub nom_temperature: f64, pub nom_process: f64,
                     pub units: LibraryUnits, pub default_max_transition: Option<Ps> }   // cell(name), combinational(), name_map()
pub struct Cell { pub name, pub area /* µm² */, pub dont_use, pub pins: Vec<Pin> /* inputs first */, pub leakage: Mw, pub sequential: Option<Sequential>,
                  pub state_vars, pub leakage_states: Vec<LeakageState>, pub footprint, pub clock_gating }  // num_inputs, pin, outputs, is_tri_state, is_combinational
pub struct Pin { pub name, pub direction: PinDirection{Input,Output,Inout,Internal}, pub capacitance: Ff, pub max_capacitance: Option<Ff>,
                 pub function: Option<BoolExpr> /* over inputs */, pub timing: Vec<TimingArc>, pub state_function, pub three_state: Option<BoolExpr>,
                 pub rise_capacitance, pub fall_capacitance: Option<Ff>, pub max_transition: Option<Ps>, pub is_clock: bool, pub internal_power: Vec<InternalPower> }
pub enum BoolExpr { Const(bool), Pin(u32), Not(Box<_>), And(Vec<_>), Or(Vec<_>), Xor(Vec<_>) }
  // truth_table(n) -> TruthTable, try_truth_table, parse(text, resolve) -> Result<_, ExprError>, eval, support, depth, as_literal, to_liberty; MAX_EXPR_DEPTH = 256
pub struct TimingArc { pub related_pin: u32, pub sense: TimingSense{Positive,Negative,NonUnate}, pub kind: TimingType /* all Liberty timing_types */,
                       pub cell_rise, cell_fall, rise_transition, fall_transition, rise_constraint, fall_constraint: Option<Lut>,
                       pub related_output_pin: Option<u32>, pub when: Option<BoolExpr> }
pub struct Lut { pub index_1 /* slew ps */, pub index_2 /* load fF | constrained slew ps */, pub values /* row-major; ps or fJ */, pub variables: [TableVariable; 2] }
  // lookup(slew: Ps, load: Ff) -> Ps, lookup_constraint(related: Ps, constrained: Ps) -> Ps, interpolate(x1, x2) -> f64, scalar(v)
pub struct Sequential { pub clock_pin, data_pin, output_pin: u32, pub edge: ClockEdge, pub reset, set: Option<(u32, bool)>, pub kind: SequentialKind{FlipFlop,Latch,Statetable},
                        pub state: Option<u32>, pub inverted_output_pin: Option<u32>, pub next_state, clocked_on, clear, preset: Option<BoolExpr>,
                        pub clear_preset_var1/2: Option<ClearPresetValue>, pub statetable: Option<Statetable> }
pub struct LibraryUnits; pub struct LeakageState { when, power: Mw }; pub struct InternalPower { related_pin, when, rise_power, fall_power, power };
pub enum LibertyError { Syntax, UnexpectedEof, Unit, UnknownPin, Expression, Number, Semantic, Unsupported, TooLarge }  // span(), code(), to_diagnostic(file)
```

## eda-frontend — B2 implemented (track B): parsing

The elaboration contract of `docs/parallel-plan.md` §2 (`read_verilog`,
`Design`, `FrontendOptions`) is delivered in B3 on top of this API
(ADR-031).

* `parse_text(sources, name, text, opts) -> (SourceUnit, Diagnostics)`,
  `parse_file(sources, path, opts) -> (Option<SourceUnit>, Diagnostics)`
  (`None` only if the file cannot be read): never panic; diagnostics in
  discovery order; includes searched in the including file's directory,
  then `include_dirs`, and registered in `sources`.
* `SourceUnit`: every module of the file, also after errors (recovery);
  AST spans are call sites; `Module::directives` is the directive state at
  `module`; ANSI ports have inherited direction/type filled in.
* Languages: Verilog-2005; SystemVerilog subset listed in ADR-031
  (`.sv`/`.svh` or `PreprocessOptions::language`). Unsupported SV
  constructs are errors `V0302`; `specify` and UDPs are skipped with
  warning `V0301`.
* `Workspace`: `set_file` returns a new `FileId` when the text changes;
  `parse(file)` re-executes only if the text, the options or an include
  (resolution or text) changed (`stats().executions` counts runs).
* `print::expr_to_string`: fully parenthesised Verilog that parses back
  to the same tree.

```rust
pub struct PreprocessOptions { pub defines: Vec<(String, String)>, pub include_dirs: Vec<PathBuf>, pub language: Option<Language> }
pub fn parse_text(sources: &mut SourceMap, name: &str, text: &str, opts: &PreprocessOptions) -> (SourceUnit, Diagnostics);
pub fn parse_file(sources: &mut SourceMap, path: &Path, opts: &PreprocessOptions) -> (Option<SourceUnit>, Diagnostics); // None: unreadable
pub fn parse_source(file: FileId, name: &str, text: &str, opts, resolver: &mut dyn IncludeResolver) -> ParsedFile;
pub trait IncludeResolver { fn resolve(&mut self, name: &str, from: FileId) -> Option<(FileId, Arc<str>)>; }  // NoIncludes, FsIncludeResolver
pub struct ParsedFile { pub unit: SourceUnit, pub diagnostics: Vec<Diagnostic>, pub expansions: Vec<Expansion>, pub includes: Vec<FileId>, pub missing_includes }
pub struct Expansion { pub name: Symbol, pub call_site: Span, pub definition: Span, pub parent: u32 }
pub struct DirectiveState { pub default_nettype: DefaultNettype, pub timescale: Option<Symbol>, pub celldefine: bool, pub unconnected_drive: Option<bool> }
pub enum Language { Verilog2005, SystemVerilog }   // from_file_name: .sv/.svh = SV
pub struct Token { pub kind: TokenKind, pub text: Symbol, pub span: Span /* physical */, pub site: Span /* call site */, pub expansion: u32, pub flags: u8 }
pub enum FrontendError { Io { path, source }, Query(QueryError) }   // to_diagnostic()
// incremental (eda_query): inputs SourceText(FileId→SourceInput{name,text}), Options(()→Arc<PreprocessOptions>), IncludeLookup((String, FileId)→Option<FileId>); query ParseFile(FileId→Arc<ParsedFile>)
pub struct Workspace;  // new(opts), set_options, set_file(path, text) -> FileId (new id on change), load(path), file_id(path), parse(file) -> Result<Arc<ParsedFile>, FrontendError>, sources(), stats()
pub mod ast {  // flat arenas, typed u32 ids, List<T> ranges (Ast::list / push_list), names: Names (Interner with content Eq)
  SourceUnit { ast: Ast, items: List<ItemId>, file, language }  // modules(), module(name)
  Ast { exprs, stmts, items, modules, types, dims, decls, ports, conns, insts, case_items, gen_arms, attrs, events, timings, enum_members, net_assigns, delays }
  ExprKind { Ident, Number(Number{size,signed,base,based,digits}), UnbasedUnsized, Real, Str, Unary, Binary, Cond, Concat, Replicate, Index, Slice{kind: Range|PlusUp|MinusDown},
             Member, Call, SysCall, Cast{target: Expr|Type|Signed|Unsigned}, MinTypMax, Empty }
  StmtKind { Null, Block{par,label,stmts}, Decl, Assign{op,nonblocking,lhs,rhs,timing}, IncDec, If{qualifier}, Case{kind: Case|Casez|Casex, items}, For, While, DoWhile, Repeat,
             Forever, Timed{timing,body}, Wait, Trigger, Expr, Disable, Return, Break, Continue, ProcAssign, Assert }
  ItemKind { Module, Primitive, Decl(Decl{kind: Net|Var|Param|Localparam|Specparam|Genvar, ty, names, delay}), PortDecl, Typedef, ContAssign, Always{kind: Always|Comb|Ff|Latch},
             Initial, Final, Function(Subroutine), Task(Subroutine), Instance{module,params,instances}, Gate, Defparam, Generate, GenBlock, GenIf, GenCase, GenFor, Specify, Assertion }
  Module { kind, name, params: List<ItemId>, ports: List<PortId>, ansi, items, directives: DirectiveState, attrs, end_label, span }
  Port { dir, net, var, ty, name, dims, default, expr, attrs, span }  // ANSI: direction/type inherited; non-ANSI: name and/or expr
  DataType { kind: TypeKind{Implicit, Reg, Logic, Bit, Integer, Int, Shortint, Longint, Byte, Time, Real, Shortreal, Realtime, String, Event, Void, Named, Enum{base, members}}, signing, packed }
}
pub mod print { pub fn expr_to_string(ast: &Ast, e: ExprId) -> String; }   // fully parenthesised; parse ∘ print is the identity on trees
pub mod diag::code { LEX V0001, PP_* V0101–V0108, SYNTAX V0201, LABEL V0202, LITERAL V0203, SKIPPED V0301, UNSUPPORTED V0302, LIMIT V0303, IO V0401 }
pub const MAX_ERRORS = 200, MAX_EXPANSION_DEPTH = 256, MAX_INCLUDE_DEPTH = 32, MAX_EXPANSIONS = 2^20, MAX_TOKENS = 2^22;
```

## eda-ml — planned (chat 5, stage 12)

Graph features, model inference (`candle` default, `ort` feature) and
predictors used by the flow, the e-graph extractor and the RL
environment.

```rust
pub struct FeatureSpec { pub node: Vec<NodeFeature>, pub edge: Vec<EdgeFeature>, pub version: u32 }
pub struct GraphTensor {                                  // COO, row-major, see docs/rl-env-plan.md
    pub num_nodes: usize, pub node_dim: usize, pub x: Vec<f32>,                 // [num_nodes × node_dim]
    pub edge_index: Vec<i64>,                                                     // [2 × num_edges], src row then dst row
    pub edge_dim: usize, pub edge_attr: Vec<f32>,                                 // [num_edges × edge_dim]
    pub global: Vec<f32>,
}
pub fn aig_features(aig: &Aig, spec: &FeatureSpec) -> GraphTensor;               // O(n + e), deterministic node order = node index

pub trait Model: Send + Sync {
    fn spec(&self) -> &FeatureSpec;
    fn predict(&self, g: &GraphTensor) -> Result<Prediction, MlError>;          // Prediction { graph: Vec<f32>, node: Option<Vec<f32>> }
}
pub enum Runtime { Candle, Ort }
pub fn load_model(path: &Path, runtime: Runtime) -> Result<Box<dyn Model>, MlError>;   // safetensors / ONNX + spec sidecar
pub struct TimingPredictor(Box<dyn Model>);  pub struct CongestionPredictor(Box<dyn Model>);
pub struct ExtractionCostModel(Box<dyn Model>);   // implements eda_egraph::CostModel via cached per-class scores
```

Contract: feature extraction is a pure function of the graph and `spec`
(versioned; a model refuses a mismatching spec with `MlError::Spec`);
inference is CPU-deterministic with a fixed intra-op thread count; models
never mutate designs — they only score; every ML-guided decision has a
classical fallback selected when a model is absent.
