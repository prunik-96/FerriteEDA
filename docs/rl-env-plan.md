# eda-rl-env integration plan

Target: chat 5 (stages 12–13). `eda-rl-env` exposes Gymnasium-compatible,
vectorised environments to Python through PyO3/maturin, with zero-copy
tensors for PyTorch / PyTorch Geometric (PyG). The first environment is
**logic synthesis**: an agent chooses `eda-synth` passes to minimise AND
count and depth of an AIG while preserving its function.

The plan only depends on frozen APIs from this chat (`eda_ir::Aig`,
`eda_ir::analysis`, `eda_ir::cuts`, `eda_ir::sim`, `eda_ir::power`,
`eda_verify::cec`, `eda_core::DetRng`, `eda_core::par`) plus the planned
contracts in [`api-contracts.md`](api-contracts.md) (`eda_synth::Pass`
registry, `eda_ml::GraphTensor`).

## 1. Observation: graph features

Node set = constant, combinational inputs (PIs, latch outputs), AND nodes,
plus one virtual node per primary output and per latch input (sinks), in
`AigNode` index order followed by sinks in `outputs()` / `latches()`
order. Node `i` of the tensor is therefore stable across calls for the
same graph.

| # | Node feature | Type | Source |
|---|---|---|---|
| 0–4 | one-hot kind: const, PI, latch output, AND, sink | f32 | `Aig::kind` |
| 5 | level / max level | f32 | `analysis::levels` |
| 6 | reverse level / max level | f32 | `analysis::reverse_levels` |
| 7 | normalised slack under unit delay | f32 | `analysis::analyze_timing` |
| 8 | on a critical path (slack = 0) | 0/1 | idem |
| 9 | log2(1 + fanout) | f32 | `Aig::fanout_count` |
| 10 | number of complemented fanin edges (0–2) / 2 | f32 | `fanin0/1` |
| 11 | log2(1 + MFFC size) | f32 | `analysis::mffc` |
| 12 | signal probability p | f32 | `power::signal_probabilities` |
| 13 | switching activity 2p(1−p) | f32 | `power::activity_from_probabilities` |
| 14–21 | simulation signature: 8 bits of a 64-pattern word, ±1 | f32 | `sim::simulate` with seed 0 |
| 22 | NPN class id of the best 4-cut (0–221) / 221, −1 if none | f32 | `cuts` + `npn::canonicalize_word` |
| 23 | is a choice representative | 0/1 | `Aig::is_choice_repr` |

Edge features (one directed edge fanin → fanout per AND input and per sink
driver): `[complemented, is_fanin0, level difference / max level]`.

Global features (`GraphTensor::global`): `[log2 #ANDs, depth, #PIs, #POs,
#latches, ANDs/initial ANDs, depth/initial depth, step/horizon,
one-hot of the last 3 actions]`.

All features are computed in `O(n + e)` except MFFC (`O(Σ|MFFC|)`, capped at
1 000 nodes per root) and cuts (`O(n · C²)`, C = 4 for features); the
feature spec is versioned (`FeatureSpec::version`) and recorded with every
episode.

## 2. Tensor format: COO for PyG, DLPack zero copy

* `x`: `float32 [N, F]` row-major; `edge_index`: `int64 [2, E]` (row 0 =
  source, row 1 = target; PyG convention); `edge_attr`: `float32 [E, Fe]`;
  `global`: `float32 [G]`.
* Buffers are owned by Rust (`Vec<f32>` / `Vec<i64>` inside a `#[pyclass]`
  `GraphObs`), exposed via the buffer protocol and `__dlpack__` /
  `__dlpack_device__` (DLPack v1.0, `kDLCPU`, byte offset 0, strides in
  elements). `torch.from_dlpack(obs.x)` and `numpy.from_dlpack` share
  memory; the Python wrapper keeps the `GraphObs` alive while views exist.
  The only unsafe code (DLPack capsule) lives in the separate
  `eda-rl-env` crate (ADR to be written in chat 5; core crates stay
  `forbid(unsafe_code)`).
* Batching (`VecEnv` of `B` environments): node tensors are concatenated,
  `edge_index` is offset per graph and a `batch: int64 [ΣN]` vector is
  provided — exactly `torch_geometric.data.Batch` layout, so
  `Batch(x=..., edge_index=..., edge_attr=..., batch=...)` needs no copy.
* `torch_geometric.data.Data` construction helper in the Python package:
  `eda_rl_env.to_pyg(obs) -> Data`.

## 3. Action space

