# HANDOFF — FerriteEDA, after chat 1

## 1. Version and status

* Workspace version `0.1.0`, edition 2024, MSRV **1.88** (CI-checked),
  dev toolchain **1.97.0**; license `Apache-2.0 OR MIT`.
* Branch `claude/affectionate-allen-jp861e`.
* **Done:** stage 0 (workspace, `eda-core`, `eda-query`, CI), stage 1
  (`eda-ir`, complete per §6 of the master prompt), stage 2 (`eda-sat`,
  `eda-verify` incl. IC3/PDR; CEC verified on all 15 EPFL designs after
  random rewrites; DRAT verified by `drat-trim`).
* **Moved out of chat 1, with reason:** Craig interpolation → stage 3 (needs
  LRAT/antecedent logging; interface fixed in ADR-012). Kissat/Bitwuzla FFI
  → when a client needs them (ADR-011: Kissat lacks incremental API;
  Bitwuzla is word-level). Liveness (AIGER `J`/`F` are parsed and kept, not
  checked) → with `eda-frontend` assertions.

## 2. File tree

```
Cargo.toml  Cargo.lock  rust-toolchain.toml  rustfmt.toml  clippy.toml  deny.toml
LICENSE-APACHE  LICENSE-MIT  README.md  HANDOFF.md
.github/workflows/ci.yml        ci/bench-compare.sh
supply-chain/{config.toml,audits.toml,imports.lock}      # cargo-vet
docs/{algorithms.md,api-contracts.md,rl-env-plan.md,parallel-plan.md}  docs/adr/{README.md,ADR-001…ADR-022,ADR-030,ADR-031}
docs/parallel/{A3-PLAN,STATUS-A,STATUS-A3.1,HANDOFF-A3.1,STATUS-A3.2,HANDOFF-A3.2,STATUS-A3.3,HANDOFF-A3.3,STATUS-A3.4,HANDOFF-A3.4,STATUS-A3.5,HANDOFF-A3.5,STATUS-B,HANDOFF-B}.md
fuzz/{Cargo.toml,fuzz_targets/{aiger_ascii,aiger_binary,blif,dimacs_solve,drat_parse,genlib,liberty,verilog}.rs}
crates/eda-core/src/{lib,arena,bitset,diag,hash,index,intern,par,rng,telemetry,units}.rs
crates/eda-query/src/lib.rs   tests/incremental_props.rs
crates/eda-ir/src/{lib,lit,aig,builder,analysis,cuts,npn,tt,sim,power,netlist,error}.rs  src/aig/choice.rs
crates/eda-ir/src/io/{mod,aiger,blif,dot}.rs
crates/eda-ir/tests/{arithmetic,choices,cuts_npn,structural}.rs tests/common/mod.rs
crates/eda-ir/benches/aig.rs  examples/abc_compare.rs
crates/eda-sat/src/{lib,types,clause,heap,restart,proof,dimacs,drat,generate,solver,inprocess,backend}.rs
crates/eda-sat/src/bin/eda-sat.rs  tests/solver.rs  benches/sat.rs
crates/eda-verify/src/{lib,encode,miter,cec,mc,pdr,sec,trace,cdc,mutate}.rs
crates/eda-verify/tests/{cec_epfl,model_checking}.rs  tests/data/epfl/*.aig (15 + LICENSE)
crates/eda-verify/benches/verify.rs  examples/epfl_cec.rs
crates/eda-egraph/src/{lib,lang,rules,tt,window,extract,cost}.rs
crates/eda-synth/src/{lib,script,verify,balance,dag,rewrite,refactor,sop,resub,fraig,egraph,dch,exact}.rs  src/dch/sweep.rs
crates/eda-synth/examples/{epfl_synth,epfl_dch,gen_npn4}.rs  tests/synth.rs  crates/eda-ir/src/npn/library.rs
crates/eda-map/src/{lib,error,order,cuts,lut}.rs  src/lut/network.rs
crates/eda-map/src/cell/{mod,library,expr,genlib,gate,matching,supergate,mapper,netlist,liberty,nldm}.rs
crates/eda-map/tests/{lut_props,lut_epfl,cell_genlib,cell_match,cell_supergate,cell_map,cell_liberty}.rs  tests/data/cells.genlib
crates/eda-map/benches/{lut,cell_map}.rs  examples/{epfl_lut,epfl_cell}.rs   fuzz/fuzz_targets/genlib.rs
crates/eda-liberty/src/{lib,error,syntax,expr,lut,model,semantic}.rs
crates/eda-liberty/tests/{sky130,errors,props,semantic}.rs  tests/data/{sky130_fd_sc_hd_excerpt.lib,LICENSE,NOTICE}
crates/eda-liberty/benches/liberty.rs   fuzz/fuzz_targets/liberty.rs
crates/eda-frontend/src/{lib,token,lexer,preproc,diag,ast,print,query}.rs  src/parser/{mod,expr,stmt,decl,item}.rs
crates/eda-frontend/tests/{constructs,preproc,errors,props,corpus,query}.rs
crates/eda-frontend/tests/data/{counter.v,gen.v,alu.sv,legacy.v,inc/defs.vh,picorv32_excerpt.v,LICENSE.picorv32}
crates/eda-frontend/benches/frontend.rs  examples/parse_corpus.rs   fuzz/fuzz_targets/verilog.rs
```

