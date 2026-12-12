//! # eda-frontend
//!
//! Verilog-2005 (IEEE 1364-2005) and SystemVerilog-subset (IEEE 1800-2017)
//! front end, milestone B2: preprocessor, lexer, parser and AST with
//! spans. Elaboration to `eda_ir` (`read_verilog`, `Design`) builds on
//! this in milestone B3. Decisions: ADR-031.
//!
//! * [`parse_text`] / [`parse_file`]: one file → [`SourceUnit`] +
//!   [`Diagnostics`]; `` `include `` files are read from disk (the
//!   including file's directory, then [`PreprocessOptions::include_dirs`])
//!   and registered in the [`SourceMap`].
//! * [`Workspace`]: the same as an incremental `eda_query` query
//!   ([`ParseFile`]): re-parsing an unchanged file is a memo hit; a file
//!   is re-parsed only when its text or one of its includes changes.
//! * [`ast`]: flat arenas with typed `u32` ids, no recursion anywhere
//!   (lexing, preprocessing, parsing, printing, dropping), so input nesting
//!   is limited only by memory.
//!
//! Every diagnostic has a stable code ([`diag::code`]) and a primary span;
//! tokens produced by macros point at the call site, with secondary labels
//! at the macro body and the `` `define ``. The parser recovers at
//! statement and module-item boundaries.
//!
//! ```
//! use eda_core::SourceMap;
//! use eda_frontend::{parse_text, PreprocessOptions, ast::ItemKind};
//!
//! let mut sm = SourceMap::new();
//! let (unit, diags) = parse_text(
//!     &mut sm,
//!     "add.v",
//!     "`define W 8\nmodule add(input [`W-1:0] a, b, output [`W:0] s);\n  assign s = a + b;\nendmodule\n",
//!     &PreprocessOptions::default(),
//! );
//! assert!(!diags.has_errors());
//! let m = unit.module("add").unwrap();
//! assert_eq!(unit.ast.list(m.ports).len(), 3);
//! let item = unit.ast.items[unit.ast.list(m.items)[0]];
//! assert!(matches!(item.kind, ItemKind::ContAssign { .. }));
//! ```
#![forbid(unsafe_code)]

pub mod ast;
pub mod diag;
mod lexer;
mod parser;
mod preproc;
pub mod print;
mod query;
pub mod token;

pub use ast::SourceUnit;
pub use parser::MAX_ERRORS;
pub use preproc::{
    DefaultNettype, DirectiveState, Expansion, IncludeResolver, MAX_EXPANSION_DEPTH,
    MAX_EXPANSIONS, MAX_INCLUDE_DEPTH, MAX_TOKENS, NoIncludes,
};
pub use query::{IncludeLookup, Options, ParseFile, SourceInput, SourceText, Workspace};
pub use token::{Language, Token, TokenKind};

use eda_core::hash::FxHashMap;
use eda_core::{Diagnostic, Diagnostics, FileId, Interner, SourceMap};
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// Preprocessor and language options.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct PreprocessOptions {
    /// Predefined macros `(name, body)` (like `+define+name=body`).
    pub defines: Vec<(String, String)>,
    /// Directories searched for `` `include `` files after the including
    /// file's directory.
    pub include_dirs: Vec<PathBuf>,
    /// Language; `None` = by file extension ([`Language::from_file_name`]).
    pub language: Option<Language>,
}

/// Errors of the file-level API.
#[derive(Debug, thiserror::Error)]
pub enum FrontendError {
    /// A file could not be read.
    #[error("cannot read {path}: {source}")]
    Io {
        /// Path.
        path: PathBuf,
        /// Cause.
        source: std::io::Error,
    },
    /// The incremental engine failed (cancellation, cycle).
    #[error("query failed: {0}")]
    Query(#[from] eda_query::QueryError),
}

impl FrontendError {
    /// Converts to a diagnostic (code [`diag::code::IO`]).
    #[must_use]
    pub fn to_diagnostic(&self) -> Diagnostic {
        Diagnostic::error(self.to_string()).with_code(diag::code::IO)
    }
}

/// The result of parsing one file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ParsedFile {
    /// The AST.
    pub unit: SourceUnit,
    /// Diagnostics in source order of discovery.
    pub diagnostics: Vec<Diagnostic>,
    /// Macro expansions referenced by [`Token::expansion`].
    pub expansions: Vec<Expansion>,
    /// Files included (directly or indirectly), in first-include order.
    pub includes: Vec<FileId>,
    /// `` `include `` requests the resolver could not answer yet
    /// (query mode only; [`Workspace`] resolves them and re-parses).
    pub missing_includes: Vec<(String, FileId)>,
}

impl ParsedFile {
    /// `true` if any diagnostic is an error.
    #[must_use]
    pub fn has_errors(&self) -> bool {
        self.diagnostics
            .iter()
            .any(|d| d.severity == eda_core::Severity::Error)
    }

