//! Static timing of a [`CellNetlist`] with the NLDM tables of its Liberty
//! cells, under the conventions of ABC's `stime` (`src/map/scl/sclSize.c`,
//! `sclLoad.c`, `sclLib.h`), so that ABC's `topo; stime` of our mapped BLIF
//! reproduces our numbers.
//!
//! * Load of a net (rise and fall separately): the `rise_capacitance` and
//!   `fall_capacitance` (else `capacitance`) of every fanout pin, plus
//!   [`StaOptions::output_load`] per primary output it drives (ABC
//!   `set_load`, default 0), plus, with a [`WireLoad`], the wire
//!   capacitance for its number of fanouts (pins and outputs).
//! * Primary inputs and constants arrive at 0; inputs with slew
//!   [`StaOptions::input_slew`] (ABC without `set_driving_cell`: 0),
//!   constants with slew 0.
//! * Each arc of the output related to an input propagates
//!   (`Scl_LibPinArrival`): a positive-unate arc carries the input's rise
//!   to the output's rise (`cell_rise`, `rise_transition` at the input's
//!   rise slew and the output's rise load) and fall to fall; a negative
//!   unate arc rise to fall and fall to rise; a non-unate one both. The
//!   output's arrival and slew are the maxima over all arcs (the slew is
//!   the worst slew, not that of the latest arc, as in ABC).
//! * Tables are interpolated bilinearly and extrapolated linearly outside
//!   their grid ([`eda_liberty::Lut::interpolate`], as `Scl_LibLookup`).
//! * The delay is the latest rise or fall arrival at a primary output.
//!
//! Units: ps and fF.

use super::liberty::{LibertyCells, delay_arcs, pin_caps};
use super::library::CellId;
use super::netlist::{CellNetlist, Signal};
use eda_liberty::{Lut, TimingSense};

/// A Liberty `wire_load` model: wire capacitance by number of fanouts.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct WireLoad {
    /// Capacitance per unit length (fF).
    pub capacitance: f64,
    /// Length per fanout beyond the table.
    pub slope: f64,
    /// `fanout_length(fanouts, length)` entries.
    pub fanout_length: Vec<(u32, f64)>,
}

impl WireLoad {
    /// Wire capacitance (fF) of a net with `fanouts` fanouts: the table's
    /// length for that count, else the length of the largest smaller
    /// count plus `slope` per extra fanout (ABC `Abc_SclFindWireCaps`),
    /// times [`Self::capacitance`]; 0 for no fanout.
    ///
    /// Complexity: `O(table)`.
    #[must_use]
    pub fn wire_cap(&self, fanouts: usize) -> f64 {
        if fanouts == 0 {
            return 0.0;
        }
        let n = u32::try_from(fanouts).unwrap_or(u32::MAX);
        let mut best: Option<(u32, f64)> = None;
        for &(f, len) in &self.fanout_length {
            if f == n {
                return len * self.capacitance;
            }
            if f < n && best.is_none_or(|(bf, _)| f > bf) {
                best = Some((f, len));
            }
        }
        let len = best.map_or(f64::from(n) * self.slope, |(f, len)| {
            len + f64::from(n - f) * self.slope
        });
        len * self.capacitance
    }
}

/// Boundary conditions of [`nldm_timing`].
#[derive(Clone, Debug, Default, PartialEq)]
pub struct StaOptions {
    /// Slew of the primary inputs (ps), rise and fall.
    pub input_slew: f64,
    /// Load of each primary output (fF).
    pub output_load: f64,
    /// Wire-load model; `None`: no wire capacitance.
    pub wire_load: Option<WireLoad>,
}

/// Why a netlist cannot be timed with a library.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum StaError {
    /// Instance `0` uses a cell that is not in the library or whose
    /// Liberty cell is not in the Liberty library.
    #[error("instance {0} uses a cell unknown to the library")]
    UnknownCell(usize),
    /// Instance `0` has a different number of fanins than its cell.
    #[error("instance {0} does not fit its cell")]
    Shape(usize),
}