## 3. Public API (signatures only; frozen)

### eda-core
```rust
pub trait Idx: Copy + Eq + Ord + Hash + Debug + 'static { fn from_usize(usize) -> Self; fn try_from_usize(usize) -> Option<Self>; fn index(self) -> usize; }
macro_rules! define_index { ($vis struct $Name;) }     // u32 newtype: from_raw/raw/index/is_valid, INVALID = u32::MAX
pub fn len_u32(len: usize, what: &'static str) -> u32; // checked index conversion (panics with message on overflow)
pub struct IndexVec<I: Idx, T>;  // new/with_capacity/from_raw/from_elem_n/from_fn_n/push→I/pop/len/get/get_mut/iter/
                                 // iter_enumerated/indices/resize/ensure_contains/truncate/pick2_mut/slice/map; Index<I>
pub struct Arena<I, T>;          // alloc→I, alloc_extend→Range<I>, get, iter
pub struct SliceArena<I, T>;     // CSR: push_slice/push_iter/push_elem+finish_slice→I, get(I)→&[T], from_pairs
pub struct BitSet; pub struct IdxBitSet<I>;  // new/full/insert/remove/contains/count/union_with/intersect_with/subtract/is_subset/iter
pub struct DetRng;               // xoshiro256**: seed_from_u64, fork(stream), next_u64/u32/f64/bool, below, below_usize,
                                 // range_inclusive, chance, biased_word, shuffle, fill_u64, jump
pub mod par { pub const DEFAULT_CHUNK: usize; pub fn chunked_map_fold(..); pub fn det_sum(..) -> f64; pub fn pairwise_sum(&[f64]) -> f64; pub fn det_argmax(..); }
pub struct Interner; pub struct Symbol;      // intern(&str)→Symbol, get, resolve, try_resolve
pub struct Diagnostic; pub struct Diagnostics; pub struct SourceMap; pub struct Span; pub struct FileId; pub enum Severity; pub struct Label;
pub mod units { Ps, Ff, Um, Mw, KOhm, Volt, Ghz (f64 newtypes, total_cmp), Dbu(i64) }
pub mod telemetry { PhaseTimer::start(name), PhaseStats::{record,time,report}, init_subscriber() }
pub mod hash { FxHashMap, FxHashSet, FxBuildHasher, fx_hash, mix64 }
```

### eda-query
```rust
pub trait InputQuery: 'static { type Key: Clone+Eq+Hash+Debug+Send; type Value: Clone+Eq+Debug+Send; }
pub trait Query: 'static { type Key: Clone+Eq+Hash+Debug+Send; type Value: Clone+Eq+Debug+Send; fn execute(ctx: &mut QueryCtx<'_>, key: &Self::Key) -> Result<Self::Value, QueryError>; }
pub struct Engine;  // new, set_input::<I>(k, v), remove_input, input::<I>(&k), get::<Q>(&k), revision, bump_revision,
                    // cancellation_token, stats::<Q>() -> QueryStats, memo_count::<Q>, retain_memos::<Q>(pred)
pub struct QueryCtx<'a>; // get::<Q>, input::<I>, check_cancelled, revision
pub enum QueryError { Cancelled, Cycle{..}, MissingInput{..}, Failed{..} }   pub struct Revision(pub u64); pub struct CancellationToken;
```

