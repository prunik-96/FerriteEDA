//! Expressions (1364-2005 §5, A.8; 1800-2017 §11).
//!
//! Operator-precedence parsing with an explicit frame stack (no recursion):
//! operator frames (`Unary`, `Binary`, `Colon`) are reduced by
//! precedence (1364-2005 Table 5-4: unary > `**` > `* / %` > `+ -` >
//! shifts > relational > equality > `&` > `^ ~^` > `|` > `&&` > `||` >
//! `?:`; binary operators left-associative, `?:` right-associative);
//! bracket frames (parentheses, concatenation, replication, calls,
//! selects, casts, the `?` of a conditional) collect operands until their
//! closing token. O(tokens) time, O(nesting) heap memory.

use super::{PResult, Parser, Recover};
use crate::ast::{
    Base, BinaryOp, CastTarget, DataType, Expr, ExprId, ExprKind, Ident, List, Number, SliceKind,
    TypeKind, UnaryOp,
};
use crate::diag::code;
use crate::token::{Kw, P, TokenKind};
use eda_core::{Span, Symbol};

#[derive(Copy, Clone, Debug)]
pub(crate) enum Callee {
    User(ExprId),
    Sys(Symbol),
}

#[derive(Copy, Clone, Debug)]
pub(crate) enum EFrame {
    Unary {
        op: UnaryOp,
        start: Span,
    },
    Binary {
        op: BinaryOp,
    },
    /// Else part of `cond ? then : else` pending.
    Colon {
        cond: ExprId,
        then_e: ExprId,
    },
    /// `cond ?` seen, waiting for `:`.
    Question {
        cond: ExprId,
        start: Span,
    },
    Paren {
        start: Span,
        mtm: [ExprId; 2],
        n: u8,
    },
    Concat {
        start: Span,
        base: u32,
    },
    Replicate {
        start: Span,
        count: ExprId,
    },
    Call {
        start: Span,
        callee: Callee,
        base: u32,
    },
    Index {
        start: Span,
        base_e: ExprId,
        kind: Option<SliceKind>,
        left: ExprId,
    },
    Cast {
        start: Span,
        target: CastTarget,
    },
}

impl EFrame {
    fn is_operator(self) -> bool {
        matches!(
            self,
            Self::Unary { .. } | Self::Binary { .. } | Self::Colon { .. }
        )
    }

    fn closer(self) -> &'static str {
        match self {
            Self::Question { .. } => "`:`",
            Self::Paren { .. } | Self::Call { .. } | Self::Cast { .. } => "`)`",
            Self::Concat { .. } | Self::Replicate { .. } => "`}`",
            Self::Index { .. } => "`]`",
            _ => "an operand",
        }
    }

    fn start(self) -> Option<Span> {
        match self {
            Self::Question { start, .. }
            | Self::Paren { start, .. }
            | Self::Concat { start, .. }
            | Self::Replicate { start, .. }
            | Self::Call { start, .. }
            | Self::Index { start, .. }
            | Self::Cast { start, .. } => Some(start),
            _ => None,
        }
    }
}

fn unary_op(p: P) -> Option<UnaryOp> {
    Some(match p {
        P::Plus => UnaryOp::Plus,
        P::Minus => UnaryOp::Minus,
        P::Bang => UnaryOp::LogNot,
        P::Tilde => UnaryOp::BitNot,
        P::Amp => UnaryOp::RedAnd,
        P::TildeAmp => UnaryOp::RedNand,
        P::Pipe => UnaryOp::RedOr,
        P::TildePipe => UnaryOp::RedNor,
        P::Caret => UnaryOp::RedXor,
        P::TildeCaret | P::CaretTilde => UnaryOp::RedXnor,
        _ => return None,
    })
}

