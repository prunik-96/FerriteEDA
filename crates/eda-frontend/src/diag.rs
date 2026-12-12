//! Diagnostic codes and helpers.
//!
//! Every diagnostic of the front end carries a stable code (`V…`) and a
//! primary span at the user-visible location; tokens produced by a macro
//! get secondary labels at the macro body and the `` `define ``.

use crate::preproc::Expansion;
use crate::token::Token;
use eda_core::{Diagnostic, Interner};

/// Stable diagnostic codes.
pub mod code {
    /// Lexical error.
    pub const LEX: &str = "V0001";
    /// Malformed preprocessor directive.
    pub const PP_SYNTAX: &str = "V0101";
    /// Unbalanced `` `ifdef `` / `` `else `` / `` `endif ``.
    pub const PP_COND: &str = "V0102";
    /// Use of an undefined macro.
    pub const PP_UNDEFINED: &str = "V0103";
    /// Wrong macro arguments.
    pub const PP_ARGS: &str = "V0104";
    /// `` `include `` file not found.
    pub const PP_INCLUDE: &str = "V0105";
    /// Recursion or size limit in the preprocessor.
    pub const PP_LIMIT: &str = "V0106";
    /// `` `` `` or `` `" `` outside a macro body.
    pub const PP_STRAY: &str = "V0107";
    /// Directive accepted but ignored (warning).
    pub const PP_IGNORED: &str = "V0108";
    /// Syntax error.
    pub const SYNTAX: &str = "V0201";
    /// Mismatched end label (`end : name`).
    pub const LABEL: &str = "V0202";
    /// Malformed literal.
    pub const LITERAL: &str = "V0203";
    /// Construct parsed but skipped (warning): `specify`, UDPs, ….
    pub const SKIPPED: &str = "V0301";
    /// Construct outside the supported subset (error).
    pub const UNSUPPORTED: &str = "V0302";
    /// Nesting or size limit in the parser.
    pub const LIMIT: &str = "V0303";
    /// I/O error reading a file.
    pub const IO: &str = "V0401";
}

/// Adds the labels of `tok` to `d`: primary at the user-visible site and,
/// for macro-produced tokens, secondary labels at the macro body and the
/// macro definition.
pub(crate) fn token_diagnostic(
    d: Diagnostic,
    tok: &Token,
    expansions: &[Expansion],
    names: &Interner,
) -> Diagnostic {
    let mut d = d.with_primary(tok.site, "");
    if let Some(e) = expansions.get(tok.expansion as usize) {
        let name = names.try_resolve(e.name).unwrap_or("?");
        if tok.span != tok.site {
            d = d.with_secondary(tok.span, format!("in expansion of macro `{name}`"));
        }
        if e.definition != tok.span {
            d = d.with_secondary(e.definition, format!("macro `{name}` defined here"));
        }
    }
    d
}
