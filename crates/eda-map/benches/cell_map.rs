//! Criterion benchmarks of standard-cell mapping (numbers in
//! `docs/parallel/STATUS-A3.3.md`).
//!
//! * `matcher_cells` — expanding the 37 cells of `tests/data/cells.genlib`
//!   into the variant table.
//! * `supergates` — generating the default supergates of that library.
//! * `map/map_multiplier` — mapping the EPFL `multiplier` (27k ANDs) with
//!   the default options.
//! * `map/map_sin` — mapping the EPFL `sin` (5.4k ANDs).
#![allow(missing_docs, clippy::unwrap_used)]

use criterion::{Criterion, criterion_group, criterion_main};
use eda_core::FileId;
use eda_map::cell::{
    CellMapOptions, Matcher, SupergateOptions, map_cells, read_genlib, supergates,
};
use std::hint::black_box;
use std::path::PathBuf;

fn bench(c: &mut Criterion) {
    let lib = read_genlib(
        include_str!("../tests/data/cells.genlib"),
        FileId::from_raw(0),
    )
    .unwrap()
    .0;
    c.bench_function("matcher_cells", |b| {
        b.iter(|| black_box(Matcher::new(&lib, Vec::new()).unwrap().num_matches()));
    });
    c.bench_function("supergates", |b| {
        b.iter(|| black_box(supergates(&lib, &SupergateOptions::default()).len()));
    });
    let m = Matcher::new(&lib, Vec::new()).unwrap();
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../eda-verify/tests/data/epfl");
    let mut group = c.benchmark_group("map");
    group.sample_size(10);
    for name in ["multiplier", "sin"] {
        let g = eda_ir::io::read_aiger(&std::fs::read(dir.join(format!("{name}.aig"))).unwrap())
            .unwrap();
        group.bench_function(format!("map_{name}"), |b| {
            b.iter(|| {
                black_box(
                    map_cells(&g, &m, &lib, &CellMapOptions::default())
                        .unwrap()
                        .stats
                        .area,
                )
            });
        });
    }
    group.finish();
}

criterion_group!(benches, bench);
criterion_main!(benches);
