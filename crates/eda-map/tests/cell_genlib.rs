//! Genlib reader and expression parser: the test library, property tests
//! of expressions against truth tables, and robustness on corrupted input.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use eda_core::{FileId, SourceMap};
use eda_ir::tt::VAR_MASKS;
use eda_map::cell::{Library, parse_expr, read_genlib};
use proptest::prelude::*;

const CELLS: &str = include_str!("data/cells.genlib");

fn library() -> Library {
    let (lib, warnings) = read_genlib(CELLS, FileId::from_raw(0)).unwrap();
    assert!(warnings.items().is_empty(), "{warnings:?}");
    lib
}

#[test]
fn the_test_library_reads_cleanly() {
    let lib = library();
    assert_eq!(lib.len(), 37);
    let id = |n: &str| lib.cell_by_name(n).unwrap();
    assert_eq!(lib.inverter(), Some(id("inv1")));
    assert_eq!(lib.buffer(), Some(id("buf1")));
    assert_eq!(lib.const0(), Some(id("zero")));
    assert_eq!(lib.const1(), Some(id("one")));
    let [a, b, c, d, e, f] = VAR_MASKS;
    let check = |n: &str, t: u64| assert_eq!(lib.cell(id(n)).truth, t, "{n}");
    check("aoi222", !((a & b) | (c & d) | (e & f)));
    check("oai221", !((a | b) & (c | d) & e));
    check("mux2", (c & b) | (!c & a));
    check("maj3", (a & b) | (a & c) | (b & c));
    check("xor3", a ^ b ^ c);
    check("nand2b", !(!a & b));
    for (_, cell) in lib.cells().iter_enumerated() {
        assert!(cell.has_full_support(), "{}", cell.name);
    }
}

#[test]
fn diagnostics_render_with_file_and_line() {
    let mut sm = SourceMap::new();
    let text = "GATE ok 1 Y=A; PIN * NONINV 1 9 1 0 1 0\nGATE bad 1 Y=A+(B;\n";
    let f = sm.add_file("lib.genlib", text);
    let e = read_genlib(text, f).unwrap_err();
    let r = sm.render(&e.diagnostics.items()[0]);
    assert!(r.contains("error[GENLIB010]"), "{r}");
    assert!(r.contains("--> lib.genlib:2:16"), "{r}");
}

/// A random expression and its truth table over 6 variables.
#[derive(Clone, Debug)]
enum Ast {
    Var(u8),
    Const(bool),
    Not(Box<Ast>),
    Bin(u8, Box<Ast>, Box<Ast>),
}

fn ast() -> impl Strategy<Value = Ast> {
    let leaf = prop_oneof![
        8 => (0u8..6).prop_map(Ast::Var),
        1 => any::<bool>().prop_map(Ast::Const),
    ];
    leaf.prop_recursive(6, 48, 2, |inner| {
        prop_oneof![
            inner.clone().prop_map(|a| Ast::Not(Box::new(a))),
            (0u8..3, inner.clone(), inner).prop_map(|(o, a, b)| Ast::Bin(
                o,
                Box::new(a),
                Box::new(b)
            )),
        ]
    })
}

fn eval(a: &Ast) -> u64 {
    match a {
        Ast::Var(v) => VAR_MASKS[usize::from(*v)],
        Ast::Const(c) => {
            if *c {
                u64::MAX
            } else {
                0
            }
        }
        Ast::Not(x) => !eval(x),
        Ast::Bin(0, x, y) => eval(x) & eval(y),
        Ast::Bin(1, x, y) => eval(x) ^ eval(y),
        Ast::Bin(_, x, y) => eval(x) | eval(y),
    }
}

/// Prints `a` with syntax variants chosen by `style` bits. Every operand is
/// parenthesised, so precedence is exercised by `flat` below.
fn print(a: &Ast, style: &mut impl Iterator<Item = u8>, out: &mut String) {
    let mut s = || style.next().unwrap_or(0);
    match a {
        Ast::Var(v) => out.push_str(["a", "b1", "c_x", "D[0]", "e.e", "F"][usize::from(*v)]),
        Ast::Const(c) => out.push_str(if *c { "CONST1" } else { "CONST0" }),
        Ast::Not(x) => {
            if s() % 2 == 0 {
                out.push_str("!(");
                print(x, style, out);
                out.push(')');
            } else {
                out.push('(');
                print(x, style, out);
                out.push_str(")'");
            }
        }
        Ast::Bin(o, x, y) => {
            let op = match (o, s() % 3) {
                (0, 0) => "*",
                (0, 1) => " & ",
                (0, _) => " ",
                (1, _) => "^",
                (_, 0) => "+",
                _ => " | ",
            };
            out.push('(');
            print(x, style, out);
            out.push(')');
            out.push_str(op);
            out.push('(');
            print(y, style, out);
            out.push(')');
        }
    }
}

