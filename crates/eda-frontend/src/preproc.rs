//! Preprocessor (IEEE 1364-2005 §19, IEEE 1800-2017 §22) on the token
//! stream.
//!
//! Handles `` `define `` (with formal arguments and SystemVerilog default
//! values), `` `undef ``, `` `undefineall ``, `` `ifdef ``/`` `ifndef ``/
//! `` `elsif ``/`` `else ``/`` `endif ``, `` `include `` (through an
//! [`IncludeResolver`]), macro uses with token pasting (`` `` ``) and
//! stringification (`` `" ``), and records `` `timescale ``,
//! `` `default_nettype ``, `` `celldefine ``/`` `endcelldefine ``,
//! `` `unconnected_drive `` and `` `resetall `` as [`DirectiveState`]
//! changes. `` `line ``, `` `pragma ``, `` `begin_keywords ``,
//! `` `end_keywords ``, `` `protect `` and `` `endprotect `` are ignored
//! (rest of the line skipped; `` `begin_keywords `` with a warning).
//!
//! Every output token keeps its physical span (file or macro body) and its
//! call-site span; each expansion is recorded in an [`Expansion`]. Macro
//! recursion is detected through the expansion parent chain (a token
//! produced by the body of macro `M` cannot expand `M` again), expansion
//! depth is limited to [`MAX_EXPANSION_DEPTH`], include depth to
//! [`MAX_INCLUDE_DEPTH`], and the output to [`MAX_TOKENS`] tokens, so no
//! input can loop or exhaust memory. Iterative: an explicit source stack,
//! no recursion. O(output tokens × expansion depth).

use crate::diag::{code, token_diagnostic};
use crate::lexer::{lex, raw_text};
use crate::token::{Kw, Language, NL_BEFORE, P, Token, TokenKind, WS_BEFORE, keyword};
use eda_core::hash::FxHashMap;
use eda_core::{Diagnostic, FileId, Interner, Span, Symbol};
use std::sync::Arc;

/// Maximum nesting of macro expansions.
pub const MAX_EXPANSION_DEPTH: usize = 256;
/// Maximum nesting of `` `include `` files.
pub const MAX_INCLUDE_DEPTH: usize = 32;
/// Maximum number of tokens produced for one file (all includes and
/// expansions together).
pub const MAX_TOKENS: usize = 1 << 22;
/// Maximum number of macro expansions in one file.
pub const MAX_EXPANSIONS: usize = 1 << 20;

/// Resolves `` `include `` names to source files.
pub trait IncludeResolver {
    /// Returns the id and text of the file named `name` (as written in the
    /// directive) included from `from`, or `None` if it cannot be found.
    fn resolve(&mut self, name: &str, from: FileId) -> Option<(FileId, Arc<str>)>;
}

/// A resolver that finds no file.
#[derive(Copy, Clone, Debug, Default)]
pub struct NoIncludes;

impl IncludeResolver for NoIncludes {
    fn resolve(&mut self, _name: &str, _from: FileId) -> Option<(FileId, Arc<str>)> {
        None
    }
}

/// One macro expansion.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Expansion {
    /// Macro name.
    pub name: Symbol,
    /// Physical span of the macro use (`` `NAME `` up to the closing `)`
    /// of its arguments when they are in the same file).
    pub call_site: Span,
    /// Span of the macro name in its `` `define ``.
    pub definition: Span,
    /// Expansion that produced the macro use, or `u32::MAX`.
    pub parent: u32,
}

/// Net type selected by `` `default_nettype `` (1364-2005 §19.2).
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash, Default)]
pub enum DefaultNettype {
    /// `wire` (the default).
    #[default]
    Wire,
    /// `tri`.
    Tri,
    /// `tri0`.
    Tri0,
    /// `tri1`.
    Tri1,
    /// `wand`.
    Wand,
    /// `triand`.
    Triand,
    /// `wor`.
    Wor,
    /// `trior`.
    Trior,
    /// `trireg`.
    Trireg,
    /// `uwire`.
    Uwire,
    /// `none`: implicit nets are errors.
    None,
}

