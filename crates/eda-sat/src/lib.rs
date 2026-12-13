//! # eda-sat
//!
//! The SAT layer of FerriteEDA: an incremental CDCL solver written in safe
//! Rust, DRAT proof production and checking, DIMACS I/O and a backend trait
//! that also admits external solvers (CaDiCaL behind the `cadical` feature).
//!
//! | Component | Algorithm | Time | Memory | Source |
//! |---|---|---|---|---|
//! | BCP | 2 watched literals + blockers, binary watches | `O(visited watches)` | `O(|F|)` | Moskewicz et al. DAC'01; Chu et al. 2008 |
//! | Learning | 1-UIP + recursive minimisation | `O(trail)` per conflict | `O(n)` | Marques-Silva & Sakallah 1996; Sörensson & Biere 2009 |
//! | Clause DB | LBD, 3 tiers, activity reduction | `O(L log L)` per reduction | arena | Audemard & Simon 2009; Oh 2015 |
//! | Decisions | EVSIDS / LRB / CHB, phase saving | `O(log n)` per decision | `O(n)` | Eén & Sörensson 2003; Liang et al. 2016 |
//! | Restarts | Glucose EMA + blocking / Luby / hybrid | `O(1)` | `O(1)` | Audemard & Simon 2012; Biere & Fröhlich 2015 |
//! | Inprocessing | subsumption, BVE, vivification | `O(|F|)` budgeted | `O(|F|)` | Eén & Biere 2005; Järvisalo et al. 2012; Luo et al. 2017 |
//! | Incremental | assumptions, final conflict, reactivation | `O(trail)` core | — | Eén & Sörensson 2003 |
//! | Proofs | DRAT text/binary; forward RUP/RAT checker | `O(proof · BCP)` | `O(|F|+|P|)` | Wetzler, Heule & Hunt 2014 |

pub mod backend;
mod clause;
pub mod dimacs;
pub mod drat;
pub mod generate;
mod heap;
mod inprocess;
pub mod proof;
pub mod restart;
mod solver;
mod types;

pub use backend::SatBackend;
pub use dimacs::{Cnf, parse_dimacs, write_dimacs};
pub use drat::{DratError, check_drat, parse_drat};
pub use proof::{Proof, ProofFormat, ProofStep};
pub use restart::RestartPolicy;
pub use solver::{Heuristic, Solver, SolverConfig, SolverStats};
pub use types::{Lit, MAX_VARS, SatError, SolveResult, Var};
