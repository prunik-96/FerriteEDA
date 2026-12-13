# ADR-016 — eda-egraph: equality saturation on AIG windows with egg

**Context.** Stage 3 calls for equality saturation over AIG windows that
returns either a rewritten AIG or choice nodes for mapping (ADR-005),
extracting by depth, area or (later) a learned cost.

**Decision.**

* **Engine: `egg` 0.11** (MIT; Willsey et al., *egg: Fast and extensible
  equality saturation*, POPL 2021), with `default-features = false,
  features = ["deterministic"]`: IndexMap-backed tables, so e-class ids
  and iteration orders do not depend on hashing (ADR-015). `egglog` is not
  used: its API still moves, and windows are small enough that egg's
  e-class analyses cover what is needed. Revisit if rules need relational
  facts beyond per-e-class data.
* **Language `BoolLang`**: `!`, `&`, `|`, `^`, `maj`, `mux`, constants,
  leaf variables `x<i>`, and free signals `s<j>` for the window's shared
  nodes (see below), which a result may use at no cost.
* **Truth-table analysis `TtAnalysis`.** Every e-class carries its function
  over the window's leaves (at most 16 leaves). Every merge is checked: a
  merge of unequal functions marks the e-graph unsound and the window is
  left unchanged, so rules need not be trusted (`RuleSet::Custom`).
  E-classes of equal function are merged (functional merging), which finds
  constants and redundancy without simplification rules. The rule sets
  therefore hold only structural identities (commutativity, associativity,
  distributivity and De Morgan both ways, XOR/MUX/MAJ decompositions,
  Amarù et al.'s MIG axioms); each built-in rule is checked to be a
  tautology by a unit test.
* **Windows.** A root and a cut of at most 8 leaves, grown first over nodes
  used only inside the window (the *interior*, freed by a replacement),
  then over any AND (*shared* nodes, which stay in the graph and enter the
  e-graph both as logic and as free signals); at most 32 nodes. Interiors
  are disjoint; windows come in topological order of their roots.
  Windows limited to the interior (MFFC) were tried first: on `voter` they
  averaged 4.4 nodes, and the 15 EPFL designs below lost 2.66 % of their
  ANDs, against 5.42 % with shared nodes under the same rules and 6
  iterations.
* **Extraction and evaluation.** Knuth's generalisation of Dijkstra's
  algorithm (tree costs, acyclic by construction) with a depth proxy (leaf
  arrival times) and an area proxy, optionally plus seeded randomised area
  proxies. A selection names one e-node per e-class, so every candidate is
  rebuilt as a structurally hashed AIG (shared e-classes built once) and
  ranked by a `CostModel` over exact metrics (`Candidate`: ANDs, depth from
  arrival times, and the original window's metrics). This replaces the
  planned per-e-node `CostModel::cost(op, child_costs)`: e-node sums
  misjudge sharing, strash and two-level rules, and a learned model
  (eda-ml, later; `LearnedCost` is deferred to it) fits whole candidates
  better. A greedy DAG extraction was the only best candidate in 1 of
  3,668 improved EPFL windows and took 15 % of the run time; randomised
  candidates were the only best in 7: the former was removed, the latter
  are off by default.
* **Verification.** Each chosen candidate, composed with the shared nodes,
  is compared with the window's cone by exhaustive simulation over the
  leaves (complete, since windows have at most 16 leaves), and also by
  `eda_verify::cec` with `EgraphOptions::verify`.
* **Splicing (`optimize`).** From the outputs towards the inputs, each
  candidate is built into the graph and measured there exactly: new ANDs
  against the root's MFFC (computed with the new nodes in place, so reused
  nodes do not count as freed) and exact levels. The root is replaced only
  if the cost model still prefers the candidate. Hence `AreaCost` and
  `AreaKeepDepth` never increase the AND count and `AreaKeepDepth` and
  `DepthThenArea` never increase depth (property tests).
  `EgraphOptions::passes` repeats the whole round on the result.
* **Limits.** Per window 4,000 e-nodes and 3 iterations; no time limit by
  default, since one would make results depend on machine speed.
  Measured on the 15 EPFL designs in `eda-verify/tests/data/epfl`
  (87,785 ANDs; 4 threads; every result proven equivalent with
  `eda_verify::cec`), with `AreaKeepDepth`:

  | iterations | passes | ANDs after | change | time |
  |---:|---:|---:|---:|---:|
  | 2 | 1 | 84,383 | −3.88 % | 1.5 s |
  | **3** | **1** | **83,413** | **−4.98 %** | **4.9 s** |
  | 3 | 2 | 83,082 | −5.36 % | 9.5 s |
  | 3 | 3 | 82,963 | −5.49 % | 14.2 s |
  | 4 | 1 | 83,037 | −5.41 % | 19.9 s |

  For reference, ABC's `strash; rewrite` gives 84,646 ANDs (−3.58 %) in
  1.0 s on one core: it is better on `int2float`, `priority` and `voter`,
  worse on `bar`, `ctrl`, `i2c`, `multiplier`, `sin` and `square`, and it
  raises `multiplier`'s depth from 264 to 274 (ours: 262).
* **Choices (`to_choices`).** The best candidates under `AreaCost` and
  `DepthThenArea` become choices of their window roots. This exposed a gap
  in eda-ir: `add_choice` checked only the plain fanin cone, so two
  classes could depend on each other. `add_choice` now refuses an
  alternative whose fanin cone reaches the class, or that the class's
  cones reach, with fanins followed through classes
  (`Aig::in_choice_tfi`, as ABC's `Dch_ObjCheckTfi`), and `Aig::check`
  verifies acyclicity with every class taken as one node.
* **Determinism.** Windows are processed independently in parallel
  (rayon), window `i` uses random stream `i`, and splicing is sequential:
  results are identical for 1, 2 and 4 threads (tested).

**Consequences.**
* egg brings about 30 crates: the `quanta` clock (with wasm32, WASI and
  Windows dependencies that Linux builds do not compile), `symbol_table`,
  `num-bigint`, `env_logger` 0.9, `thiserror` 1 and `hashbrown` 0.15 next
  to the workspace's 0.16/0.17. All licences are on the allow-list; the
  crates no imported audit covers are `cargo vet` exemptions with notes;
  `cargo deny` warns about the duplicate `hashbrown`, `syn` and
  `thiserror` versions (warnings, accepted).
* `optimize` costs about 20 times ABC's `rewrite` in CPU time (about 19
  CPU seconds against 1 on the EPFL set) for 1.4 points more AND
  reduction; `eda-synth` decides where it pays off.
* Windows with more than 16 leaves cannot be checked exhaustively;
  `WindowOptions::max_leaves` is capped there.
