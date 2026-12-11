//! Runs a synthesis script on every EPFL design in a directory and prints
//! ANDs, depth and time before/after, each result proven equivalent to its
//! input with `eda_verify::cec`.
//!
//! ```text
//! cargo run --release -p eda-synth --example epfl_synth -- [DIR] [SCRIPT]
//! ```
//!
//! `DIR` defaults to the designs checked in under `eda-verify/tests/data/epfl`,
//! `SCRIPT` to `b`. Optionally writes each result as `<design>_syn.aig` into
//! `$SYNTH_OUT`.
#![allow(clippy::print_stdout, clippy::unwrap_used, clippy::expect_used)]

use eda_ir::io::{AigerFormat, read_aiger, to_aiger_bytes};
use eda_synth::{PassCtx, VerifyMode, parse_script, run_script};
use eda_verify::{CecOptions, CecVerdict, cec};
use std::path::PathBuf;
use std::time::Instant;

fn main() {
    let dir = std::env::args().nth(1).map_or_else(
        || PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../eda-verify/tests/data/epfl"),
        PathBuf::from,
    );
    let script = std::env::args().nth(2).unwrap_or_else(|| "b".to_string());
    let steps = parse_script(&script).expect("script");
    let out_dir = std::env::var_os("SYNTH_OUT").map(PathBuf::from);
    let mut files: Vec<PathBuf> = std::fs::read_dir(&dir)
        .expect("benchmark directory")
        .filter_map(Result::ok)
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|e| e == "aig"))
        .collect();
    files.sort();
    println!("script `{script}`");
    println!("| design | ANDs | depth | ANDs after | depth after | time (s) | CEC |");
    println!("|---|---:|---:|---:|---:|---:|---|");
    let (mut sum_before, mut sum_after, mut total) = (0usize, 0usize, 0.0f64);
    for f in files {
        let name = f.file_stem().unwrap().to_string_lossy().into_owned();
        let g = read_aiger(&std::fs::read(&f).unwrap()).unwrap();
        let mut h = g.clone();
        let mut ctx = PassCtx {
            verify: VerifyMode::Off,
            ..PassCtx::default()
        };
        let t = Instant::now();
        run_script(&mut h, &steps, &mut ctx).unwrap();
        let secs = t.elapsed().as_secs_f64();
        let ok = matches!(
            cec(&g, &h, &CecOptions::default()).unwrap().verdict,
            CecVerdict::Equivalent
        );
        println!(
            "| {name} | {} | {} | {} | {} | {secs:.2} | {} |",
            g.num_ands(),
            eda_ir::analysis::depth(&g),
            h.num_ands(),
            eda_ir::analysis::depth(&h),
            if ok { "ok" } else { "FAIL" }
        );
        sum_before += g.num_ands();
        sum_after += h.num_ands();
        total += secs;
        if let Some(d) = &out_dir {
            std::fs::write(
                d.join(format!("{name}_syn.aig")),
                to_aiger_bytes(&h, AigerFormat::Binary).unwrap(),
            )
            .unwrap();
        }
    }
    println!(
        "total ANDs {sum_before} -> {sum_after} ({:+.2} %), time {total:.2} s",
        100.0 * (sum_after as f64 - sum_before as f64) / sum_before as f64
    );
}
