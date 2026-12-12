//! E-graph benchmarks: windowing, and rewriting an 8-bit array multiplier
//! for area (depth kept) and for depth.
#![allow(missing_docs, clippy::unwrap_used)]

use criterion::{Criterion, criterion_group, criterion_main};
use eda_egraph::{AreaKeepDepth, DepthThenArea, EgraphOptions, WindowOptions, optimize, windows};
use eda_ir::Aig;
use std::hint::black_box;

fn multiplier(n: usize) -> Aig {
    let mut g = Aig::new();
    let a = g.add_word_input("a", n);
    let b = g.add_word_input("b", n);
    let p = g.array_multiplier(&a, &b);
    g.add_word_output("y", &p);
    g
}

fn bench(c: &mut Criterion) {
    let mut grp = c.benchmark_group("egraph");
    grp.sample_size(10);
    let m8 = multiplier(8);
    let m32 = multiplier(32);
    let opts = EgraphOptions::default();
    grp.bench_function("windows_mult32", |b| {
        b.iter(|| windows(black_box(&m32), &WindowOptions::default()).unwrap());
    });
    grp.bench_function("optimize_area_mult8", |b| {
        b.iter(|| optimize(black_box(&m8), &opts, &AreaKeepDepth).unwrap());
    });
    grp.bench_function("optimize_depth_mult8", |b| {
        b.iter(|| optimize(black_box(&m8), &opts, &DepthThenArea).unwrap());
    });
    grp.finish();
}

criterion_group!(benches, bench);
criterion_main!(benches);
