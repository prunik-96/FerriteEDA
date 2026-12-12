//! Maps every EPFL design in a directory onto a genlib library and prints
//! area, delay and time per design; every result is proven equivalent to
//! its input with `eda_verify::cec`. With `--abc`, ABC maps the same
//! design with the same library (`&nf`, `map`, `amap`) and also evaluates
//! and checks our mapped BLIF (`read_blif; print_stats; cec -n`).
//!
//! ```text
//! cargo run --release -p eda-map --example epfl_cell -- \
//!     [DIR] [--lib FILE.genlib | --liberty FILE.lib] [--abc PATH/abc] [--out DIR] \
//!     [--supergates] [--dch] [--area] [--relax PERCENT] [--no-perm]
//!     [--delay-start] [--eager-supergates] [--flow N] [--exact N] [--cuts N]
//! ```
//!
//! `--delay-start` starts area recovery from the delay round's cover (as
//! ABC `&nf`) instead of its area-flow cover; `--eager-supergates` makes
//! the area-recovery rounds look at every supergate variant (ADR-022).
//! With `CELL_ROUNDS` set, cell counts and every round are printed.
//!
//! With `--liberty`, the library is derived from a Liberty file
//! (`eda_map::cell::from_liberty`: ABC's unit-delay library, or with
//! `--gain PERCENT` NLDM-derived delays as ABC `read_lib -G`; `--slew PS`,
//! `--all-cells` set the other options), areas are Liberty areas and delays NLDM
//! delays (`nldm_timing`; `--pi-slew PS`, `--po-load FF`, `--wire-load`
//! for the library's `default_wire_load`, `--exact-arcs` for unmerged
//! arcs), and ABC reads the same file
//! (`read_lib`) and reports `topo; stime` for its flows and for our BLIF.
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
    CellMapOptions, DeriveOptions, LibertyCells, Library, Matcher, RecoveryStart, StaOptions,
    SupergateOptions, WireLoad, from_liberty, map_cells, nldm_timing, read_genlib,
    read_mapped_blif, supergates,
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

/// Runs ABC on `script` and parses the last `print_stats` line (or, with
/// `nldm`, the last `stime` line).
fn abc(bin: &Path, script: &str, nldm: bool) -> Option<(Abc, String)> {
    let t = Instant::now();
    let out = Command::new(bin).arg("-c").arg(script).output().ok()?;
    let secs = t.elapsed().as_secs_f64();
    let raw = String::from_utf8_lossy(&out.stdout);
    // Drop ANSI colour sequences (`stime` prints them).
    let mut text = String::with_capacity(raw.len());
    let mut it = raw.chars();
    while let Some(c) = it.next() {
        if c == '\u{1b}' {
            for d in it.by_ref() {
                if d.is_ascii_alphabetic() {
                    break;
                }
            }
        } else {
            text.push(c);
        }
    }
    let (ka, kd) = if nldm {
        ("Area =", "Delay =")
    } else {
        ("area =", "delay =")
    };
    let line = text
        .lines()
        .rev()
        .find(|l| l.contains(ka) && l.contains(kd))?;
    let num = |key: &str| -> Option<f64> {
        let i = line.find(key)? + key.len();
        line[i..].split_whitespace().next()?.parse().ok()
    };
    Some((
        Abc {
            area: num(ka)?,
            delay: num(kd)?,
            secs,
        },
        text,
    ))
}

