//! Deterministic, platform-independent random number generation.
//!
//! [`DetRng`] is xoshiro256** (Blackman & Vigna, "Scrambled linear
//! pseudorandom number generators", ACM TOMS 2021) seeded through
//! SplitMix64. It is implemented here (not taken from `rand`) so that the
//! exact output sequence is part of *our* compatibility contract: a design,
//! a seed and a binary version reproduce results bit-for-bit (principle 4).
//!
//! Parallel determinism: never share one generator across threads. Instead
//! derive per-task generators with [`DetRng::fork`] keyed by a *logical*
//! task id (e.g. the node index or chunk number), so results are independent
//! of scheduling and thread count.

use crate::hash::mix64;

/// SplitMix64 generator (Steele, Lea & Flood, OOPSLA 2014).
///
/// Used for seeding and as a cheap stateless hash-stream.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SplitMix64 {
    state: u64,
}

impl SplitMix64 {
    /// Creates a generator from a seed.
    #[must_use]
    pub const fn new(seed: u64) -> Self {
        Self { state: seed }
    }

    /// Next 64-bit output.
    #[inline]
    pub fn next_u64(&mut self) -> u64 {
        self.state = self.state.wrapping_add(0x9e37_79b9_7f4a_7c15);
        mix64(self.state)
    }
}

/// xoshiro256** — the platform's deterministic RNG.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DetRng {
    s: [u64; 4],
}

impl DetRng {
    /// Creates a generator from a 64-bit seed (expanded with SplitMix64,
    /// which guarantees a non-zero state).
    #[must_use]
    pub fn seed_from_u64(seed: u64) -> Self {
        let mut sm = SplitMix64::new(seed);
        Self {
            s: [sm.next_u64(), sm.next_u64(), sm.next_u64(), sm.next_u64()],
        }
    }

    /// Derives an independent generator for logical stream `stream`.
    ///
    /// Does not advance `self`; `fork(i)` is a pure function of the current
    /// state and `i`.
    #[must_use]
    pub fn fork(&self, stream: u64) -> Self {
        let key = mix64(
            self.s[0]
                ^ mix64(self.s[1].rotate_left(17) ^ stream.wrapping_mul(0xd6e8_feb8_6659_fd93)),
        );
        Self::seed_from_u64(key ^ self.s[2] ^ self.s[3].rotate_left(31))
    }

    /// Next 64-bit output.
    #[inline]
    pub fn next_u64(&mut self) -> u64 {
        let result = self.s[1].wrapping_mul(5).rotate_left(7).wrapping_mul(9);
        let t = self.s[1] << 17;
        self.s[2] ^= self.s[0];
        self.s[3] ^= self.s[1];
        self.s[1] ^= self.s[2];
        self.s[0] ^= self.s[3];
        self.s[2] ^= t;
        self.s[3] = self.s[3].rotate_left(45);
        result
    }

    /// Next 32-bit output (upper half, the better-mixed bits).
    #[inline]
    pub fn next_u32(&mut self) -> u32 {
        (self.next_u64() >> 32) as u32
    }

    /// Uniform integer in `0..bound` without modulo bias (Lemire 2019).
    ///
    /// Returns 0 if `bound == 0`.
    #[inline]
    pub fn below(&mut self, bound: u64) -> u64 {
        if bound == 0 {
            return 0;
        }
        loop {
            let x = self.next_u64();
            let m = u128::from(x) * u128::from(bound);
            let low = m as u64;
            if low >= bound.wrapping_neg() % bound {
                return (m >> 64) as u64;
            }
        }
    }

    /// Uniform `usize` in `0..bound` (0 if `bound == 0`).
    #[inline]
    pub fn below_usize(&mut self, bound: usize) -> usize {
        self.below(bound as u64) as usize
    }

    /// Uniform integer in the inclusive range `lo..=hi` (`lo` if `hi < lo`).
    #[inline]
    pub fn range_inclusive(&mut self, lo: u64, hi: u64) -> u64 {
        if hi <= lo {
            return lo;
        }
        match (hi - lo).checked_add(1) {
            Some(span) => lo + self.below(span),
            None => self.next_u64(),
        }
    }

    /// Uniform `f64` in `[0, 1)` with 53 random bits.
    #[inline]
    pub fn next_f64(&mut self) -> f64 {
        (self.next_u64() >> 11) as f64 * (1.0 / (1u64 << 53) as f64)
    }

    /// Bernoulli trial with probability `p` (clamped to `[0, 1]`).
    #[inline]
    pub fn chance(&mut self, p: f64) -> bool {
        self.next_f64() < p
    }

    /// A random boolean.
    #[inline]
    pub fn next_bool(&mut self) -> bool {
        self.next_u64() >> 63 == 1
    }

