//! # eda-synth
//!
//! Technology-independent optimisation of And-Inverter Graphs
//! ([`eda_ir::Aig`]): passes in the style of ABC, an ABC-compatible script
//! language, and an equivalence check after every pass.
//!
//! * A [`Pass`] rewrites an AIG in place and leaves it compacted and
//!   [`check`](eda_ir::Aig::check)-clean, with the combinational function
//!   of every sink (outputs, next-state functions, enables, resets,
//!   properties) unchanged; latches keep their count and order.
//! * Passes are listed in a fixed [`registry`] and named by [`PassId`],
//!   whose numbering is append-only: it is the action space of the
//!   synthesis RL agent.
//! * Scripts use ABC's syntax ([`parse_script`]): `b; rw -l; rs -K 6 -N 2`.
//!   Flags follow ABC: `-l` toggles level preservation (on by default),
//!   `-z` allows zero-gain replacements, `-K`/`-N`/`-C` set cut size,
//!   node count and conflict limits.
//! * [`run_script`] runs a script under a [`PassCtx`]: seed, time and
//!   conflict [`Budget`], cancellation, per-pass statistics, and a
//!   [`VerifyMode`] (random simulation by default, SAT-based CEC on
//!   request) that compares every pass's result with its input.
//!
//! Passes so far: [`Balance`] (`b`), [`Rewrite`] (`rw`, `rwz`),
//! [`Refactor`] (`rf`, `rfz`), [`Resub`] (`rs`), [`Fraig`] (`fraig`),
//! [`Egraph`] (`eg`, equality saturation via `eda-egraph`), [`Dch`]
//! (`dch`, structural choices for mapping; the only pass that keeps
//! choices, all others clear them); script aliases `resyn`, `resyn2`,
//! `resyn2rs`, `compress2rs` ([`ALIASES`]). Results are deterministic for
//! a given seed (ADR-015) unless a time budget cuts a pass short.

pub mod balance;
mod dag;
pub mod dch;
pub mod egraph;
pub mod exact;
pub mod fraig;
pub mod refactor;
pub mod resub;
pub mod rewrite;
mod script;
mod sop;
mod verify;

pub use balance::{Balance, balance};
pub use dch::{Dch, DchOptions, DchProfile, DchStats, dch, dch_profiled, dch_with};
pub use egraph::Egraph;
pub use exact::{ExactOptions, ExactResult, SmallAig, exact_aig};
pub use fraig::Fraig;
pub use refactor::{Refactor, RefactorStats, refactor};
pub use resub::{Resub, ResubStats, resub};
pub use rewrite::{Rewrite, RewriteStats, rewrite};
pub use script::{ALIASES, PassOptions, Step, parse_script};

use eda_core::telemetry::PhaseStats;
use eda_ir::{Aig, IrError, analysis};
use eda_query::CancellationToken;
use eda_verify::VerifyError;
use std::fmt;
use std::time::{Duration, Instant};

/// Errors of synthesis passes and scripts.
#[derive(Debug, thiserror::Error)]
pub enum SynthError {
    /// A script does not parse.
    #[error("script error at byte {position}: {message}")]
    Script {
        /// Byte offset in the script text.
        position: usize,
        /// What is wrong.
        message: String,
    },
    /// A pass changed the function of the graph (a bug in the pass,
    /// caught by [`VerifyMode`]).
    #[error("pass `{pass}` changed the function: {message}")]
    Verification {
        /// Pass mnemonic.
        pass: &'static str,
        /// Which sink differs, or the CEC verdict.
        message: String,
    },
    /// An argument is out of range.
    #[error("invalid argument: {0}")]
    InvalidArgument(String),
    /// An IR operation failed.
    #[error(transparent)]
    Ir(#[from] IrError),
    /// A SAT-based check failed to run.
    #[error(transparent)]
    Verify(#[from] VerifyError),
    /// The e-graph pass failed.
    #[error(transparent)]
    Egraph(#[from] eda_egraph::EgraphError),
}

/// Stable pass identifiers. The numbering is append-only: a value never
/// changes meaning, so it can index RL actions and logged traces.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
#[repr(u16)]
#[non_exhaustive]
pub enum PassId {
    /// [`Balance`].
    Balance = 0,
    /// [`Rewrite`].
    Rewrite = 1,
    /// [`Refactor`].
    Refactor = 2,
    /// [`Resub`].
    Resub = 3,
    /// [`Fraig`].
    Fraig = 4,
    /// [`Egraph`].
    Egraph = 5,
    /// [`Dch`].
    Dch = 6,
}

impl PassId {
    /// All passes, in numbering order.
    pub const ALL: &'static [Self] = &[
        Self::Balance,
        Self::Rewrite,
        Self::Refactor,
        Self::Resub,
        Self::Fraig,
        Self::Egraph,
        Self::Dch,
    ];

    /// The stable number of this pass.
    #[must_use]
    pub const fn index(self) -> u16 {
        self as u16
    }

    /// The pass with stable number `i`.
    #[must_use]
    pub fn from_index(i: u16) -> Option<Self> {
        Self::ALL.get(usize::from(i)).copied()
    }

    /// The implementation of this pass.
    #[must_use]
    pub fn pass(self) -> &'static dyn Pass {
        registry()[usize::from(self.index())]
    }
}

/// Resource limits of a script run.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Budget {
    /// Wall-clock limit for a whole [`run_script`] call. Passes check it
    /// between units of work and stop early, leaving a valid graph; a time
    /// limit makes results depend on machine speed.
    pub time: Option<Duration>,
    /// Conflict limit per SAT query of passes that use SAT (`None`: each
    /// pass's own default).
    pub conflicts: Option<u64>,
}

