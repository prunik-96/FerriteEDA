//! SAT solver benchmarks: random 3-SAT at the threshold, pigeonhole and
//! XOR-chain miters, with each decision heuristic.
#![allow(missing_docs, clippy::unwrap_used)]

use criterion::{BenchmarkId, Criterion, criterion_group, criterion_main};
use eda_sat::generate::{pigeonhole, random_ksat, xor_chain_miter};
use eda_sat::{Cnf, Heuristic, SolveResult, Solver, SolverConfig};

fn solve(cnf: &Cnf, cfg: &SolverConfig) -> SolveResult {
    let mut s = Solver::with_config(cfg.clone());
    for c in &cnf.clauses {
        s.add_clause(c);
    }
    s.solve()
}

fn bench(c: &mut Criterion) {
    let mut g = c.benchmark_group("sat");
    g.sample_size(10);
    let r3: Vec<Cnf> = (0..8).map(|s| random_ksat(200, 852, 3, s)).collect();
    let php = pigeonhole(9, 8);
    let xm = xor_chain_miter(22, 1);
    for h in [Heuristic::Vsids, Heuristic::Lrb, Heuristic::Chb] {
        let cfg = SolverConfig {
            heuristic: h,
            ..SolverConfig::default()
        };
        g.bench_with_input(
            BenchmarkId::new("random3sat_200x8", format!("{h:?}")),
            &cfg,
            |b, cfg| {
                b.iter(|| {
                    r3.iter()
                        .map(|f| u32::from(solve(f, cfg) == SolveResult::Sat))
                        .sum::<u32>()
                });
            },
        );
        g.bench_with_input(
            BenchmarkId::new("php_9_8", format!("{h:?}")),
            &cfg,
            |b, cfg| {
                b.iter(|| assert_eq!(solve(&php, cfg), SolveResult::Unsat));
            },
        );
        g.bench_with_input(
            BenchmarkId::new("xor_miter_22", format!("{h:?}")),
            &cfg,
            |b, cfg| {
                b.iter(|| assert_eq!(solve(&xm, cfg), SolveResult::Unsat));
            },
        );
    }
    g.finish();
}

criterion_group!(benches, bench);
criterion_main!(benches);
