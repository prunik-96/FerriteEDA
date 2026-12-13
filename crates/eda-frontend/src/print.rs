//! Printing expressions back to Verilog.
//!
//! [`expr_to_string`] prints every compound sub-expression in parentheses,
//! so re-parsing the output gives the same tree regardless of operator
//! precedence. Iterative (explicit work stack): O(size of the expression),
//! no recursion.

use crate::ast::{Ast, Base, CastTarget, ExprId, ExprKind, SliceKind, TypeKind};

enum Work<'a> {
    Expr(ExprId),
    Text(&'a str),
    Owned(String),
}

/// Prints `e` as Verilog source with full parenthesisation.
#[must_use]
pub fn expr_to_string(ast: &Ast, e: ExprId) -> String {
    let mut out = String::new();
    let mut work = vec![Work::Expr(e)];
    while let Some(w) = work.pop() {
        let id = match w {
            Work::Text(s) => {
                out.push_str(s);
                continue;
            }
            Work::Owned(s) => {
                out.push_str(&s);
                continue;
            }
            Work::Expr(id) => id,
        };
        let Some(node) = ast.exprs.get(id) else {
            out.push_str("/*?*/");
            continue;
        };
        // Pieces are pushed in reverse order.
        match node.kind {
            ExprKind::Ident(s) => out.push_str(&escape_ident(ast.name(s))),
            ExprKind::Number(n) => {
                if let Some(sz) = n.size {
                    out.push_str(&sz.to_string());
                }
                if n.based {
                    out.push('\'');
                    if n.signed {
                        out.push('s');
                    }
                    out.push(match n.base {
                        Base::Binary => 'b',
                        Base::Octal => 'o',
                        Base::Decimal => 'd',
                        Base::Hex => 'h',
                    });
                }
                out.push_str(ast.name(n.digits));
            }
            ExprKind::UnbasedUnsized(c) => {
                out.push('\'');
                out.push(c as char);
            }
            ExprKind::Real(s) => out.push_str(ast.name(s)),
            ExprKind::Str(s) => {
                out.push('"');
                out.push_str(ast.name(s));
                out.push('"');
            }
            ExprKind::Unary { op, operand } => {
                work.push(Work::Text(")"));
                work.push(Work::Expr(operand));
                work.push(Work::Text(op.as_str()));
                work.push(Work::Text("("));
            }
            ExprKind::Binary { op, lhs, rhs } => {
                work.push(Work::Text(")"));
                work.push(Work::Expr(rhs));
                work.push(Work::Text(" "));
                work.push(Work::Text(op.as_str()));
                work.push(Work::Text(" "));
                work.push(Work::Expr(lhs));
                work.push(Work::Text("("));
            }
            ExprKind::Cond {
                cond,
                then_e,
                else_e,
            } => {
                work.push(Work::Text(")"));
                work.push(Work::Expr(else_e));
                work.push(Work::Text(" : "));
                work.push(Work::Expr(then_e));
                work.push(Work::Text(" ? "));
                work.push(Work::Expr(cond));
                work.push(Work::Text("("));
            }
            ExprKind::Concat(items) => {
                work.push(Work::Text("}"));
                push_list(&mut work, ast.list(items));
                work.push(Work::Text("{"));
            }
            ExprKind::Replicate { count, value } => {
                work.push(Work::Text("}"));
                work.push(Work::Expr(value));
                work.push(Work::Expr(count));
                work.push(Work::Text("{"));
            }
            ExprKind::Index { base, index } => {
                work.push(Work::Text("]"));
                work.push(Work::Expr(index));
                work.push(Work::Text("["));
                work.push(Work::Expr(base));
            }
            ExprKind::Slice {
                base,
                kind,
                left,
                right,
            } => {
                work.push(Work::Text("]"));
                work.push(Work::Expr(right));
                work.push(Work::Text(match kind {
                    SliceKind::Range => ":",
                    SliceKind::PlusUp => "+:",
                    SliceKind::MinusDown => "-:",
                }));
                work.push(Work::Expr(left));
                work.push(Work::Text("["));
                work.push(Work::Expr(base));
            }
            ExprKind::Member { base, name } => {
                work.push(Work::Owned(escape_ident(ast.name(name.name))));
                work.push(Work::Text("."));
                work.push(Work::Expr(base));
            }
            ExprKind::Call { callee, args } => {
                work.push(Work::Text(")"));
                push_list(&mut work, ast.list(args));
                work.push(Work::Text("("));
                work.push(Work::Expr(callee));
            }
            ExprKind::SysCall { name, args, parens } => {
                if parens {
                    work.push(Work::Text(")"));
                    push_list(&mut work, ast.list(args));
                    work.push(Work::Text("("));
                }
                out.push_str(ast.name(name));
            }
            ExprKind::Cast { target, expr } => {
                work.push(Work::Text(")"));
                work.push(Work::Expr(expr));
                work.push(Work::Text("'("));
                match target {
                    CastTarget::Expr(t) => work.push(Work::Expr(t)),
                    CastTarget::Signed => work.push(Work::Text("signed")),
                    CastTarget::Unsigned => work.push(Work::Text("unsigned")),
                    CastTarget::Type(t) => {
                        let s = match ast.types.get(t).map(|t| t.kind) {
                            Some(TypeKind::Logic) => "logic",
                            Some(TypeKind::Bit) => "bit",
                            Some(TypeKind::Int) => "int",
                            Some(TypeKind::Integer) => "integer",
                            Some(TypeKind::Byte) => "byte",
                            Some(TypeKind::Shortint) => "shortint",
                            Some(TypeKind::Longint) => "longint",
                            Some(TypeKind::Real) => "real",
                            _ => "reg",
                        };
                        work.push(Work::Text(s));
                    }
                }
            }
            ExprKind::MinTypMax { min, typ, max } => {
                work.push(Work::Text(")"));
                work.push(Work::Expr(max));
                work.push(Work::Text(":"));
                work.push(Work::Expr(typ));
                work.push(Work::Text(":"));
                work.push(Work::Expr(min));
                work.push(Work::Text("("));
            }
            ExprKind::Empty => {}
        }
    }
    out
}

fn push_list(work: &mut Vec<Work<'_>>, items: &[ExprId]) {
    for (i, &e) in items.iter().enumerate().rev() {
        work.push(Work::Expr(e));
        if i > 0 {
            work.push(Work::Text(", "));
        }
    }
}

/// Escapes an identifier that is not a simple identifier (`\name `).
fn escape_ident(s: &str) -> String {
    let simple = s
        .bytes()
        .next()
        .is_some_and(|b| b.is_ascii_alphabetic() || b == b'_')
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'$');
    if simple {
        s.to_owned()
    } else {
        format!("\\{s} ")
    }
}
