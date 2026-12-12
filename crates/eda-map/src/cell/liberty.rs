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
//! * Delay models ([`DeriveOptions::gain`]): with gain 0 (the default,
//!   ABC `read_lib` without `-G`) every cell is offered with every pin
//!   delay 1, ABC's unit-delay library (`Abc_SclProduceGenlibStrSimple`):
//!   the mappers then minimise the number of cell levels. With a nonzero
//!   gain (ABC `read_lib -G 250`) delays are derived from NLDM per
//!   function class as below.
//! * Function classes ([`DeriveOptions::classes`], with a nonzero gain): the
//!   cells with the same number of inputs and the same function in pin
//!   order form a class; only its representative is offered to the
//!   mapper, with the class's average pin delays
//!   (`Abc_SclComputeDelayClassPin`). The representative is ABC's
//!   (`Abc_SclLinkCells`, `Abc_SclCompareCells`): the smallest average
//!   input capacitance, then the name. This prunes the drive strengths,
//!   which a load-independent mapper cannot tell apart, and is what ABC's
//!   `&nf`/`map` see after `read_lib`.
//! * Arcs ([`PinTiming`]): as ABC's Liberty reader
//!   (`Scl_LibertyReadSclStr`), all combinational arcs from one input are
//!   merged into one worst-case arc: element-wise maxima of the tables
//!   with the first arc's index vectors (arcs with other indices are
//!   ignored) and the first arc's `timing_sense`; a missing `cell_rise`
//!   is replaced by `cell_fall` and so on. The unmerged arcs are kept in
//!   [`CellSource::arcs`] for Liberty-exact timing.
//!
//! Delay of pin `i` of a cell (`Abc_SclComputeDelayCellPin`,
//! `Abc_SclComputeParametersPin`): with `A(L)` the mean of `cell_rise`
//! and `cell_fall` of the merged arc at input slew `S` and load `L`,
//! `L₁, L₂` the first and the second-to-last load index, and `Cᵢ` the
//! pin's capacitance (rise and fall averaged), the delay is
//! `PD + gain/100 · LD` with `PD = A(0)` and `LD = (A(L₂) − A(L₁)) · Cᵢ /
//! (L₂ − L₁)`: a linear delay model evaluated at a load of `gain` % of the
//! pin's own capacitance. It is stored as both block delays of [`Pin`]
//! (fanout delays 0). The default slew is ABC's: `index_1[n/3]` (input
//! transition axis, `n` points) of the `cell_rise` table of the inverter
//! class representative (`Abc_SclComputeAverageSlew`, `read_lib -S 0`);
//! the gain is typically 250 % (`read_lib -G 250`). ABC prints the derived
//! genlib with two decimals (areas too); we keep the exact values. Units:
//! ps, fF, µm².

use super::expr::{Expr, ExprOp};
use super::library::{Cell, CellDefError, CellId, Library, MAX_CELL_INPUTS, Pin, PinPhase};
use eda_core::IndexVec;
use eda_core::hash::FxHashMap;
use eda_ir::tt;
use eda_liberty::{BoolExpr, Lut, PinDirection, TimingArc, TimingSense};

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
    /// Load gain in percent of the pin's capacitance (ABC `read_lib -G`).
    /// `0` (the default, as ABC's `read_lib`) gives ABC's unit-delay
    /// library instead: every cell, every pin delay 1
    /// (`Abc_SclProduceGenlibStrSimple`); [`Self::classes`] and
    /// [`Self::slew`] are then not used.
    pub gain: f64,
    /// With a nonzero gain: offer one cell per function class (ABC);
    /// `false`: every cell, each with its own delays.
    pub classes: bool,
}

