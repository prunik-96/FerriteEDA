//! Solver-agnostic incremental interface.
//!
//! Every client of the SAT layer (equivalence checking, model checking,
//! synthesis) talks to a [`SatBackend`]; the built-in [`Solver`] implements
//! it, and so does [`CadicalBackend`] when the `cadical` feature is enabled.
//! The contract is IPASIR's: clauses accumulate, assumptions hold for one
//! call, models and cores are valid until the next modification.

use crate::solver::Solver;
use crate::types::{Lit, SolveResult, Var};

/// Incremental SAT solver interface (IPASIR semantics).
pub trait SatBackend {
    /// Short backend name.
    fn name(&self) -> &'static str;
    /// Creates a variable.
    fn new_var(&mut self) -> Var;
    /// Number of variables.
    fn num_vars(&self) -> usize;
    /// Adds a clause; returns `false` if the formula became trivially UNSAT.
    fn add_clause(&mut self, lits: &[Lit]) -> bool;
    /// Solves under assumptions.
    fn solve_with(&mut self, assumptions: &[Lit]) -> SolveResult;
    /// Model value after `Sat`.
    fn value(&self, lit: Lit) -> Option<bool>;
    /// After `Unsat`: whether the assumption is in the core.
    fn failed(&self, lit: Lit) -> bool;
    /// Protects a variable from elimination (no-op for backends without
    /// elimination or with automatic reactivation).
    fn freeze(&mut self, var: Var);
    /// Conflict limit for subsequent calls (`None` = unlimited).
    fn set_conflict_limit(&mut self, limit: Option<u64>);

    /// Solves without assumptions.
    fn solve(&mut self) -> SolveResult {
        self.solve_with(&[])
    }
}

impl SatBackend for Solver {
    fn name(&self) -> &'static str {
        "ferrite-cdcl"
    }
    fn new_var(&mut self) -> Var {
        Self::new_var(self)
    }
    fn num_vars(&self) -> usize {
        Self::num_vars(self)
    }
    fn add_clause(&mut self, lits: &[Lit]) -> bool {
        Self::add_clause(self, lits)
    }
    fn solve_with(&mut self, assumptions: &[Lit]) -> SolveResult {
        Self::solve_with(self, assumptions)
    }
    fn value(&self, lit: Lit) -> Option<bool> {
        Self::value(self, lit)
    }
    fn failed(&self, lit: Lit) -> bool {
        Self::failed(self, lit)
    }
    fn freeze(&mut self, var: Var) {
        Self::freeze(self, var);
    }
    fn set_conflict_limit(&mut self, limit: Option<u64>) {
        Self::set_conflict_limit(self, limit);
    }
}

#[cfg(feature = "cadical")]
pub use cadical_backend::CadicalBackend;

#[cfg(feature = "cadical")]
mod cadical_backend {
    use super::SatBackend;
    use crate::types::{Lit, SolveResult, Var};

    /// CaDiCaL (Biere et al.) through the `cadical` crate's safe binding.
    pub struct CadicalBackend {
        inner: cadical::Solver,
        vars: usize,
        limit: Option<u64>,
        last: Option<bool>,
    }

    impl std::fmt::Debug for CadicalBackend {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.debug_struct("CadicalBackend")
                .field("vars", &self.vars)
                .finish_non_exhaustive()
        }
    }

    impl Default for CadicalBackend {
        fn default() -> Self {
            Self::new()
        }
    }

    impl CadicalBackend {
        /// Fresh solver with CaDiCaL's default configuration.
        #[must_use]
        pub fn new() -> Self {
            Self {
                inner: cadical::Solver::new(),
                vars: 0,
                limit: None,
                last: None,
            }
        }

        fn to_i32(&self, l: Lit) -> Option<i32> {
            if l.var().index() >= self.vars {
                return None;
            }
            i32::try_from(l.to_dimacs()).ok()
        }

        fn grow(&mut self, lits: &[Lit]) {
            if let Some(m) = lits.iter().map(|l| l.var().index() + 1).max()
                && m > self.vars
            {
                self.vars = m;
                self.inner.reserve(i32::try_from(m).unwrap_or(i32::MAX));
            }
        }
    }

    impl SatBackend for CadicalBackend {
        fn name(&self) -> &'static str {
            "cadical"
        }
        fn new_var(&mut self) -> Var {
            let v = Var::new(self.vars as u32);
            self.grow(&[v.pos()]);
            v
        }
        fn num_vars(&self) -> usize {
            self.vars
        }
        fn add_clause(&mut self, lits: &[Lit]) -> bool {
            self.grow(lits);
            self.last = None;
            self.inner.add_clause(
                lits.iter()
                    .filter_map(|&l| i32::try_from(l.to_dimacs()).ok()),
            );
            self.inner.status() != Some(false)
        }
        fn solve_with(&mut self, assumptions: &[Lit]) -> SolveResult {
            self.grow(assumptions);
            let lim = self
                .limit
                .map_or(-1, |l| i32::try_from(l).unwrap_or(i32::MAX));
            if self.inner.set_limit("conflicts", lim).is_err() {
                return SolveResult::Unknown;
            }
            let a: Vec<i32> = assumptions
                .iter()
                .filter_map(|&l| i32::try_from(l.to_dimacs()).ok())
                .collect();
            self.last = self.inner.solve_with(a);
            match self.last {
                Some(true) => SolveResult::Sat,
                Some(false) => SolveResult::Unsat,
                None => SolveResult::Unknown,
            }
        }
        fn value(&self, lit: Lit) -> Option<bool> {
            if self.last != Some(true) {
                return None;
            }
            self.to_i32(lit)
                .map(|x| self.inner.value(x).unwrap_or(false))
        }
        fn failed(&self, lit: Lit) -> bool {
            self.last == Some(false) && self.to_i32(lit).is_some_and(|x| self.inner.failed(x))
        }
        fn freeze(&mut self, _var: Var) {}
        fn set_conflict_limit(&mut self, limit: Option<u64>) {
            self.limit = limit;
        }
    }
}
