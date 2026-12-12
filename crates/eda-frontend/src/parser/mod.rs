//! Parser: preprocessed tokens → [`SourceUnit`].
//!
//! Hand-written, LL with bounded lookahead. Nesting constructs never use
//! Rust recursion: expressions (`expr.rs`), statements (`stmt.rs`) and
//! module/generate items (`item.rs`) each run a push-down automaton over an
//! explicit frame stack, so input nesting depth is limited only by memory.
//! Errors are reported as diagnostics and the parser recovers at statement
//! and item boundaries, so one file reports several errors.

mod decl;
mod expr;
mod item;
mod stmt;

use crate::ast::{Ast, Ident, ItemId, List, ListElem, SourceUnit};
use crate::diag::{code, token_diagnostic};
use crate::preproc::{DirectiveState, Expansion};
use crate::token::{Kw, Language, P, Token, TokenKind};
use eda_core::{Diagnostic, FileId, Span, Symbol};

/// Maximum number of error diagnostics reported per file; parsing goes on
/// silently after that.
pub const MAX_ERRORS: usize = 200;

/// Marker: an error was reported, the caller must recover.
#[derive(Copy, Clone, Debug)]
pub(crate) struct Recover;

pub(crate) type PResult<T> = Result<T, Recover>;

pub(crate) struct Parser<'a> {
    toks: &'a [Token],
    pos: usize,
    pub(crate) ast: Ast,
    diags: &'a mut Vec<Diagnostic>,
    expansions: &'a [Expansion],
    directives: &'a [(u32, DirectiveState)],
    errors: usize,
    scratch: Vec<u32>,
    operands: Vec<crate::ast::ExprId>,
    eframes: Vec<expr::EFrame>,
}

/// Parses preprocessed tokens (the last token must be `Eof`).
pub(crate) fn parse(
    toks: &[Token],
    names: eda_core::Interner,
    file: FileId,
    lang: Language,
    expansions: &[Expansion],
    directives: &[(u32, DirectiveState)],
    diags: &mut Vec<Diagnostic>,
) -> SourceUnit {
    let mut ast = Ast::default();
    ast.names = crate::ast::Names(names);
    let fallback = [Token {
        kind: TokenKind::Eof,
        text: Symbol::INVALID,
        span: Span::new(file, 0, 0),
        site: Span::new(file, 0, 0),
        expansion: u32::MAX,
        flags: 0,
    }];
    let toks = if toks.last().is_some_and(|t| t.kind == TokenKind::Eof) {
        toks
    } else {
        &fallback
    };
    let mut p = Parser {
        toks,
        pos: 0,
        ast,
        diags,
        expansions,
        directives,
        errors: 0,
        scratch: Vec::new(),
        operands: Vec::new(),
        eframes: Vec::new(),
    };
    let items = p.source_text();
    SourceUnit {
        ast: p.ast,
        items,
        file,
        language: lang,
    }
}

impl<'a> Parser<'a> {
    // ------------------------------------------------------------ tokens

