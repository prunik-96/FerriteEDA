//! The mapper's [`Library`] from a Liberty library (`eda_liberty`), with
//! load-independent pin delays derived from the NLDM tables the way ABC
//! derives its genlib library from a Liberty library (`read_lib`,
//! `Abc_SclDeriveGenlib` in `src/map/scl/sclLibUtil.c`).
//!
//! * Cells: the single-output combinational cells of
//!   [`eda_liberty::Library::combinational`] with 1 to [`MAX_CELL_INPUTS`]
//!   inputs and a delay arc from every input. Names and pin order (the
//!   Liberty input order) are kept, so a mapped BLIF names real cells and
//!   pins and can be read by any tool with the same `.lib`. The function
//!   is converted from [`BoolExpr`] directly (not through genlib text:
//!   Liberty binds `^` tighter than AND, genlib the other way).
//! * Skipped, with a count each ([`SkipCounts`]): `dont_use` cells,
//!   multi-output cells (`fa`, `ha`, `conb`: the matcher is
//!   single-output, as ABC's), sequential, tri-state and other
//!   non-combinational cells, cells with more than [`MAX_CELL_INPUTS`]
//!   inputs, cells without inputs, cells missing a delay arc. ADR-021.
//! * Constants: two pseudo cells `_const0_` and `_const1_` of area 0 with
//!   output pin `z`, ABC's names (`Abc_SclProduceGenlibStr`), so that ABC
//!   reads our mapped BLIF with the same Liberty file.
//! * Function classes ([`DeriveOptions::classes`], default as ABC): the
//!   cells with the same number of inputs and the same function in pin
//!   order form a class; only its representative (smallest area, then
//!   name) is offered to the mapper, with the class's average pin delays.
//!   This prunes the drive strengths, which a load-independent mapper
//!   cannot tell apart, and is what ABC's `&nf`/`map` see after
//!   `read_lib`.
//!
//! Delay of pin `i` of a cell (`Abc_SclComputeDelayCellPin`): the arcs of
//! the output related to input `i` are looked up at input slew `S` and
//! output load `L = gain/100 · C̄`, `C̄` the cell's average input-pin
//! capacitance (rise and fall averaged); the delay is `(rise + fall)/2` of
//! the worst `cell_rise` and `cell_fall` over those arcs, stored as both
//! block delays of [`Pin`] (fanout delays 0). The default slew is ABC's:
//! `index_1[n/3]` (input transition axis, `n` points) of the `cell_rise`
//! table of the smallest inverter (`Abc_SclComputeAverageSlew`), the
//! default gain 250 % (`read_lib -G 250`). Units: ps, fF, µm².

use super::expr::{Expr, ExprOp};
use super::library::{Cell, CellDefError, CellId, Library, MAX_CELL_INPUTS, Pin, PinPhase};
use eda_core::IndexVec;
use eda_core::hash::FxHashMap;
use eda_ir::tt;
use eda_liberty::{BoolExpr, Lut, PinDirection, TimingArc};

/// Name of the constant-0 pseudo cell (ABC's).
pub const CONST0_NAME: &str = "_const0_";
/// Name of the constant-1 pseudo cell (ABC's).
pub const CONST1_NAME: &str = "_const1_";

/// How delays and cells are derived from a Liberty library.
#[derive(Clone, Debug, PartialEq)]
pub struct DeriveOptions {
    /// Input slew (ps) at which the delays are looked up; `None`: ABC's
    /// default (`read_lib -S 0`), see the module documentation.
    pub slew: Option<f64>,
    /// Output load as a percentage of the cell's average input
    /// capacitance (ABC `read_lib -G`, default 250).
    pub gain: f64,
    /// Offer one cell per function class (ABC); `false`: every cell, each
    /// with its own delays.
    pub classes: bool,
}

impl Default for DeriveOptions {
    fn default() -> Self {
        Self {
            slew: None,
            gain: 250.0,
            classes: true,
        }
    }
}

/// Liberty cells not taken into the mapper's library, by reason.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SkipCounts {
    /// `dont_use : true`.
    pub dont_use: usize,
    /// More than one output pin (and otherwise combinational).
    pub multi_output: usize,
    /// Sequential, tri-state, without a function or with an inout pin.
    pub not_combinational: usize,
    /// More than [`MAX_CELL_INPUTS`] inputs.
    pub too_many_inputs: usize,
    /// No inputs (the pseudo constant cells replace them).
    pub no_inputs: usize,
    /// An input without a combinational delay arc to the output.
    pub missing_timing: usize,
    /// Not the representative of its function class
    /// ([`DeriveOptions::classes`]).
    pub class_member: usize,
}

