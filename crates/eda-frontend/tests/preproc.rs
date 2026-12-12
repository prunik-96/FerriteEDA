//! Preprocessor: macros with arguments, nested conditionals, includes,
//! pasting, stringification, limits, and spans through expansions.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use eda_core::{Diagnostic, FileId, SourceMap, Span};
use eda_frontend::ast::{ExprKind, ItemKind, SourceUnit};
use eda_frontend::print::expr_to_string;
use eda_frontend::{IncludeResolver, NoIncludes, ParsedFile, PreprocessOptions, parse_source};
use std::fmt::Write as _;
use std::sync::Arc;

/// In-memory include files registered in a `SourceMap`.
struct MemFs {
    files: Vec<(String, FileId, Arc<str>)>,
}

impl IncludeResolver for MemFs {
    fn resolve(&mut self, name: &str, _from: FileId) -> Option<(FileId, Arc<str>)> {
        self.files
            .iter()
            .find(|(n, _, _)| n == name)
            .map(|(_, f, t)| (*f, t.clone()))
    }
}

fn parse_with(
    src: &str,
    opts: &PreprocessOptions,
    incs: &[(&str, &str)],
) -> (SourceMap, ParsedFile) {
    let mut sm = SourceMap::new();
    let main = sm.add_file("main.v", src);
    let mut fs = MemFs { files: Vec::new() };
    for (n, t) in incs {
        let f = sm.add_file(*n, *t);
        fs.files.push(((*n).to_owned(), f, (*t).into()));
    }
    let p = parse_source(main, "main.v", src, opts, &mut fs);
    (sm, p)
}

fn parse(src: &str) -> (SourceMap, ParsedFile) {
    parse_with(src, &PreprocessOptions::default(), &[])
}

fn rhs_list(u: &SourceUnit) -> Vec<String> {
    let mut out = Vec::new();
    for m in u.modules() {
        for &i in u.ast.list(m.items) {
            if let ItemKind::ContAssign { assigns, .. } = u.ast.items[i].kind {
                for &a in u.ast.list(assigns) {
                    out.push(expr_to_string(&u.ast, u.ast.net_assigns[a].rhs));
                }
            }
        }
    }
    out
}

fn codes(d: &[Diagnostic]) -> Vec<&str> {
    d.iter().filter_map(|d| d.code.as_deref()).collect()
}

