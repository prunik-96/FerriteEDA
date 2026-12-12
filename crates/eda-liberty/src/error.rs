//! Error type of `eda-liberty`.

use eda_core::{Diagnostic, FileId, Span};

/// Errors of the Liberty reader.
///
/// Every variant that points at the input carries a [`Span`] (byte range
/// in the text given to [`crate::parse_liberty`]); [`Self::to_diagnostic`]
/// turns the error into a [`Diagnostic`] with that span as its primary
/// label. No input makes the reader panic.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum LibertyError {
    /// The text does not follow the generic Liberty group/attribute syntax
    /// (Liberty Reference Manual, "Library Description Syntax").
    #[error("syntax error: {message}")]
    Syntax {
        /// What was expected or found.
        message: String,
        /// Where.
        span: Span,
    },
    /// The text ends inside a string, comment or group.
    #[error("unexpected end of input: {message}")]
    UnexpectedEof {
        /// What is unterminated; the span points at its start.
        message: String,
        /// Where the unterminated construct starts.
        span: Span,
    },
    /// A `*_unit` attribute has a value the reader does not know.
    #[error("invalid unit `{value}` for `{attribute}`")]
    Unit {
        /// The attribute, e.g. `time_unit`.
        attribute: String,
        /// Its value as written.
        value: String,
        /// Span of the value.
        span: Span,
    },
    /// A function, `related_pin` or state-group expression names a pin the
    /// cell does not declare.
    #[error("unknown pin `{pin}` in cell `{cell}`")]
    UnknownPin {
        /// Cell name.
        cell: String,
        /// The unknown name.
        pin: String,
        /// Span of the name inside the expression string.
        span: Span,
    },
    /// A Boolean expression is malformed (Liberty Reference Manual,
    /// "function simple attribute": operators `' ! ^ & * | +`, space).
    #[error("invalid expression: {message}")]
    Expression {
        /// What is wrong.
        message: String,
        /// Span inside the expression string.
        span: Span,
    },
    /// A value that must be a number is not one.
    #[error("invalid number `{text}`")]
    Number {
        /// The text found.
        text: String,
        /// Span of the text.
        span: Span,
    },
    /// The text is syntactically valid but not a valid library (missing
    /// name, unknown template, table size mismatch, ...).
    #[error("{message}")]
    Semantic {
        /// What is wrong.
        message: String,
        /// Where.
        span: Span,
    },
    /// A valid Liberty construct this reader does not model (bus pins,
    /// banks, several state groups in one cell, three-dimensional timing
    /// tables). See ADR-030.
    #[error("unsupported: {message}")]
    Unsupported {
        /// The construct.
        message: String,
        /// Where.
        span: Span,
    },
    /// The text is longer than spans can address (4 GiB).
    #[error("input of {len} bytes exceeds the 4 GiB limit")]
    TooLarge {
        /// Input length in bytes.
        len: usize,
    },
}

impl LibertyError {
    /// The span the error points at, if any.
    #[must_use]
    pub fn span(&self) -> Option<Span> {
        match self {
            Self::Syntax { span, .. }
            | Self::UnexpectedEof { span, .. }
            | Self::Unit { span, .. }
            | Self::UnknownPin { span, .. }
            | Self::Expression { span, .. }
            | Self::Number { span, .. }
            | Self::Semantic { span, .. }
            | Self::Unsupported { span, .. } => Some(*span),
            Self::TooLarge { .. } => None,
        }
    }

    /// Short machine-readable code, e.g. `LIB-SYNTAX`.
    #[must_use]
    pub fn code(&self) -> &'static str {
        match self {
            Self::Syntax { .. } => "LIB-SYNTAX",
            Self::UnexpectedEof { .. } => "LIB-EOF",
            Self::Unit { .. } => "LIB-UNIT",
            Self::UnknownPin { .. } => "LIB-PIN",
            Self::Expression { .. } => "LIB-EXPR",
            Self::Number { .. } => "LIB-NUMBER",
            Self::Semantic { .. } => "LIB-SEMANTIC",
            Self::Unsupported { .. } => "LIB-UNSUPPORTED",
            Self::TooLarge { .. } => "LIB-SIZE",
        }
    }

    /// Converts the error into a [`Diagnostic`] whose primary label is the
    /// error's span placed in `file` (like `eda_ir::IrError::to_diagnostic`).
    #[must_use]
    pub fn to_diagnostic(&self, file: FileId) -> Diagnostic {
        let d = Diagnostic::error(self.to_string()).with_code(self.code());
        match self.span() {
            Some(s) => d.with_primary(Span::new(file, s.start, s.end), self.to_string()),
            None => d,
        }
    }
}
