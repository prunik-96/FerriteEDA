//! # eda-map
//!
//! Technology mapping of And-Inverter Graphs ([`eda_ir::Aig`]), with
//! structural choices (from `eda-synth`'s `dch` or `eda-egraph`'s
//! `to_choices`) taken into account.
//!
//! * [`class_order`] and [`class_lit`]: the order in which a mapper visits
//!   a choice network, one choice class at a time, and the class of a
//!   fanin literal. Shared by the mappers.
//!
//! Mapping results are networks whose function can be rebuilt as an AIG
//! and checked against the input with `eda_verify::cec`. Work on the
//! mappers (priority cuts and LUT mapping, standard-cell mapping) is split
//! as in `docs/parallel/A3-PLAN.md`; each part adds its modules in its own
//! block below.

pub mod error;
pub mod order;

pub use error::MapError;
pub use order::{class_lit, class_order};

// A3.2 (cuts, LUT mapping): modules and re-exports below.
pub mod cuts;

pub mod lut;

pub use cuts::{Cut, CutEngine, CutError, CutParams, CutRanking, CutStats};
pub use lut::{LutError, LutMapping, LutNetwork, LutParams, LutStats};

// A3.3 (standard-cell mapping): modules and re-exports below.
pub mod cell;
