# EPFL combinational benchmark suite (subset)

AIGER files from <https://github.com/lsils/benchmarks> (Amarù, Gaillardon &
De Micheli, "The EPFL Combinational Benchmark Suite", IWLS 2015), used by the
equivalence-checking tests after random function-preserving rewrites and
fault injection. Distributed under the MIT license (see `LICENSE`).

Included: arithmetic `adder bar max sin multiplier square`; random/control
`arbiter cavlc ctrl dec i2c int2float priority router voter`. The larger
designs (`div hyp log2 sqrt mem_ctrl`) are left out to keep the repository
small; the bench harness can point at a full checkout via `EPFL_DIR`.
