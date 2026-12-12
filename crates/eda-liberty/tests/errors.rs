//! Malformed input: every error has the right kind and span; nothing
//! panics.
#![allow(clippy::unwrap_used)]

use eda_core::{FileId, SourceMap};
use eda_liberty::{LibertyError, parse_liberty};

const SMALL: &str = r#"library (t) {
  time_unit : "1ns";
  capacitive_load_unit (1, pf);
  leakage_power_unit : "1nW";
  lu_table_template (d2) { variable_1 : input_net_transition; variable_2 : total_output_net_capacitance; }
  cell (inv) {
    area : 1.25;
    pin (A) { direction : input; capacitance : 0.002; }
    pin (Y) { direction : output; function : "A'";
      timing () { related_pin : "A"; timing_sense : negative_unate;
        cell_rise (d2) { index_1 ("0.01, 0.1"); index_2 ("0.001, 0.01"); values ("0.01, 0.02", "0.03, 0.05"); }
      }
    }
  }
}
"#;

fn parse(s: &str) -> Result<eda_liberty::Library, LibertyError> {
    parse_liberty(s, FileId::from_raw(0))
}

/// Byte range of the `n`-th occurrence (0-based) of `needle`.
fn find(s: &str, needle: &str, n: usize) -> (u32, u32) {
    let i = s.match_indices(needle).nth(n).unwrap().0;
    (i as u32, (i + needle.len()) as u32)
}

fn span(e: &LibertyError) -> (u32, u32) {
    let s = e.span().unwrap();
    (s.start, s.end)
}

#[test]
fn small_library_parses() {
    let lib = parse(SMALL).unwrap();
    let c = &lib.cells[lib.cell("inv").unwrap()];
    let t = c.pins[1].timing[0].cell_rise.as_ref().unwrap();
    assert_eq!(t.index_1, [10.0, 100.0]);
    assert_eq!(t.index_2, [1.0, 10.0]);
    assert_eq!(lib.combinational().count(), 1);
}

#[test]
fn truncated_input_never_panics() {
    for cut in 0..SMALL.trim_end().len() {
        let Some(prefix) = SMALL.get(..cut) else {
            continue;
        };
        let e = parse(prefix).unwrap_err();
        let (a, b) = span(&e);
        assert!(a <= b && b as usize <= prefix.len(), "cut {cut}: {e:?}");
    }
    let e = parse(&SMALL[..SMALL.find("cell (inv)").unwrap()]).unwrap_err();
    assert!(matches!(e, LibertyError::UnexpectedEof { .. }));
    assert_eq!(span(&e), find(SMALL, "library", 0));
}

#[test]
fn unbalanced_braces() {
    let extra = format!("{SMALL}}}");
    let e = parse(&extra).unwrap_err();
    assert!(matches!(e, LibertyError::Syntax { .. }));
    assert_eq!(span(&e), (SMALL.len() as u32, SMALL.len() as u32 + 1));
    let missing = SMALL.replacen("capacitance : 0.002; }", "capacitance : 0.002; ", 1);
    let e = parse(&missing).unwrap_err();
    assert!(matches!(e, LibertyError::UnexpectedEof { .. }));
    // The remaining braces pair up so that `library` is left open.
    assert_eq!(span(&e), find(&missing, "library", 0));
}

#[test]
fn bad_units() {
    let s = SMALL.replace("\"1ns\"", "\"1parsec\"");
    let e = parse(&s).unwrap_err();
    assert!(matches!(&e, LibertyError::Unit { attribute, .. } if attribute == "time_unit"));
    assert_eq!(span(&e), find(&s, "1parsec", 0));
    let s = SMALL.replace("(1, pf)", "(1, xf)");
    let e = parse(&s).unwrap_err();
    assert_eq!(span(&e), find(&s, "xf", 0));
    let s = SMALL.replace("\"1nW\"", "\"-1nW\"");
    assert!(matches!(parse(&s).unwrap_err(), LibertyError::Unit { .. }));
}

#[test]
fn unknown_pin_in_function() {
    let s = SMALL.replace("\"A'\"", "\"A' & Q2\"");
    let e = parse(&s).unwrap_err();
    assert!(
        matches!(&e, LibertyError::UnknownPin { cell, pin, .. } if cell == "inv" && pin == "Q2")
    );
    assert_eq!(span(&e), find(&s, "Q2", 0));
    let s = SMALL.replace("related_pin : \"A\"", "related_pin : \"A Z\"");
    let e = parse(&s).unwrap_err();
    let (a, b) = span(&e);
    assert_eq!(&s[a as usize..b as usize], "Z");
}

#[test]
fn malformed_expressions_and_tables() {
    let s = SMALL.replace("\"A'\"", "\"A & (\"");
    let e = parse(&s).unwrap_err();
    assert!(matches!(e, LibertyError::Expression { .. }));
    let s = SMALL.replace("\"0.03, 0.05\"", "\"0.03\"");
    let e = parse(&s).unwrap_err();
    assert!(matches!(e, LibertyError::Semantic { .. }));
    let s = SMALL.replace("\"0.03, 0.05\"", "\"0.03, 0.0x5\"");
    let e = parse(&s).unwrap_err();
    assert!(matches!(&e, LibertyError::Number { text, .. } if text == "0.0x5"));
    assert_eq!(span(&e), find(&s, "0.0x5", 0));
    let s = SMALL.replace("cell_rise (d2)", "cell_rise (d3)");
    let e = parse(&s).unwrap_err();
    assert_eq!(span(&e), find(&s, "d3", 0));
    let s = SMALL.replace("\"0.01, 0.1\"", "\"0.1, 0.01\"");
    assert!(matches!(
        parse(&s).unwrap_err(),
        LibertyError::Semantic { .. }
    ));
    let s = SMALL.replace("direction : output;", "");
    assert!(matches!(
        parse(&s).unwrap_err(),
        LibertyError::Semantic { .. }
    ));
    let s = SMALL.replace("pin (Y)", "bus (Y)");
    assert!(matches!(
        parse(&s).unwrap_err(),
        LibertyError::Unsupported { .. }
    ));
}

#[test]
fn diagnostics_carry_the_span() {
    let s = SMALL.replace("\"A'\"", "\"A & B\"");
    let mut sm = SourceMap::new();
    let file = sm.add_file("t.lib", s.clone());
    let e = parse_liberty(&s, file).unwrap_err();
    let d = e.to_diagnostic(file);
    assert_eq!(d.code.as_deref(), Some("LIB-PIN"));
    let p = d.primary_span().unwrap();
    assert_eq!(
        (p.file, p.start, p.end),
        (file, find(&s, "B\"", 0).0, find(&s, "B\"", 0).0 + 1)
    );
    assert!(sm.render(&d).contains("unknown pin `B`"));
}

#[test]
fn garbage_never_panics() {
    let pieces = [
        "library", "(", ")", "{", "}", ":", ";", ",", "\"", "x", "\\", "/*", "*/", "//", "\n", " ",
        "cell", "pin", "1.5", "timing",
    ];
    let mut seed = 0x9E37_79B9_7F4A_7C15u64;
    for _ in 0..2000 {
        let mut s = String::new();
        for _ in 0..(seed % 40) {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            s.push_str(pieces[(seed % pieces.len() as u64) as usize]);
        }
        if let Err(e) = parse(&s) {
            let (a, b) = span(&e);
            assert!(a <= b && b as usize <= s.len());
        }
    }
}
