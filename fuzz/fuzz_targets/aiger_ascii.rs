//! ASCII AIGER reader: must never panic; accepted graphs must pass
//! `check()` and round-trip through both formats.
#![no_main]

use eda_ir::io::{AigerFormat, ReadOptions, read_aiger_with, to_aiger_bytes};
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    let mut input = b"aag ".to_vec();
    input.extend_from_slice(data);
    if let Ok(aig) = read_aiger_with(&input, ReadOptions { max_nodes: 1 << 16 }) {
        assert!(aig.check().is_ok());
        for f in [AigerFormat::Ascii, AigerFormat::Binary] {
            let bytes = to_aiger_bytes(&aig, f).expect("write");
            let back =
                read_aiger_with(&bytes, ReadOptions { max_nodes: 1 << 20 }).expect("re-read");
            assert_eq!(back.num_inputs(), aig.num_inputs());
            assert_eq!(back.num_outputs(), aig.num_outputs());
            assert_eq!(back.num_latches(), aig.num_latches());
            // Names and comments come back unchanged and the writer is
            // canonical, so writing what was read back reproduces the bytes.
            assert_eq!(back.comments(), aig.comments());
            assert_eq!(to_aiger_bytes(&back, f).expect("re-write"), bytes);
        }
    }
});
