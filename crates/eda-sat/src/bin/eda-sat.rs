//! `eda-sat` — command-line SAT solver (SAT-competition output conventions).
//!
//! ```text
//! eda-sat [options] <input.cnf | ->
//!   --proof <file>        write a DRAT proof
//!   --binary-proof        binary DRAT (default: text)
//!   --check               verify the produced proof with the built-in checker
//!   --heuristic <h>       vsids | lrb | chb
//!   --restarts <r>        glucose | luby | hybrid
//!   --no-inprocessing     disable subsumption / elimination / vivification
//!   --conflicts <n>       conflict limit
//!   --seed <n>            random seed
//!   --stats               print statistics
//! ```
//! Exit code 10 = SAT, 20 = UNSAT, 0 = unknown.
#![allow(clippy::print_stdout, clippy::print_stderr)]

use std::fmt::Write as _;
use std::io::{BufWriter, Read};
use std::process::ExitCode;

use anyhow::{Context, Result, bail};
use eda_sat::{
    Heuristic, Proof, ProofFormat, RestartPolicy, SolveResult, Solver, SolverConfig, check_drat,
    parse_dimacs, parse_drat,
};

struct Args {
    input: String,
    proof: Option<String>,
    binary: bool,
    check: bool,
    stats: bool,
    conflicts: Option<u64>,
    cfg: SolverConfig,
}

fn parse_args() -> Result<Args> {
    let mut a = Args {
        input: String::new(),
        proof: None,
        binary: false,
        check: false,
        stats: false,
        conflicts: None,
        cfg: SolverConfig::default(),
    };
    let mut it = std::env::args().skip(1);
    while let Some(x) = it.next() {
        let mut val = |name: &str| it.next().with_context(|| format!("{name} needs a value"));
        match x.as_str() {
            "--proof" => a.proof = Some(val("--proof")?),
            "--binary-proof" => a.binary = true,
            "--check" => a.check = true,
            "--stats" => a.stats = true,
            "--no-inprocessing" => a.cfg.inprocessing = false,
            "--heuristic" => {
                a.cfg.heuristic = match val("--heuristic")?.as_str() {
                    "vsids" => Heuristic::Vsids,
                    "lrb" => Heuristic::Lrb,
                    "chb" => Heuristic::Chb,
                    h => bail!("unknown heuristic `{h}`"),
                }
            }
            "--restarts" => {
                a.cfg.restarts = match val("--restarts")?.as_str() {
                    "glucose" => RestartPolicy::Glucose,
                    "luby" => RestartPolicy::Luby { unit: 100 },
                    "hybrid" => RestartPolicy::Hybrid,
                    r => bail!("unknown restart policy `{r}`"),
                }
            }
            "--conflicts" => {
                a.conflicts = Some(val("--conflicts")?.parse().context("--conflicts")?);
            }
            "--seed" => a.cfg.seed = val("--seed")?.parse().context("--seed")?,
            "-h" | "--help" => {
                println!(
                    "usage: eda-sat [--proof F] [--binary-proof] [--check] [--heuristic vsids|lrb|chb] [--restarts glucose|luby|hybrid] [--no-inprocessing] [--conflicts N] [--seed N] [--stats] <input.cnf|->"
                );
                std::process::exit(0);
            }
            _ if a.input.is_empty() => a.input = x,
            _ => bail!("unexpected argument `{x}`"),
        }
    }
    if a.input.is_empty() {
        bail!("missing input file (use `-` for stdin)");
    }
    if a.check && a.proof.is_none() {
        bail!("--check requires --proof");
    }
    Ok(a)
}

fn run() -> Result<ExitCode> {
    let args = parse_args()?;
    let text = if args.input == "-" {
        let mut s = String::new();
        std::io::stdin().read_to_string(&mut s)?;
        s
    } else {
        std::fs::read_to_string(&args.input).with_context(|| format!("reading {}", args.input))?
    };
    let cnf = parse_dimacs(&text, false).with_context(|| format!("parsing {}", args.input))?;
    println!(
        "c eda-sat: {} variables, {} clauses",
        cnf.num_vars,
        cnf.clauses.len()
    );
    let mut s = Solver::with_config(args.cfg.clone());
    s.ensure_vars(cnf.num_vars);
    if let Some(path) = &args.proof {
        let f = std::fs::File::create(path).with_context(|| format!("creating {path}"))?;
        let fmt = if args.binary {
            ProofFormat::Binary
        } else {
            ProofFormat::Text
        };
        s.set_proof(Proof::to_writer(Box::new(BufWriter::new(f)), fmt));
    }
    s.set_conflict_limit(args.conflicts);
    let t0 = std::time::Instant::now();
    for c in &cnf.clauses {
        if !s.add_clause(c) {
            break;
        }
    }
    let r = s.solve();
    let secs = t0.elapsed().as_secs_f64();
    if let Some(mut p) = s.take_proof() {
        p.flush().context("writing proof")?;
    }
    if args.stats {
        let st = s.stats();
        println!(
            "c time {secs:.3}s conflicts {} decisions {} propagations {} restarts {}",
            st.conflicts, st.decisions, st.propagations, st.restarts
        );
        println!(
            "c learnt {} minimized-lits {} reductions {} inprocessings {} eliminated {} subsumed {} strengthened {} vivified {}",
            st.learnt_clauses,
            st.minimized_literals,
            st.reductions,
            st.inprocessings,
            st.eliminated,
            st.subsumed,
            st.strengthened,
            st.vivified_literals
        );
    }
    match r {
        SolveResult::Sat => {
            let model = s.model().context("model missing")?;
            if !cnf.eval(model) {
                bail!("internal error: model does not satisfy the formula");
            }
            println!("s SATISFIABLE");
            let mut line = String::from("v");
            for (v, &b) in model.iter().enumerate() {
                let d = i64::try_from(v).unwrap_or(i64::MAX - 1) + 1;
                let _ = write!(line, " {}", if b { d } else { -d });
                if line.len() > 70 {
                    println!("{line}");
                    line = String::from("v");
                }
            }
            println!("{line} 0");
            Ok(ExitCode::from(10))
        }
        SolveResult::Unsat => {
            if args.check
                && let Some(path) = &args.proof
            {
                let bytes = std::fs::read(path)?;
                let steps = parse_drat(&bytes)?;
                check_drat(&cnf, &steps).context("proof check failed")?;
                println!("c proof verified ({} steps)", steps.len());
            }
            println!("s UNSATISFIABLE");
            Ok(ExitCode::from(20))
        }
        SolveResult::Unknown => {
            println!("s UNKNOWN");
            Ok(ExitCode::from(0))
        }
    }
}

fn main() -> ExitCode {
    match run() {
        Ok(c) => c,
        Err(e) => {
            eprintln!("error: {e:#}");
            ExitCode::from(1)
        }
    }
}
