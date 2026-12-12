//! Truth tables.
//!
//! * Functions of up to 6 variables are `u64` words. A function of `k < 6`
//!   variables is stored **replicated** (it simply does not depend on the
//!   variables `k..6`), so all word operations are uniform and need no
//!   masking. Bit `m` holds `f(m)` where bit `i` of `m` is variable `i`.
//! * [`TruthTable`] holds functions of up to 16 variables in `2^(n-6)`
//!   words (used by exhaustive simulation).

/// Elementary truth tables of variables 0..6.
pub const VAR_MASKS: [u64; 6] = [
    0xAAAA_AAAA_AAAA_AAAA,
    0xCCCC_CCCC_CCCC_CCCC,
    0xF0F0_F0F0_F0F0_F0F0,
    0xFF00_FF00_FF00_FF00,
    0xFFFF_0000_FFFF_0000,
    0xFFFF_FFFF_0000_0000,
];

/// Masks for swapping adjacent variables `i` and `i+1` (as in ABC's
/// `s_PMasks`).
const PMASKS: [[u64; 3]; 5] = [
    [
        0x9999_9999_9999_9999,
        0x2222_2222_2222_2222,
        0x4444_4444_4444_4444,
    ],
    [
        0xC3C3_C3C3_C3C3_C3C3,
        0x0C0C_0C0C_0C0C_0C0C,
        0x3030_3030_3030_3030,
    ],
    [
        0xF00F_F00F_F00F_F00F,
        0x00F0_00F0_00F0_00F0,
        0x0F00_0F00_0F00_0F00,
    ],
    [
        0xFF00_00FF_FF00_00FF,
        0x0000_FF00_0000_FF00,
        0x00FF_0000_00FF_0000,
    ],
    [
        0xFFFF_0000_0000_FFFF,
        0x0000_0000_FFFF_0000,
        0x0000_FFFF_0000_0000,
    ],
];

/// Swaps variables `i` and `i + 1` (`i < 5`). `O(1)`.
#[must_use]
#[inline]
pub const fn swap_adjacent(t: u64, i: usize) -> u64 {
    let m = PMASKS[i];
    let s = 1u32 << i;
    (t & m[0]) | ((t & m[1]) << s) | ((t & m[2]) >> s)
}

/// Negative cofactor with respect to variable `i`, replicated.
#[must_use]
#[inline]
pub const fn cofactor0(t: u64, i: usize) -> u64 {
    let s = 1u32 << i;
    let lo = t & !VAR_MASKS[i];
    lo | (lo << s)
}

/// Positive cofactor with respect to variable `i`, replicated.
#[must_use]
#[inline]
pub const fn cofactor1(t: u64, i: usize) -> u64 {
    let s = 1u32 << i;
    let hi = t & VAR_MASKS[i];
    hi | (hi >> s)
}

/// `true` if the function depends on variable `i`.
#[must_use]
#[inline]
pub const fn has_var(t: u64, i: usize) -> bool {
    cofactor0(t, i) != cofactor1(t, i)
}

/// Support as a bitmask over variables 0..6.
#[must_use]
pub fn support(t: u64) -> u8 {
    (0..6)
        .filter(|&i| has_var(t, i))
        .fold(0, |m, i| m | (1 << i))
}

/// Complements input variable `i` (`f(x) ↦ f(x ⊕ e_i)`).
#[must_use]
#[inline]
pub const fn flip_var(t: u64, i: usize) -> u64 {
    let s = 1u32 << i;
    ((t & VAR_MASKS[i]) >> s) | ((t & !VAR_MASKS[i]) << s)
}

/// Re-expresses a function of `k` variables whose variable `j` must move to
/// position `positions[j]` (strictly increasing, all `< 6`). Variables not
/// in the original support are don't-cares, so swapping through them is
/// sound. `O(Σ (positions[j] − j))` swaps.
#[must_use]
pub fn stretch(mut t: u64, positions: &[u8]) -> u64 {
    for j in (0..positions.len()).rev() {
        let target = positions[j] as usize;
        for v in j..target {
            t = swap_adjacent(t, v);
        }
    }
    t
}

/// Replicates the low `2^k` bits of `t` over the whole word.
#[must_use]
pub const fn replicate(t: u64, k: usize) -> u64 {
    if k >= 6 {
        return t;
    }
    let width = 1u32 << k;
    let mut r = t & ((1u64 << width) - 1);
    let mut w = width;
    while w < 64 {
        r |= r << w;
        w *= 2;
    }
    r
}

/// A truth table of up to 16 variables.
#[derive(Clone, PartialEq, Eq, Hash)]
pub struct TruthTable {
    vars: u32,
    words: Vec<u64>,
}

