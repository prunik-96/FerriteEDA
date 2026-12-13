//! Standard-cell technology mapping.
//!
//! * [`Library`]: combinational cells with area, pin loads and
//!   load-independent pin-to-pin delays, and the output function as a
//!   truth table; read from genlib with [`read_genlib`].
//! * [`expr`]: the Boolean expressions of cell functions.
//! * [`Matcher`]: every gate (cell or supergate, [`Gate`]) expanded into
//!   all input permutations and phases, indexed by truth table.
//! * [`supergates`]: non-dominated trees of cells matched as one gate.
//! * [`map_cells`]: delay-oriented mapping with area recovery (area flow,
//!   exact area) under required times, on choice networks; the result is a
//!   [`CellNetlist`].
//! * [`from_liberty`]: the library from a Liberty library, with
//!   load-independent delays derived from NLDM as ABC's `read_lib`;
//!   [`nldm_timing`]: NLDM static timing of a mapped netlist (ABC `stime`
//!   conventions).

pub mod expr;
pub mod gate;
pub mod genlib;
pub mod liberty;
pub mod library;
pub mod mapper;
pub mod matching;
pub mod netlist;
pub mod nldm;
pub mod supergate;

pub use expr::{Expr, ExprOp, ParsedExpr, parse_expr};
pub use gate::{Gate, GateInput, GateNode};
pub use genlib::{GenlibError, read_genlib, write_genlib};
pub use liberty::{
    CONST0_NAME, CONST1_NAME, CellSource, DeriveOptions, LibertyCells, PinTiming, SkipCounts,
    delay_arcs, expr_from_liberty, from_liberty, pin_caps,
};
pub use library::{Cell, CellDefError, CellId, Library, MAX_CELL_INPUTS, Pin, PinPhase};
pub use mapper::{
    CellError, CellMapOptions, CellMapStats, CellMapping, RecoveryStart, RoundStats, map_cells,
};
pub use matching::{LibraryError, Match, Matcher};
pub use netlist::{CellNetlist, NetlistError, Signal, read_mapped_blif};
pub use nldm::{NldmTiming, StaError, StaOptions, WireLoad, nldm_timing};
pub use supergate::{SupergateOptions, np_canonical, supergates};
