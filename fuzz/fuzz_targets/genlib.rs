//! Genlib reader: must never panic; every diagnostic span lies in the
//! input; an accepted library round-trips through the writer.
#![no_main]

use eda_core::{FileId, SourceMap};
use eda_map::cell::{read_genlib, write_genlib};
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    if data.len() > 1 << 14 {
        return;
    }
    let Ok(text) = std::str::from_utf8(data) else {
        return;
    };
    let mut sm = SourceMap::new();
    let file = sm.add_file("fuzz.genlib", text);
    let diags = match read_genlib(text, file) {
        Ok((lib, warnings)) => {
            for (_, c) in lib.cells().iter_enumerated() {
                assert_eq!(c.truth, c.expr.truth());
                assert!(c.pins.len() <= 6);
            }
            let again = write_genlib(&lib);
            let (lib2, _) =
                read_genlib(&again, FileId::from_raw(0)).expect("written library reads back");
            assert_eq!(lib.cells().as_slice(), lib2.cells().as_slice());
            warnings
        }
        Err(e) => {
            assert!(e.diagnostics.has_errors());
            e.diagnostics
        }
    };
    for d in diags.items() {
        for l in &d.labels {
            assert!(l.span.end as usize <= text.len());
        }
        let _ = sm.render(d);
    }
});