### eda-ir
```rust
pub struct AigNode(u32); pub struct AigLit(u32);   // lit = node<<1 | compl; FALSE=0, TRUE=1, INVALID; not/regular/is_compl/xor_compl; `!`, `^ bool`
pub enum NodeKind { Const0, Input, Latch, And, Dead }   pub enum LatchInit { Zero, One, X }
pub struct Reset { pub signal: AigLit, pub kind: ResetKind /* Sync|Async */, pub value: bool }
pub struct Latch { pub node: AigNode, pub next: AigLit, pub init: LatchInit, pub enable: Option<AigLit>, pub reset: Option<Reset>, pub domain: ClockDomainId }
pub struct StrashConfig { pub two_level: bool }   // default true
impl Aig {
  new, with_config, reserve, add_input/add_named_input/add_inputs, add_output/add_named_output/set_output,
  add_latch(init)->(LatchId, AigLit), add_latch_in(init, domain), set_latch_next/enable/reset/init, add_clock_domain(name, edge),
  add_bad, add_constraint, add_justice, add_fairness, names (set/get for nodes, outputs, inputs, latches), interner,
  num_nodes/num_ands/num_inputs/num_outputs/num_latches, kind, is_ci, is_live, fanin0, fanin1, fanins, refs, level,
  fanouts, fanout_count, input(i), inputs, input_index, latch_index, output(i), outputs, latch(i), latches,
  clock_domains, bad, constraints, justice, fairness, and_nodes, live_nodes, for_each_sink, stats, check_lit,
  and(a,b)->AigLit /*strash*/, find_and, add_choice(repr, alt)->Result, is_choice_repr, choice_repr, choices(repr),
  num_choices, clear_choices, in_tfi, in_choice_tfi, in_choice_tfi_with(target, from, &mut ChoiceScratch)->bool,
  replace(old, new)->Result, remove_dangling()->usize, compact()->Remap,
  dfs_from_sinks(with_choices), dfs_post_order(roots), lower_latch_controls(allow_async)->Result, check()->Result
}
impl Aig /* builder */ { or, xor, xnor, mux, maj, and_n, or_n, xor_n, half_adder, full_adder, ripple_adder(a,b,cin),
  kogge_stone_adder(a,b,cin), subtract, equal, less_than(a,b,signed), array_multiplier, add_word_input(name,n), add_word_output(name,bits) }
pub struct Remap;  // node(n)->Option<AigLit>, lit(l)->Option<AigLit>
pub struct ChoiceScratch;  // reusable epoch-stamped marks: new(); Clone gives empty marks
pub mod analysis { topo_order, levels, reverse_levels, depth, enum DelayModel{Unit, Weights(Vec<f64>)}, analyze_timing(aig,&model,period)->Timing
  (slack, max_arrival, worst_slack, endpoints), critical_path(aig,&t)->Option<Path>, k_worst_paths(aig,&t,&model,k)->Vec<Path>, mffc(aig, root)->Mffc }
pub mod cuts { CutParams{max_leaves:6, max_cuts:8, truth:true, priority:CutPriority::Depth}, enumerate_cuts(aig,&p)->CutSet, CutSet::cuts(n)->&[Cut],
  Cut{signature, truth: u64, depth, area_flow; leaves(), size(), is_subset_of}, cone_truth(aig, root, leaves)->Option<u64> }
pub mod npn { NPN4_CLASSES=222, canonicalize(u16)->u16, canonicalize_with_transform, apply, class_representatives, canonicalize_word(u64)->u16 }
pub mod tt { TruthTable (≤16 vars), cofactor0/1, has_var, support, flip_var, swap_adjacent, stretch, replicate, VAR_MASKS }
pub mod sim { BLOCK=4, Patterns{zeros, random, random_for(aig,words,seed), word, ci_words(_mut), extended}, simulate(aig,&p)->Result<SimValues>,
  simulate_lits, simulate_outputs, exhaustive(aig)->Result<Vec<TruthTable>>, XPolicy, simulate_sequential(..)->Result<SeqTrace>,
  signatures(aig,words,seed), signatures_from, equivalence_classes(aig,&sim)->Vec<Vec<AigLit>> }
pub mod power { signal_probabilities(aig, ci_prob), activity_from_probabilities, simulated_activity, PowerModel, estimate_dynamic_power->PowerReport }
pub mod io { read_aiger(&[u8]), read_aiger_with(.., ReadOptions), write_aiger(aig, w, AigerFormat::{Ascii,Binary}), to_aiger_bytes,
  read_blif(&str), write_blif(aig)->Result<String>, to_dot(aig, &DotOptions)->String }
pub mod netlist { Netlist{new, add_generic_library, add_leaf_cell, add_module, add_net, add_port, add_instance, set_top, validate, flatten(top),
  from_aig(aig, name), to_aig(module)}, Module, Instance, Port, PortDir, LeafCell, CellRef, GENERIC_CELLS }
pub enum IrError { InvalidLiteral, DeadNode, NotAnAnd, ReplaceConstant, WouldCreateCycle, Invariant, InvalidChoice, Parse, Unsupported, TooManyInputs, Shape, Io } // to_diagnostic(file)
```

### eda-sat — see `docs/api-contracts.md` §eda-sat (full signatures and contract)
```rust
Var, Lit (MAX_VARS = 2^30), SolveResult{Sat,Unsat,Unknown}, SatError, Solver (+SolverConfig, SolverStats, Heuristic{Vsids,Lrb,Chb},
RestartPolicy{Glucose,Luby{unit},Hybrid}), trait SatBackend {name,new_var,num_vars,add_clause,solve_with,value,failed,freeze,set_conflict_limit,solve},
CadicalBackend (feature "cadical"), Cnf/parse_dimacs/write_dimacs, Proof/ProofFormat/ProofStep, check_drat/parse_drat, generate::*
```

