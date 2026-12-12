//! Incremental parsing through `eda_query` (ADR-009, ADR-031).
//!
//! Inputs: [`SourceText`] (file → name and text), [`Options`] (preprocessor
//! options) and [`IncludeLookup`] (`` `include `` name + including file →
//! resolved file). Derived: [`ParseFile`] (file → [`ParsedFile`]). The query
//! is pure: include lookups it cannot answer are reported in
//! [`ParsedFile::missing_includes`], and [`Workspace`] resolves them on
//! disk, sets the inputs and asks again. A file is re-parsed only when its
//! text, the options or the resolution or text of one of its includes
//! changes; otherwise [`Workspace::parse`] is a memo hit.

use crate::{
    FrontendError, IncludeResolver, ParsedFile, PreprocessOptions, include_candidates, parse_source,
};
use eda_core::hash::FxHashMap;
use eda_core::{FileId, SourceMap};
use eda_query::{Engine, InputQuery, Query, QueryCtx, QueryError, QueryStats};
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// Name and text of a source file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SourceInput {
    /// Display name / path.
    pub name: Arc<str>,
    /// Text.
    pub text: Arc<str>,
}

/// Input: the text of a file.
#[derive(Debug)]
pub struct SourceText;
impl InputQuery for SourceText {
    type Key = FileId;
    type Value = SourceInput;
    const NAME: &'static str = "verilog_source_text";
}

/// Input: preprocessor options (one global value, key `()`).
#[derive(Debug)]
pub struct Options;
impl InputQuery for Options {
    type Key = ();
    type Value = Arc<PreprocessOptions>;
    const NAME: &'static str = "verilog_options";
}

/// Input: resolution of `` `include "name" `` from a file (`None` = not
/// found).
#[derive(Debug)]
pub struct IncludeLookup;
impl InputQuery for IncludeLookup {
    type Key = (String, FileId);
    type Value = Option<FileId>;
    const NAME: &'static str = "verilog_include_lookup";
}

/// Query: preprocess and parse one file.
#[derive(Debug)]
pub struct ParseFile;
impl Query for ParseFile {
    type Key = FileId;
    type Value = Arc<ParsedFile>;
    const NAME: &'static str = "verilog_parse_file";

    fn execute(ctx: &mut QueryCtx<'_>, file: &FileId) -> Result<Arc<ParsedFile>, QueryError> {
        let src = ctx.input::<SourceText>(file)?;
        let opts = ctx.input::<Options>(&())?;
        let mut resolver = QueryResolver {
            ctx,
            missing: Vec::new(),
            error: None,
        };
        let mut parsed = parse_source(*file, &src.name, &src.text, &opts, &mut resolver);
        if let Some(e) = resolver.error {
            return Err(e);
        }
        parsed.missing_includes = resolver.missing;
        Ok(Arc::new(parsed))
    }
}

struct QueryResolver<'c, 'q> {
    ctx: &'c mut QueryCtx<'q>,
    missing: Vec<(String, FileId)>,
    error: Option<QueryError>,
}

impl IncludeResolver for QueryResolver<'_, '_> {
    fn resolve(&mut self, name: &str, from: FileId) -> Option<(FileId, Arc<str>)> {
        match self.ctx.input::<IncludeLookup>(&(name.to_owned(), from)) {
            Ok(Some(fid)) => match self.ctx.input::<SourceText>(&fid) {
                Ok(s) => Some((fid, s.text)),
                Err(QueryError::MissingInput { .. }) => {
                    self.missing.push((name.to_owned(), from));
                    None
                }
                Err(e) => {
                    self.error.get_or_insert(e);
                    None
                }
            },
            Ok(None) => None,
            Err(QueryError::MissingInput { .. }) => {
                self.missing.push((name.to_owned(), from));
                None
            }
            Err(e) => {
                self.error.get_or_insert(e);
                None
            }
        }
    }
}

/// Maximum resolve-and-retry rounds of [`Workspace::parse`].
const MAX_ROUNDS: usize = 1024;

/// A set of source files parsed incrementally.
///
/// Files are identified by path. Changing a file's text registers a new
/// [`FileId`] in the [`SourceMap`] (spans of old results stay valid);
/// parses of other files stay memoised.
#[derive(Debug)]
pub struct Workspace {
    engine: Engine,
    sources: SourceMap,
    options: PreprocessOptions,
    by_path: FxHashMap<PathBuf, FileId>,
    /// Include lookups set so far.
    resolved: Vec<((String, FileId), Option<FileId>)>,
}

