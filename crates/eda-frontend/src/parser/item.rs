//! Modules and module items, generate constructs, instances, functions
//! and tasks (1364-2005 §12, §10, A.1, A.4; 1800-2017 §23, §27).
//!
//! Module bodies and generate constructs share one push-down automaton:
//! container frames (module body, `generate` region, generate block,
//! generate `case`) collect items until their closing keyword; `if`,
//! `else`, `for` and case-arm frames wait for exactly one item.

use super::{PResult, Parser, Recover, is_block_end};
use crate::ast::{
    AlwaysKind, AssertKind, AssignOp, AttrId, Conn, ConnId, ConnKind, ExprId, GateKind, GenArm,
    GenStep, Ident, InstId, Instance, Item, ItemId, ItemKind, List, Module, ModuleKind, NetAssign,
    PortDir, StmtId, Subroutine, TypeId,
};
use crate::diag::code;
use crate::parser::decl::port_dir;
use crate::token::{Kw, P, Token, TokenKind};
use eda_core::Span;

#[derive(Copy, Clone, Debug)]
enum Container {
    Module,
    Region,
    Block(Option<Ident>),
    Case(ExprId),
}

#[derive(Copy, Clone, Debug)]
enum IFrame {
    Container {
        kind: Container,
        start: Span,
        mark: usize,
        attrs: List<AttrId>,
    },
    IfThen {
        start: Span,
        cond: ExprId,
        attrs: List<AttrId>,
    },
    IfElse {
        start: Span,
        cond: ExprId,
        then_item: ItemId,
        attrs: List<AttrId>,
    },
    For {
        start: Span,
        genvar: Ident,
        declares: bool,
        init: ExprId,
        cond: ExprId,
        step: GenStep,
        attrs: List<AttrId>,
    },
    Arm {
        start: Span,
        labels: List<ExprId>,
    },
}

enum Head {
    Done(ItemId),
    Pushed,
    Nothing,
}

fn gate_kind(kw: Kw) -> Option<GateKind> {
    Some(match kw {
        Kw::And => GateKind::And,
        Kw::Nand => GateKind::Nand,
        Kw::Or => GateKind::Or,
        Kw::Nor => GateKind::Nor,
        Kw::Xor => GateKind::Xor,
        Kw::Xnor => GateKind::Xnor,
        Kw::Buf => GateKind::Buf,
        Kw::Not => GateKind::Not,
        Kw::Bufif0 => GateKind::Bufif0,
        Kw::Bufif1 => GateKind::Bufif1,
        Kw::Notif0 => GateKind::Notif0,
        Kw::Notif1 => GateKind::Notif1,
        Kw::Pullup => GateKind::Pullup,
        Kw::Pulldown => GateKind::Pulldown,
        Kw::Nmos
        | Kw::Pmos
        | Kw::Rnmos
        | Kw::Rpmos
        | Kw::Cmos
        | Kw::Rcmos
        | Kw::Tran
        | Kw::Rtran
        | Kw::Tranif0
        | Kw::Tranif1
        | Kw::Rtranif0
        | Kw::Rtranif1 => GateKind::Switch(kw),
        _ => return None,
    })
}

/// Tokens at which item-level recovery stops.
fn item_stop(t: &Token) -> bool {
    is_block_end(t)
        || matches!(
            t.kind,
            TokenKind::Kw(
                Kw::Module
                    | Kw::Macromodule
                    | Kw::Always
                    | Kw::AlwaysComb
                    | Kw::AlwaysFf
                    | Kw::AlwaysLatch
                    | Kw::Initial
                    | Kw::Final
                    | Kw::Assign
                    | Kw::Function
                    | Kw::Task
                    | Kw::Generate
                    | Kw::Input
                    | Kw::Output
                    | Kw::Inout
                    | Kw::Wire
                    | Kw::Reg
                    | Kw::Parameter
                    | Kw::Localparam
            )
        )
}

