//! The cell library model used by the standard-cell mapper.
//!
//! A [`Library`] is a list of combinational single-output cells, each with
//! an area, input pins (load and pin-to-pin delays) and an output function
//! over at most [`MAX_CELL_INPUTS`] inputs, stored both as an expression
//! (to rebuild the mapped network as an AIG) and as a 6-variable truth
//! table (to match cuts). This is the information ABC's genlib library
//! (`Mio_Library_t`) carries; [`super::read_genlib`] fills it from a genlib
//! file, and a Liberty library can fill it through [`Library::push`] with
//! delays taken from its NLDM tables at a nominal slew and load.
//!
//! Delays are load-independent: the mapper uses [`Pin::delay`], the larger
//! of the rise and fall block delays, as ABC's `&nf` and `map` do
//! (`Mio_PinReadDelayBlockMax`). Units are the library's own (genlib is
//! unitless).

use super::expr::Expr;
use eda_core::{IndexVec, define_index};
use eda_ir::tt;

define_index! {
    /// A cell of a [`Library`].
    pub struct CellId;
}

/// Maximum number of inputs of a cell the mapper uses (the cut size).
pub const MAX_CELL_INPUTS: usize = 6;

/// The genlib input phase of a pin: how the output reacts to the input.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum PinPhase {
    /// Negative unate (`INV`).
    Inv,
    /// Positive unate (`NONINV`).
    NonInv,
    /// Binate (`UNKNOWN`).
    Unknown,
}

/// An input pin of a cell.
#[derive(Clone, Debug, PartialEq)]
pub struct Pin {
    /// Pin name.
    pub name: String,
    /// Declared phase.
    pub phase: PinPhase,
    /// Input load.
    pub load: f64,
    /// Maximum load the pin may drive (genlib `max-load`, unused by the
    /// load-independent mapper).
    pub max_load: f64,
    /// Rise block delay (intrinsic delay of the arc to a rising output).
    pub rise_block: f64,
    /// Rise fanout delay (delay per unit load).
    pub rise_fanout: f64,
    /// Fall block delay.
    pub fall_block: f64,
    /// Fall fanout delay.
    pub fall_fanout: f64,
}

impl Pin {
    /// The load-independent pin-to-pin delay: the larger block delay.
    #[must_use]
    pub fn delay(&self) -> f64 {
        self.rise_block.max(self.fall_block)
    }
}

/// A combinational single-output cell.
#[derive(Clone, Debug, PartialEq)]
pub struct Cell {
    /// Cell name.
    pub name: String,
    /// Area.
    pub area: f64,
    /// Name of the output pin.
    pub output: String,
    /// Input pins; pin `i` is variable `i` of the function.
    pub pins: Vec<Pin>,
    /// Output function over the pins.
    pub expr: Expr,
    /// Output function as a 6-variable truth table (pin `i` = variable
    /// `i`), replicated if the cell has fewer than 6 inputs.
    pub truth: u64,
}

impl Cell {
    /// Number of inputs.
    #[must_use]
    pub fn num_inputs(&self) -> usize {
        self.pins.len()
    }

    /// `true` if the function depends on every pin.
    #[must_use]
    pub fn has_full_support(&self) -> bool {
        let k = self.pins.len();
        k <= MAX_CELL_INPUTS && u32::from(tt::support(self.truth)) == (1u32 << k) - 1
    }
}

/// Why a cell cannot be added to a library.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum CellDefError {
    /// More inputs than [`MAX_CELL_INPUTS`].
    #[error("cell `{0}` has {1} inputs; at most 6 are supported")]
    TooManyInputs(String, usize),
    /// The expression is over a different number of variables than pins.
    #[error("the function of cell `{0}` is not over its {1} pins")]
    FunctionArity(String, usize),
    /// A negative or non-finite area, load or delay.
    #[error("cell `{0}` has a negative or non-finite {1}")]
    BadNumber(String, &'static str),
    /// A cell of this name exists.
    #[error("cell `{0}` is defined twice")]
    Duplicate(String),
}

/// A library of combinational cells with the special cells identified.
#[derive(Clone, Debug, Default)]
pub struct Library {
    /// Library name (the file name for genlib).
    pub name: String,
    cells: IndexVec<CellId, Cell>,
    inverter: Option<CellId>,
    buffer: Option<CellId>,
    const0: Option<CellId>,
    const1: Option<CellId>,
}