### eda-verify
```rust
pub enum VerifyError { Interface(String), Unsupported(String), Ir(IrError), Limit, Internal(String) }
// encode
pub fn fresh<S: SatBackend + ?Sized>(s: &mut S) -> Lit;  and_clauses, xor_clauses, or_lit(s, lits, const_true)
pub struct Encoder;  // new, bind(n, lit), get(n), const_true(s), lit(aig, s, AigLit) -> Lit   (lazy Tseitin of the cone)
pub enum InitMode { Reset, Free }  pub struct Unroller;  // new(mode), num_frames, get(f, n), lit(aig, s, frame, AigLit)
// miter
pub struct Joint { pub aig: Aig, pub pairs: Vec<(AigLit, AigLit)>, pub num_output_pairs: usize }
pub fn joint(a, b) -> Result<Joint>; pub fn product(a, b) -> Result<Aig>; pub fn properties(aig) -> Vec<AigLit>;
pub fn prepare(aig) -> Result<(Aig, AigLit)>;  // lowers latch controls, ORs all bad outputs
// cec
pub struct FraigOptions { pub sim_words: usize /*16*/, pub seed: u64, pub conflict_limit: Option<u64> /*1000*/, pub max_retries: usize /*2*/ }
pub struct FraigStats { initial_classes, sat_calls, proved, structural, disproved, undecided }
pub struct FraigResult { pub aig: Aig, pub map: Vec<AigLit>, pub stats: FraigStats }
pub fn fraig(aig: &Aig, opts: &FraigOptions) -> Result<FraigResult, VerifyError>;
pub enum ComparePoint { Output(usize), NextState(usize) }
pub enum CecVerdict { Equivalent, NotEquivalent { point, inputs: Vec<bool>, latches: Vec<bool> }, Undecided { points } }
pub struct CecOptions { pub fraig: FraigOptions, pub final_conflict_limit: Option<u64> }
pub struct CecReport { pub verdict: CecVerdict, pub stats: FraigStats, pub merged_points: usize }
pub fn cec(a: &Aig, b: &Aig, opts: &CecOptions) -> Result<CecReport, VerifyError>;
pub fn cec_with<S: SatBackend>(a, b, opts, solver: S) -> Result<CecReport, VerifyError>;
pub fn eval_point(g, p, inputs, latches) -> bool;
// model checking
pub struct Invariant { pub cubes: Vec<Vec<(usize, bool)>> }       // ∧ ¬cube over latch indices
pub enum Certificate { Induction { k }, Invariant(Invariant), Combinational }
pub enum SafetyResult { Safe(Certificate), Unsafe(Trace), Unknown { depth: usize } }
pub struct BmcOptions { pub max_depth: usize, pub conflict_limit: Option<u64> }
pub fn bmc(aig, &BmcOptions) -> Result<SafetyResult>;  pub fn k_induction(aig, &BmcOptions) -> Result<SafetyResult>;
pub fn check_invariant(aig, &Invariant) -> Result<bool>;
pub struct PdrOptions { pub max_frames: usize /*200*/, pub conflict_limit: Option<u64>, pub generalize: bool }
pub fn pdr(aig, &PdrOptions) -> Result<SafetyResult>;  pub fn pdr_with_stats(aig, &PdrOptions) -> Result<(SafetyResult, PdrStats)>;
pub struct SafetyOptions { pub bmc_depth: usize /*10*/, pub kind_depth: usize /*4*/, pub pdr: PdrOptions }
pub fn check_safety(aig, &SafetyOptions) -> Result<SafetyResult>;   // BMC → k-induction → PDR
pub fn sec(a, b, &SafetyOptions) -> Result<SafetyResult>;  pub fn sec_product(a, b) -> Result<Aig>;
// traces, CDC, mutation
pub struct Trace { pub init: Vec<bool>, pub inputs: Vec<Vec<bool>> }  // len, simulate(aig)->TraceValues, violates(aig)
pub fn write_vcd(aig, &Trace, w: &mut impl Write) -> io::Result<()>;
pub fn cdc::cdc_analysis(aig) -> CdcReport { crossings: Vec<Crossing{from,to,from_domain,to_domain,kind}>, reconvergence, reset_crossings }
pub enum CrossingKind { Synchronized{..}, SingleFlop, Combinational }
pub fn mutate::random_rewrite(aig, seed, percent) -> Aig;  pub fn mutate::inject_fault(aig, seed) -> (Aig, Option<AigNode>);
```

## 4. Invariants and contracts

* **Literals.** `AigLit = 2·node + compl`; node 0 = const false; CIs are
  PIs then latch outputs in creation order; ANDs are created after their
  fanins (index order is topological for every graph built through the
  API or read from AIGER). `MAX_NODE = 2³¹ − 2`. SAT `Lit = 2·var + neg`,
  0-based vars; DIMACS is 1-based.