/// How a pass's result is compared with its input.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum VerifyMode {
    /// No check.
    Off,
    /// Random simulation of every sink with `words × 64` patterns: cheap,
    /// catches almost every real bug, proves nothing.
    Sampled {
        /// 64-bit pattern words.
        words: usize,
    },
    /// SAT-based CEC of outputs and next-state functions
    /// ([`eda_verify::cec()`]) plus simulation of the other sinks.
    Full,
}

impl Default for VerifyMode {
    fn default() -> Self {
        Self::Sampled { words: 16 }
    }
}

/// Context of a pass or script run.
#[derive(Debug, Default)]
pub struct PassCtx {
    /// Seed for randomised passes and sampled verification.
    pub seed: u64,
    /// Resource limits.
    pub budget: Budget,
    /// Check after each pass.
    pub verify: VerifyMode,
    /// Wall-clock time per pass mnemonic.
    pub stats: PhaseStats,
    /// Cooperative cancellation: passes stop early once it is set.
    pub cancel: CancellationToken,
    /// Passes stop early after this instant; [`run_script`] sets it from
    /// [`Budget::time`] for the duration of the script.
    pub deadline: Option<Instant>,
}

impl PassCtx {
    /// A context with default settings.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// `true` once cancellation was requested or the time budget is spent;
    /// passes poll it between units of work.
    #[must_use]
    pub fn should_stop(&self) -> bool {
        self.cancel.is_cancelled() || self.deadline.is_some_and(|d| Instant::now() >= d)
    }
}

/// A synthesis pass.
pub trait Pass: Send + Sync + fmt::Debug {
    /// Stable identifier.
    fn id(&self) -> PassId;
    /// ABC-style mnemonic (`b`, `rw`, …).
    fn name(&self) -> &'static str;
    /// The option letters the pass accepts (see [`PassOptions`]).
    fn flags(&self) -> &'static str;
    /// Rewrites `aig` in place; see the crate documentation for the
    /// contract.
    ///
    /// # Errors
    /// Pass-specific; [`SynthError::Ir`] for internal IR errors.
    fn run(&self, aig: &mut Aig, opts: &PassOptions, ctx: &mut PassCtx) -> Result<(), SynthError>;
}

/// What one pass did.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PassReport {
    /// The pass.
    pub pass: PassId,
    /// AND nodes before and after.
    pub ands: (usize, usize),
    /// Depth before and after.
    pub depth: (u32, u32),
    /// Wall-clock time of the pass (without verification).
    pub time: Duration,
    /// The pass stopped early (cancellation or time budget).
    pub stopped: bool,
}

static REGISTRY: [&dyn Pass; 7] = [&Balance, &Rewrite, &Refactor, &Resub, &Fraig, &Egraph, &Dch];

/// All passes, indexed by [`PassId::index`].
#[must_use]
pub fn registry() -> &'static [&'static dyn Pass] {
    &REGISTRY
}

/// Runs one step and checks its result per `ctx.verify`.
///
/// # Errors
/// The pass's errors; [`SynthError::Verification`] if the result differs
/// from the input.
pub fn run_pass(aig: &mut Aig, step: &Step, ctx: &mut PassCtx) -> Result<PassReport, SynthError> {
    let pass = step.pass.pass();
    let before = (aig.num_ands(), analysis::depth(aig));
    let reference = (ctx.verify != VerifyMode::Off).then(|| aig.clone());
    let span = tracing::debug_span!("eda_synth::pass", pass = pass.name());
    let _enter = span.enter();
    let start = Instant::now();
    pass.run(aig, &step.options, ctx)?;
    let time = start.elapsed();
    ctx.stats.record(pass.name(), time);
    if let Some(r) = reference {
        verify::check(&r, aig, ctx.verify, ctx.seed, pass.name())?;
    }
    let report = PassReport {
        pass: step.pass,
        ands: (before.0, aig.num_ands()),
        depth: (before.1, analysis::depth(aig)),
        time,
        stopped: ctx.should_stop(),
    };
    tracing::debug!(
        pass = pass.name(),
        ands_before = report.ands.0,
        ands_after = report.ands.1,
        depth_before = report.depth.0,
        depth_after = report.depth.1,
        "pass done"
    );
    Ok(report)
}

/// Runs `steps` in order under `ctx`; stops before the next step once
/// [`PassCtx::should_stop`] holds. Returns one report per step run.
///
/// # Errors
/// As [`run_pass`].
pub fn run_script(
    aig: &mut Aig,
    steps: &[Step],
    ctx: &mut PassCtx,
) -> Result<Vec<PassReport>, SynthError> {
    ctx.deadline = ctx.budget.time.map(|t| Instant::now() + t);
    let mut out = Vec::with_capacity(steps.len());
    for s in steps {
        if ctx.should_stop() {
            break;
        }
        out.push(run_pass(aig, s, ctx)?);
    }
    ctx.deadline = None;
    Ok(out)
}

/// Parses and runs a script (see [`parse_script`]).
///
/// # Errors
/// [`SynthError::Script`] for a malformed script; otherwise as
/// [`run_script`].
pub fn run(aig: &mut Aig, script: &str, ctx: &mut PassCtx) -> Result<Vec<PassReport>, SynthError> {
    let steps = parse_script(script)?;
    run_script(aig, &steps, ctx)
}
