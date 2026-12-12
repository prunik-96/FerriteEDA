//! # eda-core — FerriteEDA platform layer 0
//!
//! Foundational, dependency-light building blocks shared by every other crate:
//!
//! | Module | Contents |
//! |---|---|
//! | [`index`] | [`Idx`] trait, [`define_index!`] macro and [`IndexVec`] — typed `u32` indices (ADR-002) |
//! | [`arena`] | append-only [`Arena`] and variable-length [`SliceArena`] (CSR storage) |
//! | [`bitset`] | dense [`BitSet`] and typed [`IdxBitSet`] |
//! | [`units`] | physical units as newtypes: [`Ps`], [`Ff`], [`Um`], [`Mw`], [`KOhm`], [`Volt`], [`Ghz`], [`Dbu`] |
//! | [`diag`] | diagnostics with spans, [`SourceMap`], rustc-style rendering |
//! | [`rng`] | deterministic, platform-independent [`DetRng`] (xoshiro256**) with stream forking |
//! | [`intern`] | string interner producing [`Symbol`]s |
//! | [`telemetry`] | `tracing` conventions and RAII phase timers |
//! | [`par`] | thread-count-independent deterministic parallel reductions |
//! | [`hash`] | Fx hash maps/sets (deterministic, non-randomized) |
//!
//! Every type in this crate is deterministic: no randomized hashing, no
//! dependence on thread count, no platform-dependent arithmetic.
#![forbid(unsafe_code)]
#![cfg_attr(test, allow(clippy::float_cmp))]

pub mod arena;
pub mod bitset;
pub mod diag;
pub mod hash;
pub mod index;
pub mod intern;
pub mod par;
pub mod rng;
pub mod telemetry;
pub mod units;

pub use arena::{Arena, SliceArena};
pub use bitset::{BitSet, IdxBitSet};
pub use diag::{Diagnostic, Diagnostics, FileId, Label, Severity, SourceMap, Span};
pub use index::{Idx, IndexVec};
pub use intern::{Interner, Symbol};
pub use rng::DetRng;
pub use units::{Dbu, Ff, Ghz, KOhm, Mw, Ps, Um, Volt};
