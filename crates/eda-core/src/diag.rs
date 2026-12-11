//! Diagnostics with source spans.
//!
//! Parsers and checkers report problems as [`Diagnostic`]s that point into
//! files registered in a [`SourceMap`]. Rendering is rustc-like and
//! dependency-free; binaries may additionally convert diagnostics into
//! `miette` reports. Diagnostics are plain data (no trait objects), so they
//! can be collected from parallel workers and sorted deterministically.

use crate::index::IndexVec;
use std::fmt::{self, Write as _};

crate::define_index! {
    /// A file registered in a [`SourceMap`].
    pub struct FileId;
}

/// A half-open byte range `[start, end)` in a source file.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Span {
    /// File containing the span.
    pub file: FileId,
    /// Start byte offset (inclusive).
    pub start: u32,
    /// End byte offset (exclusive).
    pub end: u32,
}

impl Span {
    /// Creates a span. `start > end` is normalised by swapping.
    #[must_use]
    pub fn new(file: FileId, start: u32, end: u32) -> Self {
        if start <= end {
            Self { file, start, end }
        } else {
            Self {
                file,
                start: end,
                end: start,
            }
        }
    }

    /// Smallest span covering both (same file required; otherwise `self`).
    #[must_use]
    pub fn join(self, other: Self) -> Self {
        if self.file != other.file {
            return self;
        }
        Self {
            file: self.file,
            start: self.start.min(other.start),
            end: self.end.max(other.end),
        }
    }

    /// Length in bytes.
    #[must_use]
    pub fn len(self) -> u32 {
        self.end - self.start
    }

    /// `true` for a zero-width span.
    #[must_use]
    pub fn is_empty(self) -> bool {
        self.start == self.end
    }
}

/// Diagnostic severity, ordered from most to least severe.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Severity {
    /// The input is rejected.
    Error,
    /// Suspicious but accepted.
    Warning,
    /// Additional information.
    Note,
    /// A suggested fix.
    Help,
}

impl fmt::Display for Severity {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Error => "error",
            Self::Warning => "warning",
            Self::Note => "note",
            Self::Help => "help",
        })
    }
}

/// A labelled span inside a diagnostic.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Label {
    /// The location.
    pub span: Span,
    /// Message shown next to the underline.
    pub message: String,
    /// Primary labels are underlined with `^`, secondary with `-`.
    pub primary: bool,
}

/// A diagnostic message with optional code, labels and notes.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Diagnostic {
    /// Severity.
    pub severity: Severity,
    /// Stable machine-readable code, e.g. `"AIG001"`.
    pub code: Option<String>,
    /// Main message.
    pub message: String,
    /// Source locations.
    pub labels: Vec<Label>,
    /// Free-form trailing notes.
    pub notes: Vec<String>,
}

impl Diagnostic {
    /// Creates a diagnostic without labels.
    #[must_use]
    pub fn new(severity: Severity, message: impl Into<String>) -> Self {
        Self {
            severity,
            code: None,
            message: message.into(),
            labels: Vec::new(),
            notes: Vec::new(),
        }
    }

    /// Shorthand for an error.
    #[must_use]
    pub fn error(message: impl Into<String>) -> Self {
        Self::new(Severity::Error, message)
    }

    /// Shorthand for a warning.
    #[must_use]
    pub fn warning(message: impl Into<String>) -> Self {
        Self::new(Severity::Warning, message)
    }

    /// Sets the code.
    #[must_use]
    pub fn with_code(mut self, code: impl Into<String>) -> Self {
        self.code = Some(code.into());
        self
    }

    /// Adds a primary label.
    #[must_use]
    pub fn with_primary(mut self, span: Span, message: impl Into<String>) -> Self {
        self.labels.push(Label {
            span,
            message: message.into(),
            primary: true,
        });
        self
    }

    /// Adds a secondary label.
    #[must_use]
    pub fn with_secondary(mut self, span: Span, message: impl Into<String>) -> Self {
        self.labels.push(Label {
            span,
            message: message.into(),
            primary: false,
        });
        self
    }

    /// Adds a note.
    #[must_use]
    pub fn with_note(mut self, note: impl Into<String>) -> Self {
        self.notes.push(note.into());
        self
    }

    /// The first primary span, if any.
    #[must_use]
    pub fn primary_span(&self) -> Option<Span> {
        self.labels.iter().find(|l| l.primary).map(|l| l.span)
    }
}

/// A source file with precomputed line starts.
#[derive(Clone, Debug)]
pub struct SourceFile {
    /// Display name (usually a path).
    pub name: String,
    /// Full text.
    pub text: String,
    line_starts: Vec<u32>,
}

impl SourceFile {
    fn new(name: String, text: String) -> Self {
        let mut line_starts = vec![0u32];
        for (i, b) in text.bytes().enumerate() {
            if b == b'\n' {
                line_starts.push((i + 1) as u32);
            }
        }
        Self {
            name,
            text,
            line_starts,
        }
    }

    /// Zero-based `(line, column)` of a byte offset (column in bytes).
    #[must_use]
    pub fn line_col(&self, offset: u32) -> (usize, usize) {
        let line = match self.line_starts.binary_search(&offset) {
            Ok(l) => l,
            Err(l) => l - 1,
        };
        (line, (offset - self.line_starts[line]) as usize)
    }

    /// Text of zero-based line `line` without the trailing newline.
    #[must_use]
    pub fn line_text(&self, line: usize) -> &str {
        let start = self.line_starts.get(line).copied().unwrap_or(0) as usize;
        let end = self
            .line_starts
            .get(line + 1)
            .map_or(self.text.len(), |&e| e as usize);
        self.text
            .get(start..end)
            .unwrap_or("")
            .trim_end_matches(['\n', '\r'])
    }

