//! Statements (1364-2005 §9, A.6; 1800-2017 §12).
//!
//! A push-down automaton: a statement *head* either completes a statement
//! or pushes a frame that waits for a sub-statement (`begin`, `if`,
//! `case` items, loops, timing controls, `wait`, assertion actions); the
//! *reduce* loop hands each completed statement to the frame on top.
//! Nesting depth only grows the heap-allocated frame stack.

use super::{PResult, Parser, Recover, is_block_end};
use crate::ast::{
    AssertKind, AssignOp, AttrId, CaseItem, CaseKind, ExprId, ExprKind, Ident, Item, JoinKind,
    List, ProcAssignKind, Qualifier, Stmt, StmtId, StmtKind, TimingId,
};
use crate::diag::code;
use crate::token::{Kw, P, Token, TokenKind};
use eda_core::Span;

#[derive(Copy, Clone, Debug)]
enum LoopKind {
    For {
        init: List<StmtId>,
        cond: Option<ExprId>,
        step: List<StmtId>,
    },
    While(ExprId),
    Repeat(ExprId),
    Forever,
    DoWhile,
}

#[derive(Copy, Clone, Debug)]
enum SFrame {
    Block {
        start: Span,
        label: Option<Ident>,
        par: bool,
        mark: usize,
        attrs: List<AttrId>,
    },
    IfThen {
        start: Span,
        qualifier: Option<Qualifier>,
        cond: ExprId,
        attrs: List<AttrId>,
    },
    IfElse {
        start: Span,
        qualifier: Option<Qualifier>,
        cond: ExprId,
        then_s: StmtId,
        attrs: List<AttrId>,
    },
    Case {
        start: Span,
        qualifier: Option<Qualifier>,
        kind: CaseKind,
        expr: ExprId,
        mark: usize,
        attrs: List<AttrId>,
    },
    CaseItem {
        start: Span,
        labels: List<ExprId>,
    },
    Loop {
        start: Span,
        kind: LoopKind,
        attrs: List<AttrId>,
    },
    Timed {
        start: Span,
        timing: TimingId,
        attrs: List<AttrId>,
    },
    Wait {
        start: Span,
        cond: ExprId,
        attrs: List<AttrId>,
    },
    AssertPass {
        start: Span,
        kind: AssertKind,
        expr: ExprId,
        attrs: List<AttrId>,
    },
    AssertFail {
        start: Span,
        kind: AssertKind,
        expr: ExprId,
        pass: Option<StmtId>,
        attrs: List<AttrId>,
    },
}

enum Head {
    Done(StmtId),
    Pushed,
}

fn assign_op(p: P) -> Option<AssignOp> {
    Some(match p {
        P::PlusEq => AssignOp::Add,
        P::MinusEq => AssignOp::Sub,
        P::StarEq => AssignOp::Mul,
        P::SlashEq => AssignOp::Div,
        P::PercentEq => AssignOp::Mod,
        P::AmpEq => AssignOp::And,
        P::PipeEq => AssignOp::Or,
        P::CaretEq => AssignOp::Xor,
        P::ShlEq => AssignOp::Shl,
        P::ShrEq => AssignOp::Shr,
        P::AShlEq => AssignOp::AShl,
        P::AShrEq => AssignOp::AShr,
        _ => return None,
    })
}

/// Tokens at which statement-level recovery stops.
fn stmt_stop(t: &Token) -> bool {
    is_block_end(t)
        || matches!(
            t.kind,
            TokenKind::Kw(
                Kw::Always
                    | Kw::AlwaysComb
                    | Kw::AlwaysFf
                    | Kw::AlwaysLatch
                    | Kw::Initial
                    | Kw::Final
                    | Kw::Assign
                    | Kw::Module
            )
        )
}

