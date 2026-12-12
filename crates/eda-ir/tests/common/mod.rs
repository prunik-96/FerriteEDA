//! Shared helpers for eda-ir integration tests.
#![allow(dead_code, unreachable_pub, clippy::unwrap_used)]

use eda_core::DetRng;
use eda_ir::sim::{Patterns, simulate_outputs};
use eda_ir::{Aig, AigLit, StrashConfig};

/// Evaluates all outputs for explicit input vectors (`vectors[p][i]`),
/// returning `out[p][o]`.
pub fn eval(g: &Aig, vectors: &[Vec<bool>]) -> Vec<Vec<bool>> {
    let cis = g.num_inputs() + g.num_latches();
    let words = vectors.len().div_ceil(64).max(1);
    let mut p = Patterns::zeros(cis, words);
    for (pi, v) in vectors.iter().enumerate() {
        for (i, &b) in v.iter().enumerate() {
            if b {
                p.ci_words_mut(i)[pi / 64] |= 1 << (pi % 64);
            }
        }
    }
    let out = simulate_outputs(g, &p).unwrap();
    vectors
        .iter()
        .enumerate()
        .map(|(pi, _)| {
            (0..g.num_outputs())
                .map(|o| out[o * words + pi / 64] >> (pi % 64) & 1 == 1)
                .collect()
        })
        .collect()
}

/// Bits of `x` (LSB first).
pub fn bits(x: u128, n: usize) -> Vec<bool> {
    (0..n).map(|i| x >> i & 1 == 1).collect()
}

/// Integer from bits (LSB first).
pub fn value(b: &[bool]) -> u128 {
    b.iter()
        .enumerate()
        .fold(0, |acc, (i, &x)| acc | (u128::from(x) << i))
}

/// A random combinational AIG with `inputs` inputs, about `ands` AND
/// attempts and `outputs` outputs.
pub fn random_aig(seed: u64, inputs: usize, ands: usize, outputs: usize, two_level: bool) -> Aig {
    let mut g = Aig::with_config(StrashConfig { two_level });
    let mut rng = DetRng::seed_from_u64(seed);
    let mut lits: Vec<AigLit> = g.add_inputs(inputs);
    for _ in 0..ands {
        let a = lits[rng.below_usize(lits.len())] ^ rng.next_bool();
        let b = lits[rng.below_usize(lits.len())] ^ rng.next_bool();
        let r = g.and(a, b);
        if !r.is_const() {
            lits.push(r);
        }
    }
    for _ in 0..outputs {
        let l = lits[rng.below_usize(lits.len())] ^ rng.next_bool();
        g.add_output(l);
    }
    g
}

/// Random sequential AIG: like [`random_aig`] plus `latches` latches whose
/// next-state functions are random literals.
pub fn random_seq_aig(
    seed: u64,
    inputs: usize,
    latches: usize,
    ands: usize,
    outputs: usize,
) -> Aig {
    let mut g = Aig::new();
    let mut rng = DetRng::seed_from_u64(seed);
    let mut lits: Vec<AigLit> = g.add_inputs(inputs);
    let mut ids = Vec::new();
    for k in 0..latches {
        let init = match k % 3 {
            0 => eda_ir::LatchInit::Zero,
            1 => eda_ir::LatchInit::One,
            _ => eda_ir::LatchInit::X,
        };
        let (id, q) = g.add_latch(init);
        ids.push(id);
        lits.push(q);
    }
    for _ in 0..ands {
        let a = lits[rng.below_usize(lits.len())] ^ rng.next_bool();
        let b = lits[rng.below_usize(lits.len())] ^ rng.next_bool();
        let r = g.and(a, b);
        if !r.is_const() {
            lits.push(r);
        }
    }
    for id in ids {
        let l = lits[rng.below_usize(lits.len())] ^ rng.next_bool();
        g.set_latch_next(id, l);
    }
    for _ in 0..outputs {
        let l = lits[rng.below_usize(lits.len())] ^ rng.next_bool();
        g.add_output(l);
    }
    g
}
