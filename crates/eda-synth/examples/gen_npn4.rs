//! Generates the NPN-4 structure library `eda_ir::npn::library()`
//! (`crates/eda-ir/src/npn/library.rs`) by SAT-based exact synthesis.
//!
//! For every one of the 222 NPN classes of 4-input functions:
//!
//! 1. the minimum number of AND gates `k*` (proven: every smaller size is
//!    unsatisfiable without a conflict limit) and up to `SOLUTIONS`
//!    distinct structures of that size;
//! 2. the smallest depth reachable with `k*` gates;
//! 3. the size/depth Pareto front beyond `k*`: for each smaller depth, the
//!    fewest gates (up to `k* + EXTRA` gates, conflict-limited).
//!
//! Structures are deduplicated (same internal functions and edges), sorted
//! by (gates, depth) and capped at `CAP` per class, keeping every Pareto
//! point. The run is deterministic: classes are solved independently on
//! worker threads and written in class order.
//!
//! Usage: `cargo run --release -p eda-synth --example gen_npn4 [OUT]`.
//! Finished classes are cached in `target/npn4-cache`, so an interrupted
//! run resumes where it stopped (delete the directory after changing the
//! parameters).
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::print_stderr)]

use eda_ir::npn::class_representatives;
use eda_synth::{ExactOptions, SmallAig, exact_aig};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::path::PathBuf;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Instant;

const SOLUTIONS: usize = 16;
const DEPTH_SOLUTIONS: usize = 4;
const EXTRA: usize = 3;
const CAP: usize = 12;
const DEPTH_CONFLICTS: u64 = 200_000;
const ENUM_CONFLICTS: u64 = 100_000;

struct ClassResult {
    function: u16,
    min_ands: usize,
    proven: bool,
    structures: Vec<SmallAig>,
    seconds: f64,
}

/// Truth tables of a literal of a 4-input structure.
fn lit_truth(vals: &[u16], l: u8) -> u16 {
    let v = vals[usize::from(l >> 1)];
    if l & 1 == 1 { !v } else { v }
}

/// Structure identity: the set of (gate, fanin, fanin) functions and the
/// output function, independent of gate order.
fn key(s: &SmallAig) -> (Vec<(u16, u16, u16)>, u16) {
    let mut vals: Vec<u16> = vec![0, 0xAAAA, 0xCCCC, 0xF0F0, 0xFF00];
    let mut gates = Vec::with_capacity(s.ands.len());
    for f in &s.ands {
        let (a, b) = (lit_truth(&vals, f[0]), lit_truth(&vals, f[1]));
        vals.push(a & b);
        gates.push((a & b, a.min(b), a.max(b)));
    }
    gates.sort_unstable();
    (gates, lit_truth(&vals, s.output))
}