fn binary_op(p: P) -> Option<BinaryOp> {
    Some(match p {
        P::Power => BinaryOp::Pow,
        P::Star => BinaryOp::Mul,
        P::Slash => BinaryOp::Div,
        P::Percent => BinaryOp::Mod,
        P::Plus => BinaryOp::Add,
        P::Minus => BinaryOp::Sub,
        P::Shl => BinaryOp::Shl,
        P::Shr => BinaryOp::Shr,
        P::AShl => BinaryOp::AShl,
        P::AShr => BinaryOp::AShr,
        P::Lt => BinaryOp::Lt,
        P::Le => BinaryOp::Le,
        P::Gt => BinaryOp::Gt,
        P::Ge => BinaryOp::Ge,
        P::EqEq => BinaryOp::Eq,
        P::NotEq => BinaryOp::Ne,
        P::CaseEq => BinaryOp::CaseEq,
        P::CaseNotEq => BinaryOp::CaseNe,
        P::WildEq => BinaryOp::WildEq,
        P::WildNotEq => BinaryOp::WildNe,
        P::Amp => BinaryOp::BitAnd,
        P::Caret => BinaryOp::BitXor,
        P::TildeCaret | P::CaretTilde => BinaryOp::BitXnor,
        P::Pipe => BinaryOp::BitOr,
        P::AndAnd => BinaryOp::LogAnd,
        P::OrOr => BinaryOp::LogOr,
        _ => return None,
    })
}

/// Built-in type keyword usable as a cast target.
pub(crate) fn type_keyword(kw: Kw) -> Option<TypeKind> {
    Some(match kw {
        Kw::Reg => TypeKind::Reg,
        Kw::Logic => TypeKind::Logic,
        Kw::Bit => TypeKind::Bit,
        Kw::Integer => TypeKind::Integer,
        Kw::Int => TypeKind::Int,
        Kw::Shortint => TypeKind::Shortint,
        Kw::Longint => TypeKind::Longint,
        Kw::Byte => TypeKind::Byte,
        Kw::Time => TypeKind::Time,
        Kw::Real => TypeKind::Real,
        Kw::Shortreal => TypeKind::Shortreal,
        Kw::Realtime => TypeKind::Realtime,
        Kw::String => TypeKind::String,
        Kw::Event => TypeKind::Event,
        _ => return None,
    })
}

