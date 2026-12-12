//! Error type of `eda-ir`.

use eda_core::{Diagnostic, FileId, Span};

/// Errors produced by graph manipulation, analysis and I/O.
#[derive(Debug, thiserror::Error)]
pub enum IrError {
    /// A literal refers to a node outside the graph.
    #[error("literal {0} refers to a node outside the graph")]
    InvalidLiteral(u32),
    /// A node was removed (dead) or never existed.
    #[error("node {0} is not a live node")]
    DeadNode(u32),
    /// The operation requires an AND node.
    #[error("node {0} is not an AND node")]
    NotAnAnd(u32),
    /// The constant node cannot be replaced.
    #[error("the constant node cannot be replaced")]
    ReplaceConstant,
    /// `replace(old, new)` where `new` lies in the transitive fanout of `old`.
    #[error("replacing node {old} by literal {new} would create a combinational cycle")]
    WouldCreateCycle {
        /// Replaced node.
        old: u32,
        /// Replacement literal (raw).
        new: u32,
    },
    /// A structural invariant does not hold (see [`crate::Aig::check`]).
    #[error("invariant violated: {0}")]
    Invariant(String),
    /// A choice could not be added.
    #[error("invalid choice: {0}")]
    InvalidChoice(String),
    /// Malformed input file.
    #[error("{format} parse error at line {line}: {message}")]
    Parse {
        /// File format (`"AIGER"`, `"BLIF"`).
        format: &'static str,
        /// 1-based line (0 if unknown, e.g. in binary sections).
        line: usize,
        /// Byte offset into the input.
        offset: usize,
        /// Description.
        message: String,
    },
    /// The graph uses a feature the output format cannot express.
    #[error("unsupported by {format}: {message}")]
    Unsupported {
        /// Target format.
        format: &'static str,
        /// What is unsupported.
        message: String,
    },
    /// Exhaustive simulation was requested for too many inputs.
    #[error("exhaustive simulation supports at most {limit} inputs, the graph has {inputs}")]
    TooManyInputs {
        /// Number of inputs.
        inputs: usize,
        /// Limit.
        limit: usize,
    },
    /// Input vectors have the wrong shape.
    #[error("simulation input shape mismatch: {0}")]
    Shape(String),
    /// Underlying I/O failure.
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
}

impl IrError {
    /// Converts a parse error into a span diagnostic for `file`.
    #[must_use]
    pub fn to_diagnostic(&self, file: FileId) -> Diagnostic {
        match self {
            Self::Parse {
                format,
                offset,
                message,
                ..
            } => {
                let start = u32::try_from(*offset).unwrap_or(u32::MAX);
                Diagnostic::error(format!("{format}: {message}"))
                    .with_code(format!("{format}-PARSE"))
                    .with_primary(
                        Span::new(file, start, start.saturating_add(1)),
                        message.clone(),
                    )
            }
            other => Diagnostic::error(other.to_string()),
        }
    }
}
