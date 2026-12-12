//! Criterion benchmarks of the cut engine and the LUT mapper.
//!
//! * `cut_pass_mult32`: one delay-ranked pass of the cut engine (K = 6,
//!   C = 8, truth tables) on a 32×32 array multiplier, comparable with
//!   eda-ir's `cuts_mult32` (no choices, static ranking).
//! * `lut_map_mult32`: the whole default flow (`if -K 6`) on the same
//!   multiplier.
//! * `lut_map_multiplier`: the default flow on EPFL `multiplier`.
#![allow(missing_docs, clippy::unwrap_used)]

use criterion::{BenchmarkId, Criterion, Throughput, criterion_group, criterion_main};
use eda_ir::{Aig, AigNode};
use eda_map::cuts::{Cut, CutEngine, CutParams, CutRanking};
use eda_map::lut::{self, LutParams};
use std::cmp::Ordering;
use std::hint::black_box;

fn mult32() -> Aig {
    let mut g = Aig::new();
    let a = g.add_word_input("a", 32);
    let b = g.add_word_input("b", 32);
    let p = g.array_multiplier(&a, &b);
    g.add_word_output("p", &p);
    g
}

/// Depth ranking with arrival times, as the mapper's delay pass.
struct Depth(Vec<u32>);
impl CutRanking for Depth {
    type Cost = (u32, usize);
    fn evaluate(&mut self, _: AigNode, cut: &Cut) -> Option<(u32, usize)> {
        let d = 1 + cut
            .leaves()
            .iter()
            .map(|l| self.0[l.index()])
            .max()
            .unwrap_or(0);
        Some((d, cut.size()))
    }
    fn compare(&self, a: &(u32, usize), b: &(u32, usize)) -> Ordering {
        a.cmp(b)
    }
    fn finish(&mut self, class: AigNode, _: &[Cut], costs: &[(u32, usize)]) {
        self.0[class.index()] = costs.first().map_or(0, |c| c.0);
    }
}

fn bench_cuts(c: &mut Criterion) {
    let g = mult32();
    let mut group = c.benchmark_group("cuts");
    group.sample_size(10);
    group.throughput(Throughput::Elements(g.num_ands() as u64));
    let mut engine = CutEngine::new(&g, CutParams::default()).unwrap();
    group.bench_with_input(
        BenchmarkId::new("cut_pass_mult32", g.num_ands()),
        &g,
        |bch, g| {
            bch.iter(|| {
                let mut r = Depth(vec![0; g.num_nodes()]);
                black_box(engine.run(&mut r).unwrap().stored)
            });
        },
    );
    group.finish();
}

fn bench_map(c: &mut Criterion) {
    let mut group = c.benchmark_group("lut");
    group.sample_size(10);
    let g = mult32();
    group.throughput(Throughput::Elements(g.num_ands() as u64));
    group.bench_with_input(
        BenchmarkId::new("lut_map_mult32", g.num_ands()),
        &g,
        |bch, g| {
            bch.iter(|| {
                black_box(
                    lut::map(g, &LutParams::default())
                        .unwrap()
                        .network
                        .num_luts(),
                )
            });
        },
    );
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../eda-verify/tests/data/epfl/multiplier.aig");
    if let Ok(bytes) = std::fs::read(path) {
        let m = eda_ir::io::read_aiger(&bytes).unwrap();
        group.throughput(Throughput::Elements(m.num_ands() as u64));
        group.bench_with_input(
            BenchmarkId::new("lut_map_multiplier", m.num_ands()),
            &m,
            |bch, g| {
                bch.iter(|| {
                    black_box(
                        lut::map(g, &LutParams::default())
                            .unwrap()
                            .network
                            .num_luts(),
                    )
                });
            },
        );
    }
    group.finish();
}

criterion_group!(benches, bench_cuts, bench_map);
criterion_main!(benches);
