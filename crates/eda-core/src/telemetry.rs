//! Telemetry conventions built on `tracing`.
//!
//! Library crates only *emit* `tracing` spans and events; they never install
//! a subscriber. Binaries choose the sink: the `subscriber` feature of this
//! crate offers a formatted stderr subscriber, and OpenTelemetry export is
//! attached in binaries through `tracing-opentelemetry` (ADR-006), because
//! `tracing` spans map one-to-one onto OTel spans.
//!
//! Conventions:
//! * span names are `crate::phase` (e.g. `eda_ir::strash`, `eda_sat::solve`);
//! * size fields are `nodes`, `edges`, `clauses`, `vars`;
//! * durations are reported by [`PhaseTimer`] in field `elapsed_ms`.

use std::time::{Duration, Instant};

/// RAII timer: logs the elapsed time of a phase at `DEBUG` level when
/// dropped and accumulates it into an optional [`PhaseStats`] slot.
#[derive(Debug)]
#[must_use = "the timer measures until it is dropped"]
pub struct PhaseTimer {
    name: &'static str,
    start: Instant,
}

impl PhaseTimer {
    /// Starts timing `name`.
    pub fn start(name: &'static str) -> Self {
        tracing::trace!(phase = name, "phase start");
        Self {
            name,
            start: Instant::now(),
        }
    }

    /// Elapsed time so far.
    #[must_use]
    pub fn elapsed(&self) -> Duration {
        self.start.elapsed()
    }

    /// Stops the timer and returns the elapsed time.
    #[must_use]
    pub fn stop(self) -> Duration {
        self.elapsed()
    }
}

impl Drop for PhaseTimer {
    fn drop(&mut self) {
        let ms = self.start.elapsed().as_secs_f64() * 1e3;
        tracing::debug!(phase = self.name, elapsed_ms = ms, "phase end");
    }
}

/// Accumulated wall-clock time and call counts per named phase.
///
/// Phases are stored in first-seen order so reports are deterministic.
#[derive(Debug, Default, Clone)]
pub struct PhaseStats {
    entries: Vec<(&'static str, Duration, u64)>,
}

impl PhaseStats {
    /// Creates an empty table.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Adds `d` to phase `name`.
    pub fn record(&mut self, name: &'static str, d: Duration) {
        if let Some(e) = self.entries.iter_mut().find(|e| e.0 == name) {
            e.1 += d;
            e.2 += 1;
        } else {
            self.entries.push((name, d, 1));
        }
    }

    /// Runs `f`, recording its duration under `name`.
    pub fn time<R>(&mut self, name: &'static str, f: impl FnOnce() -> R) -> R {
        let t = Instant::now();
        let r = f();
        self.record(name, t.elapsed());
        r
    }

    /// `(name, total duration, calls)` in first-seen order.
    #[must_use]
    pub fn entries(&self) -> &[(&'static str, Duration, u64)] {
        &self.entries
    }

    /// Total time of phase `name`.
    #[must_use]
    pub fn total(&self, name: &str) -> Duration {
        self.entries
            .iter()
            .find(|e| e.0 == name)
            .map_or(Duration::ZERO, |e| e.1)
    }

    /// Renders a fixed-width table.
    #[must_use]
    pub fn report(&self) -> String {
        use std::fmt::Write as _;
        let mut s = String::from("phase                            calls     total_ms\n");
        for (name, d, n) in &self.entries {
            let _ = writeln!(s, "{name:<32} {n:>5} {:>12.3}", d.as_secs_f64() * 1e3);
        }
        s
    }
}

/// Installs a formatted stderr subscriber filtered by `RUST_LOG`
/// (default `info`). Returns `false` if a global subscriber already exists.
#[cfg(feature = "subscriber")]
#[must_use]
pub fn init_subscriber() -> bool {
    use tracing_subscriber::EnvFilter;
    let filter = EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info"));
    tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_writer(std::io::stderr)
        .try_init()
        .is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stats_accumulate_in_order() {
        let mut s = PhaseStats::new();
        s.record("b", Duration::from_millis(2));
        s.record("a", Duration::from_millis(1));
        s.record("b", Duration::from_millis(3));
        let names: Vec<_> = s.entries().iter().map(|e| e.0).collect();
        assert_eq!(names, vec!["b", "a"]);
        assert_eq!(s.total("b"), Duration::from_millis(5));
        assert_eq!(s.entries()[0].2, 2);
        let x = s.time("c", || 41 + 1);
        assert_eq!(x, 42);
        assert!(s.report().contains("c "));
    }

    #[test]
    fn timer_measures() {
        let t = PhaseTimer::start("test");
        let d = t.stop();
        assert!(d < Duration::from_secs(5));
    }
}
