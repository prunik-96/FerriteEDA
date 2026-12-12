//! Profiles `dch` on every EPFL design in a directory: per design the
//! choice classes and members it forms, the time of each phase, and a
//! SAT-based equivalence check of the result against the input.
//!
//! ```text
//! cargo run --release -p eda-synth --example epfl_dch -- [DIR] [RUNS]
//! ```
//!
//! `DIR` defaults to the designs checked in under `eda-verify/tests/data/epfl`.
//! With `RUNS` > 1 each design is run that many times; the table shows the
//! fastest run, and every run must give a bit-identical result.
#![allow(clippy::print_stdout, clippy::unwrap_used, clippy::expect_used)]

use eda_ir::io::{AigerFormat, read_aiger, to_aiger_bytes};
use eda_ir::{Aig, AigLit, AigNode};
use eda_synth::{DchOptions, DchProfile, PassCtx, dch_with};
use eda_verify::{CecOptions, CecVerdict, cec};
use std::path::PathBuf;
use std::time::Duration;

/// Members that a choice-aware mapper can tell apart: a member whose
/// fanins, taken as classes with their phases (and with the member's own
/// phase), equal those of its representative or of an earlier member
/// gives the class no new cuts. Returns (classes with at least one such
/// member, such members).
fn distinct_members(g: &Aig) -> (usize, usize) {
    let class = |l: AigLit| -> AigLit { g.choice_repr(l.node()).map_or(l, |r| r ^ l.is_compl()) };
    let key = |n: AigNode, phase: bool| -> (u32, u32, bool) {
        let (a, b) = (class(g.fanin0(n)), class(g.fanin1(n)));
        let (a, b) = if a.raw() <= b.raw() { (a, b) } else { (b, a) };
        (a.raw(), b.raw(), phase)
    };
    let (mut classes, mut members) = (0, 0);
    for r in g.and_nodes() {
        if !g.is_choice_repr(r) {
            continue;
        }
        let mut seen = vec![key(r, false)];
        for m in g.choices(r) {
            let k = key(m.node(), m.is_compl());
            if !seen.contains(&k) {
                seen.push(k);
            }
        }
        if seen.len() > 1 {
            classes += 1;
            members += seen.len() - 1;
        }
    }
    (classes, members)
}

fn main() {
    let dir = std::env::args().nth(1).map_or_else(
        || PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../eda-verify/tests/data/epfl"),
        PathBuf::from,
    );
    let runs: usize = std::env::args()
        .nth(2)
        .map_or(1, |s| s.parse().expect("RUNS must be a number"));
    // `DCH_C`: conflicts per query; `DCH_SCRIPTS`: snapshot scripts
    // separated by `|` (defaults: ABC's).
    let mut opts = DchOptions::default();
    if let Some(c) = std::env::var_os("DCH_C") {
        opts.conflicts = c.to_string_lossy().parse().expect("DCH_C must be a number");
    }
    if let Some(s) = std::env::var_os("DCH_SCRIPTS") {
        opts.scripts = s.to_string_lossy().split('|').map(str::to_string).collect();
    }
    let mut files: Vec<PathBuf> = std::fs::read_dir(&dir)
        .expect("benchmark directory")
        .filter_map(Result::ok)
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|e| e == "aig"))
        .collect();
    files.sort();
    println!(
        "| design | ANDs | union | ANDs after | classes | members | distinct classes | distinct members | rejected | snap1 | snap2 | union | sweep | choices | compact | total (s) | CEC |"
    );
    println!(
        "|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---|"
    );
    let ms = |d: Duration| format!("{:.0}", d.as_secs_f64() * 1e3);
    let mut sum = [0usize; 6];
    let mut total = 0.0f64;
    let mut phases = DchProfile::default();
    for f in files {
        let name = f.file_stem().unwrap().to_string_lossy().into_owned();
        let g = read_aiger(&std::fs::read(&f).unwrap()).unwrap();
        let mut best: Option<(f64, DchProfile)> = None;
        let mut first: Option<(Vec<u8>, eda_synth::DchStats)> = None;
        let mut h = g.clone();
        for _ in 0..runs {
            h = g.clone();
            let (stats, prof) = dch_with(&mut h, &opts, &PassCtx::new()).unwrap();
            let secs = [
                prof.snapshot1,
                prof.snapshot2,
                prof.union,
                prof.sweep,
                prof.choices,
                prof.compact,
            ]
            .iter()
            .sum::<Duration>()
            .as_secs_f64();
            let bytes = to_aiger_bytes(&h, AigerFormat::Binary).unwrap();
            match &first {
                None => first = Some((bytes, stats)),
                Some((b, s)) => {
                    assert!(*b == bytes && *s == stats, "{name}: runs differ");
                }
            }
            if best.as_ref().is_none_or(|(t, _)| secs < *t) {
                best = Some((secs, prof));
            }
        }
        h.check().unwrap();
        let (secs, prof) = best.unwrap();
        let stats = first.unwrap().1;
        let ok = matches!(
            cec(&g, &h, &CecOptions::default()).unwrap().verdict,
            CecVerdict::Equivalent
        );
        let (dc, dm) = distinct_members(&h);
        println!(
            "| {name} | {} | {} | {} | {} | {} | {dc} | {dm} | {} | {} | {} | {} | {} | {} | {} | {secs:.2} | {} |",
            g.num_ands(),
            stats.union_ands,
            h.num_ands(),
            stats.classes,
            stats.choices,
            stats.rejected,
            ms(prof.snapshot1),
            ms(prof.snapshot2),
            ms(prof.union),
            ms(prof.sweep),
            ms(prof.choices),
            ms(prof.compact),
            if ok { "ok" } else { "FAIL" }
        );
        if std::env::var_os("DCH_SAT").is_some() {
            println!("  {name}: {:?}", stats.sweep);
        }
        sum[0] += g.num_ands();
        sum[1] += h.num_ands();
        sum[2] += stats.classes;
        sum[3] += stats.choices;
        sum[4] += dc;
        sum[5] += dm;
        total += secs;
        phases.snapshot1 += prof.snapshot1;
        phases.snapshot2 += prof.snapshot2;
        phases.union += prof.union;
        phases.sweep += prof.sweep;
        phases.choices += prof.choices;
        phases.compact += prof.compact;
    }
    println!(
        "total: ANDs {} -> {}, classes {}, members {}, distinct {} / {}, time {total:.2} s \
         (snap1 {} ms, snap2 {} ms, union {} ms, sweep {} ms, choices {} ms, compact {} ms)",
        sum[0],
        sum[1],
        sum[2],
        sum[3],
        sum[4],
        sum[5],
        ms(phases.snapshot1),
        ms(phases.snapshot2),
        ms(phases.union),
        ms(phases.sweep),
        ms(phases.choices),
        ms(phases.compact),
    );
}
