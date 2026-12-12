# ADR-001 — Only implemented crates are workspace members

**Context.** The target architecture has ~20 crates (`eda-db`, `eda-gpu`,
`eda-synth`, `eda-place`, …), built over five sessions. Empty placeholder
crates would compile, but violate the "no stubs" rule, mislead readers about
what exists and rot.

**Decision.** `Cargo.toml` lists only crates with real implementations. A
crate is added by the stage that implements it, together with its tests.
Internal dependencies are declared once in `[workspace.dependencies]` with a
`version` so path dependencies are never wildcards (cargo-deny `wildcards =
"deny"`). The fuzz package lives in `fuzz/` with its own workspace (nightly,
sanitizer flags) and is excluded from the main one.

**Consequences.** `cargo build --workspace` reflects the true state; the
HANDOFF file lists the planned crates and their contracts
(`docs/api-contracts.md`) instead of code shells.