`Discrete(K)` over the stable `eda_synth::PassId` registry (append-only
numbering) plus a terminal action:

| id | action | notes |
|---|---|---|
| 0 | `stop` | ends the episode |
| 1 | `b` (balance) | |
| 2 | `rw` (rewrite) | |
| 3 | `rwz` (rewrite, zero-cost) | |
| 4 | `rf` (refactor) | |
| 5 | `rfz` | |
| 6 | `rs` (resub, 6-cut) | |
| 7 | `rs -K 8 -N 2` | |
| 8 | `fraig` | `eda_verify::fraig` |
| 9 | `dch` (choices) + `strash` | |
| 10 | `sopb` (SOP balancing) | |
| 11 | `egraph` (depth cost) | `eda_egraph::optimize` |
| 12 | `egraph` (area cost) | |

An action mask (`info["action_mask"]`) disables actions that are no-ops on
the current graph (e.g. a second `fraig` without intervening changes),
detected by a structural hash of the AIG. A parameterised variant
(`MultiDiscrete`: pass × cut size × zero-cost flag) is a later extension.

## 4. Reward

Episode horizon `H = 20` passes (configurable). Let `A₀, D₀` be AND count
and depth of the initial graph, and `A_ref, D_ref` those after ABC-equivalent
`resyn2` (our `eda_synth::resyn2`) on the same graph, computed once per
design and cached.

* Step reward: `r_t = α · (A_{t−1} − A_t)/A_ref + β · (D_{t−1} − D_t)/D_ref
  − λ · time_t / time_ref` with defaults `α = 1, β = 0.5, λ = 0.01`. The sum
  telescopes, so the return equals the normalised final improvement minus
  a runtime penalty — no reward hacking by oscillating.
* Terminal bonus (on `stop` or horizon): `+1` if `A_T ≤ A_ref` and
  `D_T ≤ D_ref`, scaled by the relative improvement over `resyn2`.
* Hard constraint: after each step a sampled simulation check
  (`VerifyMode::Sampled`, 64 words) runs; at episode end full
  `eda_verify::cec` runs against the initial graph. A failed check ends
  the episode with reward `−10` and is logged as a bug (passes must never
  fail it).

## 5. Fair evaluation protocol

* **Baselines** (same horizon budget and wall-clock cap): ABC `resyn2`,
  `compress2rs`, `dch; if -K 6` mapped AND count; random pass sequences
  (best of 20, seeds 0–19); greedy one-step look-ahead; the best fixed
  sequence found by exhaustive search on the training set; DRiLLS-style
  A2C and a GNN-PPO agent as learned baselines.
* **Data splits by design family, never by variant**: train on OpenABC-D
  designs and generated variants (`eda-data`), validate on a disjoint
  family set, test on EPFL combinational suite + IWLS 2005 designs that
  never appear (nor any of their variants) in train/val. Splits are
  fixed in a versioned manifest with content hashes of the AIGER files.
* **Seeds**: 5 training seeds × 3 evaluation seeds; report mean ± 95 %
  bootstrap CI and per-design wins/ties/losses against each baseline;
  significance by a paired Wilcoxon signed-rank test over test designs.
* **Metrics**: AND count, depth, mapped LUT-6 area/depth (`eda-map`),
  runtime (wall-clock, single thread, same machine), and the
  verification result. Quality is reported relative to `resyn2`
  (geometric mean ratio).
* **Compute accounting**: total environment steps and GPU hours for
  training are reported next to results; inference-time budgets equal
  the baselines' runtime caps.
* **Determinism**: environments are seeded through `DetRng::fork(env_id)`;
  given a seed, an episode is replayable step by step from its log.

## 6. Episode serialisation for offline RL

Each step is logged as one record in an Arrow IPC / Parquet file:
`design_id, split, seed, step, action, reward, ands, depth, time_us,
feature_spec_version`, plus the AIGER bytes of the graph every `k` steps
(and always at the episode start/end) so observations can be recomputed
with any later feature spec. Logs are append-only and content-addressed;
`eda-data` builds D4RL-style datasets from them.

## 7. Milestones (chat 5)

1. `eda-ml::aig_features` + Python `to_pyg`; golden test: feature tensors
   of EPFL `ctrl` match a checked-in snapshot.
2. `SynthEnv` (single), `VecSynthEnv` (rayon-parallel step, deterministic
   ordering), Gymnasium registration `ferrite/Synth-v0`.
3. Baselines runner and evaluation report generator (Markdown + CSV).
4. PPO/GNN reference agent in Python (outside the Rust workspace), first
   honest comparison against the baselines on the test split.
