//! Restart policies.
//!
//! * **Glucose** (Audemard & Simon, IJCAI 2009/2012): restart when the
//!   short-term average LBD of learnt clauses exceeds the long-term average
//!   by a margin, with restart *blocking* when the trail is unusually long.
//!   Averages are bias-corrected exponential moving averages (Biere &
//!   Fröhlich, "Evaluating CDCL restart schemes", POS 2015).
//! * **Luby** (Luby, Sinclair & Zuckerman 1993): restart after
//!   `unit · luby(i)` conflicts.

/// Restart strategy.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Default)]
pub enum RestartPolicy {
    /// Dynamic LBD-based restarts with blocking.
    #[default]
    Glucose,
    /// Luby sequence with the given unit (conflicts).
    Luby {
        /// Conflicts per Luby unit.
        unit: u32,
    },
    /// Alternates Glucose ("focused") and Luby ("stable") phases of
    /// geometrically growing length.
    Hybrid,
}

/// Element `i` (0-based) of the Luby sequence 1,1,2,1,1,2,4,1,1,2,…
#[must_use]
pub fn luby(mut i: u64) -> u64 {
    let mut size = 1u64;
    let mut seq = 0u32;
    while size < i + 1 {
        seq += 1;
        size = 2 * size + 1;
    }
    while size - 1 != i {
        size = (size - 1) >> 1;
        seq -= 1;
        i %= size;
    }
    1u64 << seq
}

/// Bias-corrected exponential moving average.
#[derive(Copy, Clone, Debug)]
pub(crate) struct Ema {
    value: f64,
    alpha: f64,
    beta: f64,
    exp: f64,
}

impl Ema {
    pub(crate) fn new(alpha: f64) -> Self {
        Self {
            value: 0.0,
            alpha,
            beta: 1.0,
            exp: 1.0,
        }
    }

    pub(crate) fn update(&mut self, x: f64) {
        self.value += self.beta * (x - self.value);
        if self.beta > self.alpha {
            self.exp *= 1.0 - self.alpha;
            self.beta = self.alpha / (1.0 - self.exp).max(self.alpha);
            self.beta = self.beta.max(self.alpha);
        }
    }

    pub(crate) fn get(&self) -> f64 {
        self.value
    }
}

/// Restart controller state.
#[derive(Debug)]
pub(crate) struct Restarter {
    policy: RestartPolicy,
    lbd_fast: Ema,
    lbd_slow: Ema,
    trail: Ema,
    since_restart: u64,
    luby_index: u64,
    luby_limit: u64,
    /// Hybrid: `true` while in the stable (Luby) phase.
    stable: bool,
    phase_end: u64,
    phase_len: u64,
}

const GLUCOSE_K: f64 = 0.8;
const BLOCK_R: f64 = 1.4;
const MIN_CONFLICTS: u64 = 50;

impl Restarter {
    pub(crate) fn new(policy: RestartPolicy) -> Self {
        let mut r = Self {
            policy,
            lbd_fast: Ema::new(1.0 / 32.0),
            lbd_slow: Ema::new(1.0 / 16384.0),
            trail: Ema::new(1.0 / 5000.0),
            since_restart: 0,
            luby_index: 0,
            luby_limit: 0,
            stable: false,
            phase_end: 1000,
            phase_len: 1000,
        };
        r.luby_limit = r.luby_unit() * luby(0);
        r
    }

    fn luby_unit(&self) -> u64 {
        match self.policy {
            RestartPolicy::Luby { unit } => u64::from(unit.max(1)),
            _ => 512,
        }
    }

    /// `true` in a Luby-driven (stable) phase.
    pub(crate) fn is_stable(&self) -> bool {
        match self.policy {
            RestartPolicy::Glucose => false,
            RestartPolicy::Luby { .. } => true,
            RestartPolicy::Hybrid => self.stable,
        }
    }

    /// Records a conflict producing a clause of the given LBD, with the
    /// given trail length at the time of the conflict.
    pub(crate) fn on_conflict(&mut self, lbd: u32, trail_len: usize, total_conflicts: u64) {
        self.since_restart += 1;
        let lbd = f64::from(lbd);
        self.lbd_fast.update(lbd);
        self.lbd_slow.update(lbd);
        let t = trail_len as f64;
        // Glucose restart blocking: a much longer trail than usual suggests
        // we are approaching a model, so postpone the restart.
        if !self.is_stable()
            && total_conflicts > 10_000
            && self.since_restart >= MIN_CONFLICTS
            && t > BLOCK_R * self.trail.get()
        {
            self.since_restart = 0;
        }
        self.trail.update(t);
        if matches!(self.policy, RestartPolicy::Hybrid) && total_conflicts >= self.phase_end {
            self.stable = !self.stable;
            if !self.stable {
                self.phase_len = self.phase_len.saturating_mul(2);
            }
            self.phase_end = total_conflicts + self.phase_len;
            self.since_restart = 0;
            self.luby_index = 0;
            self.luby_limit = self.luby_unit() * luby(0);
        }
    }

    /// Whether to restart now.
    pub(crate) fn should_restart(&self) -> bool {
        if self.is_stable() {
            self.since_restart >= self.luby_limit
        } else {
            self.since_restart >= MIN_CONFLICTS
                && self.lbd_fast.get() * GLUCOSE_K > self.lbd_slow.get()
        }
    }

    /// Records that a restart happened.
    pub(crate) fn restarted(&mut self) {
        self.since_restart = 0;
        if self.is_stable() {
            self.luby_index += 1;
            self.luby_limit = self.luby_unit() * luby(self.luby_index);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn luby_sequence() {
        let v: Vec<u64> = (0..15).map(luby).collect();
        assert_eq!(v, [1, 1, 2, 1, 1, 2, 4, 1, 1, 2, 1, 1, 2, 4, 8]);
    }

    #[test]
    fn ema_bias_correction() {
        let mut e = Ema::new(0.01);
        e.update(5.0);
        assert!((e.get() - 5.0).abs() < 1e-9);
        for _ in 0..10_000 {
            e.update(2.0);
        }
        assert!((e.get() - 2.0).abs() < 1e-6);
    }

    #[test]
    fn glucose_restarts_on_lbd_spike() {
        let mut r = Restarter::new(RestartPolicy::Glucose);
        for c in 0..2000 {
            r.on_conflict(3, 100, c);
        }
        assert!(!r.should_restart());
        for c in 2000..2100 {
            r.on_conflict(30, 100, c);
        }
        assert!(r.should_restart());
        r.restarted();
        assert!(!r.should_restart());
    }

    #[test]
    fn luby_restarts() {
        let mut r = Restarter::new(RestartPolicy::Luby { unit: 10 });
        for c in 0..9 {
            r.on_conflict(3, 10, c);
            assert!(!r.should_restart());
        }
        r.on_conflict(3, 10, 9);
        assert!(r.should_restart());
        r.restarted();
        for c in 0..10 {
            r.on_conflict(3, 10, c);
        }
        assert!(r.should_restart());
    }
}
