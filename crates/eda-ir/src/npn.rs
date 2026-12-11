//! NPN canonization of 4-input functions.
//!
//! Two functions are NPN-equivalent if one becomes the other by
//! **N**egating inputs, **P**ermuting inputs and **N**egating the output.
//! The 2¹⁶ functions of 4 variables fall into exactly 222 classes
//! (Harrison, *Introduction to Switching and Automata Theory*, 1965).
//!
//! The canonical representative is the numerically smallest truth table of
//! the orbit. A 128 KiB table of canonical forms for all 65 536 functions is
//! built lazily once: each orbit (≤ 768 transforms) is enumerated a single
//! time, so construction costs `222 · 768` transform applications.
//! Lookup is `O(1)`; [`canonicalize_with_transform`] additionally searches
//! the 768 transforms (`O(768 · 16)`).

use std::sync::OnceLock;

/// Number of NPN classes of 4-input functions.
pub const NPN4_CLASSES: usize = 222;

/// An NPN transform `g(x) = out_neg ⊕ f(w)`, where
/// `w[perm[i]] = x[i] ⊕ in_neg[i]`.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub struct NpnTransform {
    /// Input permutation (`perm[i]` is where input `i` of `g` feeds `f`).
    pub perm: [u8; 4],
    /// Input negation mask (bit `i` negates input `i` of `g`).
    pub in_neg: u8,
    /// Output negation.
    pub out_neg: bool,
}

impl NpnTransform {
    /// The identity transform.
    pub const IDENTITY: Self = Self {
        perm: [0, 1, 2, 3],
        in_neg: 0,
        out_neg: false,
    };
}

/// All 24 permutations of 4 elements in lexicographic order.
const PERMS: [[u8; 4]; 24] = {
    let mut out = [[0u8; 4]; 24];
    let mut k = 0;
    let mut a: u8 = 0;
    while a < 4 {
        let mut b: u8 = 0;
        while b < 4 {
            let mut c: u8 = 0;
            while c < 4 {
                let s = a + b + c;
                let d = 6u8.wrapping_sub(s);
                if a != b && a != c && b != c && s <= 6 && d < 4 && d != a && d != b && d != c {
                    out[k] = [a, b, c, d];
                    k += 1;
                }
                c += 1;
            }
            b += 1;
        }
        a += 1;
    }
    out
};

/// Applies transform `t` to 4-input truth table `f`.
#[must_use]
pub fn apply(f: u16, t: NpnTransform) -> u16 {
    let mut g = 0u16;
    for m in 0..16u16 {
        let x = m ^ u16::from(t.in_neg);
        let mut w = 0u16;
        for i in 0..4 {
            w |= ((x >> i) & 1) << t.perm[i];
        }
        let bit = ((f >> w) & 1) ^ u16::from(t.out_neg);
        g |= bit << m;
    }
    g
}

fn all_transforms() -> impl Iterator<Item = NpnTransform> {
    PERMS.iter().flat_map(|&perm| {
        (0..16u8).flat_map(move |in_neg| {
            [false, true].into_iter().map(move |out_neg| NpnTransform {
                perm,
                in_neg,
                out_neg,
            })
        })
    })
}

fn table() -> &'static [u16] {
    static TABLE: OnceLock<Vec<u16>> = OnceLock::new();
    TABLE.get_or_init(|| {
        let mut canon = vec![0u16; 1 << 16];
        let mut done = vec![false; 1 << 16];
        let mut orbit = Vec::with_capacity(768);
        for f in 0..=u16::MAX {
            if done[f as usize] {
                continue;
            }
            orbit.clear();
            orbit.extend(all_transforms().map(|t| apply(f, t)));
            let min = orbit.iter().copied().min().unwrap_or(f);
            for &g in &orbit {
                canon[g as usize] = min;
                done[g as usize] = true;
            }
        }
        canon
    })
}

/// Canonical NPN representative of a 4-input function. `O(1)` after the
/// one-time table construction.
#[must_use]
pub fn canonicalize(f: u16) -> u16 {
    table()[f as usize]
}

/// Canonical representative and a transform `t` with
/// `apply(f, t) == canonical`.
#[must_use]
pub fn canonicalize_with_transform(f: u16) -> (u16, NpnTransform) {
    let c = canonicalize(f);
    let t = all_transforms()
        .find(|&t| apply(f, t) == c)
        .unwrap_or(NpnTransform::IDENTITY);
    (c, t)
}

/// All 222 canonical representatives in increasing order.
#[must_use]
pub fn class_representatives() -> Vec<u16> {
    let mut v: Vec<u16> = table().to_vec();
    v.sort_unstable();
    v.dedup();
    v
}

/// Canonical form of the low 16 bits of a replicated 6-variable word
/// (convenience for cut truth tables with ≤ 4 leaves).
#[must_use]
pub fn canonicalize_word(t: u64) -> u16 {
    canonicalize(t as u16)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exactly_222_classes() {
        assert_eq!(class_representatives().len(), NPN4_CLASSES);
    }

    #[test]
    fn identity_and_transform_roundtrip() {
        assert_eq!(apply(0xCAFE, NpnTransform::IDENTITY), 0xCAFE);
        for f in [0x0000u16, 0x8000, 0x6996, 0xE8E8, 0x1234, 0xFFFF] {
            let (c, t) = canonicalize_with_transform(f);
            assert_eq!(apply(f, t), c);
            assert_eq!(canonicalize(c), c);
        }
    }

    #[test]
    fn known_classes() {
        // Constants form one class with canonical 0.
        assert_eq!(canonicalize(0xFFFF), 0x0000);
        // All single literals are equivalent to x0 or its complement.
        let x3 = 0xFF00u16;
        assert_eq!(canonicalize(x3), canonicalize(0xAAAA));
        // AND2 and NOR2 are NPN-equivalent.
        assert_eq!(canonicalize(0x8888), canonicalize(0x1111));
        // XOR4 is not equivalent to AND4.
        assert_ne!(canonicalize(0x6996), canonicalize(0x8000));
    }

    #[test]
    fn invariant_under_random_transforms() {
        let mut rng = eda_core::DetRng::seed_from_u64(11);
        for _ in 0..500 {
            let f = rng.next_u32() as u16;
            let perm = PERMS[rng.below_usize(24)];
            let t = NpnTransform {
                perm,
                in_neg: (rng.next_u32() & 15) as u8,
                out_neg: rng.next_bool(),
            };
            assert_eq!(canonicalize(apply(f, t)), canonicalize(f));
        }
    }
}