/// Directive state in effect from a token on (1364-2005 §19).
#[derive(Clone, Debug, PartialEq, Eq, Hash, Default)]
pub struct DirectiveState {
    /// `` `default_nettype ``.
    pub default_nettype: DefaultNettype,
    /// `` `timescale `` text (e.g. `"1ns/1ps"`), if any.
    pub timescale: Option<Symbol>,
    /// Inside `` `celldefine `` … `` `endcelldefine ``.
    pub celldefine: bool,
    /// `` `unconnected_drive pull0|pull1 ``: `Some(false)` = pull0.
    pub unconnected_drive: Option<bool>,
}

/// Result of preprocessing one file.
#[derive(Clone, Debug)]
pub(crate) struct PreprocessOutput {
    pub tokens: Vec<Token>,
    pub expansions: Vec<Expansion>,
    /// `(token index, state)`: the state in effect from that token on.
    pub directives: Vec<(u32, DirectiveState)>,
    pub includes: Vec<FileId>,
}

#[derive(Clone, Debug)]
struct MacroParam {
    name: Symbol,
    default: Option<Vec<Token>>,
}

#[derive(Clone, Debug)]
struct MacroDef {
    definition: Span,
    params: Option<Vec<MacroParam>>,
    body: Vec<Token>,
}

#[derive(Debug)]
struct Source {
    toks: Vec<Token>,
    pos: usize,
    /// Set for file sources.
    file: Option<FileId>,
}

/// State of one `` `ifdef `` group (the four flags are the textbook
/// conditional-stack state).
#[allow(clippy::struct_excessive_bools)]
#[derive(Copy, Clone, Debug)]
struct Cond {
    parent_active: bool,
    taken: bool,
    active: bool,
    else_seen: bool,
    span: Span,
}

const NO_EXP: u32 = u32::MAX;

pub(crate) struct Preprocessor<'a> {
    lang: Language,
    names: &'a mut Interner,
    resolver: &'a mut dyn IncludeResolver,
    diags: &'a mut Vec<Diagnostic>,
    macros: FxHashMap<Symbol, MacroDef>,
    sources: Vec<Source>,
    conds: Vec<Cond>,
    out: Vec<Token>,
    expansions: Vec<Expansion>,
    state: DirectiveState,
    directives: Vec<(u32, DirectiveState)>,
    includes: Vec<FileId>,
    main_file: FileId,
    overflow: bool,
}

/// Converts the raw tokens of `text` into tokens of `file`.
pub(crate) fn file_tokens(
    text: &str,
    file: FileId,
    lang: Language,
    names: &mut Interner,
) -> Vec<Token> {
    let raw = lex(text);
    let mut toks = Vec::with_capacity(raw.len());
    for r in &raw {
        let t = raw_text(text, r);
        let kind = match r.kind {
            TokenKind::Ident if !text[r.start as usize..].starts_with('\\') => {
                keyword(&t, lang).map_or(TokenKind::Ident, TokenKind::Kw)
            }
            k => k,
        };
        let span = Span::new(file, r.start, r.end);
        toks.push(Token {
            kind,
            text: names.intern(&t),
            span,
            site: span,
            expansion: NO_EXP,
            flags: r.flags,
        });
    }
    toks
}

impl<'a> Preprocessor<'a> {
    pub(crate) fn new(
        lang: Language,
        names: &'a mut Interner,
        resolver: &'a mut dyn IncludeResolver,
        diags: &'a mut Vec<Diagnostic>,
        main_file: FileId,
    ) -> Self {
        Self {
            lang,
            names,
            resolver,
            diags,
            macros: FxHashMap::default(),
            sources: Vec::new(),
            conds: Vec::new(),
            out: Vec::new(),
            expansions: Vec::new(),
            state: DirectiveState::default(),
            directives: Vec::new(),
            includes: Vec::new(),
            main_file,
            overflow: false,
        }
    }

