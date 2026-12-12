//! Property tests: random expressions printed with minimal parentheses
//! re-parse to the same tree; random token soups never panic; 100k-deep
//! nesting of every nesting construct parses without stack overflow.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use eda_core::{FileId, SourceMap};
use eda_frontend::ast::{ExprKind, ItemKind, SourceUnit, StmtKind};
use eda_frontend::print::expr_to_string;
use eda_frontend::{NoIncludes, PreprocessOptions, parse_source, parse_text};
use proptest::prelude::*;

#[derive(Clone, Debug)]
enum E {
    Ident(u8),
    Num(String),
    Unary(&'static str, Box<E>),
    Binary(&'static str, u8, Box<E>, Box<E>),
    Cond(Box<E>, Box<E>, Box<E>),
    Concat(Vec<E>),
    Repl(Box<E>, Vec<E>),
    Index(u8, Box<E>),
    Slice(u8, &'static str, Box<E>, Box<E>),
    Call(u8, Vec<E>),
}

const BINARY: &[(&str, u8)] = &[
    ("**", 12),
    ("*", 11),
    ("/", 11),
    ("%", 11),
    ("+", 10),
    ("-", 10),
    ("<<", 9),
    (">>", 9),
    ("<<<", 9),
    (">>>", 9),
    ("<", 8),
    ("<=", 8),
    (">", 8),
    (">=", 8),
    ("==", 7),
    ("!=", 7),
    ("===", 7),
    ("!==", 7),
    ("&", 6),
    ("^", 5),
    ("~^", 5),
    ("|", 4),
    ("&&", 3),
    ("||", 2),
];
const UNARY: &[&str] = &["+", "-", "!", "~", "&", "~&", "|", "~|", "^", "~^"];

fn leaf() -> impl Strategy<Value = E> {
    prop_oneof![
        (0u8..6).prop_map(E::Ident),
        prop_oneof![
            Just("0".to_owned()),
            Just("42".to_owned()),
            Just("8'hFF".to_owned()),
            Just("4'b10xz".to_owned()),
            Just("'sd7".to_owned()),
            Just("3'o7".to_owned()),
            Just("'1".to_owned()),
            Just("1.5".to_owned()),
        ]
        .prop_map(E::Num),
    ]
}

fn expr() -> impl Strategy<Value = E> {
    leaf().prop_recursive(6, 48, 4, |inner| {
        prop_oneof![
            (prop::sample::select(UNARY), inner.clone())
                .prop_map(|(o, e)| E::Unary(o, Box::new(e))),
            (prop::sample::select(BINARY), inner.clone(), inner.clone())
                .prop_map(|((o, p), a, b)| E::Binary(o, p, Box::new(a), Box::new(b))),
            (inner.clone(), inner.clone(), inner.clone()).prop_map(|(a, b, c)| E::Cond(
                Box::new(a),
                Box::new(b),
                Box::new(c)
            )),
            prop::collection::vec(inner.clone(), 1..4).prop_map(E::Concat),
            (inner.clone(), prop::collection::vec(inner.clone(), 1..3))
                .prop_map(|(n, v)| E::Repl(Box::new(n), v)),
            (0u8..6, inner.clone()).prop_map(|(i, e)| E::Index(i, Box::new(e))),
            (
                0u8..6,
                prop::sample::select(&[":", "+:", "-:"][..]),
                inner.clone(),
                inner.clone()
            )
                .prop_map(|(i, k, a, b)| E::Slice(i, k, Box::new(a), Box::new(b))),
            (0u8..3, prop::collection::vec(inner, 1..4)).prop_map(|(f, v)| E::Call(f, v)),
        ]
    })
}

fn name(i: u8) -> String {
    format!("{}", (b'a' + i) as char)
}

/// Precedence of a node as an operand (primaries and unary bind tightest).
fn prec(e: &E) -> u8 {
    match e {
        E::Binary(_, p, _, _) => *p,
        E::Cond(..) => 1,
        E::Unary(..) => 13,
        _ => 14,
    }
}

/// Source text with parentheses only where precedence requires them.
fn minimal(e: &E) -> String {
    let wrap = |s: String, yes: bool| if yes { format!("({s})") } else { s };
    let list = |v: &[E]| v.iter().map(minimal).collect::<Vec<_>>().join(", ");
    match e {
        E::Ident(i) => name(*i),
        E::Num(n) => n.clone(),
        E::Unary(o, x) => format!("{o}{}", wrap(minimal(x), prec(x) <= 13)),
        E::Binary(o, p, a, b) => format!(
            "{} {o} {}",
            wrap(minimal(a), prec(a) < *p),
            wrap(minimal(b), prec(b) <= *p)
        ),
        E::Cond(c, t, f) => format!(
            "{} ? {} : {}",
            wrap(minimal(c), prec(c) <= 1),
            minimal(t),
            minimal(f)
        ),
        E::Concat(v) => format!("{{{}}}", list(v)),
        E::Repl(n, v) => format!("{{{}{{{}}}}}", minimal(n), list(v)),
        E::Index(i, x) => format!("{}[{}]", name(*i), minimal(x)),
        E::Slice(i, k, a, b) => format!("{}[{}{k}{}]", name(*i), minimal(a), minimal(b)),
        E::Call(f, v) => format!("f{f}({})", list(v)),
    }
}

/// The crate printer's fully parenthesised form of the intended tree.
fn full(e: &E) -> String {
    let list = |v: &[E]| v.iter().map(full).collect::<Vec<_>>().join(", ");
    match e {
        E::Ident(i) => name(*i),
        E::Num(n) => n.clone(),
        E::Unary(o, x) => format!("({o}{})", full(x)),
        E::Binary(o, _, a, b) => format!("({} {o} {})", full(a), full(b)),
        E::Cond(c, t, f) => format!("({} ? {} : {})", full(c), full(t), full(f)),
        E::Concat(v) => format!("{{{}}}", list(v)),
        E::Repl(n, v) => format!("{{{}{{{}}}}}", full(n), list(v)),
        E::Index(i, x) => format!("{}[{}]", name(*i), full(x)),
        E::Slice(i, k, a, b) => format!("{}[{}{k}{}]", name(*i), full(a), full(b)),
        E::Call(f, v) => format!("f{f}({})", list(v)),
    }
}

fn parse_rhs(src_expr: &str) -> (SourceUnit, eda_frontend::ast::ExprId, usize) {
    let src = format!("module m; assign y = {src_expr}; endmodule");
    let p = parse_source(
        FileId::from_raw(0),
        "p.v",
        &src,
        &PreprocessOptions::default(),
        &mut NoIncludes,
    );
    let errors = p.diagnostics.len();
    let m = p.unit.module("m").expect("module");
    let ItemKind::ContAssign { assigns, .. } = p.unit.ast.items[p.unit.ast.list(m.items)[0]].kind
    else {
        panic!("no assign in {src}: {:?}", p.diagnostics)
    };
    let rhs = p.unit.ast.net_assigns[p.unit.ast.list(assigns)[0]].rhs;
    (p.unit, rhs, errors)
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(512))]

    #[test]
    fn printed_expressions_reparse_to_the_same_tree(e in expr()) {
        let text = minimal(&e);
        let (u, rhs, errors) = parse_rhs(&text);
        prop_assert_eq!(errors, 0, "{}", text);
        let printed = expr_to_string(&u.ast, rhs);
        prop_assert_eq!(&printed, &full(&e), "source: {}", text);
        // Printing is a fixpoint of parse ∘ print.
        let (u2, rhs2, errors2) = parse_rhs(&printed);
        prop_assert_eq!(errors2, 0);
        prop_assert_eq!(expr_to_string(&u2.ast, rhs2), printed);
    }

    #[test]
    fn token_soup_never_panics(toks in prop::collection::vec(prop::sample::select(&[
        "module", "endmodule", "begin", "end", "if", "else", "case", "endcase", "assign", "always",
        "@", "(", ")", "[", "]", "{", "}", ";", ",", ":", "?", "=", "<=", "+", "-", "*", "#",
        "a", "b", "8'hF", "1", "\"s\"", "`define", "`ifdef", "`endif", "`X", "(*", "*)", "generate",
        "for", "function", "endfunction", "input", "wire", "reg", ".", "'", "\n", "posedge", "or",
        "`define X(a) a", "`X(", "\\esc", "$f", "fork", "join", "typedef", "enum", "logic",
    ][..]), 0..160)) {
        let src = toks.join(" ");
        let mut sm = SourceMap::new();
        let (_, d) = parse_text(&mut sm, "soup.sv", &src, &PreprocessOptions::default());
        for x in d.items() {
            for l in &x.labels {
                prop_assert!(l.span.end as usize <= src.len());
            }
            let _ = sm.render(x);
        }
    }
}

const DEEP: usize = 100_000;

fn parse_deep(src: &str) -> SourceUnit {
    let p = parse_source(
        FileId::from_raw(0),
        "deep.v",
        src,
        &PreprocessOptions::default(),
        &mut NoIncludes,
    );
    assert!(p.diagnostics.is_empty(), "{:?}", &p.diagnostics[..1]);
    // Clone, compare and drop the AST: none of these may recurse.
    let copy = p.unit.clone();
    assert_eq!(copy, p.unit);
    p.unit
}

#[test]
fn deep_parentheses_unary_and_concatenation() {
    let src = format!(
        "module m; assign y = {}a{}; assign z = {}b; assign w = {}c{}; assign v = {}d{}; endmodule",
        "(".repeat(DEEP),
        ")".repeat(DEEP),
        "~".repeat(DEEP),
        "{".repeat(DEEP),
        "}".repeat(DEEP),
        "x ? ".repeat(DEEP),
        " : e".repeat(DEEP)
    );
    let u = parse_deep(&src);
    let m = u.module("m").unwrap();
    let rhs: Vec<_> = u
        .ast
        .list(m.items)
        .iter()
        .map(|&i| match u.ast.items[i].kind {
            ItemKind::ContAssign { assigns, .. } => u.ast.net_assigns[u.ast.list(assigns)[0]].rhs,
            _ => panic!(),
        })
        .collect();
    assert!(matches!(u.ast.exprs[rhs[0]].kind, ExprKind::Ident(_)));
    // Walk the unary chain iteratively.
    let (mut e, mut depth) = (rhs[1], 0);
    while let ExprKind::Unary { operand, .. } = u.ast.exprs[e].kind {
        e = operand;
        depth += 1;
    }
    assert_eq!(depth, DEEP);
    let s = expr_to_string(&u.ast, rhs[2]);
    assert_eq!(s.len(), 2 * DEEP + 1);
    let (mut e, mut depth) = (rhs[3], 0);
    while let ExprKind::Cond { then_e, .. } = u.ast.exprs[e].kind {
        e = then_e;
        depth += 1;
    }
    assert_eq!(depth, DEEP);
}

#[test]
fn deep_statements() {
    let src = format!(
        "module m; initial {}x = 1;{} always @* {} y = 0; endmodule",
        "begin ".repeat(DEEP),
        " end".repeat(DEEP),
        "if (a) y = 1; else ".repeat(DEEP)
    );
    let u = parse_deep(&src);
    let m = u.module("m").unwrap();
    let it = u.ast.list(m.items);
    let ItemKind::Initial(mut s) = u.ast.items[it[0]].kind else {
        panic!()
    };
    let mut depth = 0;
    while let StmtKind::Block { stmts, .. } = u.ast.stmts[s].kind {
        s = u.ast.list(stmts)[0];
        depth += 1;
    }
    assert_eq!(depth, DEEP);
    let ItemKind::Always { body, .. } = u.ast.items[it[1]].kind else {
        panic!()
    };
    let StmtKind::Timed { body: mut s, .. } = u.ast.stmts[body].kind else {
        panic!()
    };
    let mut depth = 0;
    while let StmtKind::If {
        else_s: Some(e), ..
    } = u.ast.stmts[s].kind
    {
        s = e;
        depth += 1;
    }
    assert_eq!(depth, DEEP);
}

#[test]
fn deep_generate_blocks_and_conditionals() {
    let src = format!(
        "{}module m; {} wire w; {} if (P) {} wire q; endmodule{}",
        "`ifdef UNDEF_X\n`else\n".repeat(DEEP / 10),
        "begin ".repeat(DEEP),
        "end ".repeat(DEEP),
        "if (P) ".repeat(DEEP),
        "\n`endif".repeat(DEEP / 10)
    );
    let u = parse_deep(&src);
    let m = u.module("m").unwrap();
    let it = u.ast.list(m.items);
    let mut i = it[0];
    let mut depth = 0;
    while let ItemKind::GenBlock { items, .. } = u.ast.items[i].kind {
        i = u.ast.list(items)[0];
        depth += 1;
    }
    assert_eq!(depth, DEEP);
    let mut i = it[1];
    let mut depth = 0;
    while let ItemKind::GenIf { then_item, .. } = u.ast.items[i].kind {
        i = then_item;
        depth += 1;
    }
    assert_eq!(depth, DEEP + 1);
}