/// `true` if `a` is a better choice than `b` for a special cell: smaller
/// area, then smaller delay, then the earlier one.
fn better(a: &Cell, b: &Cell) -> bool {
    let da = a.pins.iter().map(Pin::delay).fold(0.0, f64::max);
    let db = b.pins.iter().map(Pin::delay).fold(0.0, f64::max);
    a.area.total_cmp(&b.area).then(da.total_cmp(&db)).is_lt()
}

impl Library {
    /// Creates an empty library.
    #[must_use]
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            ..Self::default()
        }
    }

    /// Adds a cell, computing its truth table from `cell.expr` (the given
    /// `truth` is overwritten), and updates the special cells: the
    /// smallest (then fastest, then first) inverter, buffer and constants.
    ///
    /// Complexity: `O(cells + expr)` (duplicate names are checked).
    ///
    /// # Errors
    /// [`CellDefError`] if the cell has more than [`MAX_CELL_INPUTS`]
    /// inputs, its expression is not over its pins, a number is negative
    /// or not finite, or the name is taken.
    pub fn push(&mut self, mut cell: Cell) -> Result<CellId, CellDefError> {
        let k = cell.pins.len();
        if k > MAX_CELL_INPUTS {
            return Err(CellDefError::TooManyInputs(cell.name, k));
        }
        if cell.expr.num_vars() as usize != k {
            return Err(CellDefError::FunctionArity(cell.name, k));
        }
        let ok = |x: f64| x.is_finite() && x >= 0.0;
        if !ok(cell.area) {
            return Err(CellDefError::BadNumber(cell.name, "area"));
        }
        for p in &cell.pins {
            for (v, what) in [
                (p.load, "input load"),
                (p.max_load, "max load"),
                (p.rise_block, "rise block delay"),
                (p.rise_fanout, "rise fanout delay"),
                (p.fall_block, "fall block delay"),
                (p.fall_fanout, "fall fanout delay"),
            ] {
                if !ok(v) {
                    return Err(CellDefError::BadNumber(cell.name, what));
                }
            }
        }
        if self.cell_by_name(&cell.name).is_some() {
            return Err(CellDefError::Duplicate(cell.name));
        }
        cell.truth = cell.expr.truth();
        let truth = cell.truth;
        let id = self.cells.push(cell);
        let slot = match (k, truth) {
            (0, 0) => Some(&mut self.const0),
            (0, u64::MAX) => Some(&mut self.const1),
            (1, t) if t == tt::VAR_MASKS[0] => Some(&mut self.buffer),
            (1, t) if t == !tt::VAR_MASKS[0] => Some(&mut self.inverter),
            _ => None,
        };
        if let Some(slot) = slot {
            match *slot {
                Some(old) if !better(&self.cells[id], &self.cells[old]) => {}
                _ => *slot = Some(id),
            }
        }
        Ok(id)
    }

    /// All cells.
    #[must_use]
    pub fn cells(&self) -> &IndexVec<CellId, Cell> {
        &self.cells
    }

    /// A cell.
    #[must_use]
    pub fn cell(&self, id: CellId) -> &Cell {
        &self.cells[id]
    }

    /// Number of cells.
    #[must_use]
    pub fn len(&self) -> usize {
        self.cells.len()
    }

    /// `true` if the library has no cells.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.cells.is_empty()
    }

    /// The cell named `name`. Complexity `O(cells)`.
    #[must_use]
    pub fn cell_by_name(&self, name: &str) -> Option<CellId> {
        self.cells
            .iter_enumerated()
            .find(|(_, c)| c.name == name)
            .map(|(i, _)| i)
    }

    /// The smallest inverter.
    #[must_use]
    pub fn inverter(&self) -> Option<CellId> {
        self.inverter
    }

    /// The smallest buffer.
    #[must_use]
    pub fn buffer(&self) -> Option<CellId> {
        self.buffer
    }

    /// The smallest constant-0 cell.
    #[must_use]
    pub fn const0(&self) -> Option<CellId> {
        self.const0
    }

    /// The smallest constant-1 cell.
    #[must_use]
    pub fn const1(&self) -> Option<CellId> {
        self.const1
    }
}