fn solve_class(c: u16) -> ClassResult {
    let t = Instant::now();
    let f = u64::from(c);
    let base = exact_aig(
        f,
        4,
        &ExactOptions {
            solutions: SOLUTIONS,
            conflicts: None,
            enumeration_conflicts: Some(ENUM_CONFLICTS),
            ..ExactOptions::default()
        },
    )
    .unwrap()
    .expect("every 4-input function has an AIG of at most 12 gates");
    let k = base.gates;
    let mut all = base.structures;
    let min_depth = |v: &[SmallAig]| v.iter().map(SmallAig::depth).min().unwrap_or(0);
    // Smallest depth with k gates.
    let mut d = min_depth(&all);
    while d > 1 {
        let o = ExactOptions {
            min_gates: k,
            max_gates: k,
            max_depth: Some(d - 1),
            solutions: DEPTH_SOLUTIONS,
            conflicts: Some(DEPTH_CONFLICTS),
            enumeration_conflicts: Some(ENUM_CONFLICTS),
        };
        match exact_aig(f, 4, &o).unwrap() {
            Some(r) => {
                d = min_depth(&r.structures);
                all.extend(r.structures);
            }
            None => break,
        }
    }
    // Pareto front beyond k gates.
    let mut size = k;
    while d > 1 {
        let o = ExactOptions {
            min_gates: size + 1,
            max_gates: k + EXTRA,
            max_depth: Some(d - 1),
            solutions: DEPTH_SOLUTIONS,
            conflicts: Some(DEPTH_CONFLICTS),
            enumeration_conflicts: Some(ENUM_CONFLICTS),
        };
        match exact_aig(f, 4, &o).unwrap() {
            Some(r) => {
                size = r.gates;
                d = min_depth(&r.structures);
                all.extend(r.structures);
            }
            None => break,
        }
    }
    for s in &all {
        assert_eq!(s.truth() as u16, c, "structure does not compute {c:#06x}");
    }
    // Dedupe, then keep every (gates, depth) group's first structure and
    // fill up to CAP round-robin over the groups.
    let mut seen = BTreeSet::new();
    let mut groups: BTreeMap<(usize, u32), Vec<SmallAig>> = BTreeMap::new();
    for s in all {
        if seen.insert(key(&s)) {
            groups.entry((s.num_ands(), s.depth())).or_default().push(s);
        }
    }
    let mut picked: Vec<SmallAig> = Vec::new();
    let mut round = 0;
    while picked.len() < CAP.max(groups.len()) {
        let mut any = false;
        for v in groups.values() {
            if let Some(s) = v.get(round) {
                any = true;
                if picked.len() < CAP || round == 0 {
                    picked.push(s.clone());
                }
            }
        }
        if !any {
            break;
        }
        round += 1;
    }
    picked.sort_by_key(|s| (s.num_ands(), s.depth()));
    ClassResult {
        function: c,
        min_ands: k,
        proven: base.optimal,
        structures: picked,
        seconds: t.elapsed().as_secs_f64(),
    }
}

/// Per-class results survive restarts in `target/npn4-cache`: a line
/// `min_ands proven seconds`, then one line per structure, `output` and
/// the fanin literals.
fn save(file: &std::path::Path, r: &ClassResult) {
    let mut s = format!("{} {} {:.1}\n", r.min_ands, u8::from(r.proven), r.seconds);
    for st in &r.structures {
        let mut line = st.output.to_string();
        for g in &st.ands {
            let _ = write!(line, " {} {}", g[0], g[1]);
        }
        s.push_str(&line);
        s.push('\n');
    }
    std::fs::write(file, s).unwrap();
}

fn load(file: &std::path::Path, c: u16) -> Option<ClassResult> {
    let text = std::fs::read_to_string(file).ok()?;
    let mut lines = text.lines();
    let head: Vec<&str> = lines.next()?.split_whitespace().collect();
    let structures: Vec<SmallAig> = lines
        .map(|l| {
            let v: Vec<u8> = l.split_whitespace().map(|x| x.parse().unwrap()).collect();
            SmallAig {
                inputs: 4,
                ands: v[1..].chunks(2).map(|p| [p[0], p[1]]).collect(),
                output: v[0],
            }
        })
        .collect();
    assert!(
        structures.iter().all(|s| s.truth() as u16 == c),
        "bad cache entry {}",
        file.display()
    );
    Some(ClassResult {
        function: c,
        min_ands: head.first()?.parse().ok()?,
        proven: *head.get(1)? == "1",
        structures,
        seconds: head.get(2)?.parse().ok()?,
    })
}