impl Default for DeriveOptions {
    fn default() -> Self {
        Self {
            slew: None,
            gain: 0.0,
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
#[derive(Clone, Debug, PartialEq)]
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
    /// Rise and fall capacitance (fF) of each input.
    pub caps: Vec<[f64; 2]>,
    /// The merged (ABC) arc of each input.
    pub merged: Vec<PinTiming>,
    /// Every combinational arc of each input, unmerged.
    pub arcs: Vec<Vec<PinTiming>>,
}

/// The NLDM tables of one timing arc (or of a merged worst-case arc),
/// complete: a missing table is replaced as in ABC (`cell_rise` ↔
/// `cell_fall`, `rise_transition` ↔ `fall_transition`).
#[derive(Clone, Debug, PartialEq)]
pub struct PinTiming {
    /// `timing_sense`.
    pub sense: TimingSense,
    /// Delay to a rising output.
    pub cell_rise: Lut,
    /// Delay to a falling output.
    pub cell_fall: Lut,
    /// Slew of a rising output.
    pub rise_transition: Lut,
    /// Slew of a falling output.
    pub fall_transition: Lut,
}

impl PinTiming {
    /// The tables of one arc; `None` if it has no delay or no transition
    /// table.
    #[must_use]
    pub fn from_arc(a: &TimingArc) -> Option<Self> {
        let pick = |x: &Option<Lut>, y: &Option<Lut>| x.as_ref().or(y.as_ref()).cloned();
        Some(Self {
            sense: a.sense,
            cell_rise: pick(&a.cell_rise, &a.cell_fall)?,
            cell_fall: pick(&a.cell_fall, &a.cell_rise)?,
            rise_transition: pick(&a.rise_transition, &a.fall_transition)?,
            fall_transition: pick(&a.fall_transition, &a.rise_transition)?,
        })
    }

    /// ABC's worst case of several arcs (`Scl_LibertyComputeWorstCase`):
    /// per table, the element-wise maximum over the arcs with the first
    /// arc's indices; the first arc's sense. `None` for no arc.
    ///
    /// Complexity: `O(arcs · table)`.
    #[must_use]
    pub fn merge(arcs: &[PinTiming]) -> Option<Self> {
        let (first, rest) = arcs.split_first()?;
        let mut m = first.clone();
        let max_into = |dst: &mut Lut, src: &Lut| {
            if dst.index_1 == src.index_1
                && dst.index_2 == src.index_2
                && dst.values.len() == src.values.len()
            {
                for (d, &v) in dst.values.iter_mut().zip(&src.values) {
                    if *d < v {
                        *d = v;
                    }
                }
            }
        };
        for a in rest {
            max_into(&mut m.cell_rise, &a.cell_rise);
            max_into(&mut m.cell_fall, &a.cell_fall);
            max_into(&mut m.rise_transition, &a.rise_transition);
            max_into(&mut m.fall_transition, &a.fall_transition);
        }
        Some(m)
    }

    /// `Scl_LibPinArrival`: propagates this arc from an input with
    /// arrival `a` and slew `s` (`[rise, fall]`) to an output with load
    /// `load` into the output's running maxima `arr` and `slew`. A
    /// positive-unate arc maps rise to rise, a negative-unate one rise to
    /// fall, a non-unate one both.
    pub fn propagate(
        &self,
        a: [f64; 2],
        s: [f64; 2],
        load: [f64; 2],
        arr: &mut [f64; 2],
        slew: &mut [f64; 2],
    ) {
        let mut edge = |r: usize, f: usize| {
            arr[0] = arr[0].max(a[r] + self.cell_rise.interpolate(s[r], load[0]));
            arr[1] = arr[1].max(a[f] + self.cell_fall.interpolate(s[f], load[1]));
            slew[0] = slew[0].max(self.rise_transition.interpolate(s[r], load[0]));
            slew[1] = slew[1].max(self.fall_transition.interpolate(s[f], load[1]));
        };
        if matches!(self.sense, TimingSense::Positive | TimingSense::NonUnate) {
            edge(0, 1);
        }
        if matches!(self.sense, TimingSense::Negative | TimingSense::NonUnate) {
            edge(1, 0);
        }
    }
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

/// The combinational delay arcs of `out` related to input pin `pin` that
/// have a delay table.
pub fn delay_arcs(out: &eda_liberty::Pin, pin: u32) -> impl Iterator<Item = &TimingArc> {
    out.timing
        .iter()
        .filter(move |a| a.related_pin == pin && a.kind.is_delay())
        .filter(|a| a.cell_rise.is_some() || a.cell_fall.is_some())
}

/// ABC's load-independent delay of an input (`Abc_SclComputeParametersPin`
/// and `Abc_SclComputeDelayCellPin`; see the module documentation): the
/// linear model `PD + gain/100 · LD` from the merged arc `t` at slew
/// `slew`, for an input of capacitance `cap`.
fn pin_delay(t: &PinTiming, cap: f64, slew: f64, gain: f64) -> f64 {
    let at = |load: f64| {
        0.5 * (t.cell_rise.interpolate(slew, load) + t.cell_fall.interpolate(slew, load))
    };
    let ix = &t.cell_rise.index_2;
    if ix.len() < 2 {
        // Constant in the load: ABC takes the first entry of `cell_rise`.
        return t.cell_rise.values.first().copied().unwrap_or(0.0);
    }
    let (l1, l2) = (ix[0], ix[ix.len() - 2]);
    let (l1, l2) = if l2 > l1 {
        (l1, l2)
    } else {
        (ix[0], ix[ix.len() - 1])
    };
    let ld = (at(l2) - at(l1)) * cap / (l2 - l1);
    at(0.0) + 0.01 * gain * ld
}

/// A candidate cell before classes are formed.
struct Cand {
    id: eda_liberty::CellId,
    inputs: Vec<u32>,
    output: u32,
    expr: Expr,
    truth: u64,
    caps: Vec<[f64; 2]>,
    merged: Vec<PinTiming>,
    arcs: Vec<Vec<PinTiming>>,
    /// Average input capacitance (ABC `SC_CellPinCapAve`).
    cap_ave: f64,
}

/// ABC's cell order within a class (`Abc_SclCompareCells`): average input
/// capacitance, then name.
fn cmp_cells(lib: &eda_liberty::Library, a: &Cand, b: &Cand) -> std::cmp::Ordering {
    a.cap_ave
        .total_cmp(&b.cap_ave)
        .then_with(|| lib.cells[a.id].name.cmp(&lib.cells[b.id].name))
}

/// ABC's default slew: `index_1[n/3]` of the `cell_rise` table of the
/// inverter class representative; 0 without an inverter.
fn default_slew(lib: &eda_liberty::Library, cands: &[Cand]) -> f64 {
    cands
        .iter()
        .filter(|c| c.inputs.len() == 1 && c.truth == !tt::VAR_MASKS[0])
        .min_by(|a, b| cmp_cells(lib, a, b))
        .and_then(|c| {
            let ix = &c.merged.first()?.cell_rise.index_1;
            ix.get(ix.len() / 3).copied()
        })
        .unwrap_or(0.0)
}

/// Derives the mapper's library from a Liberty library: see the module
/// documentation for which cells are taken and how delays are computed.
///
/// Complexity: `O(cells · (pins + arcs · table) + cells · log cells)`.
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
        let outputs = || {
            c.pins
                .iter()
                .filter(|p| p.direction == PinDirection::Output)
        };
        if !c.is_combinational() {
            let comb_outs = c.sequential.is_none()
                && !c.is_tri_state()
                && c.pins.iter().all(|p| p.direction != PinDirection::Inout)
                && outputs().all(|p| p.function.is_some());
            if outputs().count() > 1 && comb_outs {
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
        let out = &c.pins[output as usize];
        let Some(expr) = out
            .function
            .as_ref()
            .and_then(|f| expr_from_liberty(f, inputs.len() as u32))
        else {
            skipped.not_combinational += 1;
            continue;
        };
        let mut arcs = Vec::with_capacity(inputs.len());
        let mut merged = Vec::with_capacity(inputs.len());
        for &p in &inputs {
            let a: Vec<PinTiming> = delay_arcs(out, p).filter_map(PinTiming::from_arc).collect();
            if let Some(m) = PinTiming::merge(&a) {
                merged.push(m);
                arcs.push(a);
            }
        }
        if merged.len() != inputs.len() {
            skipped.missing_timing += 1;
            continue;
        }
        let caps: Vec<[f64; 2]> = inputs
            .iter()
            .map(|&p| pin_caps(&c.pins[p as usize]))
            .collect();
        let cap_ave = caps.iter().map(|[r, f]| 0.5 * (r + f)).sum::<f64>() / caps.len() as f64;
        let truth = expr.truth();
        cands.push(Cand {
            id,
            inputs,
            output,
            expr,
            truth,
            caps,
            merged,
            arcs,
            cap_ave,
        });
    }
    let slew = opts.slew.unwrap_or_else(|| default_slew(lib, &cands));
    // Classes: (inputs, truth) → members in ABC's order.
    let mut groups: Vec<Vec<usize>> = Vec::new();
    let unit = opts.gain == 0.0;
    if opts.classes && !unit {
        let mut index: FxHashMap<(usize, u64), usize> = FxHashMap::default();
        for (i, c) in cands.iter().enumerate() {
            let g = *index.entry((c.inputs.len(), c.truth)).or_insert_with(|| {
                groups.push(Vec::new());
                groups.len() - 1
            });
            groups[g].push(i);
        }
        for g in &mut groups {
            g.sort_by(|&a, &b| cmp_cells(lib, &cands[a], &cands[b]));
        }
    } else {
        groups = (0..cands.len()).map(|i| vec![i]).collect();
    }
    // Cells in Liberty order of their representatives.
    groups.sort_by_key(|g| cands[g[0]].id);
    let mut out = Library::new(lib.name.clone());
    let mut sources: IndexVec<CellId, Option<CellSource>> = IndexVec::new();
    for (name, value) in [(CONST0_NAME, false), (CONST1_NAME, true)] {
        out.push(Cell {
            name: name.to_owned(),
            area: 0.0,
            output: "z".to_owned(),
            pins: Vec::new(),
            expr: Expr::constant(value),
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
            let sum: f64 = g
                .iter()
                .map(|&m| {
                    let c = &cands[m];
                    let [r, f] = c.caps[k];
                    pin_delay(&c.merged[k], 0.5 * (r + f), slew, opts.gain)
                })
                .sum();
            let d = if unit { 1.0 } else { sum / g.len() as f64 };
            let [rcap, fcap] = rep.caps[k];
            pins.push(Pin {
                name: rc.pins[p as usize].name.clone(),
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
            caps: rep.caps.clone(),
            merged: rep.merged.clone(),
            arcs: rep.arcs.clone(),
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