/// Where a mapper cell comes from in the Liberty library.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CellSource {
    /// The Liberty cell.
    pub cell: eda_liberty::CellId,
    /// Liberty pin index of each input (the mapper's pin order).
    pub inputs: Vec<u32>,
    /// Liberty pin index of the output.
    pub output: u32,
    /// The function class: every Liberty cell with the same function in
    /// pin order (the cell itself first). Only the cell itself without
    /// [`DeriveOptions::classes`].
    pub class: Vec<eda_liberty::CellId>,
}

/// The mapper library derived from a Liberty library.
#[derive(Clone, Debug)]
pub struct LibertyCells {
    /// The library for [`super::Matcher`] and [`super::map_cells`].
    pub library: Library,
    /// For each cell of [`Self::library`], its Liberty cell; `None` for
    /// the pseudo constant cells.
    pub sources: IndexVec<CellId, Option<CellSource>>,
    /// The slew (ps) the delays were derived at.
    pub slew: f64,
    /// The gain (%) the delays were derived at.
    pub gain: f64,
    /// What was skipped.
    pub skipped: SkipCounts,
}

/// Converts a Liberty function over input pins `0..num_vars` into an
/// [`Expr`]; n-ary operators become left-deep binary chains, empty ones
/// their identity. Iterative. `None` if a variable is out of range.
///
/// Complexity: `O(size of the expression)`.
#[must_use]
pub fn expr_from_liberty(e: &BoolExpr, num_vars: u32) -> Option<Expr> {
    enum Step<'a> {
        Visit(&'a BoolExpr),
        Emit(ExprOp),
    }
    let mut ops = Vec::new();
    let mut stack = vec![Step::Visit(e)];
    while let Some(s) = stack.pop() {
        match s {
            Step::Emit(op) => ops.push(op),
            Step::Visit(e) => match e {
                BoolExpr::Const(b) => ops.push(ExprOp::Const(*b)),
                BoolExpr::Pin(i) => ops.push(ExprOp::Var(u8::try_from(*i).ok()?)),
                BoolExpr::Not(x) => {
                    stack.push(Step::Emit(ExprOp::Not));
                    stack.push(Step::Visit(x));
                }
                BoolExpr::And(xs) | BoolExpr::Or(xs) | BoolExpr::Xor(xs) => {
                    let (op, empty) = match e {
                        BoolExpr::And(_) => (ExprOp::And, true),
                        BoolExpr::Or(_) => (ExprOp::Or, false),
                        _ => (ExprOp::Xor, false),
                    };
                    if xs.is_empty() {
                        ops.push(ExprOp::Const(empty));
                        continue;
                    }
                    // Postfix x0 x1 op x2 op ...: pushed in reverse.
                    for (k, x) in xs.iter().enumerate().rev() {
                        if k > 0 {
                            stack.push(Step::Emit(op));
                        }
                        stack.push(Step::Visit(x));
                    }
                }
            },
        }
    }
    Expr::from_ops(ops, num_vars)
}

/// The phase of variable `v` in the truth table `t`.
fn phase(t: u64, v: usize) -> PinPhase {
    let (f0, f1) = (tt::cofactor0(t, v), tt::cofactor1(t, v));
    if f0 & !f1 == 0 {
        PinPhase::NonInv
    } else if f1 & !f0 == 0 {
        PinPhase::Inv
    } else {
        PinPhase::Unknown
    }
}

/// Rise and fall capacitance of a Liberty pin (fF).
#[must_use]
pub fn pin_caps(p: &eda_liberty::Pin) -> [f64; 2] {
    let c = p.capacitance.value();
    [
        p.rise_capacitance.map_or(c, eda_core::Ff::value),
        p.fall_capacitance.map_or(c, eda_core::Ff::value),
    ]
}

/// The combinational delay arcs of `out` related to input pin `pin`.
pub fn delay_arcs(out: &eda_liberty::Pin, pin: u32) -> impl Iterator<Item = &TimingArc> {
    out.timing
        .iter()
        .filter(move |a| a.related_pin == pin && a.kind.is_delay())
        .filter(|a| a.cell_rise.is_some() || a.cell_fall.is_some())
}

