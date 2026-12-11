//! Single-run timings of the README's eda-ir workloads on AIGER files that
//! ABC can read as well, so both tools are measured on identical graphs on
//! the same machine.
//!
//! ```text
//! cargo run --release -p eda-ir --example abc_compare -- <out dir>
//! ```
//!
//! Writes `random_1m.aig` (1 000 000 ANDs), `mult64.aig` (64×64 array
//! multiplier) and `mult32.aig` (32×32) to `<out dir>` and prints:
//! * `restrash` — rebuild every AND of `random_1m.aig` through the
//!   structural hash table (ABC: `&r random_1m.aig; &st`);
//! * `sim` — 4096 random patterns through `mult64.aig`, all node values
//!   stored (ABC: `&r mult64.aig; &sim -F 1 -W 64`);
//! * `cuts` — 6-input priority cuts, 8 per node, with truth tables on
//!   `mult32.aig` (ABC: `read mult32.aig; strash; cut -K 6 -M 8 -t`).
#![allow(clippy::print_stdout, clippy::unwrap_used, clippy::expect_used)]

use std::path::PathBuf;
use std::time::Instant;

use eda_core::DetRng;
use eda_ir::cuts::{CutParams, enumerate_cuts};
use eda_ir::io::{AigerFormat, read_aiger, to_aiger_bytes};
use eda_ir::sim::{Patterns, simulate};
use eda_ir::{Aig, AigLit};

/// The benchmark's random AIG (same construction as `benches/aig.rs`).
fn random_aig(inputs: usize, n: usize, seed: u64) -> Aig {
    let mut g = Aig::new();
    g.reserve(inputs + n);
    let mut lits: Vec<AigLit> = g.add_inputs(inputs);
    let mut rng = DetRng::seed_from_u64(seed);
    while g.num_ands() < n {
        let window = lits.len().min(4096);
        let base = lits.len() - window;
        let a = lits[base + rng.below_usize(window)] ^ rng.next_bool();
        let b = lits[base + rng.below_usize(window)] ^ rng.next_bool();
        let before = g.num_ands();
        let r = g.and(a, b);
        if g.num_ands() > before {
            lits.push(r);
        }
    }
    let k = lits.len();
    for &l in &lits[k - 64..] {
        g.add_output(l);
    }
    g
}

fn multiplier(bits: usize) -> Aig {
    let mut g = Aig::new();
    let a = g.add_word_input("a", bits);
    let b = g.add_word_input("b", bits);
    let p = g.array_multiplier(&a, &b);
    g.add_word_output("p", &p);
    g
}

/// Rebuilds the combinational logic of `g` through the strash table.
fn restrash(g: &Aig) -> Aig {
    let mut h = Aig::new();
    h.reserve(g.num_nodes());
    let mut map = vec![AigLit::INVALID; g.num_nodes()];
    map[0] = AigLit::FALSE;
    for &i in g.inputs() {
        map[i.index()] = h.add_input();
    }
    let tr = |map: &[AigLit], l: AigLit| map[l.node().index()] ^ l.is_compl();
    for n in g.and_nodes() {
        let (a, b) = g.fanins(n).expect("AND node");
        map[n.index()] = h.and(tr(&map, a), tr(&map, b));
    }
    for &o in g.outputs() {
        h.add_output(tr(&map, o));
    }
    h
}

/// Best wall-clock time of `runs` executions of `f`, in milliseconds, and
/// the last result.
fn best_of<R>(runs: usize, mut f: impl FnMut() -> R) -> (f64, R) {
    let mut best = f64::INFINITY;
    let mut last = None;
    for _ in 0..runs {
        let t = Instant::now();
        let r = f();
        best = best.min(t.elapsed().as_secs_f64() * 1e3);
        last = Some(r);
    }
    (best, last.expect("runs > 0"))
}

fn main() {
    let out = PathBuf::from(
        std::env::args()
            .nth(1)
            .expect("usage: abc_compare <out dir>"),
    );
    let write = |name: &str, g: &Aig| {
        std::fs::write(
            out.join(name),
            to_aiger_bytes(g, AigerFormat::Binary).unwrap(),
        )
        .expect("write AIGER");
    };
    write("random_1m.aig", &random_aig(1024, 1_000_000, 1));
    write("mult64.aig", &multiplier(64));
    write("mult32.aig", &multiplier(32));
    let read = |name: &str| read_aiger(&std::fs::read(out.join(name)).unwrap()).unwrap();

    // Best of 5 runs each (the first run also pays for thread-pool start-up).
    let g = read("random_1m.aig");
    let (t, h) = best_of(5, || restrash(&g));
    println!(
        "restrash random_1m ({} ANDs in file, {} after): {t:.1} ms",
        g.num_ands(),
        h.num_ands()
    );

    let g = read("mult64.aig");
    let pats = Patterns::random_for(&g, 64, 7);
    let (t, s) = best_of(5, || simulate(&g, &pats).unwrap());
    println!(
        "sim mult64 ({} ANDs, {} patterns): {t:.2} ms",
        g.num_ands(),
        s.words() * 64
    );

    let g = read("mult32.aig");
    let (t, cuts) = best_of(5, || enumerate_cuts(&g, &CutParams::default()));
    println!(
        "cuts mult32 ({} ANDs, {} cuts): {t:.1} ms",
        g.num_ands(),
        cuts.total()
    );
}
