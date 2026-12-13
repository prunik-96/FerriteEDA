//! Error reporting and recovery: codes, exact spans, several errors per
//! file, no panics on truncated or garbled input.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use eda_core::{Severity, SourceMap};
use eda_frontend::{MAX_ERRORS, PreprocessOptions, SourceUnit, parse_text};

fn parse(src: &str) -> (SourceMap, SourceUnit, Vec<eda_core::Diagnostic>) {
    let mut sm = SourceMap::new();
    let (u, d) = parse_text(&mut sm, "e.v", src, &PreprocessOptions::default());
    (sm, u, d.into_vec())
}

/// `(code, snippet at the primary span)` of every error.
fn errors(sm: &SourceMap, d: &[eda_core::Diagnostic]) -> Vec<(String, String)> {
    let mut d: Vec<_> = d.iter().filter(|d| d.severity == Severity::Error).collect();
    d.sort_by_key(|d| d.primary_span().map(|s| s.start));
    d.into_iter()
        .map(|d| {
            (
                d.code.clone().unwrap_or_default(),
                d.primary_span()
                    .map(|s| sm.snippet(s).to_owned())
                    .unwrap_or_default(),
            )
        })
        .collect()
}

#[test]
fn recovery_reports_several_errors_per_file() {
    let src = "module a(input x, output reg y);
  wire [3:0 w;
  assign z = x +;
  always @(posedge x) begin
    y <= ;
    y = x
  end
  initial y = 1;
endmodule
module b; reg r; always r = r ** ; endmodule
module c; endmodule
";
    let (sm, u, d) = parse(src);
    assert_eq!(
        errors(&sm, &d),
        [
            ("V0201".into(), "w".into()),
            ("V0201".into(), ";".into()),
            ("V0201".into(), ";".into()),
            ("V0201".into(), "end".into()),
            ("V0201".into(), ";".into()),
        ]
    );
    let names: Vec<&str> = u.modules().map(|m| u.ast.name(m.name.name)).collect();
    assert_eq!(names, ["a", "b", "c"]);
    // Items after the errors are still there.
    let a = u.module("a").unwrap();
    assert_eq!(u.ast.list(a.items).len(), 2);
}

#[test]
fn missing_end_keywords() {
    let src = "module a; initial begin x = 1; endmodule
module b; always @* case (x) 1: y = 2; endmodule
module c; generate if (1) begin wire w; endmodule
module d
";
    let (sm, u, d) = parse(src);
    let e = errors(&sm, &d);
    assert_eq!(e[0], ("V0201".into(), "endmodule".into()));
    assert_eq!(e[1], ("V0201".into(), "endmodule".into()));
    assert!(e.len() >= 4, "{e:?}");
    assert_eq!(u.modules().count(), 4);
    let first = d.iter().find(|d| d.severity == Severity::Error).unwrap();
    assert!(
        first
            .labels
            .iter()
            .any(|l| !l.primary && sm.snippet(l.span) == "begin")
    );
}

#[test]
fn labels_and_lexical_errors() {
    let src = "module a; initial begin : x end : y endmodule : z\nmodule b; initial $display(\"abc\n); endmodule";
    let (sm, _, d) = parse(src);
    let e = errors(&sm, &d);
    assert_eq!(e[0], ("V0202".into(), "y".into()));
    assert_eq!(e[1], ("V0202".into(), "z".into()));
    assert_eq!(e[2].0, "V0001");
    assert_eq!(e[2].1, "\"abc");
}

#[test]
fn unsupported_constructs_are_errors_not_crashes() {
    let src = "module a; typedef struct packed { logic x; } s_t; endmodule
module b; int q [$]; endmodule
module c; initial x = '{1, 2}; endmodule
module d; module inner; endmodule endmodule";
    let mut sm = SourceMap::new();
    let opts = PreprocessOptions {
        language: Some(eda_frontend::Language::SystemVerilog),
        ..PreprocessOptions::default()
    };
    let (u, d) = parse_text(&mut sm, "e.sv", src, &opts);
    let e = errors(&sm, d.items());
    assert!(e.iter().filter(|(c, _)| c == "V0302").count() >= 3, "{e:?}");
    assert!(u.module("d").is_some());
}

#[test]
fn error_count_is_capped() {
    let src = "module m;\n".to_owned() + &"assign = ;\n".repeat(MAX_ERRORS * 3) + "endmodule\n";
    let (_, u, d) = parse(&src);
    let n = d.iter().filter(|d| d.severity == Severity::Error).count();
    assert_eq!(n, MAX_ERRORS + 1);
    assert!(u.module("m").is_some());
}

#[test]
fn every_prefix_and_garbling_is_handled() {
    let src = include_str!("data/gen.v");
    let mut cut = 0;
    while cut < src.len() {
        if src.is_char_boundary(cut) {
            let (_, _, d) = parse(&src[..cut]);
            for x in &d {
                for l in &x.labels {
                    assert!(l.span.start <= l.span.end && l.span.end as usize <= cut);
                }
            }
        }
        cut += 7;
    }
    // Swap every k-th token-ish chunk for punctuation.
    let bytes: Vec<u8> = src.bytes().collect();
    for k in [3usize, 5, 11, 17] {
        let mut b = bytes.clone();
        for i in (0..b.len()).step_by(k) {
            if b[i].is_ascii() {
                b[i] = b"(;)[]{}#@:,"[i % 11];
            }
        }
        let s = String::from_utf8(b).unwrap();
        let _ = parse(&s);
    }
}

#[test]
fn stray_block_ends_terminate() {
    // Found by the mutation stress run: `module end` used to loop forever.
    for src in [
        "module end",
        "module m; end endmodule",
        "module m; if (a) end endmodule",
        "module m; endcase join endgenerate endfunction endtask endmodule",
        "module m; always end endmodule",
        "module m; case (x) end endmodule",
        "module m(input a; initial begin endcase end endmodule",
    ] {
        let (_, u, d) = parse(src);
        assert!(d.iter().any(|d| d.severity == Severity::Error), "{src}");
        assert_eq!(u.modules().count(), 1, "{src}");
    }
}
