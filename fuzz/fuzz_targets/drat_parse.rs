//! DRAT parser and checker: never panic on arbitrary proofs.
#![no_main]

use eda_sat::{Cnf, check_drat, parse_drat};
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    if let Ok(steps) = parse_drat(data) {
        let cnf = Cnf {
            num_vars: 4,
            clauses: Vec::new(),
        };
        if steps.len() < 256
            && steps.iter().all(|s| match s {
                eda_sat::ProofStep::Add(c) | eda_sat::ProofStep::Delete(c) => {
                    c.iter().all(|l| l.var().index() < 1 << 12)
                }
            })
        {
            let _ = check_drat(&cnf, &steps);
        }
    }
});
