//! Reproduces the README's CEC table: for each EPFL design, checks it
//! against a 25%-rewritten copy and against its FRAIG-reduced form.
//!
//! ```text
//! cargo run --release -p eda-verify --example epfl_cec [-- <dir with .aig files> [<out dir>]]
//! ```
//!
//! With `<out dir>`, the rewritten copies and the FRAIG results are written
//! there as binary AIGER (`<design>_rw.aig`, `<design>_fraig.aig`) so that
//! external tools (e.g. ABC `&cec`) can check the same pairs.
#![allow(clippy::print_stdout, clippy::unwrap_used, clippy::expect_used)]

use std::path::PathBuf;
use std::time::Instant;

use eda_ir::io::{AigerFormat, read_aiger, to_aiger_bytes};
use eda_verify::mutate::random_rewrite;
use eda_verify::{CecOptions, FraigOptions, cec, fraig};

fn main() {
    let dir = std::env::args().nth(1).map_or_else(
        || PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/data/epfl"),
        PathBuf::from,
    );
    let out_dir = std::env::args().nth(2).map(PathBuf::from);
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
        if let Some(out) = &out_dir {
            let name = format!("{}_rw.aig", f.file_stem().unwrap().to_string_lossy());
            std::fs::write(
                out.join(name),
                to_aiger_bytes(&h, AigerFormat::Binary).unwrap(),
            )
            .expect("write rewritten AIGER");
        }
        let t = Instant::now();
        let r = cec(&g, &h, &CecOptions::default()).unwrap();
        let cec_ms = t.elapsed().as_secs_f64() * 1e3;
        let t = Instant::now();
        let fr = fraig(&g, &FraigOptions::default()).unwrap();
        let fr_ms = t.elapsed().as_secs_f64() * 1e3;
        if let Some(out) = &out_dir {
            let name = format!("{}_fraig.aig", f.file_stem().unwrap().to_string_lossy());
            std::fs::write(
                out.join(name),
                to_aiger_bytes(&fr.aig, AigerFormat::Binary).unwrap(),
            )
            .expect("write FRAIG AIGER");
        }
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