    /// Defines a macro from `name` and body `text` (command-line style;
    /// tokens get a zero-width span at the start of the main file).
    pub(crate) fn predefine(&mut self, name: &str, text: &str) {
        let at = Span::new(self.main_file, 0, 0);
        let mut body = file_tokens(text, self.main_file, self.lang, self.names);
        for t in &mut body {
            t.span = at;
            t.site = at;
            t.flags &= !NL_BEFORE;
        }
        let sym = self.names.intern(name);
        self.macros.insert(
            sym,
            MacroDef {
                definition: at,
                params: None,
                body,
            },
        );
    }

    fn error(&mut self, code: &'static str, tok: &Token, msg: impl Into<String>) {
        let d = token_diagnostic(
            Diagnostic::error(msg).with_code(code),
            tok,
            &self.expansions,
            self.names,
        );
        self.diags.push(d);
    }

    fn warning(&mut self, code: &'static str, tok: &Token, msg: impl Into<String>) {
        let d = token_diagnostic(
            Diagnostic::warning(msg).with_code(code),
            tok,
            &self.expansions,
            self.names,
        );
        self.diags.push(d);
    }

    fn active(&self) -> bool {
        self.conds.last().is_none_or(|c| c.active)
    }

    fn fetch(&mut self) -> Option<Token> {
        loop {
            let top = self.sources.last_mut()?;
            if let Some(&t) = top.toks.get(top.pos) {
                top.pos += 1;
                return Some(t);
            }
            self.sources.pop();
        }
    }

    fn peek(&self) -> Option<&Token> {
        self.sources.iter().rev().find_map(|s| s.toks.get(s.pos))
    }

    /// Next token of the current source if it is on the same line.
    fn fetch_line(&mut self) -> Option<Token> {
        let top = self.sources.last_mut()?;
        let t = *top.toks.get(top.pos)?;
        if t.flags & NL_BEFORE != 0 {
            return None;
        }
        top.pos += 1;
        Some(t)
    }

    fn skip_line(&mut self) -> Vec<Token> {
        let mut v = Vec::new();
        while let Some(t) = self.fetch_line() {
            v.push(t);
        }
        v
    }

    fn text(&self, s: Symbol) -> &str {
        self.names.resolve(s)
    }

    fn set_state(&mut self, state: DirectiveState) {
        if state != self.state {
            self.state = state;
            let at = self.out.len() as u32;
            if let Some(last) = self.directives.last_mut()
                && last.0 == at
            {
                last.1 = self.state.clone();
                return;
            }
            self.directives.push((at, self.state.clone()));
        }
    }

    fn include_depth(&self) -> usize {
        self.sources.iter().filter(|s| s.file.is_some()).count()
    }

    fn current_file(&self) -> FileId {
        self.sources
            .iter()
            .rev()
            .find_map(|s| s.file)
            .unwrap_or(self.main_file)
    }

    /// Runs the preprocessor over `toks` of the main file.
    pub(crate) fn run(mut self, toks: Vec<Token>) -> PreprocessOutput {
        let end = toks.last().map_or(Span::new(self.main_file, 0, 0), |t| {
            Span::new(t.span.file, t.span.end, t.span.end)
        });
        self.sources.push(Source {
            toks,
            pos: 0,
            file: Some(self.main_file),
        });
        while let Some(tok) = self.fetch() {
            match tok.kind {
                TokenKind::Directive => self.directive(tok),
                _ if !self.active() => {}
                TokenKind::Error(e) => self.error(code::LEX, &tok, e.message()),
                TokenKind::Paste | TokenKind::MacroQuote | TokenKind::MacroEscQuote => self.error(
                    code::PP_STRAY,
                    &tok,
                    "`` and `\" are only allowed in macro bodies",
                ),
                _ => self.emit(tok),
            }
        }
        for c in std::mem::take(&mut self.conds) {
            let t = Token {
                kind: TokenKind::Eof,
                text: Symbol::INVALID,
                span: c.span,
                site: c.span,
                expansion: NO_EXP,
                flags: 0,
            };
            self.error(code::PP_COND, &t, "`ifdef/`ifndef without matching `endif");
        }
        self.out.push(Token {
            kind: TokenKind::Eof,
            text: Symbol::INVALID,
            span: end,
            site: end,
            expansion: NO_EXP,
            flags: NL_BEFORE | WS_BEFORE,
        });
        PreprocessOutput {
            tokens: self.out,
            expansions: self.expansions,
            directives: self.directives,
            includes: self.includes,
        }
    }

