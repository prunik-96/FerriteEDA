//! Attributes, data types, dimensions, declarations, ports, delays and
//! timing controls (1364-2005 A.2, A.6.5; 1800-2017 A.2).

use super::{PResult, Parser, Recover};
use crate::ast::{
    Attr, AttrId, DataType, Decl, DeclId, DeclKind, Declarator, Delay, DelayId, DimId, DimKind,
    Dimension, Edge, EnumMember, EventExpr, EventId, ExprId, ExprKind, Ident, ItemId, ItemKind,
    List, NetKind, Port, PortDecl, PortDir, PortId, Signing, Timing, TimingId, TimingKind, TypeId,
    TypeKind,
};
use crate::diag::code;
use crate::parser::expr::type_keyword;
use crate::token::{Kw, P, TokenKind};
use eda_core::Span;

pub(crate) fn net_kind(kw: Kw) -> Option<NetKind> {
    Some(match kw {
        Kw::Wire => NetKind::Wire,
        Kw::Tri => NetKind::Tri,
        Kw::Tri0 => NetKind::Tri0,
        Kw::Tri1 => NetKind::Tri1,
        Kw::Wand => NetKind::Wand,
        Kw::Wor => NetKind::Wor,
        Kw::Triand => NetKind::Triand,
        Kw::Trior => NetKind::Trior,
        Kw::Trireg => NetKind::Trireg,
        Kw::Supply0 => NetKind::Supply0,
        Kw::Supply1 => NetKind::Supply1,
        Kw::Uwire => NetKind::Uwire,
        _ => return None,
    })
}

pub(crate) fn port_dir(kw: Kw) -> Option<PortDir> {
    Some(match kw {
        Kw::Input => PortDir::Input,
        Kw::Output => PortDir::Output,
        Kw::Inout => PortDir::Inout,
        _ => return None,
    })
}

fn is_strength(kw: Kw) -> bool {
    matches!(
        kw,
        Kw::Supply0
            | Kw::Supply1
            | Kw::Strong0
            | Kw::Strong1
            | Kw::Pull0
            | Kw::Pull1
            | Kw::Weak0
            | Kw::Weak1
            | Kw::Highz0
            | Kw::Highz1
    )
}