impl std::fmt::Debug for TruthTable {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "TruthTable({} vars, 0x", self.vars)?;
        for w in self.words.iter().rev() {
            write!(f, "{w:016x}")?;
        }
        write!(f, ")")
    }
}

impl TruthTable {
    /// Maximum number of variables.
    pub const MAX_VARS: u32 = 16;

    /// Number of 64-bit words for `vars` variables.
    #[must_use]
    pub const fn words_for(vars: u32) -> usize {
        if vars <= 6 { 1 } else { 1 << (vars - 6) }
    }

    /// Constant-0 function of `vars` variables.
    ///
    /// # Panics
    /// Panics if `vars > 16`.
    #[must_use]
    pub fn zero(vars: u32) -> Self {
        assert!(
            vars <= Self::MAX_VARS,
            "TruthTable supports at most 16 variables"
        );
        Self {
            vars,
            words: vec![0; Self::words_for(vars)],
        }
    }

    /// Projection function of variable `i`.
    ///
    /// # Panics
    /// Panics if `i >= vars` or `vars > 16`.
    #[must_use]
    pub fn var(vars: u32, i: u32) -> Self {
        assert!(i < vars);
        let mut t = Self::zero(vars);
        if i < 6 {
            t.words.fill(VAR_MASKS[i as usize]);
        } else {
            let stride = 1usize << (i - 6);
            for (w, word) in t.words.iter_mut().enumerate() {
                if (w / stride) % 2 == 1 {
                    *word = u64::MAX;
                }
            }
        }
        t.normalize();
        t
    }

    /// Builds from raw words (length must match; extra bits are masked).
    ///
    /// # Panics
    /// Panics on a length mismatch or `vars > 16`.
    #[must_use]
    pub fn from_words(vars: u32, words: Vec<u64>) -> Self {
        assert!(vars <= Self::MAX_VARS);
        assert_eq!(words.len(), Self::words_for(vars));
        let mut t = Self { vars, words };
        t.normalize();
        t
    }

    fn normalize(&mut self) {
        if self.vars < 6 {
            let bits = 1u32 << self.vars;
            self.words[0] &= if bits == 64 {
                u64::MAX
            } else {
                (1u64 << bits) - 1
            };
        }
    }

    /// Number of variables.
    #[must_use]
    pub fn num_vars(&self) -> u32 {
        self.vars
    }

    /// Raw words.
    #[must_use]
    pub fn words(&self) -> &[u64] {
        &self.words
    }

    /// Value at minterm `m`.
    #[must_use]
    pub fn bit(&self, m: usize) -> bool {
        self.words[m / 64] >> (m % 64) & 1 == 1
    }

    /// Number of true minterms.
    #[must_use]
    pub fn count_ones(&self) -> u64 {
        self.words.iter().map(|w| u64::from(w.count_ones())).sum()
    }

    /// Complement.
    #[must_use]
    pub fn not(&self) -> Self {
        let mut t = Self {
            vars: self.vars,
            words: self.words.iter().map(|w| !w).collect(),
        };
        t.normalize();
        t
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cofactors_and_support() {
        let f = VAR_MASKS[0] & VAR_MASKS[2]; // x0 ∧ x2
        assert_eq!(support(f), 0b101);
        assert_eq!(cofactor1(f, 0), VAR_MASKS[2]);
        assert_eq!(cofactor0(f, 0), 0);
        assert!(!has_var(f, 1));
        assert_eq!(flip_var(VAR_MASKS[3], 3), !VAR_MASKS[3]);
    }

    #[test]
    fn swap_and_stretch() {
        for i in 0..5 {
            assert_eq!(swap_adjacent(VAR_MASKS[i], i), VAR_MASKS[i + 1]);
            assert_eq!(swap_adjacent(VAR_MASKS[i + 1], i), VAR_MASKS[i]);
        }
        // f(a, b) = a ∧ ¬b over vars (0,1) moved to positions (2, 5).
        let f = VAR_MASKS[0] & !VAR_MASKS[1];
        assert_eq!(stretch(f, &[2, 5]), VAR_MASKS[2] & !VAR_MASKS[5]);
    }

    #[test]
    fn replicate_small() {
        assert_eq!(replicate(0b10, 1), VAR_MASKS[0]);
        assert_eq!(replicate(0b1000, 2), VAR_MASKS[0] & VAR_MASKS[1]);
    }

    #[test]
    fn big_truth_tables() {
        let v7 = TruthTable::var(8, 7);
        assert_eq!(v7.count_ones(), 128);
        assert!(v7.bit(128) && !v7.bit(127));
        let v1 = TruthTable::var(3, 1);
        assert_eq!(v1.words(), &[0b1100_1100]);
        assert_eq!(v1.not().words(), &[0b0011_0011]);
    }
}