/// Result of [`nldm_timing`]; per instance `[rise, fall]` pairs.
#[derive(Clone, Debug, PartialEq)]
pub struct NldmTiming {
    /// Output arrival of each instance (ps).
    pub arrival: Vec<[f64; 2]>,
    /// Output slew of each instance (ps).
    pub slew: Vec<[f64; 2]>,
    /// Load of each instance's output (fF).
    pub load: Vec<[f64; 2]>,
    /// The latest rise or fall arrival at a primary output (ps).
    pub delay: f64,
    /// The output with that arrival (the first such), if any.
    pub critical_output: Option<usize>,
}

impl NldmTiming {
    /// The worst arrival of a signal (0 for inputs and constants).
    #[must_use]
    pub fn signal_arrival(&self, s: Signal) -> f64 {
        match s {
            Signal::Cell(j) => {
                let a = self.arrival[j as usize];
                a[0].max(a[1])
            }
            _ => 0.0,
        }
    }

    /// The critical path, from the input side: the instances from a
    /// primary input or constant to [`Self::critical_output`], following
    /// at each instance the fanin whose arrival plus arc delay (at the
    /// computed slews and loads) is the latest.
    ///
    /// Complexity: `O(path · fanins · arcs)`.
    #[must_use]
    pub fn critical_path(
        &self,
        net: &CellNetlist,
        cells: &LibertyCells,
        liberty: &eda_liberty::Library,
    ) -> Vec<usize> {
        let mut path = Vec::new();
        let Some(o) = self.critical_output else {
            return path;
        };
        let mut cur = match net.outputs().get(o) {
            Some(&Signal::Cell(j)) => Some(j as usize),
            _ => None,
        };
        while let Some(i) = cur {
            path.push(i);
            cur = None;
            let Some(Some(src)) = cells.sources.as_slice().get(net.cell(i).index()) else {
                break;
            };
            let Some(cell) = liberty.cells.as_slice().get(src.cell.index()) else {
                break;
            };
            let out = &cell.pins[src.output as usize];
            let mut best = f64::NEG_INFINITY;
            for (k, &s) in net.fanins(i).iter().enumerate() {
                let Signal::Cell(j) = s else { continue };
                let (a, sl) = (self.arrival[j as usize], self.slew[j as usize]);
                let mut arr = [0.0f64; 2];
                let mut slew = [0.0f64; 2];
                for arc in delay_arcs(out, src.inputs[k]) {
                    propagate(arc.sense, arc, a, sl, self.load[i], &mut arr, &mut slew);
                }
                let t = arr[0].max(arr[1]);
                if t > best {
                    best = t;
                    cur = Some(j as usize);
                }
            }
        }
        path.reverse();
        path
    }
}

fn look(t: Option<&Lut>, other: Option<&Lut>, slew: f64, load: f64) -> f64 {
    t.or(other).map_or(0.0, |t| t.interpolate(slew, load))
}

/// `Scl_LibPinArrival`: propagates one arc from an input with arrival
/// `a` and slew `s` into the output's running maxima.
fn propagate(
    sense: TimingSense,
    arc: &eda_liberty::TimingArc,
    a: [f64; 2],
    s: [f64; 2],
    load: [f64; 2],
    arr: &mut [f64; 2],
    slew: &mut [f64; 2],
) {
    let (cr, cf) = (arc.cell_rise.as_ref(), arc.cell_fall.as_ref());
    let (tr, tf) = (arc.rise_transition.as_ref(), arc.fall_transition.as_ref());
    let mut edge = |from_rise: usize, from_fall: usize| {
        arr[0] = arr[0].max(a[from_rise] + look(cr, cf, s[from_rise], load[0]));
        arr[1] = arr[1].max(a[from_fall] + look(cf, cr, s[from_fall], load[1]));
        slew[0] = slew[0].max(look(tr, tf, s[from_rise], load[0]));
        slew[1] = slew[1].max(look(tf, tr, s[from_fall], load[1]));
    };
    if matches!(sense, TimingSense::Positive | TimingSense::NonUnate) {
        edge(0, 1);
    }
    if matches!(sense, TimingSense::Negative | TimingSense::NonUnate) {
        edge(1, 0);
    }
}

