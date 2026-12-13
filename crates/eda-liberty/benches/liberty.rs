//! Criterion benchmarks of the Liberty reader.
//!
//! * `parse_excerpt` — the checked-in sky130_fd_sc_hd excerpt
//!   (`tests/data/sky130_fd_sc_hd_excerpt.lib`).
//! * `parse_sky130_hd` — the full sky130_fd_sc_hd tt corner (12.8 MB, 428
//!   cells), read from the path in env `SKY130_HD_LIB`; skipped when unset.
#![allow(missing_docs, clippy::unwrap_used, clippy::print_stderr)]

use criterion::{Criterion, criterion_group, criterion_main};
use eda_core::FileId;
use eda_liberty::parse_liberty;
use std::hint::black_box;

fn bench(c: &mut Criterion) {
    let excerpt = include_str!("../tests/data/sky130_fd_sc_hd_excerpt.lib");
    c.bench_function("parse_excerpt", |b| {
        b.iter(|| {
            black_box(
                parse_liberty(excerpt, FileId::from_raw(0))
                    .unwrap()
                    .cells
                    .len(),
            )
        });
    });
    match std::env::var("SKY130_HD_LIB") {
        Ok(path) => {
            let text = std::fs::read_to_string(path).unwrap();
            let mut g = c.benchmark_group("full");
            g.sample_size(10);
            g.bench_function("parse_sky130_hd", |b| {
                b.iter(|| {
                    black_box(
                        parse_liberty(&text, FileId::from_raw(0))
                            .unwrap()
                            .cells
                            .len(),
                    )
                });
            });
            g.finish();
        }
        Err(_) => eprintln!("SKY130_HD_LIB not set: skipping the full sky130 hd parse benchmark"),
    }
}

criterion_group!(benches, bench);
criterion_main!(benches);