/// The `default_wire_load` model of a Liberty file, read from its text
/// (eda-liberty does not model wire loads; capacitance in the library's
/// unit, converted to fF with `cap_ff`).
fn default_wire_load(text: &str, cap_ff: f64) -> Option<WireLoad> {
    let name = text
        .lines()
        .find_map(|l| l.trim().strip_prefix("default_wire_load "))?
        .trim_start_matches([' ', ':'])
        .trim_end_matches([' ', ';'])
        .trim_matches('"')
        .to_owned();
    let start = text.find(&format!("wire_load(\"{name}\")"))?;
    let body = &text[start..start + text[start..].find('}')?];
    let mut wl = WireLoad::default();
    for l in body.lines().map(str::trim) {
        let val = |k: &str| -> Option<f64> {
            l.strip_prefix(k)?
                .trim_start_matches([' ', ':'])
                .trim_end_matches([' ', ';'])
                .parse()
                .ok()
        };
        if let Some(c) = val("capacitance") {
            wl.capacitance = c * cap_ff;
        } else if let Some(s) = val("slope") {
            wl.slope = s;
        } else if let Some(r) = l.strip_prefix("fanout_length(") {
            let mut it = r
                .trim_end_matches([' ', ';', ')'])
                .split(',')
                .map(str::trim);
            let f = it.next()?.parse().ok()?;
            let len = it.next()?.parse().ok()?;
            wl.fanout_length.push((f, len));
        }
    }
    Some(wl)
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
    let (mut delay_start, mut eager_sg) = (false, false);
    let mut liberty_path: Option<PathBuf> = None;
    let mut derive = DeriveOptions::default();
    let mut sta = StaOptions::default();
    let mut use_wire_load = false;
    let mut sg_levels = SupergateOptions::default().max_levels;
    let (mut per_class, mut sg_inputs) = (
        SupergateOptions::default().max_per_class,
        SupergateOptions::default().max_inputs,
    );
    while let Some(a) = args.next() {
        match a.as_str() {
            "--lib" => lib_path = args.next().expect("--lib FILE").into(),
            "--liberty" => liberty_path = Some(args.next().expect("--liberty FILE").into()),
            "--slew" => {
                derive.slew = Some(args.next().expect("--slew PS").parse().expect("number"))
            }
            "--gain" => {
                derive.gain = args
                    .next()
                    .expect("--gain PERCENT")
                    .parse()
                    .expect("number")
            }
            "--all-cells" => derive.classes = false,
            "--pi-slew" => {
                sta.input_slew = args.next().expect("--pi-slew PS").parse().expect("number")
            }
            "--po-load" => {
                sta.output_load = args.next().expect("--po-load FF").parse().expect("number")
            }
            "--wire-load" => use_wire_load = true,
            "--exact-arcs" => sta.merge_arcs = false,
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
            "--delay-start" => delay_start = true,
            "--eager-supergates" => eager_sg = true,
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
    let t = Instant::now();
    let mut liberty: Option<(eda_liberty::Library, LibertyCells)> = None;
    let lib: Library = if let Some(lp) = &liberty_path {
        let text = std::fs::read_to_string(lp).expect("Liberty library");
        let parsed = eda_liberty::parse_liberty(&text, FileId::from_raw(0)).expect("Liberty");
        let lc = from_liberty(&parsed, &derive).expect("derived library");
        if use_wire_load {
            sta.wire_load = default_wire_load(&text, parsed.units.capacitance_ff);
            println!("wire load: {:?}", sta.wire_load);
        }
        println!(
            "Liberty {}: {} cells, {} taken ({} pseudo constants), slew {:.2} ps, gain {} %, skipped {:?}",
            lp.display(),
            parsed.cells.len(),
            lc.library.len(),
            2,
            lc.slew,
            lc.gain,
            lc.skipped
        );
        lib_path.clone_from(lp);
        let lib = lc.library.clone();
        liberty = Some((parsed, lc));
        lib
    } else {
        let text = std::fs::read_to_string(&lib_path).expect("library");
        read_genlib(&text, FileId::from_raw(0)).expect("genlib").0
    };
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
        start: if delay_start {
            RecoveryStart::DelayCover
        } else {
            RecoveryStart::AreaFlow
        },
        lazy_supergates: !eager_sg,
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
        let (area, mut delay) = (m.stats.area, m.stats.delay);
        // With Liberty: the NLDM delay of our netlist, and area and NLDM
        // delay of the BLIF as written (output buffers included), which
        // ABC's `stime` of that BLIF must reproduce.
        let mut blif_eval = (area, delay);
        if let Some((_, lc)) = &liberty {
            delay = nldm_timing(&m.netlist, lc, &sta).unwrap().delay;
            let tb = nldm_timing(&back, lc, &sta).unwrap();
            blif_eval = (back.area(&lib), tb.delay);
        }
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
            let nldm = liberty.is_some();
            let (rd, stats) = if nldm {
                // ABC rejects `-G 0`; without `-G` it builds its
                // unit-delay library, as our gain 0.
                let mut rd = "read_lib".to_owned();
                if derive.gain != 0.0 {
                    let _ = write!(rd, " -G {}", derive.gain);
                }
                if let Some(s) = derive.slew {
                    let _ = write!(rd, " -S {s}");
                }
                (rd, "topo; stime")
            } else {
                ("read_genlib".to_owned(), "print_stats")
            };
            let (nf_pre, pre) = if use_dch {
                ("&dch; ", "dch; ")
            } else {
                ("", "")
            };
            let runs = [
                format!("{rd} {l}; read {fp}; strash; &get -n; {nf_pre}&nf; &put; {stats}"),
                format!("{rd} {l}; read {fp}; strash; &get -n; {nf_pre}&nf -p; &put; {stats}"),
                format!("{rd} {l}; read {fp}; strash; {pre}map; {stats}"),
                format!("{rd} {l}; read {fp}; strash; {pre}amap; {stats}"),
            ];
            for (i, s) in runs.iter().enumerate() {
                match abc(bin, s, nldm) {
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
            let s = format!("{rd} {l}; read_blif {bp}; {stats}; cec -n {fp}");
            match abc(bin, &s, nldm) {
                Some((r, text)) => {
                    let same =
                        (r.area - blif_eval.0).abs() < 0.05 && (r.delay - blif_eval.1).abs() < 0.05;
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