* **Strash.** `Aig::and` canonicalises (smaller fanin first), applies
  one- and two-level rules (when `two_level`), returns an existing node if
  present. No two live ANDs have the same fanin pair. `check()` verifies
  this plus refs/fanouts/levels/choices.
* **Ownership.** All graph data in SoA `Vec`s owned by `Aig`; indices are
  never reused except through `compact()`, which returns `Remap`
  (old → new literal, `None` if removed). Choice members carry virtual
  references (ADR-005). Choice classes: `add_choice` keeps the class
  graph acyclic (one search per member when the member has no
  references, two otherwise); `compact` carries classes over unchecked
  when it only renumbers, and re-adds them with checks otherwise;
  `remove_dangling` drops a class whose nodes are all unreferenced
  (ADR-018).
* **Sequential semantics.** Latches update on their domain's edge; enable
  and sync/async reset are attributes; `lower_latch_controls(true)` turns
  them into plain next-state logic (async reset sampled at the edge).
  `LatchInit::X` = free initial value (InitMode::Free).
* **Verification soundness.** Every `NotEquivalent`/`Unsafe` result is
  replayed by simulation before being returned (`eval_point`,
  `Trace::violates`); every `Safe(Invariant)` passes `check_invariant`;
  FRAIG merges only SAT-proven pairs.
* **SAT.** See api-contracts.md (models, cores, freezing, limits, proofs).
* **Determinism (ADR-015).** Fx hashing (no random state); all randomness
  from `DetRng` with explicit seeds, forked per logical task; parallel
  reductions via `eda_core::par` (fixed chunking, pairwise sums) — results
  independent of thread count.
* **Units.** `Ps`, `Ff`, `Um`, `Mw`, `KOhm`, `Volt`, `Ghz` (f64 newtypes),
  `Dbu` (i64). The AIG timing model in `analysis` is unitless (unit or
  user weights).
* **AIGER I/O.** The writer emits the ANDs reachable from sinks in DFS
  order (dangling ANDs are dropped), so its output is canonical: writing
  what was read and reading it back reproduces the bytes (both fuzz
  targets check this). The reader drops every `\r` before a `\n`; the
  writer refuses names and comments that hold a `\n` or end in `\r`.
* **Mapping.** Mappers visit choice classes in `class_order`; cut leaves
  are class nodes and cut truth tables are functions of the class
  representative (members' phases applied). A `LutNetwork` lists LUTs in
  topological order. Its outputs are complemented only for constants,
  since complements are materialised as LUTs and counted. Every mapping
  in tests, examples and tables is CEC-proven.
* **Cell mapping.** `map_cells` maps a combinational AIG with or without
  choices (latches: `CellError::Sequential`); every result in tests and
  tables is proven equivalent with `eda_verify::cec` on
  `CellNetlist::to_aig`. Delays are load-independent
  (`Pin::delay` = max block delay); area recovery keeps the delay of the
  delay round (or the given target, `CellMapStats::required`) from either
  start cover (`RecoveryStart::AreaFlow` default, `DelayCover` = ABC):
  the cover takes the first of A, D and the delay round's implementation
  P that meets the required time, and P always does (ADR-022).
  Deterministic, single-threaded.
  `to_blif` output is read by ABC after `read_genlib` (`.gate` lines,
  inputs `pi<i>`, outputs `po<i>`).
* **Liberty mapping.** `from_liberty` keeps Liberty cell names, pin names
  and input order; functions come from `BoolExpr` (never genlib text);
  multi-output, `dont_use`, sequential, tri-state, >6-input and 0-input
  cells are skipped and counted; constants are ABC's `_const0_`/`_const1_`
  (area 0). Derivation = ABC `read_lib` (unit delay by default, `-G`
  NLDM-derived per function class), equal to ABC's genlib. `nldm_timing`
  follows ABC `stime` conventions (merged worst-case arc per input, PI
  slew 0, PO load 0, no wire load; ADR-021) and equals ABC's `stime` on
  our BLIFs; ps, fF, µm².
* **Liberty.** `parse_liberty` never panics and never recurses over the
  input's nesting (flat SoA syntax tree; shunting-yard expressions with a
  height limit of 256). All values are normalised at parse time: ps, fF,
  mW, V, fJ (internal power), area as written (µm²). `Cell::pins` lists
  inputs first in declaration order, then the other pins; `pg_pin` and
  `test_cell` pins are not pins. `Pin::function` is over input indices and
  set only for functions of inputs; other expressions use cell variables
  (`i < pins.len()` = pin, `pins.len() + k` = state variable `k`).
  `Lut` is normalised so `index_1` is the related-pin transition and
  `index_2` the load (or constrained transition); `lookup` is exact on
  grid points, bilinear inside, linear extrapolation outside.
  `related_pin : "A B"` gives one arc per pin. Every error carries a span.
  Liberty expression precedence is `!`/`'` > `^` > AND > OR (unlike
  genlib).