impl Default for Workspace {
    fn default() -> Self {
        Self::new(PreprocessOptions::default())
    }
}

impl Workspace {
    /// An empty workspace.
    #[must_use]
    pub fn new(options: PreprocessOptions) -> Self {
        let mut engine = Engine::new();
        engine.set_input::<Options>((), Arc::new(options.clone()));
        Self {
            engine,
            sources: SourceMap::new(),
            options,
            by_path: FxHashMap::default(),
            resolved: Vec::new(),
        }
    }

    /// Replaces the options (all files are re-parsed on next access if
    /// they differ).
    pub fn set_options(&mut self, options: PreprocessOptions) {
        self.engine
            .set_input::<Options>((), Arc::new(options.clone()));
        self.options = options;
    }

    /// Registers or updates the file at `path` with `text`; returns its
    /// current id (unchanged if the text is the same). O(len).
    pub fn set_file(&mut self, path: impl AsRef<Path>, text: &str) -> FileId {
        let path = path.as_ref().to_path_buf();
        if let Some(&fid) = self.by_path.get(&path)
            && self.sources.file(fid).is_some_and(|f| f.text == text)
        {
            return fid;
        }
        let name = path.display().to_string();
        let fid = self.sources.add_file(name.clone(), text);
        self.engine.set_input::<SourceText>(
            fid,
            SourceInput {
                name: name.into(),
                text: text.into(),
            },
        );
        if let Some(old) = self.by_path.insert(path, fid) {
            self.repoint_includes(old, fid);
        }
        fid
    }

    /// Reads the file at `path` from disk ([`Self::set_file`]).
    ///
    /// # Errors
    /// [`FrontendError::Io`] if it cannot be read.
    pub fn load(&mut self, path: impl AsRef<Path>) -> Result<FileId, FrontendError> {
        let path = path.as_ref();
        let text = std::fs::read_to_string(path).map_err(|source| FrontendError::Io {
            path: path.to_path_buf(),
            source,
        })?;
        Ok(self.set_file(path, &text))
    }

    /// The current id of the file at `path`.
    #[must_use]
    pub fn file_id(&self, path: impl AsRef<Path>) -> Option<FileId> {
        self.by_path.get(path.as_ref()).copied()
    }

    /// Include lookups that resolved to `old` now resolve to `new`.
    fn repoint_includes(&mut self, old: FileId, new: FileId) {
        for (k, v) in &mut self.resolved {
            if *v == Some(old) {
                *v = Some(new);
                self.engine.set_input::<IncludeLookup>(k.clone(), Some(new));
            }
        }
    }

    /// Parses the file `file` (a memo hit if nothing it depends on
    /// changed), resolving `` `include `` files on disk.
    ///
    /// # Errors
    /// [`FrontendError::Query`] if the engine fails (cancellation).
    pub fn parse(&mut self, file: FileId) -> Result<Arc<ParsedFile>, FrontendError> {
        for _ in 0..MAX_ROUNDS {
            let r = self.engine.get::<ParseFile>(&file)?;
            if r.missing_includes.is_empty() {
                return Ok(r);
            }
            for (name, from) in r.missing_includes.clone() {
                let from_name = self
                    .sources
                    .file(from)
                    .map(|f| f.name.clone())
                    .unwrap_or_default();
                let mut found = None;
                for cand in include_candidates(&name, &from_name, &self.options.include_dirs) {
                    if let Some(&fid) = self.by_path.get(&cand) {
                        found = Some(fid);
                        break;
                    }
                    if cand.is_file()
                        && let Ok(fid) = self.load(&cand)
                    {
                        found = Some(fid);
                        break;
                    }
                }
                self.resolved.push(((name.clone(), from), found));
                self.engine.set_input::<IncludeLookup>((name, from), found);
            }
        }
        Ok(self.engine.get::<ParseFile>(&file)?)
    }

    /// Source files (for rendering diagnostics).
    #[must_use]
    pub fn sources(&self) -> &SourceMap {
        &self.sources
    }

    /// Execution statistics of [`ParseFile`].
    #[must_use]
    pub fn stats(&self) -> QueryStats {
        self.engine.stats::<ParseFile>()
    }
}