impl Parser<'_> {
    // --------------------------------------------------------- attributes

    /// Zero or more attribute instances `(* a, b = expr *)`.
    pub(crate) fn attributes(&mut self) -> PResult<List<AttrId>> {
        let mark = self.mark();
        while self.eat_p(P::AttrOpen) {
            if self.eat_p(P::AttrClose) {
                continue;
            }
            loop {
                let name = match self.ident() {
                    Ok(n) => n,
                    Err(e) => {
                        self.scratch.truncate(mark);
                        return Err(e);
                    }
                };
                let value = if self.eat_p(P::Eq) {
                    match self.expr() {
                        Ok(v) => Some(v),
                        Err(e) => {
                            self.scratch.truncate(mark);
                            return Err(e);
                        }
                    }
                } else {
                    None
                };
                let a = self.ast.attrs.push(Attr { name, value });
                self.push_scratch(a);
                if self.eat_p(P::Comma) {
                    continue;
                }
                if self.eat_p(P::AttrClose) {
                    break;
                }
                self.scratch.truncate(mark);
                return self.error_expected("`,` or `*)`");
            }
        }
        Ok(self.finish_list(mark))
    }

    // --------------------------------------------------------- dimensions

    /// Zero or more dimensions `[l:r]` / `[n]`.
    pub(crate) fn dims(&mut self) -> PResult<List<DimId>> {
        let mark = self.mark();
        while self.at_p(P::LBracket) {
            match self.dim() {
                Ok(d) => self.push_scratch(d),
                Err(e) => {
                    self.scratch.truncate(mark);
                    return Err(e);
                }
            }
        }
        Ok(self.finish_list(mark))
    }

    fn dim(&mut self) -> PResult<DimId> {
        let start = self.expect_p(P::LBracket)?.site;
        if self.at_p(P::RBracket) || self.at_p(P::Dollar) || self.at_p(P::Star) {
            let here = self.here();
            self.error_span(
                here,
                code::UNSUPPORTED,
                "dynamic arrays, queues and associative arrays are not supported",
            );
            return Err(Recover);
        }
        let left = self.expr()?;
        let kind = if self.eat_p(P::Colon) {
            let right = self.expr()?;
            DimKind::Range { left, right }
        } else {
            DimKind::Size(left)
        };
        self.expect_p(P::RBracket)?;
        let span = self.span_from(start);
        Ok(self.ast.dims.push(Dimension { kind, span }))
    }

    // -------------------------------------------------------------- types

    /// `true` if the current token starts an explicit data type.
    pub(crate) fn at_type_keyword(&self) -> bool {
        match self.peek().kind {
            TokenKind::Kw(Kw::Enum | Kw::Struct | Kw::Union | Kw::Void) => true,
            TokenKind::Kw(k) => type_keyword(k).is_some(),
            _ => false,
        }
    }

    /// `true` if `Ident [dims] Ident` starts here (a user-typed declaration).
    pub(crate) fn at_named_type_decl(&self) -> bool {
        if self.peek().kind != TokenKind::Ident {
            return false;
        }
        let mut k = 1;
        let mut depth = 0u32;
        loop {
            let t = self.peek_at(k);
            match t.kind {
                TokenKind::P(P::LBracket) => depth += 1,
                TokenKind::P(P::RBracket) if depth > 0 => depth -= 1,
                TokenKind::Eof => return false,
                TokenKind::Ident if depth == 0 => return true,
                _ if depth == 0 => return false,
                _ => {}
            }
            k += 1;
            if k > 4096 {
                return false;
            }
        }
    }

    /// Parses a data type. With `implicit_ok`, a missing type keyword
    /// gives [`TypeKind::Implicit`] (signing and ranges may follow).
    /// `named` parses an identifier as a typedef name.
    pub(crate) fn data_type(&mut self, implicit_ok: bool, named: bool) -> PResult<TypeId> {
        let start = self.here();
        let t = *self.peek();
        let kind = match t.kind {
            TokenKind::Kw(Kw::Enum) => return self.enum_type(),
            TokenKind::Kw(Kw::Struct | Kw::Union) => {
                self.error_at(
                    &t,
                    code::UNSUPPORTED,
                    "struct and union types are not supported",
                );
                return Err(Recover);
            }
            TokenKind::Kw(Kw::Void) => {
                self.bump();
                TypeKind::Void
            }
            TokenKind::Kw(k) if type_keyword(k).is_some() => {
                self.bump();
                type_keyword(k).unwrap_or(TypeKind::Logic)
            }
            TokenKind::Ident if named => {
                let n = self.ident()?;
                if self.at_p(P::ColonColon) {
                    let here = self.here();
                    self.error_span(here, code::UNSUPPORTED, "package scopes are not supported");
                    return Err(Recover);
                }
                TypeKind::Named(n)
            }
            _ if implicit_ok => TypeKind::Implicit,
            _ => return self.error_expected("a data type"),
        };
        let signing = if self.eat_kw(Kw::Signed) {
            Some(Signing::Signed)
        } else if self.eat_kw(Kw::Unsigned) {
            Some(Signing::Unsigned)
        } else {
            None
        };
        let packed = self.dims()?;
        let span = if kind == TypeKind::Implicit && signing.is_none() && packed.is_empty() {
            Span::new(start.file, start.start, start.start)
        } else {
            self.span_from(start)
        };
        Ok(self.ast.types.push(DataType {
            kind,
            signing,
            packed,
            span,
        }))
    }

    fn enum_type(&mut self) -> PResult<TypeId> {
        let start = self.expect_kw(Kw::Enum)?.site;
        let base = if self.at_p(P::LBrace) {
            TypeId::INVALID
        } else {
            let named = self.peek().kind == TokenKind::Ident;
            self.data_type(true, named)?
        };
        self.expect_p(P::LBrace)?;
        let mark = self.mark();
        let r = (|| -> PResult<()> {
            loop {
                let s = self.here();
                let name = self.ident()?;
                if self.at_p(P::LBracket) {
                    let here = self.here();
                    self.error_span(
                        here,
                        code::UNSUPPORTED,
                        "enum name ranges are not supported",
                    );
                    return Err(Recover);
                }
                let init = if self.eat_p(P::Eq) {
                    Some(self.expr()?)
                } else {
                    None
                };
                let span = self.span_from(s);
                let m = self.ast.enum_members.push(EnumMember { name, init, span });
                self.push_scratch(m);
                if self.eat_p(P::Comma) {
                    continue;
                }
                self.expect_p(P::RBrace)?;
                return Ok(());
            }
        })();
        if let Err(e) = r {
            self.scratch.truncate(mark);
            return Err(e);
        }
        let members = self.finish_list(mark);
        let signing = if self.eat_kw(Kw::Signed) {
            Some(Signing::Signed)
        } else if self.eat_kw(Kw::Unsigned) {
            Some(Signing::Unsigned)
        } else {
            None
        };
        let packed = self.dims()?;
        let span = self.span_from(start);
        Ok(self.ast.types.push(DataType {
            kind: TypeKind::Enum { base, members },
            signing,
            packed,
            span,
        }))
    }

    // ------------------------------------------------------------- delays

    /// Skips a drive or charge strength `(strong0, weak1)` / `(small)`.
    pub(crate) fn skip_strength(&mut self) {
        if !self.at_p(P::LParen) {
            return;
        }
        let n = self.peek_at(1);
        let is_s = match n.kind {
            TokenKind::Kw(k) => is_strength(k),
            TokenKind::Ident => {
                matches!(self.ast.names.resolve(n.text), "small" | "medium" | "large")
            }
            _ => false,
        };
        if is_s {
            while !self.at_eof() && !self.at_p(P::RParen) && !self.at_p(P::Semi) {
                self.bump();
            }
            self.eat_p(P::RParen);
        }
    }

    /// A delay value after `#`: number, real, identifier or `(expr)`.
    fn delay_value(&mut self) -> PResult<ExprId> {
        let t = *self.peek();
        match t.kind {
            TokenKind::P(P::LParen) => self.expr(),
            TokenKind::Number | TokenKind::Real => {
                self.bump();
                let mut kind = if t.kind == TokenKind::Real {
                    ExprKind::Real(t.text)
                } else {
                    ExprKind::Number(crate::ast::Number {
                        size: None,
                        signed: true,
                        base: crate::ast::Base::Decimal,
                        based: false,
                        digits: t.text,
                    })
                };
                if self.peek().kind == TokenKind::BasedNumber {
                    self.pos -= 1;
                    let e = self.expr()?;
                    kind = self.ast.exprs[e].kind;
                }
                // Time literal `1ns` (1800-2017 §5.8): the unit is dropped.
                let u = self.peek();
                if u.kind == TokenKind::Ident
                    && u.flags & crate::token::WS_BEFORE == 0
                    && matches!(
                        self.ast.names.resolve(u.text),
                        "s" | "ms" | "us" | "ns" | "ps" | "fs"
                    )
                {
                    self.bump();
                }
                let span = self.span_from(t.site);
                Ok(self.mk_expr(kind, span))
            }
            TokenKind::Ident => {
                self.bump();
                Ok(self.mk_expr(ExprKind::Ident(t.text), t.site))
            }
            _ => self.error_expected("a delay value"),
        }
    }

    /// Optional `#d` / `#(d1, d2, d3)` (net, gate or assignment delay).
    pub(crate) fn delay3(&mut self) -> PResult<Option<DelayId>> {
        if !self.at_p(P::Hash) {
            return Ok(None);
        }
        let start = self.bump().site;
        let mark = self.mark();
        if self.eat_p(P::LParen) {
            loop {
                match self.expr() {
                    Ok(e) => self.push_scratch(e),
                    Err(e) => {
                        self.scratch.truncate(mark);
                        return Err(e);
                    }
                }
                if self.eat_p(P::Comma) {
                    continue;
                }
                if let Err(e) = self.expect_p(P::RParen) {
                    self.scratch.truncate(mark);
                    return Err(e);
                }
                break;
            }
        } else {
            match self.delay_value() {
                Ok(e) => self.push_scratch(e),
                Err(e) => {
                    self.scratch.truncate(mark);
                    return Err(e);
                }
            }
        }
        if self.scratch.len() - mark > 3 {
            self.scratch.truncate(mark);
            let span = self.span_from(start);
            self.error_span(span, code::SYNTAX, "a delay has at most three values");
            return Err(Recover);
        }
        let values = self.finish_list(mark);
        let span = self.span_from(start);
        Ok(Some(self.ast.delays.push(Delay { values, span })))
    }

    /// Timing control `#d`, `@*`, `@(…)`, `@name` (1364-2005 §9.7).
    pub(crate) fn timing_control(&mut self) -> PResult<TimingId> {
        let start = self.here();
        let kind = if self.eat_p(P::Hash) {
            TimingKind::Delay(self.delay_value()?)
        } else if self.eat_kw(Kw::Repeat) {
            self.expect_p(P::LParen)?;
            let count = self.expr()?;
            self.expect_p(P::RParen)?;
            let t = self.timing_control()?;
            if let TimingKind::Event(events) = self.ast.timings[t].kind {
                TimingKind::Repeat { count, events }
            } else {
                let span = self.span_from(start);
                self.error_span(span, code::SYNTAX, "repeat needs an event control");
                return Err(Recover);
            }
        } else {
            self.expect_p(P::At)?;
            if self.eat_p(P::Star) {
                TimingKind::Star
            } else if self.at_p(P::LParen) && self.peek_at(1).is_p(P::Star) {
                self.bump();
                self.bump();
                self.expect_p(P::RParen)?;
                TimingKind::Star
            } else if self.eat_p(P::LParen) {
                let mark = self.mark();
                let r = (|| -> PResult<()> {
                    loop {
                        let e = self.event_expr()?;
                        self.push_scratch(e);
                        if self.eat_kw(Kw::Or) || self.eat_p(P::Comma) {
                            continue;
                        }
                        self.expect_p(P::RParen)?;
                        return Ok(());
                    }
                })();
                if let Err(e) = r {
                    self.scratch.truncate(mark);
                    return Err(e);
                }
                TimingKind::Event(self.finish_list(mark))
            } else {
                // `@name` / `@a.b`
                let s = self.here();
                let mut e = {
                    let n = self.ident()?;
                    self.mk_expr(ExprKind::Ident(n.name), n.span)
                };
                while self.at_p(P::Dot) && self.peek_at(1).kind == TokenKind::Ident {
                    self.bump();
                    let name = self.ident()?;
                    let span = self.span_from(s);
                    e = self.mk_expr(ExprKind::Member { base: e, name }, span);
                }
                let span = self.span_from(s);
                let ev = self.ast.events.push(EventExpr {
                    edge: Edge::Any,
                    expr: e,
                    iff: None,
                    span,
                });
                TimingKind::Event(self.ast.push_list(&[ev]))
            }
        };
        let span = self.span_from(start);
        Ok(self.ast.timings.push(Timing { kind, span }))
    }

    fn event_expr(&mut self) -> PResult<EventId> {
        let start = self.here();
        let edge = if self.eat_kw(Kw::Posedge) {
            Edge::Pos
        } else if self.eat_kw(Kw::Negedge) {
            Edge::Neg
        } else if self.eat_kw(Kw::Edge) {
            Edge::Both
        } else {
            Edge::Any
        };
        let expr = self.expr()?;
        let iff = if self.eat_kw(Kw::Iff) {
            Some(self.expr()?)
        } else {
            None
        };
        let span = self.span_from(start);
        Ok(self.ast.events.push(EventExpr {
            edge,
            expr,
            iff,
            span,
        }))
    }

    // -------------------------------------------------------- declarators

    /// `name [dims] [= expr] {, …}`; consumes the final `;` if `semi`.
    pub(crate) fn declarators(&mut self, semi: bool) -> PResult<List<DeclId>> {
        let mark = self.mark();
        let r = (|| -> PResult<()> {
            loop {
                let s = self.here();
                let name = self.ident()?;
                let dims = self.dims()?;
                let init = if self.eat_p(P::Eq) {
                    Some(self.expr()?)
                } else {
                    None
                };
                let span = self.span_from(s);
                let d = self.ast.decls.push(Declarator {
                    name,
                    dims,
                    init,
                    span,
                });
                self.push_scratch(d);
                if self.eat_p(P::Comma) {
                    continue;
                }
                if semi {
                    self.expect_p(P::Semi)?;
                }
                return Ok(());
            }
        })();
        if let Err(e) = r {
            self.scratch.truncate(mark);
            return Err(e);
        }
        Ok(self.finish_list(mark))
    }

    /// `true` if the current token starts a declaration (in a module, block
    /// or subroutine).
    pub(crate) fn at_declaration(&self) -> bool {
        match self.peek().kind {
            TokenKind::Kw(
                Kw::Input
                | Kw::Output
                | Kw::Inout
                | Kw::Parameter
                | Kw::Localparam
                | Kw::Specparam
                | Kw::Genvar
                | Kw::Typedef
                | Kw::Var
                | Kw::Automatic
                | Kw::Static
                | Kw::Const
                | Kw::Enum
                | Kw::Struct
                | Kw::Union,
            ) => true,
            TokenKind::Kw(k) => net_kind(k).is_some() || type_keyword(k).is_some(),
            TokenKind::Ident => self.at_named_type_decl() && !self.instance_follows(),
            _ => false,
        }
    }

    /// `Ident [#(…)] Ident [dims] (` : a module instantiation.
    pub(crate) fn instance_follows(&self) -> bool {
        if self.peek().kind != TokenKind::Ident {
            return false;
        }
        if self.peek_at(1).is_p(P::Hash) {
            return true;
        }
        if self.peek_at(1).kind != TokenKind::Ident {
            return false;
        }
        let mut k = 2;
        let mut depth = 0u32;
        loop {
            let t = self.peek_at(k);
            match t.kind {
                TokenKind::P(P::LBracket) => depth += 1,
                TokenKind::P(P::RBracket) if depth > 0 => depth -= 1,
                TokenKind::P(P::LParen) if depth == 0 => return true,
                TokenKind::Eof => return false,
                _ if depth == 0 => return false,
                _ => {}
            }
            k += 1;
            if k > 4096 {
                return false;
            }
        }
    }

    /// A declaration item (the current token satisfies
    /// [`Self::at_declaration`]); consumes the final `;`.
    pub(crate) fn declaration(&mut self) -> PResult<ItemKind> {
        let t = *self.peek();
        match t.kind {
            TokenKind::Kw(k) if port_dir(k).is_some() => {
                self.bump();
                let dir = port_dir(k).unwrap_or(PortDir::Input);
                let (net, var, ty) = self.port_kind_and_type(dir)?;
                let names = self.declarators(true)?;
                Ok(ItemKind::PortDecl(PortDecl {
                    dir,
                    net,
                    var: var.unwrap_or(false),
                    ty,
                    names,
                }))
            }
            TokenKind::Kw(k) if net_kind(k).is_some() => {
                self.bump();
                let kind = net_kind(k).unwrap_or(NetKind::Wire);
                self.skip_strength();
                while self.eat_kw(Kw::Vectored) || self.eat_kw(Kw::Scalared) {}
                let named = self.at_named_type_decl();
                let ty = self.data_type(true, named)?;
                let delay = self.delay3()?;
                let names = self.declarators(true)?;
                Ok(ItemKind::Decl(Decl {
                    kind: DeclKind::Net(kind),
                    ty,
                    names,
                    delay,
                }))
            }
            TokenKind::Kw(Kw::Parameter | Kw::Localparam | Kw::Specparam) => {
                self.bump();
                let kind = match t.kind {
                    TokenKind::Kw(Kw::Parameter) => DeclKind::Param,
                    TokenKind::Kw(Kw::Localparam) => DeclKind::Localparam,
                    _ => DeclKind::Specparam,
                };
                if self.at_ident_text("type") {
                    let here = self.here();
                    self.error_span(here, code::UNSUPPORTED, "type parameters are not supported");
                    return Err(Recover);
                }
                let named = self.at_named_type_decl();
                let ty = self.data_type(true, named)?;
                let names = self.declarators(true)?;
                Ok(ItemKind::Decl(Decl {
                    kind,
                    ty,
                    names,
                    delay: None,
                }))
            }
            TokenKind::Kw(Kw::Genvar) => {
                self.bump();
                let ty = self.data_type(true, false)?;
                let names = self.declarators(true)?;
                Ok(ItemKind::Decl(Decl {
                    kind: DeclKind::Genvar,
                    ty,
                    names,
                    delay: None,
                }))
            }
            TokenKind::Kw(Kw::Typedef) => {
                self.bump();
                let named = self.peek().kind == TokenKind::Ident;
                let ty = self.data_type(false, named)?;
                let name = self.ident()?;
                let dims = self.dims()?;
                self.expect_p(P::Semi)?;
                Ok(ItemKind::Typedef { ty, name, dims })
            }
            _ => {
                // Variables: [const] [automatic|static] [var] type names;
                while self.eat_kw(Kw::Const)
                    || self.eat_kw(Kw::Automatic)
                    || self.eat_kw(Kw::Static)
                {}
                let has_var = self.eat_kw(Kw::Var);
                let named = self.at_named_type_decl();
                let ty = self.data_type(has_var, named)?;
                let names = self.declarators(true)?;
                Ok(ItemKind::Decl(Decl {
                    kind: DeclKind::Var,
                    ty,
                    names,
                    delay: None,
                }))
            }
        }
    }

    /// `true` if the current token is the identifier `s`.
    pub(crate) fn at_ident_text(&self, s: &str) -> bool {
        let t = self.peek();
        t.kind == TokenKind::Ident && self.ast.names.resolve(t.text) == s
    }

    /// After a direction: `[net_type | var] [data type | implicit]`.
    /// Returns `(net, var, type)`; `var` is `None` when neither a net type,
    /// `var` nor an explicit data type was given.
    fn port_kind_and_type(
        &mut self,
        dir: PortDir,
    ) -> PResult<(Option<NetKind>, Option<bool>, TypeId)> {
        let net = match self.peek().kind {
            TokenKind::Kw(k) => net_kind(k).inspect(|_| {
                self.bump();
            }),
            _ => None,
        };
        let has_var = net.is_none() && self.eat_kw(Kw::Var);
        let named = self.at_named_type_decl();
        let explicit = named || self.at_type_keyword();
        let ty = self.data_type(true, named)?;
        // 1800-2017 §23.2.2.3: outputs with a data type and no net type are
        // variables; inputs and inouts are nets unless `var` is given.
        let var = if net.is_some() {
            Some(false)
        } else if has_var {
            Some(true)
        } else if explicit {
            Some(dir == PortDir::Output || self.ast.types[ty].kind == TypeKind::Reg)
        } else {
            None
        };
        Ok((net, var, ty))
    }

    // ------------------------------------------------------------ headers

    /// `#( parameter … )` of a module header: returns [`ItemKind::Decl`]
    /// items (1364-2005 §12.2, 1800-2017 A.1.3).
    pub(crate) fn param_port_list(&mut self) -> PResult<List<ItemId>> {
        self.expect_p(P::Hash)?;
        self.expect_p(P::LParen)?;
        let mark = self.mark();
        if self.eat_p(P::RParen) {
            return Ok(List::EMPTY);
        }
        let r = (|| -> PResult<()> {
            let mut kind = DeclKind::Param;
            let mut group: Option<(usize, TypeId, Span, List<AttrId>)> = None;
            loop {
                let attrs = self.attributes()?;
                let start = self.here();
                let kw = if self.eat_kw(Kw::Parameter) {
                    Some(DeclKind::Param)
                } else if self.eat_kw(Kw::Localparam) {
                    Some(DeclKind::Localparam)
                } else {
                    None
                };
                if self.at_ident_text("type") {
                    let here = self.here();
                    self.error_span(here, code::UNSUPPORTED, "type parameters are not supported");
                    return Err(Recover);
                }
                let new_type = kw.is_some()
                    || group.is_none()
                    || self.at_type_keyword()
                    || self.at_kw(Kw::Signed)
                    || self.at_kw(Kw::Unsigned)
                    || self.at_p(P::LBracket)
                    || self.at_named_type_decl();
                if new_type {
                    if let Some((gmark, ty, gstart, gattrs)) = group.take() {
                        let names = self.finish_list(gmark);
                        let span = self.span_from(gstart);
                        self.close_param_group(kind, ty, names, gattrs, span);
                    }
                    if let Some(k) = kw {
                        kind = k;
                    }
                    let named = self.at_named_type_decl();
                    let ty = self.data_type(true, named)?;
                    group = Some((self.mark(), ty, start, attrs));
                }
                let s = self.here();
                let name = self.ident()?;
                let dims = self.dims()?;
                let init = if self.eat_p(P::Eq) {
                    Some(self.expr()?)
                } else {
                    None
                };
                let span = self.span_from(s);
                let d = self.ast.decls.push(Declarator {
                    name,
                    dims,
                    init,
                    span,
                });
                self.push_scratch(d);
                if self.eat_p(P::Comma) {
                    continue;
                }
                self.expect_p(P::RParen)?;
                if let Some((gmark, ty, gstart, gattrs)) = group.take() {
                    let names = self.finish_list(gmark);
                    let span = self.span_from(gstart);
                    self.close_param_group(kind, ty, names, gattrs, span);
                }
                return Ok(());
            }
        })();
        if let Err(e) = r {
            self.scratch.truncate(mark);
            return Err(e);
        }
        Ok(self.finish_list(mark))
    }

    fn close_param_group(
        &mut self,
        kind: DeclKind,
        ty: TypeId,
        names: List<DeclId>,
        attrs: List<AttrId>,
        span: Span,
    ) {
        let item = self.ast.items.push(crate::ast::Item {
            kind: ItemKind::Decl(Decl {
                kind,
                ty,
                names,
                delay: None,
            }),
            attrs,
            span,
        });
        self.push_scratch(item);
    }

    /// `( ports )` of a module, function or task header. Returns the ports
    /// and whether they are ANSI style. `default_dir` is the direction of
    /// an ANSI port list whose first port has none (inout for modules,
    /// input for subroutines).
    pub(crate) fn port_list(&mut self, default_dir: PortDir) -> PResult<(List<PortId>, bool)> {
        self.expect_p(P::LParen)?;
        if self.eat_p(P::RParen) {
            return Ok((List::EMPTY, true));
        }
        // Look past attributes to classify.
        let mut k = 0;
        while self.peek_at(k).is_p(P::AttrOpen) {
            while !self.peek_at(k).is_p(P::AttrClose) && self.peek_at(k).kind != TokenKind::Eof {
                k += 1;
            }
            k += 1;
        }
        let first = self.peek_at(k);
        let ansi = match first.kind {
            TokenKind::Kw(kw) => {
                port_dir(kw).is_some()
                    || net_kind(kw).is_some()
                    || type_keyword(kw).is_some()
                    || matches!(kw, Kw::Var | Kw::Enum | Kw::Signed | Kw::Unsigned)
            }
            TokenKind::Ident => self.peek_at(k + 1).kind == TokenKind::Ident,
            _ => false,
        };
        let mark = self.mark();
        let r = if ansi {
            self.ansi_ports(default_dir)
        } else {
            self.non_ansi_ports()
        };
        if let Err(e) = r {
            self.scratch.truncate(mark);
            return Err(e);
        }
        Ok((self.finish_list(mark), ansi))
    }

    fn ansi_ports(&mut self, default_dir: PortDir) -> PResult<()> {
        let mut prev: Option<(PortDir, Option<NetKind>, bool, TypeId)> = None;
        loop {
            let attrs = self.attributes()?;
            let start = self.here();
            let dir = match self.peek().kind {
                TokenKind::Kw(k) => port_dir(k).inspect(|_| {
                    self.bump();
                }),
                _ => None,
            };
            let bare =
                dir.is_none() && self.peek().kind == TokenKind::Ident && !self.at_named_type_decl();
            let (dir, net, var, ty) = if bare && let Some(p) = prev {
                p
            } else {
                let d = dir.or(prev.map(|p| p.0)).unwrap_or(default_dir);
                let (net, var, ty) = self.port_kind_and_type(d)?;
                (d, net, var.unwrap_or(false), ty)
            };
            let name = self.ident()?;
            let dims = self.dims()?;
            let default = if self.eat_p(P::Eq) {
                Some(self.expr()?)
            } else {
                None
            };
            let span = self.span_from(start);
            let p = self.ast.ports.push(Port {
                dir: Some(dir),
                net,
                var,
                ty,
                name: Some(name),
                dims,
                default,
                expr: None,
                attrs,
                span,
            });
            self.push_scratch(p);
            prev = Some((dir, net, var, ty));
            if self.eat_p(P::Comma) {
                continue;
            }
            self.expect_p(P::RParen)?;
            return Ok(());
        }
    }

    fn non_ansi_ports(&mut self) -> PResult<()> {
        loop {
            let attrs = self.attributes()?;
            let start = self.here();
            let (name, expr) = if self.at_p(P::Comma) || self.at_p(P::RParen) {
                (None, None)
            } else if self.eat_p(P::Dot) {
                let name = self.ident()?;
                self.expect_p(P::LParen)?;
                let e = if self.at_p(P::RParen) {
                    None
                } else {
                    Some(self.expr()?)
                };
                self.expect_p(P::RParen)?;
                (Some(name), e)
            } else if self.peek().kind == TokenKind::Ident
                && (self.peek_at(1).is_p(P::Comma) || self.peek_at(1).is_p(P::RParen))
            {
                (Some(self.ident()?), None)
            } else {
                (None, Some(self.expr()?))
            };
            let span = self.span_from(start);
            let p = self.ast.ports.push(Port {
                dir: None,
                net: None,
                var: false,
                ty: TypeId::INVALID,
                name,
                dims: List::EMPTY,
                default: None,
                expr,
                attrs,
                span,
            });
            self.push_scratch(p);
            if self.eat_p(P::Comma) {
                continue;
            }
            self.expect_p(P::RParen)?;
            return Ok(());
        }
    }

    /// Identifier as an expression (helper).
    pub(crate) fn ident_expr(&mut self, n: Ident) -> ExprId {
        self.mk_expr(ExprKind::Ident(n.name), n.span)
    }
}