    /// Number of lines.
    #[must_use]
    pub fn line_count(&self) -> usize {
        self.line_starts.len()
    }
}

/// Registry of source files referenced by spans.
#[derive(Clone, Debug, Default)]
pub struct SourceMap {
    files: IndexVec<FileId, SourceFile>,
}

impl SourceMap {
    /// Creates an empty map.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Registers a file and returns its id.
    pub fn add_file(&mut self, name: impl Into<String>, text: impl Into<String>) -> FileId {
        self.files.push(SourceFile::new(name.into(), text.into()))
    }

    /// Looks up a file.
    #[must_use]
    pub fn file(&self, id: FileId) -> Option<&SourceFile> {
        self.files.get(id)
    }

    /// Text covered by a span (empty if invalid).
    #[must_use]
    pub fn snippet(&self, span: Span) -> &str {
        self.files
            .get(span.file)
            .and_then(|f| f.text.get(span.start as usize..span.end as usize))
            .unwrap_or("")
    }

    /// Renders a diagnostic in a rustc-like plain-text format.
    #[must_use]
    pub fn render(&self, diag: &Diagnostic) -> String {
        let mut out = String::new();
        let _ = write!(out, "{}", diag.severity);
        if let Some(code) = &diag.code {
            let _ = write!(out, "[{code}]");
        }
        let _ = writeln!(out, ": {}", diag.message);
        for label in &diag.labels {
            let Some(file) = self.files.get(label.span.file) else {
                let _ = writeln!(out, "  --> <unknown file {}>", label.span.file.index());
                continue;
            };
            let (line, col) = file.line_col(label.span.start);
            let _ = writeln!(out, "  --> {}:{}:{}", file.name, line + 1, col + 1);
            let text = file.line_text(line);
            let gutter = format!("{}", line + 1);
            let pad = " ".repeat(gutter.len());
            let _ = writeln!(out, "{pad} |");
            let _ = writeln!(out, "{gutter} | {text}");
            let line_len = text.len().saturating_sub(col).max(1);
            let width = (label.span.len() as usize).clamp(1, line_len);
            let mark = if label.primary { "^" } else { "-" };
            let _ = writeln!(
                out,
                "{pad} | {}{} {}",
                " ".repeat(col),
                mark.repeat(width),
                label.message
            );
        }
        for note in &diag.notes {
            let _ = writeln!(out, "  = note: {note}");
        }
        out
    }
}

/// An ordered collection of diagnostics with an error counter.
#[derive(Clone, Debug, Default)]
pub struct Diagnostics {
    items: Vec<Diagnostic>,
    errors: usize,
}

impl Diagnostics {
    /// Creates an empty collection.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Adds a diagnostic.
    pub fn push(&mut self, diag: Diagnostic) {
        if diag.severity == Severity::Error {
            self.errors += 1;
        }
        self.items.push(diag);
    }

    /// Number of errors.
    #[must_use]
    pub fn error_count(&self) -> usize {
        self.errors
    }

    /// `true` if at least one error was reported.
    #[must_use]
    pub fn has_errors(&self) -> bool {
        self.errors > 0
    }

    /// All diagnostics in insertion order.
    #[must_use]
    pub fn items(&self) -> &[Diagnostic] {
        &self.items
    }

    /// Sorts by (primary span, severity, message) for deterministic output
    /// after parallel collection.
    pub fn sort(&mut self) {
        self.items.sort_by(|a, b| {
            a.primary_span()
                .cmp(&b.primary_span())
                .then(a.severity.cmp(&b.severity))
                .then_with(|| a.message.cmp(&b.message))
        });
    }

    /// Appends all diagnostics of `other`.
    pub fn extend(&mut self, other: Self) {
        self.errors += other.errors;
        self.items.extend(other.items);
    }

    /// Consumes into a vector.
    #[must_use]
    pub fn into_vec(self) -> Vec<Diagnostic> {
        self.items
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn line_col_and_render() {
        let mut sm = SourceMap::new();
        let f = sm.add_file("t.aag", "aag 3 2 0 1 1\n2\n4\n7\n6 2 X\n");
        let span = Span::new(f, 24, 25);
        assert_eq!(sm.snippet(span), "X");
        let d = Diagnostic::error("invalid literal")
            .with_code("AIGER004")
            .with_primary(span, "expected an unsigned integer")
            .with_note("literals are decimal");
        let r = sm.render(&d);
        assert!(r.contains("error[AIGER004]: invalid literal"), "{r}");
        assert!(r.contains("--> t.aag:5:5"), "{r}");
        assert!(r.contains("6 2 X"), "{r}");
        assert!(r.contains("    ^ expected"), "{r}");
        assert!(r.contains("= note: literals are decimal"), "{r}");
    }

    #[test]
    fn diagnostics_count_and_sort() {
        let mut sm = SourceMap::new();
        let f = sm.add_file("a", "abcdef");
        let mut ds = Diagnostics::new();
        ds.push(Diagnostic::warning("w").with_primary(Span::new(f, 4, 5), ""));
        ds.push(Diagnostic::error("e").with_primary(Span::new(f, 1, 2), ""));
        assert_eq!(ds.error_count(), 1);
        ds.sort();
        assert_eq!(ds.items()[0].message, "e");
    }

    #[test]
    fn span_join() {
        let f = FileId::from_raw(0);
        let s = Span::new(f, 5, 2).join(Span::new(f, 7, 9));
        assert_eq!((s.start, s.end), (2, 9));
    }
}