/// Looks up an optional table; a missing one counts as the other edge's.
fn look(t: Option<&Lut>, other: Option<&Lut>, slew: f64, load: f64) -> f64 {
    t.or(other).map_or(0.0, |t| t.interpolate(slew, load))
}

/// ABC's load-independent delay of input `pin` of a cell: `(rise +
/// fall)/2` at input slew `slew` and output load `gain/100 · C̄`, worst
/// over the arcs. `None` without an arc.
fn cell_pin_delay(
    cell: &eda_liberty::Cell,
    out: u32,
    pin: u32,
    slew: f64,
    gain: f64,
) -> Option<f64> {
    let inputs: Vec<&eda_liberty::Pin> = cell
        .pins
        .iter()
        .filter(|p| p.direction == PinDirection::Input)
        .collect();
    let cap = if inputs.is_empty() {
        0.0
    } else {
        inputs
            .iter()
            .map(|p| pin_caps(p))
            .map(|[r, f]| 0.5 * (r + f))
            .sum::<f64>()
            / inputs.len() as f64
    };
    let load = 0.01 * gain * cap;
    let mut best: Option<(f64, f64)> = None;
    for a in delay_arcs(&cell.pins[out as usize], pin) {
        let r = look(a.cell_rise.as_ref(), a.cell_fall.as_ref(), slew, load);
        let f = look(a.cell_fall.as_ref(), a.cell_rise.as_ref(), slew, load);
        best = Some(best.map_or((r, f), |(br, bf)| (br.max(r), bf.max(f))));
    }
    best.map(|(r, f)| 0.5 * (r + f))
}

/// A candidate cell before classes are formed.
struct Cand {
    id: eda_liberty::CellId,
    inputs: Vec<u32>,
    output: u32,
    expr: Expr,
    truth: u64,
}

/// ABC's default slew: `index_1[n/3]` of the `cell_rise` table of the
/// smallest inverter (then by name); 0 without one.
fn default_slew(lib: &eda_liberty::Library, cands: &[Cand]) -> f64 {
    let inv = cands
        .iter()
        .filter(|c| c.inputs.len() == 1 && c.truth == !tt::VAR_MASKS[0])
        .min_by(|a, b| {
            let (ca, cb) = (&lib.cells[a.id], &lib.cells[b.id]);
            ca.area
                .total_cmp(&cb.area)
                .then_with(|| ca.name.cmp(&cb.name))
        });
    inv.and_then(|c| {
        let cell = &lib.cells[c.id];
        let arc = delay_arcs(&cell.pins[c.output as usize], c.inputs[0]).next()?;
        let t = arc.cell_rise.as_ref().or(arc.cell_fall.as_ref())?;
        t.index_1.get(t.index_1.len() / 3).copied()
    })
    .unwrap_or(0.0)
}

