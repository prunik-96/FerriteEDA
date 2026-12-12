//! Criterion benchmarks for eda-ir (see README for reference numbers and
//! the comparison with ABC).
//!
//! * `strash_1m_and`   — build 1 000 000 structurally hashed AND nodes.
//! * `sim_4096`        — 4096 random patterns (64 words) through a 64×64
//!   array multiplier (~37k ANDs), all nodes stored.
//! * `sim_4096_outputs`— the same, streaming only the outputs.
//! * `cuts_mult32`     — 6-input priority cuts (C = 8) with truth tables on
//!   a 32×32 array multiplier.
#![allow(missing_docs)]

use criterion::{BenchmarkId, Criterion, Throughput, criterion_group, criterion_main};
use eda_core::DetRng;
use eda_ir::cuts::{CutParams, enumerate_cuts};
use eda_ir::sim::{Patterns, simulate, simulate_outputs};
use eda_ir::{Aig, AigLit};
use std::hint::black_box;

/// Random AIG with exactly `n` AND nodes (rejection-free: retries until the
/// strash creates a new node).
fn random_aig(inputs: usize, n: usize, seed: u64) -> Aig {
    let mut g = Aig::new();
    g.reserve(inputs + n);
    let mut lits: Vec<AigLit> = g.add_inputs(inputs);
    let mut rng = DetRng::seed_from_u64(seed);
    while g.num_ands() < n {
        let window = lits.len().min(4096);
        let base = lits.len() - window;
        let a = lits[base + rng.below_usize(window)] ^ rng.next_bool();
        let b = lits[base + rng.below_usize(window)] ^ rng.next_bool();
        let before = g.num_ands();
        let r = g.and(a, b);
        if g.num_ands() > before {
            lits.push(r);
        }
    }
    let k = lits.len();
    for &l in &lits[k - 64..] {
        g.add_output(l);
    }
    g
}

fn multiplier(bits: usize) -> Aig {
    let mut g = Aig::new();
    let a = g.add_word_input("a", bits);
    let b = g.add_word_input("b", bits);
    let p = g.array_multiplier(&a, &b);
    g.add_word_output("p", &p);
    g
}

fn bench_strash(c: &mut Criterion) {
    let mut group = c.benchmark_group("strash");
    group.sample_size(10);
    group.throughput(Throughput::Elements(1_000_000));
    group.bench_function("strash_1m_and", |bch| {
        bch.iter(|| black_box(random_aig(1024, 1_000_000, 1)));
    });
    group.finish();
}

fn bench_sim(c: &mut Criterion) {
    let g = multiplier(64);
    let pats = Patterns::random_for(&g, 64, 7);
    let mut group = c.benchmark_group("sim");
    group.sample_size(20);
    group.throughput(Throughput::Elements((g.num_ands() * 4096) as u64));
    group.bench_with_input(BenchmarkId::new("sim_4096", g.num_ands()), &g, |bch, g| {
        bch.iter(|| black_box(simulate(g, &pats).map(|s| s.words())));
    });
    group.bench_with_input(
        BenchmarkId::new("sim_4096_outputs", g.num_ands()),
        &g,
        |bch, g| {
            bch.iter(|| black_box(simulate_outputs(g, &pats).map(|v| v.len())));
        },
    );
    group.finish();
}

fn bench_cuts(c: &mut Criterion) {
    let g = multiplier(32);
    let mut group = c.benchmark_group("cuts");
    group.sample_size(10);
    group.throughput(Throughput::Elements(g.num_ands() as u64));
    group.bench_with_input(
        BenchmarkId::new("cuts_mult32", g.num_ands()),
        &g,
        |bch, g| {
            bch.iter(|| black_box(enumerate_cuts(g, &CutParams::default()).total()));
        },
    );
    group.finish();
}

criterion_group!(benches, bench_strash, bench_sim, bench_cuts);
criterion_main!(benches);
