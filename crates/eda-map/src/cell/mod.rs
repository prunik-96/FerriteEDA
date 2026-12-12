//! Standard-cell technology mapping.
//!
//! * [`Library`]: combinational cells with area, pin loads and
//!   load-independent pin-to-pin delays, and the output function as a
//!   truth table; read from genlib with [`read_genlib`].
//! * [`expr`]: the Boolean expressions of cell functions.

pub mod expr;
pub mod genlib;
pub mod library;

pub use expr::{Expr, ExprOp, ParsedExpr, parse_expr};
pub use genlib::{GenlibError, read_genlib, write_genlib};
pub use library::{Cell, CellDefError, CellId, Library, MAX_CELL_INPUTS, Pin, PinPhase};