#[test]
fn macros_with_arguments_and_defaults() {
    let (_, p) = parse(
        "`define MAX(a, b) ((a) > (b) ? (a) : (b))
         `define F(x, y = 7) x + y
         `define G(x) `F(x)
         `define EMPTY
         `define LONG(a) a \\
                 + 1
         module m;
           assign o = `MAX(p, q);
           assign o = `F(1);
           assign o = `F(1, 2);
           assign o = `F(1, );
           assign o = `G(`G(3));
           assign o = `MAX(f(a, b), {c, d});
           assign o = `LONG(z) `EMPTY ;
         endmodule",
    );
    assert!(p.diagnostics.is_empty(), "{:#?}", p.diagnostics);
    assert_eq!(
        rhs_list(&p.unit),
        [
            "((p > q) ? p : q)",
            "(1 + 7)",
            "(1 + 2)",
            "(1 + 7)",
            "((3 + 7) + 7)",
            "((f(a, b) > {c, d}) ? f(a, b) : {c, d})",
            "(z + 1)"
        ]
    );
}

#[test]
fn nested_conditionals() {
    let src = "`define A
        `ifdef A
          `ifndef B
            `ifdef C module wrong1; endmodule
            `elsif A module ok1; endmodule
            `else module wrong2; endmodule
            `endif
          `else module wrong3; endmodule
          `endif
          `undef A
          `ifdef A module wrong4; endmodule `else module ok2; endmodule `endif
        `elsif B module wrong5; endmodule
        `endif
        `ifdef UNDEFINED_ONE `bad_directive_is_never_seen \"unterminated
        `endif";
    let (_, p) = parse(src);
    assert!(p.diagnostics.is_empty(), "{:#?}", p.diagnostics);
    let names: Vec<&str> = p
        .unit
        .modules()
        .map(|m| p.unit.ast.name(m.name.name))
        .collect();
    assert_eq!(names, ["ok1", "ok2"]);
}

#[test]
fn includes_and_guards() {
    let defs = "`ifndef DEFS\n`define DEFS\n`define W 4\n`include \"more.vh\"\n`endif\n";
    let more = "`define V (`W * 2)\n";
    let (sm, p) = parse_with(
        "`include \"defs.vh\"\n`include \"defs.vh\"\nmodule m; assign o = `V; endmodule\n",
        &PreprocessOptions::default(),
        &[("defs.vh", defs), ("more.vh", more)],
    );
    assert!(p.diagnostics.is_empty(), "{:#?}", p.diagnostics);
    assert_eq!(rhs_list(&p.unit), ["(4 * 2)"]);
    assert_eq!(p.includes.len(), 2);
    assert_eq!(sm.file(p.includes[0]).unwrap().name, "defs.vh");

    let (_, p) = parse("`include \"missing.vh\"\nmodule m; endmodule");
    assert_eq!(codes(&p.diagnostics), ["V0105"]);
    assert_eq!(p.unit.modules().count(), 1);

    let (_, p) = parse_with(
        "`include \"self.vh\"",
        &PreprocessOptions::default(),
        &[("self.vh", "`include \"self.vh\"\n")],
    );
    assert_eq!(codes(&p.diagnostics), ["V0106"]);
}

#[test]
fn pasting_stringification_and_predefines() {
    let opts = PreprocessOptions {
        defines: vec![
            ("WIDTH".into(), "16".into()),
            ("FLAG".into(), String::new()),
        ],
        ..PreprocessOptions::default()
    };
    let (_, p) = parse_with(
        "`define NAME(p, s) p``_``s
         `define STR(x) `\"x`\"
         `ifdef FLAG
         module `NAME(top, core); assign o = `WIDTH; assign s = `STR(a + b); endmodule
         `endif",
        &opts,
        &[],
    );
    assert!(p.diagnostics.is_empty(), "{:#?}", p.diagnostics);
    assert!(p.unit.module("top_core").is_some());
    assert_eq!(rhs_list(&p.unit), ["16", "\"a + b\""]);
}

#[test]
fn errors_and_limits() {
    let (_, p) = parse("`define A `B\n`define B `A\nmodule m; assign o = `A; endmodule");
    assert_eq!(codes(&p.diagnostics)[0], "V0106");
    let (_, p) = parse("module m; assign o = `NOPE; endmodule");
    assert!(codes(&p.diagnostics).contains(&"V0103"));
    let (_, p) =
        parse("`define F(a, b) a\nmodule m; assign o = `F(1, 2, 3); assign o = `F; endmodule");
    assert_eq!(codes(&p.diagnostics)[..2], ["V0104", "V0104"]);
    let (_, p) = parse("`ifdef X\nmodule m; endmodule");
    assert_eq!(codes(&p.diagnostics), ["V0102"]);
    let (_, p) = parse("`endif\n`else\n");
    assert_eq!(codes(&p.diagnostics), ["V0102", "V0102"]);
    // Exponential expansion hits the token limit instead of exhausting memory.
    let mut src = String::from("`define M0 x\n");
    for i in 1..=40 {
        writeln!(src, "`define M{i} `M{} `M{}", i - 1, i - 1).unwrap();
    }
    src.push_str("module m; assign o = {`M40}; endmodule\n");
    let (_, p) = parse(&src);
    assert!(codes(&p.diagnostics).contains(&"V0106"));
}

#[test]
fn spans_map_to_call_site_and_definition() {
    let src = "`define W (3 + 4)\n`define BAD (1 + )\nmodule m;\n  assign o = `W;\n  assign p = `BAD;\nendmodule\n";
    let (sm, p) = parse(src);
    // AST span of the expanded expression = the macro call.
    let m = p.unit.module("m").unwrap();
    let ItemKind::ContAssign { assigns, .. } = p.unit.ast.items[p.unit.ast.list(m.items)[0]].kind
    else {
        panic!()
    };
    let rhs = p.unit.ast.net_assigns[p.unit.ast.list(assigns)[0]].rhs;
    assert!(matches!(
        p.unit.ast.exprs[rhs].kind,
        ExprKind::Binary { .. }
    ));
    assert_eq!(sm.snippet(p.unit.ast.exprs[rhs].span), "`W");
    // The error inside `BAD: primary at the call, secondary labels at the
    // macro body token and at the definition.
    assert_eq!(p.diagnostics.len(), 1, "{:#?}", p.diagnostics);
    let d = &p.diagnostics[0];
    let primary = d.primary_span().unwrap();
    assert_eq!(sm.snippet(primary), "`BAD");
    let secondary: Vec<Span> = d
        .labels
        .iter()
        .filter(|l| !l.primary)
        .map(|l| l.span)
        .collect();
    assert_eq!(secondary.len(), 2);
    assert_eq!(sm.snippet(secondary[0]), ")");
    assert_eq!(sm.snippet(secondary[1]), "BAD");
    let rendered = sm.render(d);
    assert!(rendered.contains("main.v:5:14"), "{rendered}");
    assert!(
        rendered.contains("in expansion of macro `BAD`"),
        "{rendered}"
    );
    // Expansion records.
    assert_eq!(p.expansions.len(), 2);
    assert_eq!(sm.snippet(p.expansions[1].call_site), "`BAD");
}

#[test]
fn macro_arguments_keep_their_own_spans() {
    let src = "`define ID(x) x\nmodule m; assign o = `ID(a +);\nendmodule\n";
    let (sm, p) = parse(src);
    assert_eq!(p.diagnostics.len(), 1);
    // `;` follows the call; the error is at the `)` closing the argument
    // list... which belongs to the call site: the primary label is in the file.
    let span = p.diagnostics[0].primary_span().unwrap();
    assert!(!sm.snippet(span).is_empty());
}

#[test]
fn no_includes_resolver() {
    let p = parse_source(
        FileId::from_raw(0),
        "x.v",
        "`include \"a.vh\"",
        &PreprocessOptions::default(),
        &mut NoIncludes,
    );
    assert_eq!(codes(&p.diagnostics), ["V0105"]);
}
