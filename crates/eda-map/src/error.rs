//! Errors of the mapping crate.

use eda_ir::{AigNode, IrError};
use eda_verify::VerifyError;

/// Errors of `eda-map`.
///
/// Each part of the crate adds its variants in its own block below, so
/// that work in parallel branches merges without conflicts
/// (`docs/parallel/A3-PLAN.md`).
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum MapError {
    /// The graph of choice classes is cyclic: the class of this
    /// representative is in its own fanin cone. [`eda_ir::Aig::check`]
    /// reports the same; it can follow an `Aig::replace` on a graph with
    /// choices.
    #[error("the choice class of {0:?} is in its own fanin cone")]
    CyclicChoices(AigNode),
    /// An error of the underlying graph.
    #[error(transparent)]
    Ir(#[from] IrError),
    /// An error of the equivalence checker used to verify a mapping.
    #[error(transparent)]
    Verify(#[from] VerifyError),
    // A3.2 (cuts, LUT mapping): variants below.
    /// An error of the cut engine ([`crate::cuts`]).
    #[error(transparent)]
    Cuts(#[from] crate::cuts::CutError),
    /// An error of the LUT mapper ([`crate::lut`]).
    #[error(transparent)]
    Lut(#[from] crate::lut::LutError),
    // A3.3 (standard-cell mapping): variants below.
    /// An error of standard-cell mapping ([`crate::cell`]).
    #[error(transparent)]
    Cell(#[from] crate::cell::CellError),
}
