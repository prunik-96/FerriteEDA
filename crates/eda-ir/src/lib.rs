//! # eda-ir — FerriteEDA logic IR
//!
//! Structurally hashed **And-Inverter Graphs** ([`Aig`]) with complemented
//! edges, latches (init 0/1/X, enable, sync/async reset, clock domains),
//! choice nodes and AIGER 1.9 properties, plus everything needed to build,
//! analyse, simulate and exchange them:
//!
//! | Module | Contents |
//! |---|---|
//! | [`lit`] | [`AigLit`] = `(node << 1) \| compl`, [`AigNode`] |
//! | [`aig`] | SoA storage, strash with Brummayer–Biere two-level rules, fanout lists, choices, `replace`, `compact`, `check` |
//! | [`builder`] | OR/XOR/MUX/MAJ, balanced N-ary gates, ripple & Kogge–Stone adders, comparators, array multiplier |
//! | [`analysis`] | topological order, levels, timing/slack, critical path, K worst paths, MFFC |
//! | [`cuts`] | priority k-cuts (k ≤ 6) with `u64` truth tables |
//! | [`npn`] | NPN canonization of 4-input functions (222 classes) |
//! | [`tt`] | truth-table utilities |
//! | [`sim`] | bit-parallel (SIMD-friendly, rayon-parallel) combinational, exhaustive and sequential simulation; signatures |
//! | [`power`] | signal probabilities, switching activity, dynamic power estimate |
//! | [`io`] | AIGER (ASCII/binary), BLIF, DOT |
//! | [`netlist`] | hierarchical cell netlist with flattening and an AIG bridge |
//!
//! ```
//! use eda_ir::{Aig, AigLit, analysis, sim};
//! let mut g = Aig::new();
//! let a = g.add_word_input("a", 8);
//! let b = g.add_word_input("b", 8);
//! let (sum, carry) = g.kogge_stone_adder(&a, &b, AigLit::FALSE);
//! g.add_word_output("s", &sum);
//! g.add_named_output("c", carry);
//! g.check().unwrap();
//! assert!(analysis::depth(&g) <= 12);
//! let tts = sim::exhaustive(&g).unwrap(); // 16 inputs -> 65536-bit tables
//! assert_eq!(tts.len(), 9);
//! ```
#![forbid(unsafe_code)]
#![cfg_attr(test, allow(clippy::float_cmp))]

pub mod aig;
pub mod analysis;
pub mod builder;
pub mod cuts;
pub mod error;
pub mod io;
pub mod lit;
pub mod netlist;
pub mod npn;
pub mod power;
pub mod sim;
pub mod tt;

pub use aig::{
    Aig, AigStats, ChoiceScratch, ClockDomain, ClockDomainId, ClockEdge, InputId, Latch, LatchId,
    LatchInit, NodeKind, OutputId, Remap, Reset, ResetKind, StrashConfig,
};
pub use error::IrError;
pub use lit::{AigLit, AigNode};
