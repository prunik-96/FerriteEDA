//! # eda-verify
//!
//! Formal verification for FerriteEDA, built on [`eda_ir`] graphs and the
//! [`eda_sat`] incremental SAT layer.
//!
//! | Task | Algorithm | Module |
//! |---|---|---|
//! | Combinational equivalence | SAT sweeping / FRAIG with CEX-driven class refinement | [`mod@cec`] |
//! | Functional reduction | the same sweeper as a synthesis pass | [`cec::fraig`] |
//! | Sequential equivalence | product machine + BMC → k-induction → IC3/PDR | [`mod@sec`] |
//! | Bounded model checking | incremental unrolling, shortest CEX | [`mc::bmc`] |
//! | Unbounded proof | k-induction with simple-path constraints; IC3/PDR | [`mc`], [`mod@pdr`] |
//! | Certificates | inductive-invariant checker; validated counterexamples | [`mc::check_invariant`], [`trace`] |
//! | Waveforms | VCD writer for counterexamples | [`trace::write_vcd`] |
//! | Clock/reset domains | structural CDC (synchronisers, reconvergence) and RDC | [`cdc`] |
//!
//! Craig interpolation is specified in ADR-012 (it needs resolution proofs,
//! which the solver does not log yet) and is not part of this crate.

pub mod cdc;
pub mod cec;
pub mod encode;
pub mod mc;
pub mod miter;
pub mod mutate;
pub mod pdr;
pub mod sec;
pub mod trace;

pub use cec::{
    CecOptions, CecReport, CecVerdict, ComparePoint, FraigOptions, FraigResult, FraigStats, cec,
    cec_with, fraig,
};
pub use mc::{BmcOptions, Certificate, Invariant, SafetyResult, bmc, check_invariant, k_induction};
pub use pdr::{PdrOptions, PdrStats, pdr, pdr_with_stats};
pub use sec::{SafetyOptions, check_safety, sec};
pub use trace::{Trace, write_vcd};

/// Errors of the verification layer.
#[derive(Debug, thiserror::Error)]
pub enum VerifyError {
    /// The two designs do not have matching interfaces.
    #[error("interface mismatch: {0}")]
    Interface(String),
    /// A construct the engine does not handle.
    #[error("unsupported: {0}")]
    Unsupported(String),
    /// An IR-level error (e.g. lowering latch controls).
    #[error(transparent)]
    Ir(#[from] eda_ir::IrError),
    /// A resource limit was hit (engines turn this into an "unknown" verdict).
    #[error("resource limit reached")]
    Limit,
    /// An internal consistency check failed (a bug).
    #[error("internal error: {0}")]
    Internal(String),
}

/// The Rust snippets of the workspace README, compiled and run as doctests
/// so that the documented API cannot drift.
#[cfg(doctest)]
#[doc = include_str!("../../../README.md")]
pub struct ReadmeDoctests;
