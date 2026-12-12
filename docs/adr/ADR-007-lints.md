# ADR-007 — Lint policy

**Decision.** Workspace lints: `unsafe_code = forbid`, `missing_docs`,
`missing_debug_implementations`, `unreachable_pub`, `unused_qualifications`,
`rust_2018_idioms` warn; `clippy::pedantic` warn; `unwrap_used`,
`expect_used`, `dbg_macro`, `print_stdout`, `print_stderr` warn (allowed in
tests and binaries via `clippy.toml` / explicit `allow`); `todo` and
`unimplemented` deny. CI runs clippy with `-D warnings`.

Allowed pedantic lints, with reasons:
* `module_name_repetitions` — `eda_sat::SatError` reads better than `Error`.
* `similar_names`, `many_single_char_names` — algorithm code mirrors the
  papers' notation (`a`, `b`, `c`, `p`, `q`).
* `too_many_lines` — some algorithms (CDCL search, PDR blocking) are clearer
  as one function.
* `cast_possible_truncation`, `cast_precision_loss` — `u32` indices are
  checked at creation (`len_u32`), and statistics use `f64`.
* `doc_markdown` — EDA terms (AIGER, DIMACS, FRAIG) are not code.

`unreachable!()` is used only where a registration invariant makes the
branch impossible (query-engine downcasts) and carries a message; it is
never reachable from user input.
