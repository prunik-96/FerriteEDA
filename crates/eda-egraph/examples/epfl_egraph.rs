//! Rewrites every EPFL design in a directory with equality saturation and
//! prints ANDs, depth and time before/after, each result proven equivalent
//! to its input with `eda_verify::cec`.
//!
//! ```text
//! cargo run --release -p eda-egraph --example epfl_egraph -- [DIR] [area|depth|keep] \
//!     [max_leaves] [max_nodes] [e-node limit] [iterations] [rules: bool|maj] [passes]
//! ```
//!
//! `DIR` defaults to the designs checked in under `eda-verify/tests/data/epfl`.
//! Optionally writes each result as `<design>_eg.aig` into `$EGRAPH_OUT`.
#![allow(clippy::print_stdout, clippy::unwrap_used, clippy::expect_used)]

use eda_egraph::{
    AreaCost, AreaKeepDepth, CostModel, DepthThenArea, EgraphOptions, RuleSet, optimize,
};
use eda_ir::io::{AigerFormat, read_aiger, to_aiger_bytes};
use eda_verify::{CecOptions, CecVerdict, cec};
use std::path::PathBuf;
use std::time::Instant;

fn arg<T: std::str::FromStr>(i: usize, default: T) -> T {
    std::env::args()
        .nth(i)
        .and_then(|s| s.parse().ok())
        .unwrap_or(default)
}

fn main() {
    let dir = std::env::args().nth(1).map_or_else(
        || PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../eda-verify/tests/data/epfl"),
        PathBuf::from,
    );
    let mode: String = arg(2, "keep".to_string());
    let model: &dyn CostModel = match mode.as_str() {
        "area" => &AreaCost,
        "depth" => &DepthThenArea,
        _ => &AreaKeepDepth,
    };
    let mut opts = EgraphOptions::default();
    opts.windows.max_leaves = arg(3, opts.windows.max_leaves);
    opts.windows.max_nodes = arg(4, opts.windows.max_nodes);
    opts.limits.nodes = arg(5, opts.limits.nodes);
    opts.limits.iterations = arg(6, opts.limits.iterations);
    if arg(7, "bool".to_string()) == "maj" {
        opts.rules = RuleSet::BooleanMajority;
    }
    opts.passes = arg(8, opts.passes);
    let out_dir = std::env::var_os("EGRAPH_OUT").map(PathBuf::from);
    let mut files: Vec<PathBuf> = std::fs::read_dir(&dir)
        .expect("benchmark directory")
        .filter_map(Result::ok)
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|e| e == "aig"))
        .collect();
    files.sort();
    println!(
        "mode {mode}, leaves {}, nodes {}, node limit {}, iterations {}, passes {}",
        opts.windows.max_leaves,
        opts.windows.max_nodes,
        opts.limits.nodes,
        opts.limits.iterations,
        opts.passes
    );
    println!(
        "| design | ANDs | depth | ANDs after | depth after | windows | improved | saturated | time (s) | CEC |"
    );
    println!("|---|---:|---:|---:|---:|---:|---:|---:|---:|---|");
    let (mut sum_before, mut sum_after, mut total) = (0usize, 0usize, 0.0f64);
    for f in files {
        let name = f.file_stem().unwrap().to_string_lossy().into_owned();
        let g = read_aiger(&std::fs::read(&f).unwrap()).unwrap();
        let t = Instant::now();
        let (cur, r) = optimize(&g, &opts, model).unwrap();
        let secs = t.elapsed().as_secs_f64();
        let verdict = cec(&g, &cur, &CecOptions::default()).unwrap().verdict;
        let ok = matches!(verdict, CecVerdict::Equivalent);
        println!(
            "| {name} | {} | {} | {} | {} | {} | {} | {} | {secs:.2} | {} |",
            g.num_ands(),
            eda_ir::analysis::depth(&g),
            cur.num_ands(),
            eda_ir::analysis::depth(&cur),
            r.windows,
            r.improved,
            r.saturated,
            if ok { "ok" } else { "FAIL" }
        );
        sum_before += g.num_ands();
        sum_after += cur.num_ands();
        total += secs;
        if let Some(d) = &out_dir {
            std::fs::write(
                d.join(format!("{name}_eg.aig")),
                to_aiger_bytes(&cur, AigerFormat::Binary).unwrap(),
            )
            .unwrap();
        }
    }
    println!(
        "total ANDs {sum_before} -> {sum_after} ({:+.2} %), time {total:.1} s",
        100.0 * (sum_after as f64 - sum_before as f64) / sum_before as f64
    );
}