/// Prints a sum of products without parentheses: `t0 + t1 + ...` where
/// each term is a product of possibly complemented literals, and the
/// expected function.
fn flat_sop(terms: &[Vec<(u8, bool)>]) -> (String, u64) {
    let names = ["a", "b", "c", "d", "e", "f"];
    let mut s = String::new();
    let mut f = 0u64;
    for (i, t) in terms.iter().enumerate() {
        if i > 0 {
            s.push_str(if i % 2 == 0 { " + " } else { "|" });
        }
        let mut p = u64::MAX;
        for (j, &(v, neg)) in t.iter().enumerate() {
            if j > 0 {
                s.push_str(["*", " ", "&"][j % 3]);
            }
            let name = names[usize::from(v)];
            let m = VAR_MASKS[usize::from(v)];
            if neg {
                if j % 2 == 0 {
                    s.push('!');
                    s.push_str(name);
                } else {
                    s.push_str(name);
                    s.push('\'');
                }
                p &= !m;
            } else {
                s.push_str(name);
                p &= m;
            }
        }
        f |= p;
    }
    (s, f)
}

/// Truth table of the parsed text with variables renamed to their AST
/// index (the parser numbers variables by first appearance).
fn parsed_truth(text: &str, names: &[&str]) -> u64 {
    let p = parse_expr(text, FileId::from_raw(0), 0).unwrap();
    let map: Vec<u8> = p
        .vars
        .iter()
        .map(|(n, _)| names.iter().position(|m| m == n).unwrap() as u8)
        .collect();
    p.expr.remap(&map, 6).unwrap().truth()
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(512))]

    #[test]
    fn expressions_match_truth_tables(a in ast(), style in proptest::collection::vec(any::<u8>(), 64)) {
        let mut text = String::new();
        print(&a, &mut style.into_iter(), &mut text);
        let names = ["a", "b1", "c_x", "D[0]", "e.e", "F"];
        prop_assert_eq!(parsed_truth(&text, &names), eval(&a), "{}", text);
    }

    #[test]
    fn precedence_of_flat_sums_of_products(
        terms in proptest::collection::vec(proptest::collection::vec((0u8..6, any::<bool>()), 1..5), 1..6),
    ) {
        let (text, f) = flat_sop(&terms);
        prop_assert_eq!(parsed_truth(&text, &["a", "b", "c", "d", "e", "f"]), f, "{}", text);
    }

    #[test]
    fn xor_binds_between_and_and_or(x in 0u8..6, y in 0u8..6, z in 0u8..6, w in 0u8..6) {
        let n = ["a", "b", "c", "d", "e", "f"];
        let m = |v: u8| VAR_MASKS[usize::from(v)];
        let (a, b, c, d) = (n[usize::from(x)], n[usize::from(y)], n[usize::from(z)], n[usize::from(w)]);
        let text = format!("{a}+{b}^{c}*{d}");
        prop_assert_eq!(parsed_truth(&text, &n), m(x) | (m(y) ^ (m(z) & m(w))));
    }

    #[test]
    fn corrupted_libraries_never_panic(edits in proptest::collection::vec((any::<usize>(), any::<u8>()), 1..16)) {
        let mut bytes = CELLS.as_bytes().to_vec();
        for (pos, b) in edits {
            let i = pos % bytes.len();
            bytes[i] = b;
        }
        let text = String::from_utf8_lossy(&bytes);
        match read_genlib(&text, FileId::from_raw(0)) {
            Ok((lib, _)) => {
                for (_, c) in lib.cells().iter_enumerated() {
                    prop_assert_eq!(c.truth, c.expr.truth());
                    prop_assert!(c.pins.len() <= 6);
                }
            }
            Err(e) => prop_assert!(e.diagnostics.has_errors()),
        }
    }
}
