//! Parse-time benchmarks: the checked-in corpus and, with `PICORV32_V`
//! pointing at `picorv32.v` (github.com/YosysHQ/picorv32), the full core.
#![allow(missing_docs)]

use criterion::{Criterion, criterion_group, criterion_main};
use eda_core::SourceMap;
use eda_frontend::{PreprocessOptions, parse_text};
use std::hint::black_box;

fn bench(c: &mut Criterion) {
    let opts = PreprocessOptions::default();
    let corpus = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/data/picorv32_excerpt.v");
    if let Ok(text) = std::fs::read_to_string(corpus) {
        c.bench_function("parse/picorv32_excerpt", |b| {
            b.iter(|| {
                let mut sm = SourceMap::new();
                black_box(parse_text(&mut sm, "picorv32_excerpt.v", &text, &opts))
            });
        });
    }
    if let Ok(path) = std::env::var("PICORV32_V") {
        let text = std::fs::read_to_string(&path).unwrap_or_default();
        c.bench_function("parse/picorv32_full", |b| {
            b.iter(|| {
                let mut sm = SourceMap::new();
                black_box(parse_text(&mut sm, "picorv32.v", &text, &opts))
            });
        });
    }
}

criterion_group!(benches, bench);
criterion_main!(benches);