    pub(crate) fn peek(&self) -> &'a Token {
        let toks: &'a [Token] = self.toks;
        &toks[self.pos.min(toks.len() - 1)]
    }

    pub(crate) fn peek_at(&self, k: usize) -> &'a Token {
        let toks: &'a [Token] = self.toks;
        &toks[(self.pos + k).min(toks.len() - 1)]
    }

    pub(crate) fn bump(&mut self) -> Token {
        let t = *self.peek();
        if self.pos < self.toks.len() - 1 {
            self.pos += 1;
        }
        t
    }

    pub(crate) fn at_eof(&self) -> bool {
        self.peek().kind == TokenKind::Eof
    }

    pub(crate) fn at_p(&self, p: P) -> bool {
        self.peek().is_p(p)
    }

    pub(crate) fn at_kw(&self, kw: Kw) -> bool {
        self.peek().is_kw(kw)
    }

    pub(crate) fn eat_p(&mut self, p: P) -> bool {
        if self.at_p(p) {
            self.bump();
            true
        } else {
            false
        }
    }

    pub(crate) fn eat_kw(&mut self, kw: Kw) -> bool {
        if self.at_kw(kw) {
            self.bump();
            true
        } else {
            false
        }
    }

    pub(crate) fn expect_p(&mut self, p: P) -> PResult<Token> {
        if self.at_p(p) {
            Ok(self.bump())
        } else {
            self.error_expected(&format!("`{}`", p.as_str()))
        }
    }

    pub(crate) fn expect_kw(&mut self, kw: Kw) -> PResult<Token> {
        if self.at_kw(kw) {
            Ok(self.bump())
        } else {
            self.error_expected(&format!("`{}`", kw.as_str()))
        }
    }

    pub(crate) fn ident(&mut self) -> PResult<Ident> {
        let t = *self.peek();
        if t.kind == TokenKind::Ident {
            self.bump();
            Ok(Ident {
                name: t.text,
                span: t.site,
            })
        } else {
            self.error_expected("an identifier")
        }
    }

    /// Site of the start of the current token.
    pub(crate) fn here(&self) -> Span {
        self.peek().site
    }

    /// Site of the last consumed token.
    pub(crate) fn prev(&self) -> Span {
        let i = self.pos.saturating_sub(1);
        self.toks.get(i).map_or(self.here(), |t| t.site)
    }

    /// Span from `start` to the last consumed token.
    pub(crate) fn span_from(&self, start: Span) -> Span {
        start.join(self.prev())
    }

    // ------------------------------------------------------- diagnostics

    pub(crate) fn describe(&self, t: &Token) -> String {
        let text = self.ast.names.resolve(t.text);
        match t.kind {
            TokenKind::Eof => "end of file".into(),
            TokenKind::Ident => format!("identifier `{text}`"),
            TokenKind::Kw(k) => format!("keyword `{}`", k.as_str()),
            TokenKind::P(p) => format!("`{}`", p.as_str()),
            TokenKind::Str => "a string".into(),
            TokenKind::Number
            | TokenKind::BasedNumber
            | TokenKind::UnbasedUnsized
            | TokenKind::Real => format!("number `{text}`"),
            _ => format!("`{text}`"),
        }
    }

    pub(crate) fn push_diag(&mut self, d: Diagnostic) {
        if d.severity == eda_core::Severity::Error {
            self.errors += 1;
            if self.errors > MAX_ERRORS {
                return;
            }
            if self.errors == MAX_ERRORS {
                self.diags.push(d);
                self.diags.push(
                    Diagnostic::error(format!(
                        "too many errors ({MAX_ERRORS}); further errors in this file are not reported"
                    ))
                    .with_code(code::LIMIT),
                );
                return;
            }
        }
        self.diags.push(d);
    }

    pub(crate) fn error_at(&mut self, tok: &Token, c: &'static str, msg: impl Into<String>) {
        let d = token_diagnostic(
            Diagnostic::error(msg).with_code(c),
            tok,
            self.expansions,
            &self.ast.names.0,
        );
        self.push_diag(d);
    }

    pub(crate) fn error_span(&mut self, span: Span, c: &'static str, msg: impl Into<String>) {
        self.push_diag(Diagnostic::error(msg).with_code(c).with_primary(span, ""));
    }

    pub(crate) fn warn_span(&mut self, span: Span, c: &'static str, msg: impl Into<String>) {
        self.push_diag(Diagnostic::warning(msg).with_code(c).with_primary(span, ""));
    }

    pub(crate) fn error_expected<T>(&mut self, what: &str) -> PResult<T> {
        let t = *self.peek();
        let msg = format!("expected {what}, found {}", self.describe(&t));
        self.error_at(&t, code::SYNTAX, msg);
        Err(Recover)
    }

    // ------------------------------------------------------------- lists

    pub(crate) fn mark(&self) -> usize {
        self.scratch.len()
    }

    pub(crate) fn push_scratch<T: ListElem>(&mut self, id: T) {
        self.scratch.push(id.index() as u32);
    }

    pub(crate) fn finish_list<T: ListElem>(&mut self, mark: usize) -> List<T> {
        let mark = mark.min(self.scratch.len());
        let elems: Vec<T> = self.scratch[mark..]
            .iter()
            .map(|&x| T::from_usize(x as usize))
            .collect();
        self.scratch.truncate(mark);
        self.ast.push_list(&elems)
    }

    // -------------------------------------------------------- directives

    /// Directive state in effect at token index `pos`.
    pub(crate) fn directive_state(&self, pos: usize) -> DirectiveState {
        let pos = pos as u32;
        let i = self.directives.partition_point(|(at, _)| *at <= pos);
        if i == 0 {
            DirectiveState::default()
        } else {
            self.directives[i - 1].1.clone()
        }
    }

    // ------------------------------------------------------------ recovery

    /// Skips to just after the next `;` at bracket depth 0, or to (not
    /// past) a token in `stop` at depth 0. Always consumes at least one
    /// token unless at a stop token or end of file.
    pub(crate) fn recover(&mut self, stop: fn(&Token) -> bool) {
        let mut depth = 0u32;
        let start = self.pos;
        loop {
            let t = *self.peek();
            match t.kind {
                TokenKind::Eof => return,
                TokenKind::P(P::Semi) if depth == 0 => {
                    self.bump();
                    return;
                }
                TokenKind::P(P::LParen | P::LBracket | P::LBrace | P::AttrOpen) => depth += 1,
                TokenKind::P(P::RParen | P::RBracket | P::RBrace | P::AttrClose) => {
                    depth = depth.saturating_sub(1);
                }
                _ if depth == 0 && stop(&t) && self.pos > start => return,
                _ if depth == 0 && stop(&t) && is_block_end(&t) => return,
                _ => {}
            }
            self.bump();
        }
    }

    // ---------------------------------------------------------- top level

    fn source_text(&mut self) -> List<ItemId> {
        let mark = self.mark();
        while !self.at_eof() {
            let before = self.pos;
            match self.top_item() {
                Ok(Some(item)) => self.push_scratch(item),
                Ok(None) => {}
                Err(Recover) => self.recover(|t| {
                    matches!(
                        t.kind,
                        TokenKind::Kw(Kw::Module | Kw::Macromodule | Kw::Primitive)
                    )
                }),
            }
            if self.pos == before {
                self.bump();
            }
        }
        self.finish_list(mark)
    }
}

/// Keywords that close a block construct; recovery never skips them.
pub(crate) fn is_block_end(t: &Token) -> bool {
    matches!(
        t.kind,
        TokenKind::Kw(
            Kw::End
                | Kw::Endcase
                | Kw::Endmodule
                | Kw::Endfunction
                | Kw::Endtask
                | Kw::Endgenerate
                | Kw::Join
                | Kw::JoinAny
                | Kw::JoinNone
        ) | TokenKind::Eof
    )
}
