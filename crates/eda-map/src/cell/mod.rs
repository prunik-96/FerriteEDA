//! Standard-cell technology mapping.
//!
//! * [`Library`]: combinational cells with area, pin loads and
//!   load-independent pin-to-pin delays, and the output function as a
//!   truth table; read from genlib with [`read_genlib`].
//! * [`expr`]: the Boolean expressions of cell functions.
//! * [`Matcher`]: every gate (cell or supergate, [`Gate`]) expanded into
//!   all input permutations and phases, indexed by truth table.
//! * [`supergates`]: non-dominated trees of cells matched as one gate.

pub mod expr;
pub mod gate;
pub mod genlib;
pub mod library;
pub mod matching;
pub mod supergate;

pub use expr::{Expr, ExprOp, ParsedExpr, parse_expr};
pub use gate::{Gate, GateInput, GateNode};
pub use genlib::{GenlibError, read_genlib, write_genlib};
pub use library::{Cell, CellDefError, CellId, Library, MAX_CELL_INPUTS, Pin, PinPhase};
pub use matching::{LibraryError, Match, Matcher};
pub use supergate::{SupergateOptions, np_canonical, supergates};