/// NLDM static timing of `net`, whose cells are those of
/// `cells.library`, with the tables of `liberty` (the library `cells` was
/// derived from). Conventions: see the module documentation.
///
/// Complexity: `O(instances + Σ fanins · arcs · log table)`, two passes
/// (loads, then arrivals in instance order, which is topological).
///
/// # Errors
/// [`StaError`] if an instance's cell is unknown or does not fit.
pub fn nldm_timing(
    net: &CellNetlist,
    cells: &LibertyCells,
    liberty: &eda_liberty::Library,
    opts: &StaOptions,
) -> Result<NldmTiming, StaError> {
    let n = net.num_cells();
    let source =
        |i: usize| -> Result<Option<(&super::liberty::CellSource, &eda_liberty::Cell)>, StaError> {
            let id: CellId = net.cell(i);
            match cells.sources.as_slice().get(id.index()) {
                None => Err(StaError::UnknownCell(i)),
                Some(None) => {
                    if net.fanins(i).is_empty() {
                        Ok(None)
                    } else {
                        Err(StaError::Shape(i))
                    }
                }
                Some(Some(src)) => {
                    let cell = liberty
                        .cells
                        .as_slice()
                        .get(src.cell.index())
                        .ok_or(StaError::UnknownCell(i))?;
                    if src.inputs.len() != net.fanins(i).len()
                        || src.inputs.iter().any(|&p| p as usize >= cell.pins.len())
                        || src.output as usize >= cell.pins.len()
                    {
                        return Err(StaError::Shape(i));
                    }
                    Ok(Some((src, cell)))
                }
            }
        };
    // Loads.
    let mut load = vec![[0.0f64; 2]; n];
    let mut fanouts = vec![0usize; n];
    for i in 0..n {
        if let Some((src, cell)) = source(i)? {
            for (k, &s) in net.fanins(i).iter().enumerate() {
                if let Signal::Cell(j) = s {
                    let j = j as usize;
                    if j >= i {
                        return Err(StaError::Shape(i));
                    }
                    let [r, f] = pin_caps(&cell.pins[src.inputs[k] as usize]);
                    load[j][0] += r;
                    load[j][1] += f;
                    fanouts[j] += 1;
                }
            }
        }
    }
    for &s in net.outputs() {
        if let Signal::Cell(j) = s {
            let j = j as usize;
            load[j][0] += opts.output_load;
            load[j][1] += opts.output_load;
            fanouts[j] += 1;
        }
    }
    if let Some(wl) = &opts.wire_load {
        for (l, &f) in load.iter_mut().zip(&fanouts) {
            let w = wl.wire_cap(f);
            l[0] += w;
            l[1] += w;
        }
    }
    // Arrivals and slews.
    let mut arrival = vec![[0.0f64; 2]; n];
    let mut slew = vec![[0.0f64; 2]; n];
    for i in 0..n {
        let Some((src, cell)) = source(i)? else {
            continue;
        };
        let out = &cell.pins[src.output as usize];
        let (mut arr, mut sl) = ([0.0f64; 2], [0.0f64; 2]);
        for (k, &s) in net.fanins(i).iter().enumerate() {
            let (a, si) = match s {
                Signal::Cell(j) => (arrival[j as usize], slew[j as usize]),
                Signal::Input(_) => ([0.0; 2], [opts.input_slew; 2]),
                Signal::Const(_) => ([0.0; 2], [0.0; 2]),
            };
            for arc in delay_arcs(out, src.inputs[k]) {
                propagate(arc.sense, arc, a, si, load[i], &mut arr, &mut sl);
            }
        }
        arrival[i] = arr;
        slew[i] = sl;
    }
    let mut t = NldmTiming {
        arrival,
        slew,
        load,
        delay: 0.0,
        critical_output: None,
    };
    for (o, &s) in net.outputs().iter().enumerate() {
        let a = t.signal_arrival(s);
        if t.critical_output.is_none() || a > t.delay {
            t.delay = a;
            t.critical_output = Some(o);
        }
    }
    Ok(t)
}