impl Parser<'_> {
    pub(crate) fn mk_expr(&mut self, kind: ExprKind, span: Span) -> ExprId {
        self.ast.exprs.push(Expr { kind, span })
    }

    fn espan(&self, e: ExprId) -> Span {
        self.ast.exprs.get(e).map_or(self.here(), |x| x.span)
    }

    /// Parses an expression.
    pub(crate) fn expr(&mut self) -> PResult<ExprId> {
        self.expr_opts(false)
    }

    /// Parses an expression; with `stop_at_le`, a `<=` outside brackets
    /// ends it (left-hand side of a non-blocking assignment).
    pub(crate) fn expr_opts(&mut self, stop_at_le: bool) -> PResult<ExprId> {
        let fbase = self.eframes.len();
        let obase = self.operands.len();
        let r = self.expr_inner(stop_at_le, fbase, obase);
        self.eframes.truncate(fbase);
        self.operands.truncate(obase);
        r
    }

    fn pop_operand(&mut self, obase: usize) -> PResult<ExprId> {
        if self.operands.len() > obase
            && let Some(e) = self.operands.pop()
        {
            return Ok(e);
        }
        let here = self.here();
        self.error_span(here, code::SYNTAX, "malformed expression");
        Err(Recover)
    }

    fn apply(&mut self, f: EFrame, obase: usize) -> PResult<()> {
        let e = match f {
            EFrame::Unary { op, start } => {
                let operand = self.pop_operand(obase)?;
                let span = start.join(self.espan(operand));
                self.mk_expr(ExprKind::Unary { op, operand }, span)
            }
            EFrame::Binary { op } => {
                let rhs = self.pop_operand(obase)?;
                let lhs = self.pop_operand(obase)?;
                let span = self.espan(lhs).join(self.espan(rhs));
                self.mk_expr(ExprKind::Binary { op, lhs, rhs }, span)
            }
            EFrame::Colon { cond, then_e } => {
                let else_e = self.pop_operand(obase)?;
                let span = self.espan(cond).join(self.espan(else_e));
                self.mk_expr(
                    ExprKind::Cond {
                        cond,
                        then_e,
                        else_e,
                    },
                    span,
                )
            }
            _ => return Ok(()),
        };
        self.operands.push(e);
        Ok(())
    }

    fn reduce_ops(&mut self, fbase: usize, obase: usize, min_prec: u8) -> PResult<()> {
        while self.eframes.len() > fbase {
            let top = self.eframes[self.eframes.len() - 1];
            let go = match top {
                EFrame::Unary { .. } => true,
                EFrame::Binary { op } => op.precedence() >= min_prec,
                EFrame::Colon { .. } => min_prec == 0,
                _ => false,
            };
            if !go {
                break;
            }
            self.eframes.pop();
            self.apply(top, obase)?;
        }
        Ok(())
    }

    /// Innermost bracket frame above `fbase` (after reducing operators).
    fn bracket(&self, fbase: usize) -> Option<EFrame> {
        self.eframes[fbase..]
            .last()
            .copied()
            .filter(|f| !f.is_operator())
    }

    fn depth(&self, fbase: usize) -> usize {
        self.eframes[fbase..]
            .iter()
            .filter(|f| !f.is_operator())
            .count()
    }

    #[allow(clippy::too_many_lines)]
    fn expr_inner(&mut self, stop_at_le: bool, fbase: usize, obase: usize) -> PResult<ExprId> {
        let mut expect_operand = true;
        let mut callable = false;
        loop {
            let t = *self.peek();
            if expect_operand {
                callable = false;
                match t.kind {
                    TokenKind::P(p) if unary_op(p).is_some() => {
                        self.bump();
                        if let Some(op) = unary_op(p) {
                            self.eframes.push(EFrame::Unary { op, start: t.site });
                        }
                    }
                    TokenKind::P(P::LParen) => {
                        self.bump();
                        self.eframes.push(EFrame::Paren {
                            start: t.site,
                            mtm: [ExprId::INVALID; 2],
                            n: 0,
                        });
                    }
                    TokenKind::P(P::AttrOpen) => {
                        // Attributes on operators are accepted and dropped.
                        self.attributes()?;
                    }
                    TokenKind::P(P::LBrace) => {
                        self.bump();
                        if self.at_p(P::RBrace) {
                            let here = self.here();
                            self.error_span(here, code::SYNTAX, "empty concatenation");
                            return Err(Recover);
                        }
                        self.eframes.push(EFrame::Concat {
                            start: t.site,
                            base: self.operands.len() as u32,
                        });
                    }
                    TokenKind::P(P::Comma | P::RParen)
                        if matches!(self.bracket(fbase), Some(EFrame::Call { .. })) =>
                    {
                        let e = self.mk_expr(ExprKind::Empty, t.site);
                        self.operands.push(e);
                        expect_operand = false;
                    }
                    TokenKind::Number
                    | TokenKind::BasedNumber
                    | TokenKind::UnbasedUnsized
                    | TokenKind::Real
                    | TokenKind::Str => {
                        let e = self.literal()?;
                        self.operands.push(e);
                        expect_operand = false;
                    }
                    TokenKind::Ident => {
                        self.bump();
                        let e = self.mk_expr(ExprKind::Ident(t.text), t.site);
                        self.operands.push(e);
                        expect_operand = false;
                        callable = true;
                    }
                    TokenKind::SysIdent => {
                        self.bump();
                        if self.at_p(P::LParen) {
                            self.bump();
                            if self.at_p(P::RParen) {
                                self.bump();
                                let span = self.span_from(t.site);
                                let e = self.mk_expr(
                                    ExprKind::SysCall {
                                        name: t.text,
                                        args: List::EMPTY,
                                        parens: true,
                                    },
                                    span,
                                );
                                self.operands.push(e);
                                expect_operand = false;
                            } else {
                                self.eframes.push(EFrame::Call {
                                    start: t.site,
                                    callee: Callee::Sys(t.text),
                                    base: self.operands.len() as u32,
                                });
                            }
                        } else {
                            let e = self.mk_expr(
                                ExprKind::SysCall {
                                    name: t.text,
                                    args: List::EMPTY,
                                    parens: false,
                                },
                                t.site,
                            );
                            self.operands.push(e);
                            expect_operand = false;
                        }
                    }
                    TokenKind::Kw(kw)
                        if self.peek_at(1).is_p(P::Apostrophe)
                            && self.peek_at(2).is_p(P::LParen)
                            && (matches!(kw, Kw::Signed | Kw::Unsigned)
                                || type_keyword(kw).is_some()) =>
                    {
                        self.bump();
                        self.bump();
                        self.bump();
                        let target = match kw {
                            Kw::Signed => CastTarget::Signed,
                            Kw::Unsigned => CastTarget::Unsigned,
                            _ => {
                                let kind = type_keyword(kw).unwrap_or(TypeKind::Logic);
                                CastTarget::Type(self.ast.types.push(DataType {
                                    kind,
                                    signing: None,
                                    packed: List::EMPTY,
                                    span: t.site,
                                }))
                            }
                        };
                        self.eframes.push(EFrame::Cast {
                            start: t.site,
                            target,
                        });
                    }
                    TokenKind::P(P::Apostrophe) if self.peek_at(1).is_p(P::LBrace) => {
                        self.error_at(
                            &t,
                            code::UNSUPPORTED,
                            "assignment patterns '{...} are not supported",
                        );
                        return Err(Recover);
                    }
                    _ => {
                        let msg = format!("expected an expression, found {}", self.describe(&t));
                        self.error_at(&t, code::SYNTAX, msg);
                        return Err(Recover);
                    }
                }
                continue;
            }

            // ---- expecting an operator, postfix or closing token
            let was_callable = callable;
            callable = false;
            match t.kind {
                TokenKind::P(P::Le) if stop_at_le && self.depth(fbase) == 0 => break,
                TokenKind::P(p) if binary_op(p).is_some() => {
                    let Some(op) = binary_op(p) else { break };
                    self.reduce_ops(fbase, obase, op.precedence())?;
                    self.bump();
                    self.eframes.push(EFrame::Binary { op });
                    expect_operand = true;
                }
                TokenKind::P(P::Question) => {
                    self.reduce_ops(fbase, obase, 2)?;
                    self.bump();
                    let cond = self.pop_operand(obase)?;
                    let start = self.espan(cond);
                    self.eframes.push(EFrame::Question { cond, start });
                    expect_operand = true;
                }
                TokenKind::P(P::Colon) => {
                    self.reduce_ops(fbase, obase, 0)?;
                    match self.bracket(fbase) {
                        None => break,
                        Some(EFrame::Question { cond, .. }) => {
                            self.bump();
                            let then_e = self.pop_operand(obase)?;
                            self.eframes.pop();
                            self.eframes.push(EFrame::Colon { cond, then_e });
                        }
                        Some(EFrame::Index {
                            start,
                            base_e,
                            kind: None,
                            ..
                        }) => {
                            self.bump();
                            let left = self.pop_operand(obase)?;
                            self.eframes.pop();
                            self.eframes.push(EFrame::Index {
                                start,
                                base_e,
                                kind: Some(SliceKind::Range),
                                left,
                            });
                        }
                        Some(EFrame::Paren { start, mut mtm, n }) if n < 2 => {
                            self.bump();
                            mtm[n as usize] = self.pop_operand(obase)?;
                            self.eframes.pop();
                            self.eframes.push(EFrame::Paren {
                                start,
                                mtm,
                                n: n + 1,
                            });
                        }
                        Some(f) => {
                            let msg = format!("expected {}, found `:`", f.closer());
                            self.error_at(&t, code::SYNTAX, msg);
                            return Err(Recover);
                        }
                    }
                    expect_operand = true;
                }
                TokenKind::P(pp @ (P::PlusColon | P::MinusColon)) => {
                    self.reduce_ops(fbase, obase, 0)?;
                    match self.bracket(fbase) {
                        None => break,
                        Some(EFrame::Index {
                            start,
                            base_e,
                            kind: None,
                            ..
                        }) => {
                            self.bump();
                            let left = self.pop_operand(obase)?;
                            self.eframes.pop();
                            let kind = if pp == P::PlusColon {
                                SliceKind::PlusUp
                            } else {
                                SliceKind::MinusDown
                            };
                            self.eframes.push(EFrame::Index {
                                start,
                                base_e,
                                kind: Some(kind),
                                left,
                            });
                            expect_operand = true;
                        }
                        Some(_) => {
                            let msg = format!("unexpected `{}`", pp.as_str());
                            self.error_at(&t, code::SYNTAX, msg);
                            return Err(Recover);
                        }
                    }
                }
                TokenKind::P(P::LBracket) => {
                    self.bump();
                    let base_e = self.pop_operand(obase)?;
                    let start = self.espan(base_e);
                    self.eframes.push(EFrame::Index {
                        start,
                        base_e,
                        kind: None,
                        left: ExprId::INVALID,
                    });
                    expect_operand = true;
                }
                TokenKind::P(P::Dot) if self.peek_at(1).kind == TokenKind::Ident => {
                    self.bump();
                    let n = self.bump();
                    let base = self.pop_operand(obase)?;
                    let span = self.espan(base).join(n.site);
                    let e = self.mk_expr(
                        ExprKind::Member {
                            base,
                            name: Ident {
                                name: n.text,
                                span: n.site,
                            },
                        },
                        span,
                    );
                    self.operands.push(e);
                    callable = true;
                }
                TokenKind::P(P::LParen) if was_callable => {
                    self.bump();
                    let callee = self.pop_operand(obase)?;
                    let start = self.espan(callee);
                    if self.at_p(P::RParen) {
                        self.bump();
                        let span = self.span_from(start);
                        let e = self.mk_expr(
                            ExprKind::Call {
                                callee,
                                args: List::EMPTY,
                            },
                            span,
                        );
                        self.operands.push(e);
                    } else {
                        self.eframes.push(EFrame::Call {
                            start,
                            callee: Callee::User(callee),
                            base: self.operands.len() as u32,
                        });
                        expect_operand = true;
                    }
                }
                TokenKind::P(P::Apostrophe) if self.peek_at(1).is_p(P::LParen) => {
                    self.bump();
                    self.bump();
                    let size = self.pop_operand(obase)?;
                    let start = self.espan(size);
                    self.eframes.push(EFrame::Cast {
                        start,
                        target: CastTarget::Expr(size),
                    });
                    expect_operand = true;
                }
                TokenKind::P(P::Comma) => {
                    self.reduce_ops(fbase, obase, 0)?;
                    match self.bracket(fbase) {
                        None => break,
                        Some(EFrame::Call { .. } | EFrame::Concat { .. }) => {
                            self.bump();
                            expect_operand = true;
                        }
                        Some(f) => {
                            let msg = format!("expected {}, found `,`", f.closer());
                            self.error_at(&t, code::SYNTAX, msg);
                            return Err(Recover);
                        }
                    }
                }
                TokenKind::P(P::RParen) => {
                    self.reduce_ops(fbase, obase, 0)?;
                    match self.bracket(fbase) {
                        None => break,
                        Some(EFrame::Paren { start, mtm, n }) => {
                            self.bump();
                            self.eframes.pop();
                            let last = self.pop_operand(obase)?;
                            let e = match n {
                                0 => last,
                                2 => {
                                    let span = self.span_from(start);
                                    self.mk_expr(
                                        ExprKind::MinTypMax {
                                            min: mtm[0],
                                            typ: mtm[1],
                                            max: last,
                                        },
                                        span,
                                    )
                                }
                                _ => {
                                    self.error_at(&t, code::SYNTAX, "expected `min:typ:max`");
                                    return Err(Recover);
                                }
                            };
                            self.operands.push(e);
                        }
                        Some(EFrame::Call {
                            start,
                            callee,
                            base,
                        }) => {
                            self.bump();
                            self.eframes.pop();
                            let base = (base as usize).clamp(obase, self.operands.len());
                            let args: Vec<ExprId> = self.operands.drain(base..).collect();
                            let args = self.ast.push_list(&args);
                            let span = self.span_from(start);
                            let kind = match callee {
                                Callee::User(callee) => ExprKind::Call { callee, args },
                                Callee::Sys(name) => ExprKind::SysCall {
                                    name,
                                    args,
                                    parens: true,
                                },
                            };
                            let e = self.mk_expr(kind, span);
                            self.operands.push(e);
                        }
                        Some(EFrame::Cast { start, target }) => {
                            self.bump();
                            self.eframes.pop();
                            let expr = self.pop_operand(obase)?;
                            let span = self.span_from(start);
                            let e = self.mk_expr(ExprKind::Cast { target, expr }, span);
                            self.operands.push(e);
                        }
                        Some(f) => {
                            let msg = format!("expected {}, found `)`", f.closer());
                            self.error_at(&t, code::SYNTAX, msg);
                            return Err(Recover);
                        }
                    }
                }
                TokenKind::P(P::RBrace) => {
                    self.reduce_ops(fbase, obase, 0)?;
                    match self.bracket(fbase) {
                        None => break,
                        Some(EFrame::Concat { start, base }) => {
                            self.bump();
                            self.eframes.pop();
                            let base = (base as usize).clamp(obase, self.operands.len());
                            let items: Vec<ExprId> = self.operands.drain(base..).collect();
                            let items = self.ast.push_list(&items);
                            let span = self.span_from(start);
                            let e = self.mk_expr(ExprKind::Concat(items), span);
                            self.operands.push(e);
                        }
                        Some(EFrame::Replicate { start, count }) => {
                            self.bump();
                            self.eframes.pop();
                            let value = self.pop_operand(obase)?;
                            let span = self.span_from(start);
                            let e = self.mk_expr(ExprKind::Replicate { count, value }, span);
                            self.operands.push(e);
                        }
                        Some(f) => {
                            let msg = format!("expected {}, found `}}`", f.closer());
                            self.error_at(&t, code::SYNTAX, msg);
                            return Err(Recover);
                        }
                    }
                }
                TokenKind::P(P::RBracket) => {
                    self.reduce_ops(fbase, obase, 0)?;
                    match self.bracket(fbase) {
                        None => break,
                        Some(EFrame::Index {
                            start,
                            base_e,
                            kind,
                            left,
                        }) => {
                            self.bump();
                            self.eframes.pop();
                            let last = self.pop_operand(obase)?;
                            let span = self.span_from(start);
                            let k = match kind {
                                None => ExprKind::Index {
                                    base: base_e,
                                    index: last,
                                },
                                Some(kind) => ExprKind::Slice {
                                    base: base_e,
                                    kind,
                                    left,
                                    right: last,
                                },
                            };
                            let e = self.mk_expr(k, span);
                            self.operands.push(e);
                            callable = false;
                        }
                        Some(f) => {
                            let msg = format!("expected {}, found `]`", f.closer());
                            self.error_at(&t, code::SYNTAX, msg);
                            return Err(Recover);
                        }
                    }
                }
                TokenKind::P(P::LBrace) => {
                    self.reduce_ops(fbase, obase, 0)?;
                    match self.bracket(fbase) {
                        Some(EFrame::Concat { start, base })
                            if self.operands.len() == base as usize + 1 =>
                        {
                            self.bump();
                            let count = self.pop_operand(obase)?;
                            self.eframes.pop();
                            self.eframes.push(EFrame::Replicate { start, count });
                            if self.at_p(P::RBrace) {
                                let here = self.here();
                                self.error_span(here, code::SYNTAX, "empty replication");
                                return Err(Recover);
                            }
                            self.eframes.push(EFrame::Concat {
                                start: t.site,
                                base: self.operands.len() as u32,
                            });
                            expect_operand = true;
                        }
                        None => break,
                        Some(_) => {
                            self.error_at(&t, code::SYNTAX, "unexpected `{`");
                            return Err(Recover);
                        }
                    }
                }
                _ => break,
            }
        }
        // End of expression: reduce operators; every bracket must be closed.
        self.reduce_ops(fbase, obase, 0)?;
        if let Some(f) = self.bracket(fbase) {
            let t = *self.peek();
            let msg = format!("expected {}, found {}", f.closer(), self.describe(&t));
            let mut d = eda_core::Diagnostic::error(msg)
                .with_code(code::SYNTAX)
                .with_primary(t.site, "");
            if let Some(s) = f.start() {
                d = d.with_secondary(s, "unclosed here");
            }
            self.push_diag(d);
            return Err(Recover);
        }
        let e = self.pop_operand(obase)?;
        if self.operands.len() != obase {
            let here = self.here();
            self.error_span(here, code::SYNTAX, "malformed expression");
            return Err(Recover);
        }
        Ok(e)
    }

    /// Parses a literal at the current token (sized numbers take two
    /// tokens).
    fn literal(&mut self) -> PResult<ExprId> {
        let t = self.bump();
        let text = self.ast.names.resolve(t.text).to_owned();
        let kind = match t.kind {
            TokenKind::Number if self.peek().kind == TokenKind::BasedNumber => {
                let b = self.bump();
                let size = self.literal_size(&text, t.site);
                let based = self.ast.names.resolve(b.text).to_owned();
                let span = t.site.join(b.site);
                let mut n = self.based(&based, span)?;
                n.size = size;
                ExprKind::Number(n)
            }
            TokenKind::Number => ExprKind::Number(Number {
                size: None,
                signed: true,
                base: Base::Decimal,
                based: false,
                digits: t.text,
            }),
            TokenKind::BasedNumber => ExprKind::Number(self.based(&text, t.site)?),
            TokenKind::UnbasedUnsized => {
                let c = text.as_bytes().get(1).copied().unwrap_or(b'0');
                ExprKind::UnbasedUnsized(c.to_ascii_lowercase())
            }
            TokenKind::Real => ExprKind::Real(t.text),
            _ => ExprKind::Str(t.text),
        };
        let span = self.span_from(t.site);
        Ok(self.mk_expr(kind, span))
    }

    fn literal_size(&mut self, text: &str, span: Span) -> Option<u32> {
        let digits: String = text.chars().filter(|&c| c != '_').collect();
        match digits.parse::<u64>() {
            Ok(v) if (1..=1 << 24).contains(&v) => Some(v as u32),
            _ => {
                self.error_span(
                    span,
                    code::LITERAL,
                    format!("literal size `{text}` must be between 1 and 16777216"),
                );
                None
            }
        }
    }

    /// `'[s]<base><digits>` → [`Number`] (size filled by the caller).
    fn based(&mut self, text: &str, span: Span) -> PResult<Number> {
        let b = text.as_bytes();
        let mut i = 1;
        let signed = matches!(b.get(i), Some(b's' | b'S'));
        if signed {
            i += 1;
        }
        let base = match b.get(i).map(u8::to_ascii_lowercase) {
            Some(b'b') => Base::Binary,
            Some(b'o') => Base::Octal,
            Some(b'd') => Base::Decimal,
            _ => Base::Hex,
        };
        let digits = text.get(i + 1..).unwrap_or("");
        let ok = |c: u8| -> bool {
            matches!(c, b'_' | b'x' | b'X' | b'z' | b'Z' | b'?')
                || match base {
                    Base::Binary => matches!(c, b'0' | b'1'),
                    Base::Octal => (b'0'..=b'7').contains(&c),
                    Base::Decimal => c.is_ascii_digit(),
                    Base::Hex => c.is_ascii_hexdigit(),
                }
        };
        let valid = !digits.is_empty()
            && digits.bytes().all(ok)
            && (base != Base::Decimal || {
                let core: Vec<u8> = digits.bytes().filter(|&c| c != b'_').collect();
                core.iter().all(u8::is_ascii_digit)
                    || (core.len() == 1 && matches!(core[0], b'x' | b'X' | b'z' | b'Z' | b'?'))
            });
        if !valid {
            self.error_span(
                span,
                code::LITERAL,
                format!("invalid digits `{digits}` for the base of `{text}`"),
            );
            return Err(Recover);
        }
        let digits = self.ast.names.0.intern(digits);
        Ok(Number {
            size: None,
            signed,
            base,
            based: true,
            digits,
        })
    }
}
