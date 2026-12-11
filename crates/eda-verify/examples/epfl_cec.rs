//! Reproduces the README's CEC table: for each EPFL design, checks it
//! against a 25%-rewritten copy and against its FRAIG-reduced form.
//!
//! ```text
//! cargo run --release -p eda-verify --example epfl_cec [-- <dir with .aig files>]
//! ```
#![allow(clippy::print_stdout, clippy::unwrap_used, clippy::expect_used)]

use std::path::PathBuf;
use std::time::Instant;

use eda_ir::io::read_aiger;
use eda_verify::mutate::random_rewrite;
use eda_verify::{CecOptions, FraigOptions, cec, fraig};

fn main() {
    let dir = std::env::args().nth(1).map_or_else(
        || PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/data/epfl"),
        PathBuf::from,
    );
    let mut files: Vec<PathBuf> = std::fs::read_dir(&dir)
        .expect("benchmark directory")
        .filter_map(Result::ok)
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|e| e == "aig"))
        .collect();
    files.sort();
    println!("| design | ANDs | rewritten ANDs | CEC (ms) | SAT calls | FRAIG ANDs | FRAIG (ms) |");
    println!("|---|---:|---:|---:|---:|---:|---:|");
    for f in files {
        let g = read_aiger(&std::fs::read(&f).unwrap()).unwrap();
        let h = random_rewrite(&g, 1, 25);
        let t = Instant::now();
        let r = cec(&g, &h, &CecOptions::default()).unwrap();
        let cec_ms = t.elapsed().as_secs_f64() * 1e3;
        let t = Instant::now();
        let fr = fraig(&g, &FraigOptions::default()).unwrap();
        let fr_ms = t.elapsed().as_secs_f64() * 1e3;
        println!(
            "| {} | {} | {} | {:.1} ({:?}) | {} | {} | {:.1} |",
            f.file_stem().unwrap().to_string_lossy(),
            g.num_ands(),
            h.num_ands(),
            cec_ms,
            r.verdict,
            r.stats.sat_calls,
            fr.aig.num_ands(),
            fr_ms
        );
    }
}