* **Verilog front end.** Never panics; nothing recurses over input
  nesting (preprocessor source stack, explicit-stack automata for
  expressions, statements and items, iterative printer, `Box`-free AST),
  so 100 k-deep nesting parses on a 2 MiB stack. Every token keeps its
  physical `span` and its call-site `site`; AST spans are sites (always in
  the compiled file or an include). Diagnostics have a code and a primary
  span; macro tokens add labels at the body and the `define`. Recovery at
  statement and item level; ≤ 200 errors per file. Operator precedence is
  1364-2005 Table 5-4 (binary left-associative, `?:` right). ANSI ports
  carry inherited direction/type; `var` follows 1800-2017 §23.2.2.3. SV
  keywords only in `.sv`/`.svh` (or `language`). Per-file compilation
  units (macros do not leak between files). `Workspace::parse` of an
  unchanged file is a memo hit; a changed file gets a new `FileId`.
* **Errors.** Libraries: `thiserror` enums, no panics on input data;
  binaries/examples: `anyhow`. `#![forbid(unsafe_code)]` everywhere.

## 5. ADR registry

| ADR | Decision |
|---|---|
| 001 | Only implemented crates are workspace members; a crate joins with its stage |
| 002 | SoA storage, typed `u32` indices (`define_index!`), arenas/CSR, iterative traversals, no `Rc/RefCell` |
| 003 | `AigLit = 2·node + compl`, node 0 = const false, `MAX_NODE = 2³¹−2` |
| 004 | `FxHashMap<u64, AigNode>` strash with Brummayer–Biere two-level rules; `replace` cascades like ABC `Aig_ObjReplace` |
| 005 | Choices as rings per representative with phase and virtual references |
| 006 | Block simulation `[u64; 4]` autovectorised, rayon over blocks, no `std::simd` |
| 007 | clippy pedantic + documented allow-list; `forbid(unsafe_code)`; `todo!/unimplemented!` denied |
| 008 | Toolchain 1.97.0 pinned, MSRV 1.88; cargo-deny, cargo-vet (imports), CycloneDX SBOM |
| 009 | In-house red-green query engine (`eda-query`) instead of salsa (API stability, no macros) |
| 010 | Own CDCL in safe Rust: arena clauses, 2WL+blockers, LBD tiers, EVSIDS/LRB/CHB, inprocessing, DRAT |
| 011 | External solvers only behind `SatBackend`; CaDiCaL feature now; Kissat/Bitwuzla later |
| 012 | Craig interpolation deferred to stage 3 with LRAT; `InterpolatingBackend` interface fixed |
| 013 | CEC = joint AIG + FRAIG sweeping; SEC = product + BMC → k-ind → PDR; every verdict certified/replayed |
| 014 | `tracing` in libraries only; subscribers in binaries; `PhaseTimer` conventions |
| 015 | Determinism: Fx hashing, seeded `DetRng` streams via `fork`, fixed-chunk reductions |
| 016 | `eda-egraph`: egg (deterministic), truth-table analysis + functional merging, windows with shared signals, candidates ranked by exact cost models, verified splicing |
| 017 | `eda-synth`: append-only `PassId` registry, ABC script syntax and aliases, every pass checked (simulation or SAT CEC), required-level depth preservation, DAG-aware in-place gain, NPN-4 library from own SAT exact synthesis |
| 018 | dch: choice graph rebuilt in topological order over representatives (one cycle-check direction), epoch-stamped marks, unchecked class transfer in compact, own equivalence sweep with cut-based proofs; ABC's snapshots; factoring memo in `rf` |
| 019 | `eda-map`: one priority-cut engine with choices ranked by the mapper (`CutRanking`), flat recycled arena; LUT flow = ABC `if` (delay, preprocessing, area flow, exact area under required times) plus a portfolio branch; complemented outputs materialised |
| 020 | `eda-map` cell mapping: genlib library model (load-independent pin delays), `&nf`-style Boolean matching of all pin permutations and phases with phase-aware dominance, supergates, ABC `&nf` flow (D/A per phase, area flow, exact area) on the shared cut engine, mapped BLIF for ABC cross-checks |
| 021 | `eda-map` Liberty libraries: ABC `read_lib` derivation (unit delay by default, `-G` NLDM-derived delays per function class), worst-case arc merging, NLDM static timing with ABC `stime` conventions; multi-output cells skipped |
| 022 | Cell-mapping area recovery starts from the delay round's area-flow cover (ABC: delay cover), delay-round implementation as the sound fallback, A among implementations meeting the required time, three exact-area rounds, supergates only where cells miss the required time in area-flow rounds; delay-optimal default kept |
| 030 | `eda-liberty`: hand-written iterative lexer/parser (flat SoA tree, spans), semantic model normalised to ps/fF/mW at parse time, Liberty precedence, cell variables for state expressions, transposed NLDM tables, explicit `Unsupported` for buses/banks/3-D tables |
| 031 | `eda-frontend` core: token-level preprocessor with physical/call-site spans and expansion records, recursion check through the expansion chain and size limits; explicit-stack automata for expressions (1364-2005 precedence), statements and generate items; flat `u32`-id AST; recovery at statement/item level; `ParseFile` query with include lookups as inputs |

