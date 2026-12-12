//! Parses Verilog files and reports diagnostics per file.
//!
//! `cargo run --release -p eda-frontend --example parse_corpus -- [-q] [-I dir] [-D name=value] files...`
#![allow(clippy::print_stdout)]

use eda_core::SourceMap;
use eda_frontend::{PreprocessOptions, parse_file};
use std::path::PathBuf;
use std::time::Instant;

fn main() {
    let mut opts = PreprocessOptions::default();
    let mut files = Vec::new();
    let mut quiet = false;
    let mut args = std::env::args().skip(1);
    while let Some(a) = args.next() {
        match a.as_str() {
            "-q" => quiet = true,
            "-I" => opts.include_dirs.extend(args.next().map(PathBuf::from)),
            "-D" => {
                if let Some(d) = args.next() {
                    let (n, v) = d.split_once('=').unwrap_or((&d, ""));
                    opts.defines.push((n.to_owned(), v.to_owned()));
                }
            }
            _ => files.push(PathBuf::from(a)),
        }
    }
    let (mut clean, mut total) = (0, 0);
    for f in &files {
        total += 1;
        let mut sm = SourceMap::new();
        let t = Instant::now();
        let (unit, diags) = parse_file(&mut sm, f, &opts);
        let dt = t.elapsed();
        let errors = diags.error_count();
        let warnings = diags.items().len() - errors;
        let modules = unit.as_ref().map_or(0, |u| u.modules().count());
        if errors == 0 {
            clean += 1;
        }
        println!(
            "{:>4} errors {:>3} warnings {:>3} modules {:>8.2?}  {}",
            errors,
            warnings,
            modules,
            dt,
            f.display()
        );
        if !quiet {
            for d in diags.items().iter().take(5) {
                print!("{}", sm.render(d));
            }
        }
    }
    println!("{clean}/{total} files without errors");
}
