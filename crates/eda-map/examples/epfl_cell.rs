//! Maps every EPFL design in a directory onto a genlib library and prints
//! area, delay and time per design; every result is proven equivalent to
//! its input with `eda_verify::cec`. With `--abc`, ABC maps the same
//! design with the same library (`&nf`, `map`, `amap`) and also evaluates
//! and checks our mapped BLIF (`read_blif; print_stats; cec -n`).
//!
//! ```text
//! cargo run --release -p eda-map --example epfl_cell -- \
//!     [DIR] [--lib FILE.genlib] [--abc PATH/abc] [--out DIR] \
//!     [--supergates] [--dch] [--area] [--relax PERCENT]
//! ```
//!
//! `DIR` defaults to `eda-verify/tests/data/epfl`, the library to
//! `tests/data/cells.genlib`. `--dch` maps the output of `eda-synth`'s
//! `dch` (structural choices) instead of the input; `--area` maps for
//! area only (compare with `amap`); `--out` keeps the BLIF files.
#![allow(
    clippy::print_stdout,
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::semicolon_if_nothing_returned
)]

use eda_core::FileId;
use eda_ir::io::read_aiger;
use eda_map::cell::{
    CellMapOptions, Matcher, SupergateOptions, map_cells, read_genlib, read_mapped_blif, supergates,
};
use eda_verify::{CecOptions, CecVerdict, cec};
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Instant;

struct Abc {
    area: f64,
    delay: f64,
    secs: f64,
}

/// Runs ABC on `script` and parses the last `print_stats` line.
fn abc(bin: &Path, script: &str) -> Option<(Abc, String)> {
    let t = Instant::now();
    let out = Command::new(bin).arg("-c").arg(script).output().ok()?;
    let secs = t.elapsed().as_secs_f64();
    let text = String::from_utf8_lossy(&out.stdout).into_owned();
    let line = text.lines().rev().find(|l| l.contains("area ="))?;
    let num = |key: &str| -> Option<f64> {
        let i = line.find(key)? + key.len();
        line[i..].split_whitespace().next()?.parse().ok()
    };
    Some((
        Abc {
            area: num("area =")?,
            delay: num("delay =")?,
            secs,
        },
        text,
    ))
}

