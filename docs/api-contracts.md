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

## eda-egraph — planned (chat 2, stage 3)

Equality saturation over AIG windows using `egg` (`egglog` behind a
feature), extracting by depth/area/learned cost, returning either a
rewritten AIG or choice nodes (ADR-005).

```rust
pub enum BoolLang { Const(bool), Var(u32), Not(Id), And([Id; 2]), Or([Id; 2]), Xor([Id; 2]), Maj([Id; 3]), Mux([Id; 3]) } // egg::define_language!
pub struct WindowOptions { pub max_leaves: usize /* ≤ 12 */, pub max_nodes: usize /* ≤ 200 */, pub max_windows: usize, pub seed: u64 }
pub struct Window { pub root: AigNode, pub leaves: Vec<AigNode>, pub interior: Vec<AigNode> }
pub fn windows(aig: &Aig, opts: &WindowOptions) -> Vec<Window>;               // disjoint, topologically ordered

pub enum RuleSet { Boolean, BooleanArith /* + adders/comparators */, Custom(Vec<egg::Rewrite<BoolLang, ()>>) }
pub struct SaturationLimits { pub node_limit: usize, pub iter_limit: usize, pub time_limit: Duration }
pub trait CostModel: Sync {                                                      // monotone in child costs
    type Cost: Copy + Ord + Send;
    fn cost(&self, op: &BoolLang, child_costs: &[Self::Cost]) -> Self::Cost;
}
pub struct DepthCost; pub struct AreaCost; pub struct DepthThenArea;              // built-ins
pub struct LearnedCost<M: eda_ml::Model> { /* adapter, see eda-ml */ }

pub struct EgraphOptions { pub windows: WindowOptions, pub rules: RuleSet, pub limits: SaturationLimits, pub emit: Emit /* Rewrite | Choices */, pub verify: bool }
pub struct EgraphReport { pub ands_before: usize, pub ands_after: usize, pub depth_before: u32, pub depth_after: u32, pub windows: usize, pub saturated: usize, pub egraph_nodes: usize }
pub fn optimize(aig: &Aig, opts: &EgraphOptions, cost: &dyn CostModel<Cost = u64>) -> Result<(Aig, EgraphReport), EgraphError>;
pub fn to_choices(aig: &mut Aig, opts: &EgraphOptions) -> Result<EgraphReport, EgraphError>; // adds alternatives via Aig::add_choice
```

Contract: window extraction is deterministic (sorted by root index); each
window is rebuilt with `Aig::and` (strash) and spliced with `Aig::replace`;
with `verify = true` the window (leaves as free inputs) is checked with
`eda_verify::cec` before splicing, otherwise in tests only. Rules are
sound Boolean identities; extraction never increases the chosen cost of a
window (otherwise the window is left unchanged). Limits bound memory and
time per window.

## eda-synth — planned (chat 2, stage 5)

Technology-independent optimisation passes over `eda_ir::Aig` with an
ABC-compatible script language; the pass registry is the action space of
the synthesis RL agent.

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
