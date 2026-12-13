//! The checked-in corpus parses without errors; with `PICORV32_DIR` and
//! `YOSYS_SIMPLE_DIR` set, so do picorv32 and yosys `tests/simple`.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use eda_core::{Severity, SourceMap};
use eda_frontend::{PreprocessOptions, parse_file};
use std::path::{Path, PathBuf};

fn data() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/data")
}

/// Parses `path`; returns (errors, warnings, modules).
fn check(path: &Path, opts: &PreprocessOptions) -> (Vec<String>, usize, usize) {
    let mut sm = SourceMap::new();
    let (unit, diags) = parse_file(&mut sm, path, opts);
    let errors: Vec<String> = diags
        .items()
        .iter()
        .filter(|d| d.severity == Severity::Error)
        .map(|d| sm.render(d))
        .collect();
    let warnings = diags.items().len() - errors.len();
    (errors, warnings, unit.map_or(0, |u| u.modules().count()))
}

#[test]
fn checked_in_corpus() {
    let opts = PreprocessOptions {
        include_dirs: vec![data().join("inc")],
        ..PreprocessOptions::default()
    };
    let expect = [
        ("counter.v", 0, 1),
        ("gen.v", 0, 2),
        ("alu.sv", 0, 1),
        ("legacy.v", 2, 2),
        ("picorv32_excerpt.v", 0, 4),
    ];
    for (file, warnings, modules) in expect {
        let (e, w, m) = check(&data().join(file), &opts);
        assert!(e.is_empty(), "{file}:\n{}", e.join(""));
        assert_eq!((w, m), (warnings, modules), "{file}");
    }
}

fn parse_dir(dir: &Path) -> (usize, Vec<String>) {
    let mut files: Vec<PathBuf> = std::fs::read_dir(dir)
        .expect("directory")
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| matches!(p.extension().and_then(|e| e.to_str()), Some("v" | "sv")))
        .collect();
    files.sort();
    let mut failed = Vec::new();
    for f in &files {
        let (e, _, _) = check(f, &PreprocessOptions::default());
        if !e.is_empty() {
            failed.push(format!("{}:\n{}", f.display(), e.join("")));
        }
    }
    (files.len(), failed)
}

#[test]
fn external_corpora() {
    for var in ["PICORV32_DIR", "YOSYS_SIMPLE_DIR"] {
        let Ok(dir) = std::env::var(var) else {
            eprintln!("{var} not set: skipped");
            continue;
        };
        let (n, failed) = parse_dir(Path::new(&dir));
        assert!(n > 0, "{var}: no .v/.sv files in {dir}");
        assert!(
            failed.is_empty(),
            "{var}: {} of {n} files fail:\n{}",
            failed.len(),
            failed.join("\n")
        );
    }
}
