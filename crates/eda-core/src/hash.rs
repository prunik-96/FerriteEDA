//! Deterministic hashing.
//!
//! The platform uses the Fx hash (from `rustc-hash`) everywhere: it is fast on
//! integer keys and — unlike `std`'s `RandomState` — not randomized, so any
//! iteration over a hash container is reproducible run to run (principle 4).
//! Code must still never let hash-map iteration order leak into results that
//! are written out; sort first.

pub use rustc_hash::{FxBuildHasher, FxHashMap, FxHashSet, FxHasher};

use std::hash::{BuildHasher, Hash};

/// Hashes `value` with the Fx hasher.
///
/// Stable for a given binary; *not* guaranteed stable across `rustc-hash`
/// versions, so never persist the result.
#[must_use]
#[inline]
pub fn fx_hash<T: Hash + ?Sized>(value: &T) -> u64 {
    FxBuildHasher.hash_one(value)
}

/// A 64-bit finaliser (the `splitmix64` / murmur3 `fmix64` mixer).
///
/// Bijective, so it never introduces collisions; used to scramble packed
/// integer keys before table lookup and to derive RNG streams.
#[must_use]
#[inline]
pub const fn mix64(mut x: u64) -> u64 {
    x ^= x >> 30;
    x = x.wrapping_mul(0xbf58_476d_1ce4_e5b9);
    x ^= x >> 27;
    x = x.wrapping_mul(0x94d0_49bb_1331_11eb);
    x ^ (x >> 31)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mix64_is_injective_on_sample() {
        let mut seen = FxHashSet::default();
        for i in 0..10_000u64 {
            assert!(seen.insert(mix64(i)));
        }
    }

    #[test]
    fn fx_hash_is_deterministic() {
        assert_eq!(fx_hash(&(1u32, 2u32)), fx_hash(&(1u32, 2u32)));
        assert_ne!(fx_hash(&(1u32, 2u32)), fx_hash(&(2u32, 1u32)));
    }
}
