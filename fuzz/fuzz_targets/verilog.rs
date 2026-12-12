//! Verilog front end: must never panic or hang on any bytes; every
//! diagnostic span lies in a registered file; printing every expression
//! of the AST works.
#![no_main]

use eda_core::{FileId, SourceMap};
use eda_frontend::print::expr_to_string;
use eda_frontend::{Language, NoIncludes, PreprocessOptions, parse_source};
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    if data.len() > 1 << 16 {
        return;
    }
    let Ok(text) = std::str::from_utf8(data) else {
        return;
    };
    let mut sm = SourceMap::new();
    let file = sm.add_file("fuzz.sv", text);
    for lang in [Language::Verilog2005, Language::SystemVerilog] {
        let opts = PreprocessOptions {
            language: Some(lang),
            ..PreprocessOptions::default()
        };
        let p = parse_source(file, "fuzz.sv", text, &opts, &mut NoIncludes);
        for d in &p.diagnostics {
            for l in &d.labels {
                assert_eq!(l.span.file, FileId::from_raw(0));
                assert!(l.span.start <= l.span.end && l.span.end as usize <= text.len());
            }
            let _ = sm.render(d);
        }
        let ast = &p.unit.ast;
        for (id, _) in ast.exprs.iter_enumerated() {
            let _ = expr_to_string(ast, id);
        }
    }
});