    /// A 64-bit word where each bit is set with probability `p`, using the
    /// binary-expansion method (`O(precision_bits)` words consumed).
    pub fn biased_word(&mut self, p: f64) -> u64 {
        if p <= 0.0 {
            return 0;
        }
        if p >= 1.0 {
            return u64::MAX;
        }
        // Represent p with 16 bits of precision: p ≈ Σ b_i 2^{-i}.
        #[allow(clippy::cast_sign_loss)] // p is in (0, 1) here.
        let q = (p * 65536.0).round() as u32;
        let mut word = 0u64;
        // Process bits from least to most significant: w = b ? (r | w) : (r & w).
        for i in 0..16 {
            let r = self.next_u64();
            word = if (q >> i) & 1 == 1 {
                r | word
            } else {
                r & word
            };
        }
        word
    }

    /// Fisher–Yates shuffle.
    pub fn shuffle<T>(&mut self, items: &mut [T]) {
        for i in (1..items.len()).rev() {
            let j = self.below_usize(i + 1);
            items.swap(i, j);
        }
    }

    /// Fills `out` with random words.
    pub fn fill_u64(&mut self, out: &mut [u64]) {
        for w in out {
            *w = self.next_u64();
        }
    }

    /// The jump function: equivalent to 2¹²⁸ calls of `next_u64`.
    pub fn jump(&mut self) {
        const JUMP: [u64; 4] = [
            0x180e_c6d3_3cfd_0aba,
            0xd5a6_1266_f0c9_392c,
            0xa958_2618_e03f_c9aa,
            0x39ab_dc45_29b1_661c,
        ];
        let mut acc = [0u64; 4];
        for j in JUMP {
            for b in 0..64 {
                if (j >> b) & 1 == 1 {
                    for (a, s) in acc.iter_mut().zip(self.s) {
                        *a ^= s;
                    }
                }
                self.next_u64();
            }
        }
        self.s = acc;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reference_sequence_is_stable() {
        // Golden values: changing them is a breaking change (ADR-004).
        let mut r = DetRng::seed_from_u64(42);
        let v: Vec<u64> = (0..3).map(|_| r.next_u64()).collect();
        let mut r2 = DetRng::seed_from_u64(42);
        let v2: Vec<u64> = (0..3).map(|_| r2.next_u64()).collect();
        assert_eq!(v, v2);
        assert_ne!(v[0], v[1]);
        // xoshiro256** reference: state {1,2,3,4} -> first output 11520.
        let mut x = DetRng { s: [1, 2, 3, 4] };
        assert_eq!(x.next_u64(), 11520);
        assert_eq!(x.next_u64(), 0);
        assert_eq!(x.next_u64(), 1_509_978_240);
    }

    #[test]
    fn splitmix_reference() {
        // Reference output of SplitMix64 with seed 0.
        let mut s = SplitMix64::new(0);
        assert_eq!(s.next_u64(), 0xe220_a839_7b1d_cdaf);
    }

    #[test]
    fn below_is_in_range_and_roughly_uniform() {
        let mut r = DetRng::seed_from_u64(7);
        let mut hist = [0u32; 6];
        for _ in 0..60_000 {
            let x = r.below(6);
            hist[x as usize] += 1;
        }
        for h in hist {
            assert!((9_000..11_000).contains(&h), "{hist:?}");
        }
        assert_eq!(r.below(0), 0);
        assert_eq!(r.range_inclusive(5, 5), 5);
        let _ = r.range_inclusive(0, u64::MAX);
    }

    #[test]
    fn fork_is_pure_and_distinct() {
        let r = DetRng::seed_from_u64(1);
        let mut first = r.fork(3);
        let mut again = r.fork(3);
        let mut other = r.fork(4);
        let x = first.next_u64();
        assert_eq!(x, again.next_u64());
        assert_ne!(x, other.next_u64());
    }

    #[test]
    fn biased_word_density() {
        let mut r = DetRng::seed_from_u64(9);
        let ones: u32 = (0..1000).map(|_| r.biased_word(0.25).count_ones()).sum();
        let frac = f64::from(ones) / 64_000.0;
        assert!((frac - 0.25).abs() < 0.01, "{frac}");
        assert_eq!(r.biased_word(0.0), 0);
        assert_eq!(r.biased_word(1.0), u64::MAX);
    }

    #[test]
    fn shuffle_is_permutation() {
        let mut r = DetRng::seed_from_u64(3);
        let mut v: Vec<u32> = (0..100).collect();
        r.shuffle(&mut v);
        let mut s = v.clone();
        s.sort_unstable();
        assert_eq!(s, (0..100).collect::<Vec<_>>());
        assert_ne!(v, s);
    }

    #[test]
    fn jump_changes_state() {
        let mut a = DetRng::seed_from_u64(5);
        let b = a.clone();
        a.jump();
        assert_ne!(a, b);
    }
}