fn main() {
    let mut args = std::env::args().skip(1);
    let mut dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../eda-verify/tests/data/epfl");
    let mut lib_path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/data/cells.genlib");
    let mut abc_bin: Option<PathBuf> = None;
    let mut out_dir: Option<PathBuf> = None;
    let (mut use_super, mut use_dch, mut area_only, mut relax) = (false, false, false, 0.0f32);
    let (mut flow_rounds, mut exact_rounds, mut cut_limit) = (None, None, None);
    let mut pin_perm = true;
    let mut sg_levels = SupergateOptions::default().max_levels;
    let (mut per_class, mut sg_inputs) = (
        SupergateOptions::default().max_per_class,
        SupergateOptions::default().max_inputs,
    );
    while let Some(a) = args.next() {
        match a.as_str() {
            "--lib" => lib_path = args.next().expect("--lib FILE").into(),
            "--abc" => abc_bin = Some(args.next().expect("--abc PATH").into()),
            "--out" => out_dir = Some(args.next().expect("--out DIR").into()),
            "--supergates" => use_super = true,
            "--per-class" => {
                per_class = args.next().expect("--per-class N").parse().expect("number")
            }
            "--sg-levels" => {
                sg_levels = args.next().expect("--sg-levels N").parse().expect("number")
            }
            "--sg-inputs" => {
                sg_inputs = args.next().expect("--sg-inputs N").parse().expect("number")
            }
            "--dch" => use_dch = true,
            "--area" => area_only = true,
            "--no-perm" => pin_perm = false,
            "--flow" => flow_rounds = Some(args.next().expect("--flow N").parse().expect("number")),
            "--exact" => {
                exact_rounds = Some(args.next().expect("--exact N").parse().expect("number"))
            }
            "--cuts" => cut_limit = Some(args.next().expect("--cuts N").parse().expect("number")),
            "--relax" => {
                relax = args
                    .next()
                    .expect("--relax PERCENT")
                    .parse::<f32>()
                    .expect("number")
                    / 100.0;
            }
            _ => dir = a.into(),
        }
    }
    let text = std::fs::read_to_string(&lib_path).expect("library");
    let (lib, _) = read_genlib(&text, FileId::from_raw(0)).expect("genlib");
    let t = Instant::now();
    let sg = if use_super {
        supergates(
            &lib,
            &SupergateOptions {
                max_per_class: per_class,
                max_inputs: sg_inputs,
                max_levels: sg_levels,
                ..SupergateOptions::default()
            },
        )
    } else {
        Vec::new()
    };
    let nsg = sg.len();
    let matcher =
        Matcher::with_pin_permutations(&lib, sg, pin_perm).expect("library usable for mapping");
    println!(
        "library {} ({} cells, {nsg} supergates, {} variants) prepared in {:.2} s",
        lib_path.display(),
        lib.len(),
        matcher.num_matches(),
        t.elapsed().as_secs_f64()
    );
    let d = CellMapOptions::default();
    let opts = CellMapOptions {
        area_only,
        delay_relax: relax,
        flow_rounds: flow_rounds.unwrap_or(d.flow_rounds),
        exact_rounds: exact_rounds.unwrap_or(d.exact_rounds),
        cut_limit: cut_limit.unwrap_or(d.cut_limit),
        ..d
    };
    let tmp = out_dir.clone().unwrap_or_else(std::env::temp_dir);
    let mut files: Vec<PathBuf> = std::fs::read_dir(&dir)
        .expect("benchmark directory")
        .filter_map(Result::ok)
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|e| e == "aig"))
        .collect();
    files.sort();
    println!(
        "| design | ANDs | area | delay | time (s) | CEC | ABC &nf area | delay | &nf -p area | delay | map area | delay | amap area | delay | ABC eval of ours | ABC cec |"
    );
    println!("|---|---:|---:|---:|---:|---|---:|---:|---:|---:|---:|---:|---:|---:|---|---|");
    let mut tot = [0.0f64; 11];
    for f in files {
        let name = f.file_stem().unwrap().to_string_lossy().into_owned();
        let g = read_aiger(&std::fs::read(&f).unwrap()).unwrap();
        let mut h = g.clone();
        if use_dch {
            let mut ctx = eda_synth::PassCtx {
                verify: eda_synth::VerifyMode::Off,
                ..eda_synth::PassCtx::default()
            };
            eda_synth::run(&mut h, "dch", &mut ctx).unwrap();
        }
        let t = Instant::now();
        let m = map_cells(&h, &matcher, &lib, &opts).unwrap();
        let secs = t.elapsed().as_secs_f64();
        let mapped = m.netlist.to_aig(&lib).unwrap();
        let ok = matches!(
            cec(&g, &mapped, &CecOptions::default()).unwrap().verdict,
            CecVerdict::Equivalent
        );
        let (blif, added) = m.netlist.to_blif(&lib, &name).unwrap();
        // The written BLIF reads back to the same network (buffers added
        // for outputs that repeat a signal aside).
        let back = read_mapped_blif(&blif, &lib).expect("our BLIF reads back");
        assert!(added > 0 || back == m.netlist);
        let blif_path = tmp.join(format!("{name}_cell.blif"));
        std::fs::write(&blif_path, &blif).unwrap();
        let (area, delay) = (m.stats.area, m.stats.delay);
        let mut row = format!(
            "| {name} | {} | {area:.1} | {delay:.2} | {secs:.2} | {} |",
            g.num_ands(),
            if ok { "ok" } else { "FAIL" }
        );
        tot[0] += area;
        tot[1] += delay;
        tot[2] += secs;
        if let Some(bin) = &abc_bin {
            let l = lib_path.display();
            let fp = f.display();
            let (nf_pre, pre) = if use_dch {
                ("&dch; ", "dch; ")
            } else {
                ("", "")
            };
            let runs = [
                format!(
                    "read_genlib {l}; read {fp}; strash; &get -n; {nf_pre}&nf; &put; print_stats"
                ),
                format!(
                    "read_genlib {l}; read {fp}; strash; &get -n; {nf_pre}&nf -p; &put; print_stats"
                ),
                format!("read_genlib {l}; read {fp}; strash; {pre}map; print_stats"),
                format!("read_genlib {l}; read {fp}; strash; {pre}amap; print_stats"),
            ];
            for (i, s) in runs.iter().enumerate() {
                match abc(bin, s) {
                    Some((r, _)) => {
                        let _ = write!(row, " {:.1} | {:.2} |", r.area, r.delay);
                        tot[3 + 2 * i] += r.area;
                        tot[4 + 2 * i] += r.delay;
                        let _ = r.secs;
                    }
                    None => row += " ? | ? |",
                }
            }
            let bp = blif_path.display();
            let s = format!("read_genlib {l}; read_blif {bp}; print_stats; cec -n {fp}");
            match abc(bin, &s) {
                Some((r, text)) => {
                    let same = (r.area - area).abs() < 0.05 && (r.delay - delay).abs() < 0.05;
                    let eq = text.contains("Networks are equivalent");
                    let _ = write!(
                        row,
                        " {:.1} / {:.2} {} | {} |",
                        r.area,
                        r.delay,
                        if same { "(=)" } else { "(differs)" },
                        if eq { "ok" } else { "FAIL" }
                    );
                }
                None => row += " ? | ? |",
            }
        }
        println!("{row}");
        if std::env::var_os("CELL_ROUNDS").is_some() {
            println!(
                "    classes {} cuts {} cells {} inverters {}",
                m.stats.classes, m.stats.cuts, m.stats.cells, m.stats.inverters
            );
            let cc = m.netlist.cell_counts(&lib);
            let mut v: Vec<String> = cc
                .iter()
                .enumerate()
                .filter(|(_, n)| **n > 0)
                .map(|(i, n)| format!("{}:{n}", lib.cells().as_slice()[i].name))
                .collect();
            v.sort();
            println!("    {}", v.join(" "));
            for r in &m.stats.rounds {
                println!("    {} area {:.1} delay {:.2}", r.kind, r.area, r.delay);
            }
        }
    }
    println!(
        "total: ours area {:.1} delay {:.2} time {:.2} s; ABC &nf {:.1} / {:.2}; &nf -p {:.1} / {:.2}; map {:.1} / {:.2}; amap {:.1} / {:.2}",
        tot[0], tot[1], tot[2], tot[3], tot[4], tot[5], tot[6], tot[7], tot[8], tot[9], tot[10]
    );
}