    fn emit(&mut self, tok: Token) {
        if self.out.len() >= MAX_TOKENS {
            if !self.overflow {
                self.overflow = true;
                self.error(
                    code::PP_LIMIT,
                    &tok,
                    format!("preprocessed file exceeds {MAX_TOKENS} tokens"),
                );
            }
            return;
        }
        self.out.push(tok);
    }

    fn macro_name(&mut self, dir: &Token) -> Option<Token> {
        match self.fetch_line() {
            Some(t) if matches!(t.kind, TokenKind::Ident | TokenKind::Kw(_)) => Some(t),
            Some(t) => {
                let msg = format!("expected a macro name after `{}", self.text(dir.text));
                self.error(code::PP_SYNTAX, &t, msg);
                None
            }
            None => {
                let msg = format!("expected a macro name after `{}", self.text(dir.text));
                self.error(code::PP_SYNTAX, dir, msg);
                None
            }
        }
    }

    fn directive(&mut self, tok: Token) {
        let name = self.text(tok.text).to_owned();
        match name.as_str() {
            "ifdef" | "ifndef" | "elsif" => {
                let defined = self
                    .macro_name(&tok)
                    .is_some_and(|n| self.macros.contains_key(&n.text));
                let positive = if name == "ifndef" { !defined } else { defined };
                if name == "elsif" {
                    match self.conds.last_mut() {
                        Some(c) if !c.else_seen => {
                            c.active = c.parent_active && !c.taken && positive;
                            c.taken |= c.active;
                        }
                        _ => self.error(code::PP_COND, &tok, "`elsif without matching `ifdef"),
                    }
                } else {
                    let parent_active = self.active();
                    let active = parent_active && positive;
                    self.conds.push(Cond {
                        parent_active,
                        taken: active,
                        active,
                        else_seen: false,
                        span: tok.span,
                    });
                }
            }
            "else" => match self.conds.last_mut() {
                Some(c) if !c.else_seen => {
                    c.active = c.parent_active && !c.taken;
                    c.taken = true;
                    c.else_seen = true;
                }
                _ => self.error(code::PP_COND, &tok, "`else without matching `ifdef"),
            },
            "endif" => {
                if self.conds.pop().is_none() {
                    self.error(code::PP_COND, &tok, "`endif without matching `ifdef");
                }
            }
            _ if !self.active() => {}
            "define" => self.define(&tok),
            "undef" => {
                if let Some(n) = self.macro_name(&tok) {
                    self.macros.remove(&n.text);
                }
            }
            "undefineall" => self.macros.clear(),
            "include" => self.include(&tok),
            "timescale" => {
                let parts = self.skip_line();
                let mut s = String::new();
                for t in &parts {
                    s.push_str(self.text(t.text));
                }
                if parts.is_empty() {
                    self.error(code::PP_SYNTAX, &tok, "`timescale needs a time unit");
                }
                let mut st = self.state.clone();
                st.timescale = Some(self.names.intern(&s));
                self.set_state(st);
            }
            "default_nettype" => {
                let arg = self.fetch_line();
                let value = arg.map(|t| self.text(t.text).to_owned());
                let nt = match value.as_deref() {
                    Some("wire") => Some(DefaultNettype::Wire),
                    Some("tri") => Some(DefaultNettype::Tri),
                    Some("tri0") => Some(DefaultNettype::Tri0),
                    Some("tri1") => Some(DefaultNettype::Tri1),
                    Some("wand") => Some(DefaultNettype::Wand),
                    Some("triand") => Some(DefaultNettype::Triand),
                    Some("wor") => Some(DefaultNettype::Wor),
                    Some("trior") => Some(DefaultNettype::Trior),
                    Some("trireg") => Some(DefaultNettype::Trireg),
                    Some("uwire") => Some(DefaultNettype::Uwire),
                    Some("none") => Some(DefaultNettype::None),
                    _ => None,
                };
                if let Some(nt) = nt {
                    let mut st = self.state.clone();
                    st.default_nettype = nt;
                    self.set_state(st);
                } else {
                    let at = arg.unwrap_or(tok);
                    self.error(
                        code::PP_SYNTAX,
                        &at,
                        "`default_nettype needs a net type or `none`",
                    );
                }
            }
            "resetall" => self.set_state(DirectiveState::default()),
            "celldefine" | "endcelldefine" => {
                let mut st = self.state.clone();
                st.celldefine = name == "celldefine";
                self.set_state(st);
            }
            "unconnected_drive" => {
                let arg = self.fetch_line();
                let v = match arg.map(|t| t.kind) {
                    Some(TokenKind::Kw(Kw::Pull0)) => Some(false),
                    Some(TokenKind::Kw(Kw::Pull1)) => Some(true),
                    _ => None,
                };
                if v.is_none() {
                    self.error(
                        code::PP_SYNTAX,
                        &tok,
                        "`unconnected_drive needs pull0 or pull1",
                    );
                }
                let mut st = self.state.clone();
                st.unconnected_drive = v;
                self.set_state(st);
            }
            "nounconnected_drive" => {
                let mut st = self.state.clone();
                st.unconnected_drive = None;
                self.set_state(st);
            }
            "line" | "pragma" | "end_keywords" | "protect" | "endprotect" => {
                self.skip_line();
            }
            "begin_keywords" => {
                self.skip_line();
                self.warning(
                    code::PP_IGNORED,
                    &tok,
                    "`begin_keywords is ignored; the keyword set follows the file's language",
                );
            }
            _ => self.expand(tok),
        }
    }