    /// Diagnostics as a [`Diagnostics`] collection.
    #[must_use]
    pub fn diagnostics(&self) -> Diagnostics {
        let mut d = Diagnostics::new();
        for x in &self.diagnostics {
            d.push(x.clone());
        }
        d
    }
}

/// Parses `text` of `file` with an include resolver. Never panics; O(n)
/// in the size of the preprocessed token stream (times the macro nesting
/// depth for expanded tokens).
pub fn parse_source(
    file: FileId,
    file_name: &str,
    text: &str,
    opts: &PreprocessOptions,
    resolver: &mut dyn IncludeResolver,
) -> ParsedFile {
    let lang = opts
        .language
        .unwrap_or_else(|| Language::from_file_name(file_name));
    let mut names = Interner::new();
    let mut diags = Vec::new();
    let text = if u32::try_from(text.len()).is_ok() {
        text
    } else {
        diags.push(
            Diagnostic::error("file larger than 4 GiB is not supported")
                .with_code(diag::code::LIMIT),
        );
        ""
    };
    let toks = preproc::file_tokens(text, file, lang, &mut names);
    let mut pp = preproc::Preprocessor::new(lang, &mut names, resolver, &mut diags, file);
    for (name, body) in &opts.defines {
        pp.predefine(name, body);
    }
    let out = pp.run(toks);
    let unit = parser::parse(
        &out.tokens,
        names,
        file,
        lang,
        &out.expansions,
        &out.directives,
        &mut diags,
    );
    ParsedFile {
        unit,
        diagnostics: diags,
        expansions: out.expansions,
        includes: out.includes,
        missing_includes: Vec::new(),
    }
}

/// Resolves includes on disk and registers them in a [`SourceMap`].
#[derive(Debug)]
pub struct FsIncludeResolver<'a> {
    sources: &'a mut SourceMap,
    include_dirs: Vec<PathBuf>,
    by_path: FxHashMap<PathBuf, FileId>,
}

impl<'a> FsIncludeResolver<'a> {
    /// A resolver searching `include_dirs` (after the including file's
    /// directory).
    pub fn new(sources: &'a mut SourceMap, include_dirs: &[PathBuf]) -> Self {
        Self {
            sources,
            include_dirs: include_dirs.to_vec(),
            by_path: FxHashMap::default(),
        }
    }
}

/// Candidate paths for include `name` from the file named `from_name`.
pub(crate) fn include_candidates(name: &str, from_name: &str, dirs: &[PathBuf]) -> Vec<PathBuf> {
    let p = Path::new(name);
    if p.is_absolute() {
        return vec![p.to_path_buf()];
    }
    let mut v = Vec::with_capacity(dirs.len() + 1);
    if let Some(dir) = Path::new(from_name).parent() {
        v.push(dir.join(p));
    }
    for d in dirs {
        v.push(d.join(p));
    }
    v
}

impl IncludeResolver for FsIncludeResolver<'_> {
    fn resolve(&mut self, name: &str, from: FileId) -> Option<(FileId, Arc<str>)> {
        let from_name = self.sources.file(from).map(|f| f.name.clone())?;
        for cand in include_candidates(name, &from_name, &self.include_dirs) {
            if let Some(&fid) = self.by_path.get(&cand) {
                let text: Arc<str> = self.sources.file(fid)?.text.as_str().into();
                return Some((fid, text));
            }
            if let Ok(text) = std::fs::read_to_string(&cand) {
                let fid = self
                    .sources
                    .add_file(cand.display().to_string(), text.clone());
                self.by_path.insert(cand, fid);
                return Some((fid, text.into()));
            }
        }
        None
    }
}

/// Parses `text` registered under `name` (a path; its directory is searched
/// for includes).
pub fn parse_text(
    sources: &mut SourceMap,
    name: &str,
    text: &str,
    opts: &PreprocessOptions,
) -> (SourceUnit, Diagnostics) {
    let file = sources.add_file(name, text);
    let mut resolver = FsIncludeResolver::new(sources, &opts.include_dirs);
    let parsed = parse_source(file, name, text, opts, &mut resolver);
    let diags = parsed.diagnostics();
    (parsed.unit, diags)
}

/// Reads and parses the file at `path`. Returns `None` (with an I/O
/// diagnostic) if it cannot be read.
pub fn parse_file(
    sources: &mut SourceMap,
    path: &Path,
    opts: &PreprocessOptions,
) -> (Option<SourceUnit>, Diagnostics) {
    match std::fs::read_to_string(path) {
        Ok(text) => {
            let (u, d) = parse_text(sources, &path.display().to_string(), &text, opts);
            (Some(u), d)
        }
        Err(source) => {
            let mut d = Diagnostics::new();
            d.push(
                FrontendError::Io {
                    path: path.to_path_buf(),
                    source,
                }
                .to_diagnostic(),
            );
            (None, d)
        }
    }
}
