//! # eda-liberty
//!
//! Reader for Liberty (`.lib`) standard-cell libraries: a hand-written
//! lexer and an iterative parser for the generic group/attribute syntax
//! (Liberty Reference Manual, "Library Description Syntax"), and a
//! semantic layer that builds a [`Library`] with all values normalised to
//! `eda_core::units` (ps, fF, mW, V) and µm² at parse time.
//!
//! Modelled: units, `lu_table_template`/`power_lut_template`, cells (area,
//! leakage, `dont_use`, footprint), pins (direction, capacitances, limits,
//! `function` → [`BoolExpr`], `three_state`, `state_function`), timing
//! arcs with NLDM tables ([`Lut`], transposed so that `index_1` is always
//! the input transition), constraint tables, internal-power tables,
//! state-dependent leakage, `ff`/`latch` groups ([`Sequential`]) and
//! `statetable` groups (kept as text). Not modelled (error
//! [`LibertyError::Unsupported`]): bus/bundle pins, `ff_bank`/
//! `latch_bank`, several state groups in one cell, 3-D timing tables.
//! Decisions: ADR-030.
//!
//! ```
//! use eda_core::FileId;
//! let lib = eda_liberty::parse_liberty(
//!     r#"library (demo) {
//!          time_unit : "1ns"; capacitive_load_unit (1, pf);
//!          cell (nand2) { area : 3.75;
//!            pin (A) { direction : input; capacitance : 0.002; }
//!            pin (B) { direction : input; capacitance : 0.002; }
//!            pin (Y) { direction : output; function : "!(A & B)"; } } }"#,
//!     FileId::from_raw(0),
//! )?;
//! let nand = lib.cell("nand2").unwrap();
//! let y = &lib.cells[nand].pins[2];
//! assert_eq!(y.function.as_ref().unwrap().truth_table(2).words()[0], 0b0111);
//! assert_eq!(lib.cells[nand].pins[0].capacitance.value(), 2.0); // fF
//! # Ok::<(), eda_liberty::LibertyError>(())
//! ```
#![forbid(unsafe_code)]

mod error;
mod expr;
mod lut;
mod model;
mod semantic;
mod syntax;

pub use error::LibertyError;
pub use expr::{BoolExpr, ExprError, MAX_EXPR_DEPTH};
pub use lut::{Lut, TableVariable};
pub use model::{
    Cell, CellId, ClearPresetValue, ClockEdge, InternalPower, LeakageState, Library, LibraryUnits,
    Pin, PinDirection, Sequential, SequentialKind, Statetable, TimingArc, TimingSense, TimingType,
};

use eda_core::FileId;

/// Parses a Liberty library.
///
/// `file` is used for the spans of errors. O(n) time and memory in the
/// text length; iterative (no recursion over the input's nesting).
///
/// # Errors
/// [`LibertyError`] with a span for syntax errors, unknown units, pins or
/// templates, malformed expressions or tables, and unsupported constructs.
pub fn parse_liberty(text: &str, file: FileId) -> Result<Library, LibertyError> {
    let ast = syntax::parse(text, file)?;
    semantic::build(&ast)
}