    fn define(&mut self, dir: &Token) {
        let Some(name) = self.macro_name(dir) else {
            self.skip_line();
            return;
        };
        let mut params = None;
        let next_is_paren = self.sources.last().is_some_and(|s| {
            s.toks
                .get(s.pos)
                .is_some_and(|t| t.is_p(P::LParen) && t.flags & (WS_BEFORE | NL_BEFORE) == 0)
        });
        if next_is_paren {
            self.fetch_line();
            let mut list = Vec::new();
            let mut ok = false;
            while let Some(t) = self.fetch_line() {
                if t.is_p(P::RParen) && list.is_empty() {
                    ok = true;
                    break;
                }
                if !matches!(t.kind, TokenKind::Ident | TokenKind::Kw(_)) {
                    self.error(code::PP_SYNTAX, &t, "expected a macro parameter name");
                    break;
                }
                let mut default = None;
                let mut sep = self.fetch_line();
                if sep.is_some_and(|s| s.is_p(P::Eq)) {
                    let mut d = Vec::new();
                    let mut depth = 0u32;
                    sep = None;
                    while let Some(x) = self.fetch_line() {
                        if depth == 0 && (x.is_p(P::Comma) || x.is_p(P::RParen)) {
                            sep = Some(x);
                            break;
                        }
                        match x.kind {
                            TokenKind::P(P::LParen | P::LBracket | P::LBrace) => depth += 1,
                            TokenKind::P(P::RParen | P::RBracket | P::RBrace) => {
                                depth = depth.saturating_sub(1);
                            }
                            _ => {}
                        }
                        d.push(x);
                    }
                    default = Some(d);
                }
                list.push(MacroParam {
                    name: t.text,
                    default,
                });
                match sep {
                    Some(s) if s.is_p(P::Comma) => {}
                    Some(s) if s.is_p(P::RParen) => {
                        ok = true;
                        break;
                    }
                    Some(s) => {
                        self.error(
                            code::PP_SYNTAX,
                            &s,
                            "expected `,` or `)` in macro parameters",
                        );
                        break;
                    }
                    None => break,
                }
            }
            if !ok {
                self.error(code::PP_SYNTAX, &name, "unterminated macro parameter list");
                self.skip_line();
                return;
            }
            params = Some(list);
        }
        let mut body = self.skip_line();
        if let Some(f) = body.first_mut() {
            f.flags &= !(WS_BEFORE | NL_BEFORE);
        }
        self.macros.insert(
            name.text,
            MacroDef {
                definition: name.span,
                params,
                body,
            },
        );
    }

