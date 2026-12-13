# ADR-014 — Telemetry

**Decision.** Libraries emit `tracing` spans/events only (no global
subscriber, no printing). `eda_core::telemetry` provides `PhaseTimer` /
`PhaseStats` for cheap structured timing, and `init_subscriber` behind the
`subscriber` feature for binaries. OpenTelemetry export is a binary-level
concern for the later `eda-cli`/`eda-server` crates (tracing-opentelemetry
layer), so libraries stay dependency-light.