fn main() {
    let out = std::env::args().nth(1).map_or_else(
        || PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../eda-ir/src/npn/library.rs"),
        PathBuf::from,
    );
    let reps = class_representatives();
    let cache = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/npn4-cache");
    std::fs::create_dir_all(&cache).unwrap();
    let threads = std::thread::available_parallelism().map_or(1, std::num::NonZero::get);
    let next = AtomicUsize::new(0);
    let results: Mutex<Vec<Option<ClassResult>>> =
        Mutex::new((0..reps.len()).map(|_| None).collect());
    let t0 = Instant::now();
    std::thread::scope(|scope| {
        for _ in 0..threads {
            scope.spawn(|| {
                loop {
                    // Largest functions first: the hardest classes are
                    // among them, so the tail of the run stays short.
                    let j = next.fetch_add(1, Ordering::Relaxed);
                    if j >= reps.len() {
                        break;
                    }
                    let i = reps.len() - 1 - j;
                    let c = reps[i];
                    let file = cache.join(format!("{c:04x}.txt"));
                    if let Some(r) = load(&file, c) {
                        results.lock().unwrap()[i] = Some(r);
                        continue;
                    }
                    let r = solve_class(c);
                    save(&file, &r);
                    eprintln!(
                        "{c:#06x}: {} gates, {} structures, {:.1} s",
                        r.min_ands,
                        r.structures.len(),
                        r.seconds
                    );
                    results.lock().unwrap()[i] = Some(r);
                }
            });
        }
    });
    let results: Vec<ClassResult> = results
        .into_inner()
        .unwrap()
        .into_iter()
        .map(Option::unwrap)
        .collect();
    let mut hist = BTreeMap::new();
    for r in &results {
        *hist.entry(r.min_ands).or_insert(0usize) += 1;
    }
    let total: usize = results.iter().map(|r| r.structures.len()).sum();
    let gates: usize = results
        .iter()
        .flat_map(|r| &r.structures)
        .map(SmallAig::num_ands)
        .sum();
    let proven = results.iter().filter(|r| r.proven).count();

    let mut s = String::new();
    s.push_str("//! NPN-4 structure library data. Generated by\n");
    s.push_str("//! `cargo run --release -p eda-synth --example gen_npn4`; do not edit.\n//!\n");
    let _ = writeln!(
        s,
        "//! {} classes, {total} structures, {gates} gates; minimum size proven for {proven} classes.",
        results.len()
    );
    let h: Vec<String> = hist.iter().map(|(k, v)| format!("{k}: {v}")).collect();
    let _ = writeln!(s, "//! Classes by minimum AND count: {}.", h.join(", "));
    s.push_str(
        "//!\n//! `GATES` holds fanin literal pairs; `STRUCTURES` is (first gate, gate count,\n",
    );
    s.push_str("//! output literal); `CLASSES` is (function, minimum AND count, minimum\n");
    s.push_str("//! proven, first structure, structure count).\n\n");
    let mut gate_list: Vec<[u8; 2]> = Vec::new();
    let mut structs: Vec<(usize, usize, u8)> = Vec::new();
    let mut classes: Vec<(u16, usize, bool, usize, usize)> = Vec::new();
    for r in &results {
        let first = structs.len();
        for st in &r.structures {
            structs.push((gate_list.len(), st.ands.len(), st.output));
            gate_list.extend(&st.ands);
        }
        classes.push((r.function, r.min_ands, r.proven, first, r.structures.len()));
    }
    let _ = writeln!(
        s,
        "#[rustfmt::skip]\npub(super) static GATES: [[u8; 2]; {}] = [",
        gate_list.len()
    );
    for chunk in gate_list.chunks(12) {
        let items: Vec<String> = chunk
            .iter()
            .map(|g| format!("[{}, {}]", g[0], g[1]))
            .collect();
        let _ = writeln!(s, "    {},", items.join(", "));
    }
    s.push_str("];\n\n");
    let _ = writeln!(
        s,
        "#[rustfmt::skip]\npub(super) static STRUCTURES: [(u16, u8, u8); {}] = [",
        structs.len()
    );
    for chunk in structs.chunks(8) {
        let items: Vec<String> = chunk
            .iter()
            .map(|(a, n, o)| format!("({a}, {n}, {o})"))
            .collect();
        let _ = writeln!(s, "    {},", items.join(", "));
    }
    s.push_str("];\n\n");
    let _ = writeln!(
        s,
        "#[rustfmt::skip]\npub(super) static CLASSES: [(u16, u8, bool, u16, u8); {}] = [",
        classes.len()
    );
    for chunk in classes.chunks(4) {
        let items: Vec<String> = chunk
            .iter()
            .map(|(f, k, p, a, n)| format!("({f:#06x}, {k}, {p}, {a}, {n})"))
            .collect();
        let _ = writeln!(s, "    {},", items.join(", "));
    }
    s.push_str("];\n");
    std::fs::write(&out, s).unwrap();
    eprintln!(
        "wrote {} ({} classes, {total} structures, {proven} proven) in {:.0} s",
        out.display(),
        results.len(),
        t0.elapsed().as_secs_f64()
    );
}