/// Derives the mapper's library from a Liberty library: see the module
/// documentation for which cells are taken and how delays are computed.
///
/// Complexity: `O(cells · (pins + arcs · log table) + cells · log cells)`.
///
/// # Errors
/// [`CellDefError`] if a derived number is negative or not finite (a
/// table extrapolated below zero), or two cells share a name.
pub fn from_liberty(
    lib: &eda_liberty::Library,
    opts: &DeriveOptions,
) -> Result<LibertyCells, CellDefError> {
    let mut skipped = SkipCounts::default();
    let mut cands: Vec<Cand> = Vec::new();
    for (id, c) in lib.cells.iter_enumerated() {
        if c.dont_use {
            skipped.dont_use += 1;
            continue;
        }
        if !c.is_combinational() {
            let outs = c
                .pins
                .iter()
                .filter(|p| p.direction == PinDirection::Output)
                .count();
            let comb_outs = c.sequential.is_none()
                && !c.is_tri_state()
                && c.pins.iter().all(|p| p.direction != PinDirection::Inout)
                && c.pins
                    .iter()
                    .filter(|p| p.direction == PinDirection::Output)
                    .all(|p| p.function.is_some());
            if outs > 1 && comb_outs {
                skipped.multi_output += 1;
            } else {
                skipped.not_combinational += 1;
            }
            continue;
        }
        let inputs: Vec<u32> = (0..c.pins.len() as u32)
            .filter(|&i| c.pins[i as usize].direction == PinDirection::Input)
            .collect();
        let Some(output) = (0..c.pins.len() as u32)
            .find(|&i| c.pins[i as usize].direction == PinDirection::Output)
        else {
            skipped.not_combinational += 1;
            continue;
        };
        if inputs.len() > MAX_CELL_INPUTS {
            skipped.too_many_inputs += 1;
            continue;
        }
        if inputs.is_empty() {
            skipped.no_inputs += 1;
            continue;
        }
        // Variables of a pin function are input-pin indices: inputs come
        // first in `Cell::pins` (eda-liberty's contract).
        let Some(expr) = c.pins[output as usize]
            .function
            .as_ref()
            .and_then(|f| expr_from_liberty(f, inputs.len() as u32))
        else {
            skipped.not_combinational += 1;
            continue;
        };
        if inputs
            .iter()
            .any(|&p| delay_arcs(&c.pins[output as usize], p).next().is_none())
        {
            skipped.missing_timing += 1;
            continue;
        }
        let truth = expr.truth();
        cands.push(Cand {
            id,
            inputs,
            output,
            expr,
            truth,
        });
    }
    let slew = opts.slew.unwrap_or_else(|| default_slew(lib, &cands));
    // Classes: (inputs, truth) → members sorted by area, then name.
    let mut groups: Vec<Vec<usize>> = Vec::new();
    if opts.classes {
        let mut index: FxHashMap<(usize, u64), usize> = FxHashMap::default();
        for (i, c) in cands.iter().enumerate() {
            let g = *index.entry((c.inputs.len(), c.truth)).or_insert_with(|| {
                groups.push(Vec::new());
                groups.len() - 1
            });
            groups[g].push(i);
        }
        for g in &mut groups {
            g.sort_by(|&a, &b| {
                let (ca, cb) = (&lib.cells[cands[a].id], &lib.cells[cands[b].id]);
                ca.area
                    .total_cmp(&cb.area)
                    .then_with(|| ca.name.cmp(&cb.name))
            });
        }
    } else {
        groups = (0..cands.len()).map(|i| vec![i]).collect();
    }
    // Cells in Liberty order of their representatives.
    groups.sort_by_key(|g| cands[g[0]].id);
    let mut out = Library::new(lib.name.clone());
    let mut sources: IndexVec<CellId, Option<CellSource>> = IndexVec::new();
    for (name, value) in [(CONST0_NAME, false), (CONST1_NAME, true)] {
        let expr = Expr::constant(value);
        out.push(Cell {
            name: name.to_owned(),
            area: 0.0,
            output: "z".to_owned(),
            pins: Vec::new(),
            expr,
            truth: 0,
        })?;
        sources.push(None);
    }
    for g in &groups {
        skipped.class_member += g.len() - 1;
        let rep = &cands[g[0]];
        let rc = &lib.cells[rep.id];
        let mut pins = Vec::with_capacity(rep.inputs.len());
        for (k, &p) in rep.inputs.iter().enumerate() {
            let mut sum = 0.0;
            for &m in g {
                let c = &cands[m];
                sum += cell_pin_delay(&lib.cells[c.id], c.output, c.inputs[k], slew, opts.gain)
                    .unwrap_or(0.0);
            }
            let d = sum / g.len() as f64;
            let lp = &rc.pins[p as usize];
            let [rcap, fcap] = pin_caps(lp);
            pins.push(Pin {
                name: lp.name.clone(),
                phase: phase(rep.truth, k),
                load: 0.5 * (rcap + fcap),
                max_load: rc.pins[rep.output as usize]
                    .max_capacitance
                    .map_or(0.0, eda_core::Ff::value),
                rise_block: d,
                rise_fanout: 0.0,
                fall_block: d,
                fall_fanout: 0.0,
            });
        }
        out.push(Cell {
            name: rc.name.clone(),
            area: rc.area,
            output: rc.pins[rep.output as usize].name.clone(),
            pins,
            expr: rep.expr.clone(),
            truth: rep.truth,
        })?;
        sources.push(Some(CellSource {
            cell: rep.id,
            inputs: rep.inputs.clone(),
            output: rep.output,
            class: g.iter().map(|&m| cands[m].id).collect(),
        }));
    }
    Ok(LibertyCells {
        library: out,
        sources,
        slew,
        gain: opts.gain,
        skipped,
    })
}
