//! DIMACS parser + solver: never panics; answers agree with the model check
//! and every UNSAT answer carries a DRAT proof accepted by the checker.
#![no_main]

use eda_sat::{Proof, SolveResult, Solver, SolverConfig, check_drat, parse_dimacs};
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    let Ok(text) = std::str::from_utf8(data) else {
        return;
    };
    let Ok(cnf) = parse_dimacs(text, false) else {
        return;
    };
    if cnf.num_vars > 64 || cnf.clauses.len() > 512 {
        return;
    }
    let cfg = SolverConfig {
        inprocess_first: 8,
        reduce_first: 16,
        ..SolverConfig::default()
    };
    let mut s = Solver::with_config(cfg);
    s.set_proof(Proof::in_memory());
    for c in &cnf.clauses {
        s.add_clause(c);
    }
    s.set_conflict_limit(Some(20_000));
    match s.solve() {
        SolveResult::Sat => assert!(cnf.eval(s.model().expect("model"))),
        SolveResult::Unsat => {
            let p = s.take_proof().expect("proof");
            assert_eq!(check_drat(&cnf, p.steps()), Ok(()));
        }
        SolveResult::Unknown => {}
    }
});
