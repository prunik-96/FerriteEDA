# ADR-008 — Toolchain, MSRV, supply chain

**Decision.**
* `rust-toolchain.toml` pins **1.97.0** (rustfmt, clippy) for reproducible
  builds; edition 2024, resolver 3.
* MSRV is **1.88** (`rust-version`; let-chains). CI checks it with
  `cargo +1.88 check --workspace --all-targets` (verified locally).
* `deny.toml`: licence allow-list (permissive only; MPL-2.0 file-level
  copyleft accepted), advisories with yanked = deny, unknown registries and
  git sources denied, wildcard dependencies denied, `openssl` banned.
  CaDiCaL's licence is clarified as MIT.
* `cargo vet` with imported audits from major vendors runs in CI; an SBOM
  (CycloneDX JSON) is produced per CI run and uploaded as an artifact.
* Dependencies are deliberately few: rustc-hash, hashbrown, rayon,
  thiserror, tracing (+ subscriber in binaries), anyhow/miette in binaries,
  proptest/criterion for tests. CaDiCaL is optional (feature `cadical`).
* Licence: `Apache-2.0 OR MIT`.
