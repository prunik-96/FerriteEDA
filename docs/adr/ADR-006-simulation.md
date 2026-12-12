# ADR-006 — Block simulation by autovectorisation

**Context.** Bit-parallel simulation dominates FRAIG, signature computation
and activity estimation. `std::simd` is nightly-only; intrinsics need
`unsafe`.

**Decision.** Values are stored as `[u64; 4]` blocks (`BLOCK = 4`, 256
patterns); the per-node AND kernel works on whole blocks, which LLVM
vectorises to AVX2/NEON on stable Rust without `unsafe`. Rayon parallelises
over blocks (`par_chunks_mut`), each worker owning a slice of the node×block
matrix, so results are bit-identical for any thread count (tested).
Sequential simulation, exhaustive simulation (≤ 16 inputs) and signatures
build on the same kernel.

**Consequences.** ~2 ms for 4096 patterns on a 40k-node multiplier on 4
cores. A GPU backend (stage 2 of the roadmap, `eda-gpu`) can replace the
kernel behind the same `Patterns`/`SimValues` API.