impl Parser<'_> {
    fn mk_item(&mut self, kind: ItemKind, attrs: List<AttrId>, span: Span) -> ItemId {
        self.ast.items.push(Item { kind, attrs, span })
    }

    /// A top-level item; `Ok(None)` for items that produce nothing.
    pub(crate) fn top_item(&mut self) -> PResult<Option<ItemId>> {
        let attrs = self.attributes()?;
        let t = *self.peek();
        let start = t.site;
        match t.kind {
            TokenKind::Kw(Kw::Module | Kw::Macromodule) => Ok(Some(self.module(attrs))),
            TokenKind::Kw(Kw::Primitive) => {
                self.bump();
                let name = self.ident()?;
                while !self.at_eof() && !self.at_kw(Kw::Endprimitive) {
                    self.bump();
                }
                self.expect_kw(Kw::Endprimitive)?;
                let span = self.span_from(start);
                self.warn_span(
                    span,
                    code::SKIPPED,
                    format!(
                        "user-defined primitive `{}` is skipped",
                        self.ast.name(name.name)
                    ),
                );
                Ok(Some(self.mk_item(ItemKind::Primitive(name), attrs, span)))
            }
            TokenKind::P(P::Semi) => {
                self.bump();
                Ok(None)
            }
            TokenKind::Kw(
                Kw::Typedef
                | Kw::Parameter
                | Kw::Localparam
                | Kw::Function
                | Kw::Task
                | Kw::Automatic,
            ) => {
                // Compilation-unit scope items (SystemVerilog).
                match self.item_head(&mut Vec::new(), attrs)? {
                    Head::Done(i) => Ok(Some(i)),
                    Head::Pushed | Head::Nothing => Ok(None),
                }
            }
            _ => {
                let msg = format!("expected `module`, found {}", self.describe(&t));
                self.error_at(&t, code::SYNTAX, msg);
                Err(Recover)
            }
        }
    }

    /// `module name [#(params)] [(ports)] ; items endmodule`.
    fn module(&mut self, attrs: List<AttrId>) -> ItemId {
        let kw = self.bump();
        let start = kw.site;
        let directives = self.directive_state(self.pos - 1);
        let kind = if kw.is_kw(Kw::Macromodule) {
            ModuleKind::Macromodule
        } else {
            ModuleKind::Module
        };
        while self.eat_kw(Kw::Automatic) || self.eat_kw(Kw::Static) {}
        let name = match self.ident() {
            Ok(n) => n,
            Err(Recover) => Ident {
                name: eda_core::Symbol::INVALID,
                span: self.here(),
            },
        };
        let header = (|| -> PResult<(List<ItemId>, List<crate::ast::PortId>, bool)> {
            let params = if self.at_p(P::Hash) {
                self.param_port_list()?
            } else {
                List::EMPTY
            };
            let (ports, ansi) = if self.at_p(P::LParen) {
                self.port_list(PortDir::Inout)?
            } else {
                (List::EMPTY, false)
            };
            self.expect_p(P::Semi)?;
            Ok((params, ports, ansi))
        })();
        let (params, ports, ansi) = if let Ok(h) = header {
            h
        } else {
            // Skip the rest of the header.
            while !self.at_eof() && !self.at_p(P::Semi) && !item_stop(self.peek()) {
                self.bump();
            }
            self.eat_p(P::Semi);
            (List::EMPTY, List::EMPTY, false)
        };
        let items = self.items(start);
        let end_label = if self.at_kw(Kw::Endmodule) {
            self.bump();
            self.end_label(Some(name))
        } else {
            None
        };
        let span = self.span_from(start);
        let m = self.ast.modules.push(Module {
            kind,
            name,
            params,
            ports,
            ansi,
            items,
            directives,
            attrs,
            end_label,
            span,
        });
        self.mk_item(ItemKind::Module(m), List::EMPTY, span)
    }

    /// Module body items up to (not including) `endmodule`.
    fn items(&mut self, start: Span) -> List<ItemId> {
        let mut frames: Vec<IFrame> = vec![IFrame::Container {
            kind: Container::Module,
            start,
            mark: self.mark(),
            attrs: List::EMPTY,
        }];
        loop {
            // At a container: close it or parse the next item.
            let Some(&IFrame::Container {
                kind,
                start: cstart,
                mark,
                attrs: cattrs,
            }) = frames.last()
            else {
                // A single-item frame is on top: parse its item.
                if let Some(done) = self.one_item(&mut frames)
                    && let Some(list) = self.reduce_items(&mut frames, done)
                {
                    return list;
                }
                continue;
            };
            let t = *self.peek();
            let close_kw = match kind {
                Container::Module => Kw::Endmodule,
                Container::Region => Kw::Endgenerate,
                Container::Block(_) => Kw::End,
                Container::Case(_) => Kw::Endcase,
            };
            let at_close = t.is_kw(close_kw);
            let at_stop = !at_close
                && (t.kind == TokenKind::Eof
                    || t.is_kw(Kw::Module)
                    || t.is_kw(Kw::Macromodule)
                    || (is_block_end(&t) && !matches!(kind, Container::Module))
                    || t.is_kw(Kw::Endmodule));
            if at_close || at_stop {
                if at_stop {
                    let msg = format!(
                        "expected `{}`, found {}",
                        close_kw.as_str(),
                        self.describe(&t)
                    );
                    let d = eda_core::Diagnostic::error(msg)
                        .with_code(code::SYNTAX)
                        .with_primary(t.site, "")
                        .with_secondary(cstart, "opened here");
                    self.push_diag(d);
                }
                frames.pop();
                if matches!(kind, Container::Module) {
                    return self.finish_list(mark);
                }
                if at_close {
                    self.bump();
                }
                let label = match kind {
                    Container::Block(l) if at_close => self.end_label(l),
                    _ => None,
                };
                let _ = label;
                let list = self.finish_list(mark);
                let span = self.span_from(cstart);
                let k = match kind {
                    Container::Region => ItemKind::Generate(list),
                    Container::Block(label) => ItemKind::GenBlock { label, items: list },
                    Container::Case(expr) => {
                        // `list` holds GenArm ids stored as items: see one_item.
                        ItemKind::GenCase {
                            expr,
                            arms: self.arms_from(list),
                        }
                    }
                    Container::Module => unreachable_module(),
                };
                let done = self.mk_item(k, cattrs, span);
                if let Some(list) = self.reduce_items(&mut frames, done) {
                    return list;
                }
                continue;
            }
            if let Container::Case(_) = kind {
                // Parse an arm head: labels `:`; the arm frame takes one item.
                let arm_start = self.here();
                let labels = self.gen_case_labels();
                frames.push(IFrame::Arm {
                    start: arm_start,
                    labels,
                });
                continue;
            }
            if let Some(done) = self.one_item(&mut frames)
                && let Some(list) = self.reduce_items(&mut frames, done)
            {
                return list;
            }
        }
    }

    /// Generate-case arm ids are pushed to the container's scratch region
    /// as raw `u32`s; convert the item list back.
    fn arms_from(&mut self, list: List<ItemId>) -> List<crate::ast::GenArmId> {
        let ids: Vec<crate::ast::GenArmId> = self
            .ast
            .list(list)
            .iter()
            .map(|i| crate::ast::GenArmId::from_raw(i.raw()))
            .collect();
        self.ast.push_list(&ids)
    }

    /// Parses one item head; returns a completed item if there is one.
    fn one_item(&mut self, frames: &mut Vec<IFrame>) -> Option<ItemId> {
        let before = self.pos;
        let Ok(attrs) = self.attributes() else {
            self.recover(item_stop);
            return None;
        };
        match self.item_head(frames, attrs) {
            Ok(Head::Done(i)) => Some(i),
            Ok(Head::Pushed) => None,
            Ok(Head::Nothing) => {
                // A single-item frame needs an item: give it an empty block.
                if matches!(frames.last(), Some(IFrame::Container { .. }) | None) {
                    None
                } else {
                    let span = self.prev();
                    Some(self.mk_item(
                        ItemKind::GenBlock {
                            label: None,
                            items: List::EMPTY,
                        },
                        List::EMPTY,
                        span,
                    ))
                }
            }
            Err(Recover) => {
                self.recover(item_stop);
                let in_container = matches!(frames.last(), Some(IFrame::Container { .. }) | None);
                // A container must consume a stray block end itself (its own
                // closer and enclosing closers are handled before this point);
                // a single-item frame leaves it to its container.
                if self.pos == before && (in_container || !is_block_end(self.peek())) {
                    self.bump();
                }
                if in_container {
                    None
                } else {
                    let span = self.prev();
                    Some(self.mk_item(
                        ItemKind::GenBlock {
                            label: None,
                            items: List::EMPTY,
                        },
                        List::EMPTY,
                        span,
                    ))
                }
            }
        }
    }

    /// Hands a completed item to the frames; returns the module's item
    /// list if the module container was closed (never: modules close in
    /// [`Self::items`]).
    fn reduce_items(&mut self, frames: &mut Vec<IFrame>, mut done: ItemId) -> Option<List<ItemId>> {
        loop {
            let top = frames.pop()?;
            match top {
                IFrame::Container { kind, .. } => {
                    if let Container::Case(_) = kind {
                        // Only arms go into a case container.
                        frames.push(top);
                        return None;
                    }
                    self.push_scratch(done);
                    frames.push(top);
                    return None;
                }
                IFrame::IfThen { start, cond, attrs } => {
                    if self.eat_kw(Kw::Else) {
                        frames.push(IFrame::IfElse {
                            start,
                            cond,
                            then_item: done,
                            attrs,
                        });
                        return None;
                    }
                    let span = self.span_from(start);
                    done = self.mk_item(
                        ItemKind::GenIf {
                            cond,
                            then_item: done,
                            else_item: None,
                        },
                        attrs,
                        span,
                    );
                }
                IFrame::IfElse {
                    start,
                    cond,
                    then_item,
                    attrs,
                } => {
                    let span = self.span_from(start);
                    done = self.mk_item(
                        ItemKind::GenIf {
                            cond,
                            then_item,
                            else_item: Some(done),
                        },
                        attrs,
                        span,
                    );
                }
                IFrame::For {
                    start,
                    genvar,
                    declares,
                    init,
                    cond,
                    step,
                    attrs,
                } => {
                    let span = self.span_from(start);
                    done = self.mk_item(
                        ItemKind::GenFor {
                            genvar,
                            declares_genvar: declares,
                            init,
                            cond,
                            step,
                            body: done,
                        },
                        attrs,
                        span,
                    );
                }
                IFrame::Arm { start, labels } => {
                    let span = self.span_from(start);
                    let arm = self.ast.gen_arms.push(GenArm {
                        labels,
                        item: done,
                        span,
                    });
                    // Stored in the case container's region as a raw id.
                    self.scratch.push(arm.raw());
                    return None;
                }
            }
        }
    }

    fn gen_case_labels(&mut self) -> List<ExprId> {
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
            let _ = self.expect_p(P::Colon);
            return self.finish_list(mark);
        }
    }

    #[allow(clippy::too_many_lines)]
    fn item_head(&mut self, frames: &mut Vec<IFrame>, attrs: List<AttrId>) -> PResult<Head> {
        let t = *self.peek();
        let start = t.site;
        match t.kind {
            TokenKind::P(P::Semi) => {
                self.bump();
                Ok(Head::Nothing)
            }
            TokenKind::Kw(Kw::Generate) => {
                self.bump();
                frames.push(IFrame::Container {
                    kind: Container::Region,
                    start,
                    mark: self.mark(),
                    attrs,
                });
                Ok(Head::Pushed)
            }
            TokenKind::Kw(Kw::Begin) => {
                self.bump();
                let label = if self.eat_p(P::Colon) {
                    Some(self.ident()?)
                } else {
                    None
                };
                frames.push(IFrame::Container {
                    kind: Container::Block(label),
                    start,
                    mark: self.mark(),
                    attrs,
                });
                Ok(Head::Pushed)
            }
            TokenKind::Ident
                if self.peek_at(1).is_p(P::Colon) && self.peek_at(2).is_kw(Kw::Begin) =>
            {
                // `label : begin … end` (SystemVerilog).
                let label = self.ident()?;
                self.bump();
                self.bump();
                frames.push(IFrame::Container {
                    kind: Container::Block(Some(label)),
                    start,
                    mark: self.mark(),
                    attrs,
                });
                Ok(Head::Pushed)
            }
            TokenKind::Kw(Kw::If) => {
                self.bump();
                self.expect_p(P::LParen)?;
                let cond = self.expr()?;
                self.expect_p(P::RParen)?;
                frames.push(IFrame::IfThen { start, cond, attrs });
                Ok(Head::Pushed)
            }
            TokenKind::Kw(Kw::Case) => {
                self.bump();
                self.expect_p(P::LParen)?;
                let expr = self.expr()?;
                self.expect_p(P::RParen)?;
                frames.push(IFrame::Container {
                    kind: Container::Case(expr),
                    start,
                    mark: self.mark(),
                    attrs,
                });
                Ok(Head::Pushed)
            }
            TokenKind::Kw(Kw::For) => {
                self.bump();
                self.expect_p(P::LParen)?;
                let declares = self.eat_kw(Kw::Genvar);
                let genvar = self.ident()?;
                self.expect_p(P::Eq)?;
                let init = self.expr()?;
                self.expect_p(P::Semi)?;
                let cond = self.expr()?;
                self.expect_p(P::Semi)?;
                let step = self.gen_step()?;
                self.expect_p(P::RParen)?;
                frames.push(IFrame::For {
                    start,
                    genvar,
                    declares,
                    init,
                    cond,
                    step,
                    attrs,
                });
                Ok(Head::Pushed)
            }
            TokenKind::Kw(Kw::Assign) => {
                self.bump();
                self.skip_strength();
                let delay = self.delay3()?;
                let mark = self.mark();
                let r = (|| -> PResult<()> {
                    loop {
                        let s = self.here();
                        let lhs = self.expr()?;
                        self.expect_p(P::Eq)?;
                        let rhs = self.expr()?;
                        let span = self.span_from(s);
                        let a = self.ast.net_assigns.push(NetAssign { lhs, rhs, span });
                        self.push_scratch(a);
                        if !self.eat_p(P::Comma) {
                            return self.expect_p(P::Semi).map(|_| ());
                        }
                    }
                })();
                if let Err(e) = r {
                    self.scratch.truncate(mark);
                    return Err(e);
                }
                let assigns = self.finish_list(mark);
                let span = self.span_from(start);
                Ok(Head::Done(self.mk_item(
                    ItemKind::ContAssign { delay, assigns },
                    attrs,
                    span,
                )))
            }
            TokenKind::Kw(Kw::Always | Kw::AlwaysComb | Kw::AlwaysFf | Kw::AlwaysLatch) => {
                self.bump();
                let kind = match t.kind {
                    TokenKind::Kw(Kw::AlwaysComb) => AlwaysKind::Comb,
                    TokenKind::Kw(Kw::AlwaysFf) => AlwaysKind::Ff,
                    TokenKind::Kw(Kw::AlwaysLatch) => AlwaysKind::Latch,
                    _ => AlwaysKind::Always,
                };
                let body = self.statement();
                let span = self.span_from(start);
                Ok(Head::Done(self.mk_item(
                    ItemKind::Always { kind, body },
                    attrs,
                    span,
                )))
            }
            TokenKind::Kw(Kw::Initial | Kw::Final) => {
                self.bump();
                let body = self.statement();
                let span = self.span_from(start);
                let k = if t.is_kw(Kw::Initial) {
                    ItemKind::Initial(body)
                } else {
                    ItemKind::Final(body)
                };
                Ok(Head::Done(self.mk_item(k, attrs, span)))
            }
            TokenKind::Kw(Kw::Function | Kw::Task) => {
                let k = self.subroutine()?;
                let span = self.span_from(start);
                Ok(Head::Done(self.mk_item(k, attrs, span)))
            }
            TokenKind::Kw(Kw::Automatic)
                if matches!(self.peek_at(1).kind, TokenKind::Kw(Kw::Function | Kw::Task)) =>
            {
                self.bump();
                self.item_head(frames, attrs)
            }
            TokenKind::Kw(Kw::Defparam) => {
                self.bump();
                let mut last = None;
                loop {
                    let s = self.here();
                    let target = self.expr()?;
                    self.expect_p(P::Eq)?;
                    let value = self.expr()?;
                    let span = self.span_from(s);
                    let id = self.mk_item(ItemKind::Defparam { target, value }, attrs, span);
                    if self.eat_p(P::Comma) {
                        // Several defparams: all but the last go straight
                        // into the enclosing container.
                        if let Some(prev) = last.replace(id) {
                            self.push_scratch::<ItemId>(prev);
                        }
                        continue;
                    }
                    self.expect_p(P::Semi)?;
                    if let Some(prev) = last {
                        self.push_scratch::<ItemId>(prev);
                    }
                    return Ok(Head::Done(id));
                }
            }
            TokenKind::Kw(Kw::Specify) => {
                self.bump();
                while !self.at_eof() && !self.at_kw(Kw::Endspecify) && !self.at_kw(Kw::Endmodule) {
                    self.bump();
                }
                self.expect_kw(Kw::Endspecify)?;
                let span = self.span_from(start);
                self.warn_span(span, code::SKIPPED, "specify block is skipped");
                Ok(Head::Done(self.mk_item(ItemKind::Specify, attrs, span)))
            }
            TokenKind::Kw(Kw::Assert | Kw::Assume | Kw::Cover | Kw::Restrict) => {
                self.bump();
                let kind = match t.kind {
                    TokenKind::Kw(Kw::Assume) => AssertKind::Assume,
                    TokenKind::Kw(Kw::Cover) => AssertKind::Cover,
                    TokenKind::Kw(Kw::Restrict) => AssertKind::Restrict,
                    _ => AssertKind::Assert,
                };
                self.expect_kw(Kw::Property)?;
                self.expect_p(P::LParen)?;
                if self.at_p(P::At) {
                    self.timing_control()?;
                }
                let expr = self.expr()?;
                self.expect_p(P::RParen)?;
                if self.eat_kw(Kw::Else) {
                    let _ = self.statement();
                } else if !self.at_p(P::Semi) {
                    let _ = self.statement();
                    if self.eat_kw(Kw::Else) {
                        let _ = self.statement();
                    }
                } else {
                    self.bump();
                }
                let span = self.span_from(start);
                Ok(Head::Done(self.mk_item(
                    ItemKind::Assertion { kind, expr },
                    attrs,
                    span,
                )))
            }
            TokenKind::Kw(k) if gate_kind(k).is_some() => {
                self.bump();
                let kind = gate_kind(k).unwrap_or(GateKind::Buf);
                self.skip_strength();
                let delay = self.delay3()?;
                let instances = self.instances(true)?;
                let span = self.span_from(start);
                Ok(Head::Done(self.mk_item(
                    ItemKind::Gate {
                        kind,
                        delay,
                        instances,
                    },
                    attrs,
                    span,
                )))
            }
            TokenKind::Ident if self.instance_follows() => {
                let module = self.ident()?;
                let params = if self.at_p(P::Hash) {
                    self.bump();
                    if self.at_p(P::LParen) {
                        self.connections()?
                    } else {
                        // `#5` / `#P` single ordered value (1364-2005 §12.2.2.1).
                        let s = self.here();
                        let tk = *self.peek();
                        let e = match tk.kind {
                            TokenKind::Ident => {
                                let n = self.ident()?;
                                self.ident_expr(n)
                            }
                            TokenKind::Number | TokenKind::Real | TokenKind::BasedNumber => {
                                self.expr_atom()?
                            }
                            _ => return self.error_expected("a parameter value"),
                        };
                        let span = self.span_from(s);
                        let c = self.ast.conns.push(Conn {
                            kind: ConnKind::Ordered,
                            name: None,
                            expr: Some(e),
                            attrs: List::EMPTY,
                            span,
                        });
                        self.ast.push_list(&[c])
                    }
                } else {
                    List::EMPTY
                };
                let instances = self.instances(false)?;
                let span = self.span_from(start);
                Ok(Head::Done(self.mk_item(
                    ItemKind::Instance {
                        module,
                        params,
                        instances,
                    },
                    attrs,
                    span,
                )))
            }
            TokenKind::Kw(Kw::Module | Kw::Macromodule) => {
                self.error_at(&t, code::UNSUPPORTED, "nested modules are not supported");
                Err(Recover)
            }
            _ if self.at_declaration() => {
                let k = self.declaration()?;
                let span = self.span_from(start);
                Ok(Head::Done(self.mk_item(k, attrs, span)))
            }
            _ => {
                let msg = format!("expected a module item, found {}", self.describe(&t));
                self.error_at(&t, code::SYNTAX, msg);
                Err(Recover)
            }
        }
    }

    /// A single literal token (used for `#5` parameter values).
    fn expr_atom(&mut self) -> PResult<ExprId> {
        let t = *self.peek();
        let next = self.peek_at(1);
        if t.kind == TokenKind::Number && next.kind == TokenKind::BasedNumber {
            // Sized literal: let the expression parser combine both tokens,
            // which stops before the instance name.
            return self.expr();
        }
        self.bump();
        let kind = match t.kind {
            TokenKind::Real => crate::ast::ExprKind::Real(t.text),
            _ => crate::ast::ExprKind::Number(crate::ast::Number {
                size: None,
                signed: true,
                base: crate::ast::Base::Decimal,
                based: false,
                digits: t.text,
            }),
        };
        Ok(self.mk_expr(kind, t.site))
    }

    fn gen_step(&mut self) -> PResult<GenStep> {
        if self.at_p(P::Inc) || self.at_p(P::Dec) {
            let t = self.bump();
            let var = self.ident()?;
            return Ok(GenStep {
                var,
                op: None,
                value: None,
                inc: t.is_p(P::Inc),
            });
        }
        let var = self.ident()?;
        let t = *self.peek();
        let op = match t.kind {
            TokenKind::P(P::Inc | P::Dec) => {
                self.bump();
                return Ok(GenStep {
                    var,
                    op: None,
                    value: None,
                    inc: t.is_p(P::Inc),
                });
            }
            TokenKind::P(P::Eq) => AssignOp::Eq,
            TokenKind::P(P::PlusEq) => AssignOp::Add,
            TokenKind::P(P::MinusEq) => AssignOp::Sub,
            TokenKind::P(P::StarEq) => AssignOp::Mul,
            TokenKind::P(P::SlashEq) => AssignOp::Div,
            TokenKind::P(P::ShlEq) => AssignOp::Shl,
            TokenKind::P(P::ShrEq) => AssignOp::Shr,
            _ => return self.error_expected("`=` or `++` in the genvar step"),
        };
        self.bump();
        let value = Some(self.expr()?);
        Ok(GenStep {
            var,
            op: Some(op),
            value,
            inc: false,
        })
    }

    /// `#( … )` parameter values or `( … )` port connections.
    pub(crate) fn connections(&mut self) -> PResult<List<ConnId>> {
        self.expect_p(P::LParen)?;
        let mark = self.mark();
        if self.eat_p(P::RParen) {
            return Ok(List::EMPTY);
        }
        let r = (|| -> PResult<()> {
            loop {
                let attrs = self.attributes()?;
                let s = self.here();
                let (kind, name, expr) = if self.eat_p(P::DotStar) {
                    (ConnKind::Wildcard, None, None)
                } else if self.eat_p(P::Dot) {
                    let name = self.ident()?;
                    if self.eat_p(P::LParen) {
                        let e = if self.at_p(P::RParen) {
                            None
                        } else {
                            Some(self.expr()?)
                        };
                        self.expect_p(P::RParen)?;
                        (ConnKind::Named, Some(name), e)
                    } else {
                        (ConnKind::Implicit, Some(name), None)
                    }
                } else if self.at_p(P::Comma) || self.at_p(P::RParen) {
                    (ConnKind::Ordered, None, None)
                } else {
                    (ConnKind::Ordered, None, Some(self.expr()?))
                };
                let span = self.span_from(s);
                let c = self.ast.conns.push(Conn {
                    kind,
                    name,
                    expr,
                    attrs,
                    span,
                });
                self.push_scratch(c);
                if self.eat_p(P::Comma) {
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
        Ok(self.finish_list(mark))
    }

    /// `name [dims] (conns) {, …} ;` — names optional for gates.
    fn instances(&mut self, gate: bool) -> PResult<List<InstId>> {
        let mark = self.mark();
        let r = (|| -> PResult<()> {
            loop {
                let s = self.here();
                let (name, dims) = if self.peek().kind == TokenKind::Ident {
                    (Some(self.ident()?), self.dims()?)
                } else if gate {
                    (None, List::EMPTY)
                } else {
                    return self.error_expected("an instance name");
                };
                let conns = self.connections()?;
                let span = self.span_from(s);
                let i = self.ast.insts.push(Instance {
                    name,
                    dims,
                    conns,
                    span,
                });
                self.push_scratch(i);
                if self.eat_p(P::Comma) {
                    continue;
                }
                self.expect_p(P::Semi)?;
                return Ok(());
            }
        })();
        if let Err(e) = r {
            self.scratch.truncate(mark);
            return Err(e);
        }
        Ok(self.finish_list(mark))
    }

    /// `function`/`task` declaration (1364-2005 §10.2, §10.4).
    fn subroutine(&mut self) -> PResult<ItemKind> {
        let kw = self.bump();
        let is_fn = kw.is_kw(Kw::Function);
        let mut automatic = false;
        loop {
            if self.eat_kw(Kw::Automatic) {
                automatic = true;
            } else if !self.eat_kw(Kw::Static) {
                break;
            }
        }
        let ret = if is_fn {
            let name_next = self.peek().kind == TokenKind::Ident
                && (self.peek_at(1).is_p(P::Semi) || self.peek_at(1).is_p(P::LParen));
            if name_next {
                let here = self.here();
                self.ast.types.push(crate::ast::DataType {
                    kind: crate::ast::TypeKind::Implicit,
                    signing: None,
                    packed: List::EMPTY,
                    span: Span::new(here.file, here.start, here.start),
                })
            } else {
                let named = self.at_named_type_decl();
                self.data_type(true, named)?
            }
        } else {
            TypeId::INVALID
        };
        let name = self.ident()?;
        let ports = if self.at_p(P::LParen) {
            let (ports, ansi) = self.port_list(PortDir::Input)?;
            if !ansi && !ports.is_empty() {
                let here = self.prev();
                self.error_span(here, code::SYNTAX, "subroutine ports need a direction");
            }
            ports
        } else {
            List::EMPTY
        };
        self.expect_p(P::Semi)?;
        let end_kw = if is_fn { Kw::Endfunction } else { Kw::Endtask };
        let dmark = self.mark();
        // Declarations first; then statements.
        loop {
            let t = *self.peek();
            if t.is_kw(end_kw) || t.kind == TokenKind::Eof || is_block_end(&t) {
                break;
            }
            let save = self.pos;
            let attrs = match self.attributes() {
                Ok(a) => a,
                Err(Recover) => break,
            };
            if !self.at_declaration() {
                self.pos = save;
                break;
            }
            let start = self.here();
            match self.declaration() {
                Ok(k) => {
                    let span = self.span_from(start);
                    let it = self.mk_item(k, attrs, span);
                    self.push_scratch(it);
                }
                Err(Recover) => {
                    self.recover(|t| is_block_end(t) || matches!(t.kind, TokenKind::Kw(Kw::Begin)));
                }
            }
        }
        let decls = self.finish_list(dmark);
        let smark = self.mark();
        loop {
            let t = *self.peek();
            if t.is_kw(end_kw) {
                break;
            }
            if t.kind == TokenKind::Eof
                || (is_block_end(&t) && !t.is_kw(end_kw))
                || t.is_kw(Kw::Module)
            {
                let msg = format!(
                    "expected `{}`, found {}",
                    end_kw.as_str(),
                    self.describe(&t)
                );
                let d = eda_core::Diagnostic::error(msg)
                    .with_code(code::SYNTAX)
                    .with_primary(t.site, "")
                    .with_secondary(kw.site, "starts here");
                self.push_diag(d);
                break;
            }
            let s: StmtId = self.statement();
            self.push_scratch(s);
        }
        let body = self.finish_list(smark);
        let end_label = if self.eat_kw(end_kw) {
            self.end_label(Some(name))
        } else {
            None
        };
        let sub = Subroutine {
            name,
            automatic,
            ret,
            ports,
            decls,
            body,
            end_label,
        };
        Ok(if is_fn {
            ItemKind::Function(sub)
        } else {
            ItemKind::Task(sub)
        })
    }
}

#[allow(clippy::missing_const_for_fn)]
fn unreachable_module() -> ItemKind {
    // Module containers are closed before this point; produce an inert
    // item instead of panicking.
    ItemKind::Specify
}

#[allow(dead_code)]
fn _port_dir_used(k: Kw) -> Option<PortDir> {
    port_dir(k)
}