impl Parser<'_> {
    fn mk_stmt(&mut self, kind: StmtKind, attrs: List<AttrId>, span: Span) -> StmtId {
        self.ast.stmts.push(Stmt { kind, attrs, span })
    }

    /// Parses one statement (with all nested statements). Never fails:
    /// errors are reported and replaced by null statements.
    pub(crate) fn statement(&mut self) -> StmtId {
        let mut frames: Vec<SFrame> = Vec::new();
        'outer: loop {
            let before = self.pos;
            let mut done = match self.stmt_head(&mut frames) {
                Ok(Head::Done(s)) => s,
                Ok(Head::Pushed) => continue 'outer,
                Err(Recover) => {
                    let start = self.here();
                    self.recover(stmt_stop);
                    if self.pos == before && !is_block_end(self.peek()) && !stmt_stop(self.peek()) {
                        self.bump();
                    }
                    self.mk_stmt(StmtKind::Null, List::EMPTY, start)
                }
            };
            loop {
                let Some(top) = frames.pop() else {
                    return done;
                };
                match top {
                    SFrame::Block {
                        start,
                        label,
                        par,
                        mark,
                        attrs,
                    } => {
                        self.push_scratch(done);
                        let t = *self.peek();
                        let closes = if par {
                            matches!(t.kind, TokenKind::Kw(Kw::Join | Kw::JoinAny | Kw::JoinNone))
                        } else {
                            t.is_kw(Kw::End)
                        };
                        if closes {
                            done = self.close_block(start, label, par, mark, attrs, true);
                        } else if is_block_end(&t) || t.is_kw(Kw::Module) {
                            let want = if par { "`join`" } else { "`end`" };
                            let msg = format!("expected {want}, found {}", self.describe(&t));
                            let mut d = eda_core::Diagnostic::error(msg)
                                .with_code(code::SYNTAX)
                                .with_primary(t.site, "");
                            d = d.with_secondary(start, "block starts here");
                            self.push_diag(d);
                            done = self.close_block(start, label, par, mark, attrs, false);
                        } else {
                            frames.push(SFrame::Block {
                                start,
                                label,
                                par,
                                mark,
                                attrs,
                            });
                            continue 'outer;
                        }
                    }
                    SFrame::IfThen {
                        start,
                        qualifier,
                        cond,
                        attrs,
                    } => {
                        if self.eat_kw(Kw::Else) {
                            frames.push(SFrame::IfElse {
                                start,
                                qualifier,
                                cond,
                                then_s: done,
                                attrs,
                            });
                            continue 'outer;
                        }
                        let span = self.span_from(start);
                        done = self.mk_stmt(
                            StmtKind::If {
                                qualifier,
                                cond,
                                then_s: done,
                                else_s: None,
                            },
                            attrs,
                            span,
                        );
                    }
                    SFrame::IfElse {
                        start,
                        qualifier,
                        cond,
                        then_s,
                        attrs,
                    } => {
                        let span = self.span_from(start);
                        done = self.mk_stmt(
                            StmtKind::If {
                                qualifier,
                                cond,
                                then_s,
                                else_s: Some(done),
                            },
                            attrs,
                            span,
                        );
                    }
                    SFrame::CaseItem { start, labels } => {
                        let span = self.span_from(start);
                        let ci = self.ast.case_items.push(CaseItem {
                            labels,
                            body: done,
                            span,
                        });
                        self.push_scratch(ci);
                        // The Case frame is below; continue there.
                        match frames.pop() {
                            Some(SFrame::Case {
                                start,
                                qualifier,
                                kind,
                                expr,
                                mark,
                                attrs,
                            }) => {
                                match self.case_continue(start, qualifier, kind, expr, mark, attrs)
                                {
                                    Some(item_start) => {
                                        frames.push(SFrame::Case {
                                            start,
                                            qualifier,
                                            kind,
                                            expr,
                                            mark,
                                            attrs,
                                        });
                                        let labels = self.case_labels();
                                        frames.push(SFrame::CaseItem {
                                            start: item_start,
                                            labels,
                                        });
                                        continue 'outer;
                                    }
                                    None => {
                                        done = self
                                            .close_case(start, qualifier, kind, expr, mark, attrs);
                                    }
                                }
                            }
                            other => {
                                // Unreachable by construction; keep the stack sane.
                                if let Some(f) = other {
                                    frames.push(f);
                                }
                            }
                        }
                    }
                    SFrame::Case { .. } => {
                        // A Case frame is only reduced through its CaseItem.
                        frames.push(top);
                        return done;
                    }
                    SFrame::Loop { start, kind, attrs } => {
                        let k = match kind {
                            LoopKind::For { init, cond, step } => StmtKind::For {
                                init,
                                cond,
                                step,
                                body: done,
                            },
                            LoopKind::While(cond) => StmtKind::While { cond, body: done },
                            LoopKind::Repeat(count) => StmtKind::Repeat { count, body: done },
                            LoopKind::Forever => StmtKind::Forever(done),
                            LoopKind::DoWhile => {
                                let cond = if let Ok(c) = self.do_while_tail() {
                                    c
                                } else {
                                    self.recover(stmt_stop);
                                    self.mk_expr(ExprKind::Empty, start)
                                };
                                StmtKind::DoWhile { body: done, cond }
                            }
                        };
                        let span = self.span_from(start);
                        done = self.mk_stmt(k, attrs, span);
                    }
                    SFrame::Timed {
                        start,
                        timing,
                        attrs,
                    } => {
                        let span = self.span_from(start);
                        done = self.mk_stmt(StmtKind::Timed { timing, body: done }, attrs, span);
                    }
                    SFrame::Wait { start, cond, attrs } => {
                        let span = self.span_from(start);
                        done = self.mk_stmt(StmtKind::Wait { cond, body: done }, attrs, span);
                    }
                    SFrame::AssertPass {
                        start,
                        kind,
                        expr,
                        attrs,
                    } => {
                        if self.eat_kw(Kw::Else) {
                            frames.push(SFrame::AssertFail {
                                start,
                                kind,
                                expr,
                                pass: Some(done),
                                attrs,
                            });
                            continue 'outer;
                        }
                        let span = self.span_from(start);
                        done = self.mk_stmt(
                            StmtKind::Assert {
                                kind,
                                expr,
                                pass: Some(done),
                                fail: None,
                            },
                            attrs,
                            span,
                        );
                    }
                    SFrame::AssertFail {
                        start,
                        kind,
                        expr,
                        pass,
                        attrs,
                    } => {
                        let span = self.span_from(start);
                        done = self.mk_stmt(
                            StmtKind::Assert {
                                kind,
                                expr,
                                pass,
                                fail: Some(done),
                            },
                            attrs,
                            span,
                        );
                    }
                }
            }
        }
    }

    fn close_block(
        &mut self,
        start: Span,
        label: Option<Ident>,
        par: bool,
        mark: usize,
        attrs: List<AttrId>,
        consume: bool,
    ) -> StmtId {
        let join = if consume {
            let t = self.bump();
            match t.kind {
                TokenKind::Kw(Kw::JoinAny) => Some(JoinKind::Any),
                TokenKind::Kw(Kw::JoinNone) => Some(JoinKind::None),
                _ => Some(JoinKind::All),
            }
        } else {
            Some(JoinKind::All)
        };
        if consume {
            self.end_label(label);
        }
        let stmts = self.finish_list(mark);
        let span = self.span_from(start);
        self.mk_stmt(
            StmtKind::Block {
                par: if par { join } else { None },
                label,
                stmts,
            },
            attrs,
            span,
        )
    }

    /// Optional `: label` after an `end*` keyword; checks it against the
    /// opening label.
    pub(crate) fn end_label(&mut self, open: Option<Ident>) -> Option<Ident> {
        if !(self.at_p(P::Colon) && self.peek_at(1).kind == TokenKind::Ident) {
            return None;
        }
        self.bump();
        let l = self.bump();
        let label = Ident {
            name: l.text,
            span: l.site,
        };
        match open {
            Some(o) if o.name == label.name => {}
            Some(o) => {
                let msg = format!(
                    "end label `{}` does not match `{}`",
                    self.ast.name(label.name),
                    self.ast.name(o.name)
                );
                let d = eda_core::Diagnostic::error(msg)
                    .with_code(code::LABEL)
                    .with_primary(label.span, "")
                    .with_secondary(o.span, "opened here");
                self.push_diag(d);
            }
            None => {
                let msg = format!(
                    "end label `{}` on an unlabelled block",
                    self.ast.name(label.name)
                );
                self.error_span(label.span, code::LABEL, msg);
            }
        }
        Some(label)
    }

    fn close_case(
        &mut self,
        start: Span,
        qualifier: Option<Qualifier>,
        kind: CaseKind,
        expr: ExprId,
        mark: usize,
        attrs: List<AttrId>,
    ) -> StmtId {
        let items = self.finish_list(mark);
        let span = self.span_from(start);
        self.mk_stmt(
            StmtKind::Case {
                qualifier,
                kind,
                expr,
                items,
            },
            attrs,
            span,
        )
    }

    /// After a case item: `None` if the case ends here (`endcase`
    /// consumed, or a block end reported), else the start of the next item.
    fn case_continue(
        &mut self,
        start: Span,
        _q: Option<Qualifier>,
        _k: CaseKind,
        _e: ExprId,
        _m: usize,
        _a: List<AttrId>,
    ) -> Option<Span> {
        let t = *self.peek();
        if t.is_kw(Kw::Endcase) {
            self.bump();
            return None;
        }
        if is_block_end(&t) || t.is_kw(Kw::Module) {
            let msg = format!("expected `endcase`, found {}", self.describe(&t));
            let d = eda_core::Diagnostic::error(msg)
                .with_code(code::SYNTAX)
                .with_primary(t.site, "")
                .with_secondary(start, "case starts here");
            self.push_diag(d);
            return None;
        }
        Some(t.site)
    }

    /// Case item labels up to and including `:`; `default [:]` gives an
    /// empty list. On error, recovers to the next `:` or `;`.
    fn case_labels(&mut self) -> List<ExprId> {
        if self.eat_kw(Kw::Default) {
            self.eat_p(P::Colon);
            return List::EMPTY;
        }
        let mark = self.mark();
        loop {
            if let Ok(e) = self.expr() {
                self.push_scratch(e);
            } else {
                {
                    // Skip to the item's colon (or give up at `;`).
                    while !self.at_eof()
                        && !self.at_p(P::Colon)
                        && !self.at_p(P::Semi)
                        && !is_block_end(self.peek())
                    {
                        self.bump();
                    }
                    self.eat_p(P::Colon);
                    return self.finish_list(mark);
                }
            }
            if self.eat_p(P::Comma) {
                continue;
            }
            if self.expect_p(P::Colon).is_err() {
                // Treat what follows as the item body.
                return self.finish_list(mark);
            }
            return self.finish_list(mark);
        }
    }

    fn do_while_tail(&mut self) -> PResult<ExprId> {
        self.expect_kw(Kw::While)?;
        self.expect_p(P::LParen)?;
        let c = self.expr()?;
        self.expect_p(P::RParen)?;
        self.expect_p(P::Semi)?;
        Ok(c)
    }

    fn paren_expr(&mut self) -> PResult<ExprId> {
        self.expect_p(P::LParen)?;
        let e = self.expr()?;
        self.expect_p(P::RParen)?;
        Ok(e)
    }

    #[allow(clippy::too_many_lines)]
    fn stmt_head(&mut self, frames: &mut Vec<SFrame>) -> PResult<Head> {
        let attrs = self.attributes()?;
        let t = *self.peek();
        let start = t.site;
        let qualifier = match t.kind {
            TokenKind::Kw(Kw::Unique) => Some(Qualifier::Unique),
            TokenKind::Kw(Kw::Unique0) => Some(Qualifier::Unique0),
            TokenKind::Kw(Kw::Priority) => Some(Qualifier::Priority),
            _ => None,
        };
        if qualifier.is_some() {
            self.bump();
            if !matches!(
                self.peek().kind,
                TokenKind::Kw(Kw::If | Kw::Case | Kw::Casex | Kw::Casez)
            ) {
                return self.error_expected("`if` or `case`");
            }
        }
        let t = *self.peek();
        match t.kind {
            TokenKind::P(P::Semi) => {
                self.bump();
                Ok(Head::Done(self.mk_stmt(StmtKind::Null, attrs, start)))
            }
            TokenKind::Kw(Kw::Begin | Kw::Fork) => {
                self.bump();
                let par = t.is_kw(Kw::Fork);
                let label = if self.at_p(P::Colon) {
                    self.bump();
                    Some(self.ident()?)
                } else {
                    None
                };
                let mark = self.mark();
                let empty_end = if par {
                    matches!(
                        self.peek().kind,
                        TokenKind::Kw(Kw::Join | Kw::JoinAny | Kw::JoinNone)
                    )
                } else {
                    self.at_kw(Kw::End)
                };
                if empty_end {
                    return Ok(Head::Done(
                        self.close_block(start, label, par, mark, attrs, true),
                    ));
                }
                frames.push(SFrame::Block {
                    start,
                    label,
                    par,
                    mark,
                    attrs,
                });
                Ok(Head::Pushed)
            }
            TokenKind::Kw(Kw::If) => {
                self.bump();
                let cond = self.paren_expr()?;
                frames.push(SFrame::IfThen {
                    start,
                    qualifier,
                    cond,
                    attrs,
                });
                Ok(Head::Pushed)
            }
            TokenKind::Kw(Kw::Case | Kw::Casex | Kw::Casez) => {
                self.bump();
                let kind = match t.kind {
                    TokenKind::Kw(Kw::Casex) => CaseKind::Casex,
                    TokenKind::Kw(Kw::Casez) => CaseKind::Casez,
                    _ => CaseKind::Case,
                };
                let expr = self.paren_expr()?;
                let mark = self.mark();
                if self.eat_kw(Kw::Endcase) {
                    return Ok(Head::Done(
                        self.close_case(start, qualifier, kind, expr, mark, attrs),
                    ));
                }
                frames.push(SFrame::Case {
                    start,
                    qualifier,
                    kind,
                    expr,
                    mark,
                    attrs,
                });
                let item_start = self.here();
                let labels = self.case_labels();
                frames.push(SFrame::CaseItem {
                    start: item_start,
                    labels,
                });
                Ok(Head::Pushed)
            }
            TokenKind::Kw(Kw::For) => {
                self.bump();
                let kind = self.for_header()?;
                frames.push(SFrame::Loop { start, kind, attrs });
                Ok(Head::Pushed)
            }
            TokenKind::Kw(Kw::While | Kw::Repeat) => {
                self.bump();
                let e = self.paren_expr()?;
                let kind = if t.is_kw(Kw::While) {
                    LoopKind::While(e)
                } else {
                    LoopKind::Repeat(e)
                };
                frames.push(SFrame::Loop { start, kind, attrs });
                Ok(Head::Pushed)
            }
            TokenKind::Kw(Kw::Forever | Kw::Do) => {
                self.bump();
                let kind = if t.is_kw(Kw::Do) {
                    LoopKind::DoWhile
                } else {
                    LoopKind::Forever
                };
                frames.push(SFrame::Loop { start, kind, attrs });
                Ok(Head::Pushed)
            }
            TokenKind::P(P::At | P::Hash) => {
                let timing = self.timing_control()?;
                frames.push(SFrame::Timed {
                    start,
                    timing,
                    attrs,
                });
                Ok(Head::Pushed)
            }
            TokenKind::Kw(Kw::Wait) => {
                self.bump();
                if self.eat_kw(Kw::Fork) {
                    self.expect_p(P::Semi)?;
                    let span = self.span_from(start);
                    self.warn_span(span, code::SKIPPED, "`wait fork` is ignored");
                    return Ok(Head::Done(self.mk_stmt(StmtKind::Null, attrs, span)));
                }
                let cond = self.paren_expr()?;
                frames.push(SFrame::Wait { start, cond, attrs });
                Ok(Head::Pushed)
            }
            TokenKind::P(P::Arrow) => {
                self.bump();
                let e = self.expr()?;
                self.expect_p(P::Semi)?;
                let span = self.span_from(start);
                Ok(Head::Done(self.mk_stmt(StmtKind::Trigger(e), attrs, span)))
            }
            TokenKind::Kw(Kw::Disable) => {
                self.bump();
                let e = self.expr()?;
                self.expect_p(P::Semi)?;
                let span = self.span_from(start);
                Ok(Head::Done(self.mk_stmt(StmtKind::Disable(e), attrs, span)))
            }
            TokenKind::Kw(Kw::Return) => {
                self.bump();
                let e = if self.at_p(P::Semi) {
                    None
                } else {
                    Some(self.expr()?)
                };
                self.expect_p(P::Semi)?;
                let span = self.span_from(start);
                Ok(Head::Done(self.mk_stmt(StmtKind::Return(e), attrs, span)))
            }
            TokenKind::Kw(Kw::Break | Kw::Continue) => {
                self.bump();
                self.expect_p(P::Semi)?;
                let span = self.span_from(start);
                let k = if t.is_kw(Kw::Break) {
                    StmtKind::Break
                } else {
                    StmtKind::Continue
                };
                Ok(Head::Done(self.mk_stmt(k, attrs, span)))
            }
            TokenKind::Kw(Kw::Assign | Kw::Deassign | Kw::Force | Kw::Release) => {
                self.bump();
                let kind = match t.kind {
                    TokenKind::Kw(Kw::Assign) => ProcAssignKind::Assign,
                    TokenKind::Kw(Kw::Deassign) => ProcAssignKind::Deassign,
                    TokenKind::Kw(Kw::Force) => ProcAssignKind::Force,
                    _ => ProcAssignKind::Release,
                };
                let lhs = self.expr()?;
                let rhs = if matches!(kind, ProcAssignKind::Assign | ProcAssignKind::Force) {
                    self.expect_p(P::Eq)?;
                    Some(self.expr()?)
                } else {
                    None
                };
                self.expect_p(P::Semi)?;
                let span = self.span_from(start);
                Ok(Head::Done(self.mk_stmt(
                    StmtKind::ProcAssign { kind, lhs, rhs },
                    attrs,
                    span,
                )))
            }
            TokenKind::Kw(Kw::Assert | Kw::Assume | Kw::Cover | Kw::Restrict) => {
                self.bump();
                let kind = match t.kind {
                    TokenKind::Kw(Kw::Assume) => AssertKind::Assume,
                    TokenKind::Kw(Kw::Cover) => AssertKind::Cover,
                    TokenKind::Kw(Kw::Restrict) => AssertKind::Restrict,
                    _ => AssertKind::Assert,
                };
                let concurrent = self.eat_kw(Kw::Property);
                if !concurrent && self.at_p(P::Hash) {
                    // `assert #0 (…)` deferred assertion: the delay is dropped.
                    self.bump();
                    self.bump();
                } else if !concurrent && self.at_kw(Kw::Final) {
                    self.bump();
                }
                self.expect_p(P::LParen)?;
                if concurrent && self.at_p(P::At) {
                    self.timing_control()?;
                }
                let expr = self.expr()?;
                self.expect_p(P::RParen)?;
                if self.eat_p(P::Semi) {
                    let span = self.span_from(start);
                    return Ok(Head::Done(self.mk_stmt(
                        StmtKind::Assert {
                            kind,
                            expr,
                            pass: None,
                            fail: None,
                        },
                        attrs,
                        span,
                    )));
                }
                if self.eat_kw(Kw::Else) {
                    frames.push(SFrame::AssertFail {
                        start,
                        kind,
                        expr,
                        pass: None,
                        attrs,
                    });
                } else {
                    frames.push(SFrame::AssertPass {
                        start,
                        kind,
                        expr,
                        attrs,
                    });
                }
                Ok(Head::Pushed)
            }
            TokenKind::P(P::Inc | P::Dec) => {
                self.bump();
                let target = self.expr()?;
                self.expect_p(P::Semi)?;
                let span = self.span_from(start);
                Ok(Head::Done(self.mk_stmt(
                    StmtKind::IncDec {
                        target,
                        inc: t.is_p(P::Inc),
                        prefix: true,
                    },
                    attrs,
                    span,
                )))
            }
            _ if self.at_declaration() => {
                let kind = self.declaration()?;
                let span = self.span_from(start);
                let item = self.ast.items.push(Item { kind, attrs, span });
                Ok(Head::Done(self.mk_stmt(
                    StmtKind::Decl(item),
                    List::EMPTY,
                    span,
                )))
            }
            _ => {
                let s = self.simple_statement(attrs, start, true)?;
                Ok(Head::Done(s))
            }
        }
    }

    /// Assignment, increment or call statement; `semi` consumes the `;`.
    pub(crate) fn simple_statement(
        &mut self,
        attrs: List<AttrId>,
        start: Span,
        semi: bool,
    ) -> PResult<StmtId> {
        let lhs = self.expr_opts(true)?;
        let t = *self.peek();
        let kind = match t.kind {
            TokenKind::P(P::Eq | P::Le) => {
                self.bump();
                let timing = if self.at_p(P::Hash) || self.at_p(P::At) || self.at_kw(Kw::Repeat) {
                    Some(self.timing_control()?)
                } else {
                    None
                };
                let rhs = self.expr()?;
                StmtKind::Assign {
                    op: AssignOp::Eq,
                    nonblocking: t.is_p(P::Le),
                    lhs,
                    rhs,
                    timing,
                }
            }
            TokenKind::P(p) if assign_op(p).is_some() => {
                self.bump();
                let rhs = self.expr()?;
                StmtKind::Assign {
                    op: assign_op(p).unwrap_or(AssignOp::Eq),
                    nonblocking: false,
                    lhs,
                    rhs,
                    timing: None,
                }
            }
            TokenKind::P(P::Inc | P::Dec) => {
                self.bump();
                StmtKind::IncDec {
                    target: lhs,
                    inc: t.is_p(P::Inc),
                    prefix: false,
                }
            }
            _ if matches!(
                self.ast.exprs[lhs].kind,
                ExprKind::Ident(_)
                    | ExprKind::Member { .. }
                    | ExprKind::Call { .. }
                    | ExprKind::SysCall { .. }
            ) =>
            {
                StmtKind::Expr(lhs)
            }
            _ => return self.error_expected("`=`, `<=` or `;`"),
        };
        if semi {
            self.expect_p(P::Semi)?;
        }
        let span = self.span_from(start);
        Ok(self.mk_stmt(kind, attrs, span))
    }

    fn for_header(&mut self) -> PResult<LoopKind> {
        self.expect_p(P::LParen)?;
        let mark = self.mark();
        let r = (|| -> PResult<LoopKind> {
            if !self.at_p(P::Semi) {
                loop {
                    let start = self.here();
                    let s = if self.at_declaration() {
                        let kind = self.for_init_decl()?;
                        let span = self.span_from(start);
                        let item = self.ast.items.push(Item {
                            kind,
                            attrs: List::EMPTY,
                            span,
                        });
                        self.mk_stmt(StmtKind::Decl(item), List::EMPTY, span)
                    } else {
                        self.simple_statement(List::EMPTY, start, false)?
                    };
                    self.push_scratch(s);
                    if !self.eat_p(P::Comma) {
                        break;
                    }
                }
            }
            let init = self.finish_list(mark);
            self.expect_p(P::Semi)?;
            let cond = if self.at_p(P::Semi) {
                None
            } else {
                Some(self.expr()?)
            };
            self.expect_p(P::Semi)?;
            let smark = self.mark();
            if !self.at_p(P::RParen) {
                loop {
                    let start = self.here();
                    let s = if self.at_p(P::Inc) || self.at_p(P::Dec) {
                        let t = self.bump();
                        let target = self.expr()?;
                        let span = self.span_from(start);
                        self.mk_stmt(
                            StmtKind::IncDec {
                                target,
                                inc: t.is_p(P::Inc),
                                prefix: true,
                            },
                            List::EMPTY,
                            span,
                        )
                    } else {
                        self.simple_statement(List::EMPTY, start, false)?
                    };
                    self.push_scratch(s);
                    if !self.eat_p(P::Comma) {
                        break;
                    }
                }
            }
            let step = self.finish_list(smark);
            self.expect_p(P::RParen)?;
            Ok(LoopKind::For { init, cond, step })
        })();
        if r.is_err() {
            self.scratch.truncate(mark);
        }
        r
    }

    /// `for (int i = 0; …)`: one variable declaration without `;`.
    fn for_init_decl(&mut self) -> PResult<crate::ast::ItemKind> {
        while self.eat_kw(Kw::Automatic) || self.eat_kw(Kw::Static) || self.eat_kw(Kw::Var) {}
        let named = self.at_named_type_decl();
        let ty = self.data_type(false, named)?;
        let names = self.declarators(false)?;
        Ok(crate::ast::ItemKind::Decl(crate::ast::Decl {
            kind: crate::ast::DeclKind::Var,
            ty,
            names,
            delay: None,
        }))
    }
}
