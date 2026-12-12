//! Liberty reader: must never panic on any bytes; every error span lies in
//! the input; on success, every function evaluates and every table looks
//! up without panicking.
#![no_main]

use eda_core::{Ff, Ps, SourceMap};
use eda_liberty::parse_liberty;
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    if data.len() > 1 << 16 {
        return;
    }
    let Ok(text) = std::str::from_utf8(data) else {
        return;
    };
    let mut sm = SourceMap::new();
    let file = sm.add_file("fuzz.lib", text);
    match parse_liberty(text, file) {
        Ok(lib) => {
            for c in lib.cells.iter() {
                let n = c.num_inputs();
                for p in &c.pins {
                    if let Some(f) = &p.function {
                        if n <= 16 {
                            let _ = f.truth_table(n);
                        }
                        let _ = f.to_liberty(|i| format!("v{i}"));
                    }
                    for a in &p.timing {
                        for t in [
                            &a.cell_rise,
                            &a.cell_fall,
                            &a.rise_transition,
                            &a.fall_transition,
                        ]
                        .into_iter()
                        .flatten()
                        {
                            let _ = t.lookup(Ps(1.0), Ff(1.0));
                        }
                    }
                }
            }
            let _ = lib.combinational().count();
        }
        Err(e) => {
            if let Some(s) = e.span() {
                assert!(s.start <= s.end && s.end as usize <= text.len());
            }
            let _ = sm.render(&e.to_diagnostic(file));
        }
    }
});