    fn include(&mut self, dir: &Token) {
        let Some(t) = self.fetch_line() else {
            self.error(code::PP_SYNTAX, dir, "`include needs a file name");
            return;
        };
        let file_name = match t.kind {
            TokenKind::Str => self.text(t.text).to_owned(),
            TokenKind::P(P::Lt) => {
                let mut s = String::new();
                let mut closed = false;
                while let Some(x) = self.fetch_line() {
                    if x.is_p(P::Gt) {
                        closed = true;
                        break;
                    }
                    s.push_str(self.text(x.text));
                }
                if !closed {
                    self.error(code::PP_SYNTAX, &t, "unterminated `<file>` in `include");
                    return;
                }
                s
            }
            _ => {
                self.error(code::PP_SYNTAX, &t, "`include needs a \"file name\"");
                return;
            }
        };
        self.skip_line();
        if self.include_depth() >= MAX_INCLUDE_DEPTH {
            self.error(
                code::PP_LIMIT,
                &t,
                format!("`include nesting exceeds {MAX_INCLUDE_DEPTH} (recursive include?)"),
            );
            return;
        }
        let from = self.current_file();
        let Some((fid, text)) = self.resolver.resolve(&file_name, from) else {
            self.error(
                code::PP_INCLUDE,
                &t,
                format!("cannot find include file \"{file_name}\""),
            );
            return;
        };
        if !self.includes.contains(&fid) {
            self.includes.push(fid);
        }
        if u32::try_from(text.len()).is_err() {
            self.error(code::PP_LIMIT, &t, "include file larger than 4 GiB");
            return;
        }
        let toks = file_tokens(&text, fid, self.lang, self.names);
        self.sources.push(Source {
            toks,
            pos: 0,
            file: Some(fid),
        });
    }

    /// `true` if expanding `name` from a token produced by expansion `exp`
    /// would be recursive; `None` if the chain is too deep.
    fn recursion(&self, name: Symbol, mut exp: u32) -> Option<bool> {
        let mut depth = 0;
        while exp != NO_EXP {
            let e = &self.expansions[exp as usize];
            if e.name == name {
                return Some(true);
            }
            depth += 1;
            if depth >= MAX_EXPANSION_DEPTH {
                return None;
            }
            exp = e.parent;
        }
        Some(false)
    }