## 6. Dependencies (`[workspace.dependencies]`, locked versions)

| Crate | Req | Locked | Used by |
|---|---|---|---|
| rustc-hash | 2.1 | 2.1.4 | eda-core (Fx maps) |
| hashbrown | 0.16 (inline-more) | 0.16.1 | eda-core |
| rayon | 1.11 | 1.12.0 | eda-core, eda-ir |
| thiserror | 2.0 | 2.0.21 | all libraries |
| tracing | 0.1 | 0.1.44 | all libraries |
| tracing-subscriber | 0.3 (fmt, env-filter) | 0.3.23 | eda-core (optional init) |
| anyhow | 1.0 | 1.0.105 | eda-sat CLI |
| miette | 7.6 (fancy) | — (declared for future binaries) | — |
| cadical | 0.1.16 | 0.1.16 | eda-sat feature `cadical` |
| egg | 0.11 (no default features, `deterministic`) | 0.11.0 | eda-egraph (ADR-016) |
| proptest | 1.7 | 1.12.0 | dev |
| criterion | 0.7 (no default features) | 0.7.0 | dev/bench |
| libfuzzer-sys | 0.4 | — | `fuzz/` (separate workspace) |

## 7. Quality status

* `cargo test --workspace`: **374 tests pass** (unit, integration,
  proptest, doctests incl. README snippets); with `--features cadical` the
  CaDiCaL cross-checks pass too. `DRAT_TRIM` set: proofs accepted by
  `drat-trim` (text + binary).
* `cargo clippy --workspace --all-targets -- -D warnings` clean (also with
  `cadical`); `cargo fmt --check` clean; `RUSTDOCFLAGS=-D warnings cargo doc`
  clean; `cargo +1.88 check --workspace --all-targets` passes;
  `cargo deny check` ok; `cargo vet --locked` ok (30 fully and 7 partially audited, 98 exempted).
* Benchmarks (4 vCPU Xeon 2.3 GHz): strash 1 M ANDs 124 ms; re-strash
  791 k ANDs 87 ms (ABC `&st` 120 ms); sim 4096 patterns × 40 k ANDs 2.0 ms;
  6-cuts C=8 on mult32 14.6 ms (ABC `cut` 10 ms); SAT: random 3-SAT 200 vars
  ×8 1.15 s (VSIDS), PHP(9,8) 221 ms; CEC EPFL vs 25 % rewrite: total 3.8 s
  for 15 designs (ABC `&cec` 43 s, dominated by `multiplier` 28.7 s vs our
  0.63 s); FRAIG results verified by ABC `&cec`. Full tables in README.
* **Known limitations / technical debt**
  1. No interpolation, no LRAT (ADR-012); no liveness checking.
  2. SEC uses the product machine without register correspondence
     (`scorr`-style induction); large sequential designs will need it
     (stage 5 together with retiming).
  3. Cut enumeration ~1.5× slower than ABC on mult32.
  4. LRB/CHB are 2–3× slower than EVSIDS on the benches; EVSIDS is default.
  5. CDC/RDC is structural only (no metastability/glitch modelling, no
     multi-bit gray-code recognition).
  6. Miri runs only subsets (eda-core, eda-query, eda-sat lib, selected
     eda-ir modules) with Tree Borrows, permissive provenance and
     ignore-leaks, because crossbeam-epoch (under rayon) fails Stacked
     Borrows / strict provenance; our crates contain no `unsafe`.
  7. GitHub Actions (PR #1): on `3ef5c48` every job passed (fmt, clippy,
     tests on Linux/macOS/Windows, MSRV, Miri, supply chain, bench
     regression, four of five fuzz targets) except the `aiger_binary` fuzz
     smoke, which found the repeated-`\r` bug fixed in `a7149dc` (its
     crash input and 150 s of local fuzzing per AIGER target pass).
     Earlier, CI fuzzing found a too-strict round-trip property (the
     writer drops dangling ANDs by contract) and the CI proptest an
     over-strict cut test (cut truth tables may differ from `cone_truth`
     on unreachable leaf values); all fixed with regression tests. `ci/local.sh` runs the same
     gates offline.
  8. `eda-query` is not yet used by other crates (first client: frontend).
  9. `cargo vet` has 105 exemptions to audit over time (77 before
     `eda-egraph` brought in `egg` and its dependencies; ADR-016).

