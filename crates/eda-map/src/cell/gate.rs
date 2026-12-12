//! Gates of the matcher: library cells and supergates.
//!
//! A [`Gate`] is a single-output tree of library cells over at most six
//! inputs: a library cell is a gate of one node, a *supergate*
//! ([`super::supergate`]) is a gate of several. The matcher indexes gates
//! by their function; the mapper charges a gate's area and its
//! input-to-output delays, and instantiates its cells.

use super::library::{CellId, Library, MAX_CELL_INPUTS};

/// What drives an input pin of a node of a [`Gate`].
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum GateInput {
    /// Input `i` of the gate.
    Input(u8),
    /// The output of node `i` of the gate (an earlier node).
    Node(u8),
}

/// One cell of a [`Gate`].
#[derive(Clone, Debug, PartialEq)]
pub struct GateNode {
    /// The library cell.
    pub cell: CellId,
    /// What drives each input pin of the cell, in pin order.
    pub fanins: Vec<GateInput>,
}

/// A single-output tree of library cells.
#[derive(Clone, Debug, PartialEq)]
pub struct Gate {
    /// Number of inputs (`≤ 6`).
    pub num_inputs: u8,
    /// Function over the inputs (input `i` = variable `i`), replicated.
    pub truth: u64,
    /// Total area of the cells.
    pub area: f32,
    /// Delay from each input to the output: the largest sum of
    /// [`super::Pin::delay`] over the paths from the input.
    pub delay: [f32; MAX_CELL_INPUTS],
    /// The cells, each after the nodes that drive it; the last is the
    /// root (the gate's output).
    pub nodes: Vec<GateNode>,
}

impl Gate {
    /// The gate of one library cell. `None` for a cell with more than six
    /// inputs (which [`Library::push`] never accepts).
    ///
    /// Complexity: `O(inputs)`.
    #[must_use]
    pub fn from_cell(lib: &Library, id: CellId) -> Option<Self> {
        let c = lib.cell(id);
        if c.pins.len() > MAX_CELL_INPUTS {
            return None;
        }
        let mut delay = [0.0f32; MAX_CELL_INPUTS];
        for (d, p) in delay.iter_mut().zip(&c.pins) {
            *d = p.delay() as f32;
        }
        Some(Self {
            num_inputs: c.pins.len() as u8,
            truth: c.truth,
            area: c.area as f32,
            delay,
            nodes: vec![GateNode {
                cell: id,
                fanins: (0..c.pins.len() as u8).map(GateInput::Input).collect(),
            }],
        })
    }

    /// The root cell.
    #[must_use]
    pub fn root(&self) -> CellId {
        self.nodes.last().map_or(CellId::INVALID, |n| n.cell)
    }

    /// `true` if the gate is a single library cell.
    #[must_use]
    pub fn is_cell(&self) -> bool {
        self.nodes.len() == 1
    }

    /// Evaluates the gate's cells on 64 patterns at once (`inputs[i]` =
    /// values of input `i`; missing inputs read as 0).
    ///
    /// Complexity: `O(Σ cell expression sizes)`.
    #[must_use]
    pub fn eval_words(&self, lib: &Library, inputs: &[u64]) -> u64 {
        let mut vals: Vec<u64> = Vec::with_capacity(self.nodes.len());
        let mut ins: Vec<u64> = Vec::with_capacity(MAX_CELL_INPUTS);
        for n in &self.nodes {
            ins.clear();
            ins.extend(n.fanins.iter().map(|f| match *f {
                GateInput::Input(i) => inputs.get(usize::from(i)).copied().unwrap_or(0),
                GateInput::Node(j) => vals.get(usize::from(j)).copied().unwrap_or(0),
            }));
            vals.push(lib.cell(n.cell).expr.eval_words(&ins));
        }
        vals.last().copied().unwrap_or(0)
    }

    /// The gate's function computed from its cells, as a 6-variable truth
    /// table; equals [`Gate::truth`] for every gate the crate builds.
    ///
    /// Complexity: `O(Σ cell expression sizes)`.
    #[must_use]
    pub fn compose_truth(&self, lib: &Library) -> u64 {
        self.eval_words(lib, &eda_ir::tt::VAR_MASKS)
    }
}