    fn expand(&mut self, tok: Token) {
        let Some(def) = self.macros.get(&tok.text).cloned() else {
            let msg = format!("undefined macro `{}", self.text(tok.text));
            self.error(code::PP_UNDEFINED, &tok, msg);
            return;
        };
        match self.recursion(tok.text, tok.expansion) {
            Some(false) => {}
            Some(true) => {
                let msg = format!("recursive expansion of macro `{}", self.text(tok.text));
                self.error(code::PP_LIMIT, &tok, msg);
                return;
            }
            None => {
                self.error(
                    code::PP_LIMIT,
                    &tok,
                    format!("macro expansion nesting exceeds {MAX_EXPANSION_DEPTH}"),
                );
                return;
            }
        }
        if self.overflow {
            return;
        }
        if self.out.len() >= MAX_TOKENS || self.expansions.len() >= MAX_EXPANSIONS {
            self.overflow = true;
            self.error(
                code::PP_LIMIT,
                &tok,
                format!(
                    "macro expansion limit reached ({MAX_EXPANSIONS} expansions or {MAX_TOKENS} tokens)"
                ),
            );
            return;
        }
        let mut call_end = tok.span;
        let mut args: Vec<Vec<Token>> = Vec::new();
        if let Some(params) = &def.params {
            if !self.peek().is_some_and(|t| t.is_p(P::LParen)) {
                let msg = format!("macro `{} needs arguments", self.text(tok.text));
                self.error(code::PP_ARGS, &tok, msg);
                return;
            }
            self.fetch();
            let mut cur = Vec::new();
            let mut depth = 0u32;
            let mut closed = false;
            while let Some(x) = self.fetch() {
                match x.kind {
                    TokenKind::P(P::Comma) if depth == 0 => {
                        args.push(std::mem::take(&mut cur));
                        continue;
                    }
                    TokenKind::P(P::RParen) if depth == 0 => {
                        args.push(std::mem::take(&mut cur));
                        call_end = x.span;
                        closed = true;
                        break;
                    }
                    TokenKind::P(P::LParen | P::LBracket | P::LBrace) => depth += 1,
                    TokenKind::P(P::RParen | P::RBracket | P::RBrace) => {
                        depth = depth.saturating_sub(1);
                    }
                    _ => {}
                }
                cur.push(x);
            }
            if !closed {
                let msg = format!("unterminated arguments of macro `{}", self.text(tok.text));
                self.error(code::PP_ARGS, &tok, msg);
                return;
            }
            if params.is_empty() && args.len() == 1 && args[0].is_empty() {
                args.clear();
            }
            if args.len() > params.len() {
                let msg = format!(
                    "macro `{} takes {} argument(s), {} given",
                    self.text(tok.text),
                    params.len(),
                    args.len()
                );
                self.error(code::PP_ARGS, &tok, msg);
                return;
            }
            for (i, p) in params.iter().enumerate() {
                let given = args.get(i).filter(|a| !a.is_empty());
                match (given, &p.default) {
                    (Some(_), _) => {}
                    (None, Some(d)) => {
                        if i < args.len() {
                            args[i].clone_from(d);
                        } else {
                            args.push(d.clone());
                        }
                    }
                    (None, None) => {
                        if i >= args.len() {
                            let msg = format!(
                                "missing argument `{}` of macro `{}",
                                self.text(p.name),
                                self.text(tok.text)
                            );
                            self.error(code::PP_ARGS, &tok, msg);
                            return;
                        }
                    }
                }
            }
        }
        let exp_id = self.expansions.len() as u32;
        let call_site = if call_end.file == tok.span.file && call_end.start >= tok.span.start {
            tok.span.join(call_end)
        } else {
            tok.span
        };
        let root_site = if tok.expansion == NO_EXP {
            call_site
        } else {
            tok.site
        };
        self.expansions.push(Expansion {
            name: tok.text,
            call_site,
            definition: def.definition,
            parent: tok.expansion,
        });
        // Substitute parameters.
        let params = def.params.as_deref().unwrap_or(&[]);
        let mut subst: Vec<Token> = Vec::with_capacity(def.body.len());
        for (k, b) in def.body.iter().enumerate() {
            let pi = if matches!(b.kind, TokenKind::Ident | TokenKind::Kw(_)) {
                params.iter().position(|p| p.name == b.text)
            } else {
                None
            };
            if let Some(pi) = pi {
                let arg = args.get(pi).map_or(&[][..], Vec::as_slice);
                for (j, a) in arg.iter().enumerate() {
                    let mut a = *a;
                    if j == 0 {
                        a.flags = (a.flags & !(NL_BEFORE | WS_BEFORE)) | (b.flags & WS_BEFORE);
                    }
                    subst.push(a);
                }
            } else {
                let mut t = *b;
                t.site = root_site;
                t.expansion = exp_id;
                if k == 0 {
                    t.flags = tok.flags & WS_BEFORE;
                }
                subst.push(t);
            }
        }
        let expanded = self.paste_and_stringify(subst, root_site, exp_id);
        if self.sources.len() > MAX_EXPANSION_DEPTH + MAX_INCLUDE_DEPTH {
            self.error(
                code::PP_LIMIT,
                &tok,
                format!("macro expansion nesting exceeds {MAX_EXPANSION_DEPTH}"),
            );
            return;
        }
        self.sources.push(Source {
            toks: expanded,
            pos: 0,
            file: None,
        });
    }