## 8. Task for chat 2 (stages 3–5: synthesis)

Chat 2 runs as **two parallel tracks** — A (`eda-egraph`, `eda-synth`,
`eda-map`) and B (`eda-liberty`, `eda-frontend`); ownership, contracts,
milestones and sync points are in `docs/parallel-plan.md`. The list below
is the combined scope.

Order and mandatory interfaces:

1. **`eda-egraph`** (stage 3) — **done** (track A, milestone A1; API in
   `docs/api-contracts.md`, decisions in ADR-016, status in
   `docs/parallel/STATUS-A.md`). Original brief:
   Uses `Aig::{and, replace, add_choice, compact}`, `eda_ir::cuts` for
   windows, `eda_verify::cec` for window/regression checks. Also add LRAT
   antecedent logging to `eda-sat` and implement `InterpolatingBackend`
   (ADR-012) if budget allows.
2. **`eda-frontend`** (stage 4) — **B2 done** (track B: preprocessor,
   lexer, explicit-stack parser, AST, incremental parse; ADR-031; API in
   `docs/api-contracts.md`; picorv32 and yosys `tests/simple` 106/106
   parse, picorv32.v in 2.24 ms). Next: B3, elaboration to `eda_ir`
   (`read_verilog`, `Design`) with golden equivalence vs Yosys.
   Original brief: Verilog-2005 synthesizable subset +
   common SV constructs → `eda_ir::netlist::Netlist` → `Aig`
   (`Netlist::to_aig`); diagnostics via `eda_core::diag`; incremental
   elaboration through `eda_query::Engine`. Golden equivalence vs Yosys
   (`write_aiger`) on picorv32/ibex with `eda_verify::cec`/`sec`.
3. **`eda-liberty`** — **done** (track B, milestone B1; API in
   `docs/api-contracts.md`, decisions in ADR-030, status in
   `docs/parallel/STATUS-B.md`). sky130_fd_sc_hd tt (12.8 MB, 428 cells)
   reads in 38.9 ms (ABC `read_lib` 130 ms); functions and areas agree
   with ABC on every combinational output. Original brief: Liberty
   parser (NLDM, power tables; CCS optional), units in `eda_core::units`.
4. **`eda-synth`** (stage 5) — **done** (track A, milestone A2; API in
   `docs/api-contracts.md`, decisions in ADR-017, results in `README.md`
   and `docs/parallel/STATUS-A.md`). Deferred: SOP balancing (after the
   mapper), don't-care resubstitution, MIG algebra and retiming.
   Original brief:
   passes per contract: balance, SOP-balance,
   rewrite (NPN-4 library from `eda_ir::npn`), refactor, resub with
   SAT don't-cares (`eda_sat::SatBackend`), `fraig` (`eda_verify::fraig`),
   `dch` (choices), exact synthesis, MIG algebra, retiming; scripts
   `resyn2`, `compress2rs`; every pass CEC-checked in tests.
5. **`eda-map`** — **done** (track A, milestone A3, four agent
   sessions: `docs/parallel/A3-PLAN.md`). The shared base
   (`class_order`, `class_lit`); LUT mapping (A3.2: choice-aware priority
   cuts, `lut::map` as ABC `if`; EPFL 18,035 LUTs against ABC `if -K 6`
   19,708 at equal depth; ADR-019); standard-cell mapping on genlib
   libraries (A3.3: matching, supergates, `map_cells`; ADR-020; own
   37-cell library after A3.5's area recovery (ADR-022): area/delay
   119,873 / 1,364.8 against ABC `&nf` 119,474 / 1,387.2, and
   110,061 / 1,376.4 with 1 % delay relaxation); `dch` faster than ABC (A3.1: 4.8 s against 6.9 s,
   ADR-018). API in `docs/api-contracts.md`. sky130hd (A3.4, ADR-021):
   Liberty libraries derived as ABC `read_lib`, NLDM timing equal to ABC
   `stime`; EPFL with NLDM-derived delays: default 334,075 µm² /
   145,670 ps against ABC `&nf` 341,593 / 146,018, `dch` 310,849 /
   115,612 (ABC `&dch; &nf` 335,654 / 121,115).
   Open: load-aware sizing and buffering, multi-output cells, wire-load
   models in `eda-liberty`.
   Original brief: priority-cut LUT and standard-cell mapping with
   choices, area recovery; sky130hd via `eda-liberty`.
6. DoD: Verilog → sky130hd netlist with proven equivalence; EPFL AND
   count/depth vs ABC `resyn2` and `dch; if` in README; new ADRs from 016.

Rules: treat §3 as frozen (changes need an ADR with a migration diff);
keep `forbid(unsafe_code)`, pedantic clippy, determinism and the CI gates.
