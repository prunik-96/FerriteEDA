//! Binary AIGER reader: must never panic on arbitrary bytes.
#![no_main]

use eda_ir::io::{AigerFormat, ReadOptions, read_aiger_with, to_aiger_bytes};
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    let mut input = b"aig ".to_vec();
    input.extend_from_slice(data);
    if let Ok(aig) = read_aiger_with(&input, ReadOptions { max_nodes: 1 << 16 }) {
        assert!(aig.check().is_ok());
        // The writer emits the ANDs reachable from sinks (dangling ones are
        // dropped by contract), so the round trip keeps exactly those, and
        // writing what was read back reproduces the same bytes.
        let bytes = to_aiger_bytes(&aig, AigerFormat::Binary).expect("write");
        let back = read_aiger_with(&bytes, ReadOptions { max_nodes: 1 << 20 }).expect("re-read");
        assert_eq!(back.num_ands(), aig.dfs_from_sinks(false).len());
        assert_eq!(
            to_aiger_bytes(&back, AigerFormat::Binary).expect("re-write"),
            bytes
        );
    }
});