    fn paste_and_stringify(&mut self, toks: Vec<Token>, site: Span, exp: u32) -> Vec<Token> {
        let has_special = toks.iter().any(|t| {
            matches!(
                t.kind,
                TokenKind::Paste | TokenKind::MacroQuote | TokenKind::MacroEscQuote
            )
        });
        if !has_special {
            return toks;
        }
        // Stringification first: `" ... `" becomes one string token.
        let mut s1: Vec<Token> = Vec::with_capacity(toks.len());
        let mut i = 0;
        while i < toks.len() {
            let t = toks[i];
            if t.kind != TokenKind::MacroQuote {
                s1.push(t);
                i += 1;
                continue;
            }
            let Some(close) = toks[i + 1..]
                .iter()
                .position(|x| x.kind == TokenKind::MacroQuote)
            else {
                self.error(code::PP_SYNTAX, &t, "unterminated `\" in macro body");
                i += 1;
                continue;
            };
            let mut s = String::new();
            for (j, x) in toks[i + 1..i + 1 + close].iter().enumerate() {
                if j > 0 && x.flags & WS_BEFORE != 0 {
                    s.push(' ');
                }
                match x.kind {
                    TokenKind::MacroEscQuote => s.push_str("\\\""),
                    TokenKind::Str => {
                        s.push_str("\\\"");
                        s.push_str(self.text(x.text));
                        s.push_str("\\\"");
                    }
                    TokenKind::Paste => {}
                    _ => s.push_str(self.text(x.text)),
                }
            }
            s1.push(Token {
                kind: TokenKind::Str,
                text: self.names.intern(&s),
                span: t.span,
                site,
                expansion: exp,
                flags: t.flags,
            });
            i += close + 2;
        }
        // Pasting.
        let mut out: Vec<Token> = Vec::with_capacity(s1.len());
        let mut i = 0;
        while i < s1.len() {
            let t = s1[i];
            if t.kind != TokenKind::Paste {
                out.push(t);
                i += 1;
                continue;
            }
            let right = s1.get(i + 1).copied();
            match (out.pop(), right) {
                (Some(l), Some(r)) if r.kind != TokenKind::Paste => {
                    let text = format!("{}{}", self.text(l.text), self.text(r.text));
                    let span = l.span.join(r.span);
                    let mut re = file_tokens(&text, span.file, self.lang, self.names);
                    if re.len() == 1 && !matches!(re[0].kind, TokenKind::Error(_)) {
                        let mut n = re.remove(0);
                        n.span = span;
                        n.site = site;
                        n.expansion = exp;
                        n.flags = l.flags;
                        out.push(n);
                    } else {
                        let msg = format!("pasting gives `{text}`, which is not one token");
                        self.error(code::PP_SYNTAX, &t, msg);
                        out.push(l);
                        out.push(r);
                    }
                    i += 2;
                }
                (l, _) => {
                    if let Some(l) = l {
                        out.push(l);
                    }
                    i += 1;
                }
            }
        }
        // `\`" outside `" ... `" is a literal quote: keep as an error token.
        for t in &mut out {
            if t.kind == TokenKind::MacroEscQuote {
                t.kind = TokenKind::Error(crate::token::LexError::BadChar);
            }
        }
        out
    }
}
