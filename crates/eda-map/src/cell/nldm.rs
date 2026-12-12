//! Static timing of a [`CellNetlist`] with the NLDM tables of its Liberty
//! cells, under the conventions of ABC's `stime` (`src/map/scl/sclSize.c`,
//! `sclLoad.c`, `sclLib.h`), so that ABC's `topo; stime` of our mapped BLIF
//! reproduces our numbers.
//!
//! * Load of a net (rise and fall separately): the `rise_capacitance` and
//!   `fall_capacitance` (else `capacitance`) of every fanout pin, plus
//!   [`StaOptions::output_load`] per primary output it drives (ABC
//!   `set_load`, default 0), plus, with a [`WireLoad`], the wire
//!   capacitance for its number of fanouts (pins and outputs); ABC's
//!   `stime` uses no wire load unless `-c` is given.
//! * Primary inputs and constants arrive at 0; inputs with slew
//!   [`StaOptions::input_slew`] (ABC without `set_driving_cell`: 0),
//!   constants with slew 0.
//! * Arcs: by default each input has one arc, the merged worst-case arc
//!   of ABC's Liberty reader ([`super::PinTiming::merge`]: element-wise
//!   maxima, the first arc's `timing_sense`); with
//!   [`StaOptions::merge_arcs`] off, every arc of the input propagates
//!   with its own sense (Liberty-exact; differs from ABC on pins with
//!   arcs of both senses, e.g. the select of a mux).
//! * An arc propagates as `Scl_LibPinArrival`: a positive-unate arc
//!   carries the input's rise to the output's rise (`cell_rise`,
//!   `rise_transition` at the input's rise slew and the output's rise
//!   load) and fall to fall; a negative-unate arc rise to fall and fall to
//!   rise; a non-unate one both. The output's arrival and slew are the
//!   maxima over all arcs (the slew is the worst slew, not that of the
//!   latest arc, as in ABC).
//! * Tables are interpolated bilinearly and extrapolated linearly outside
//!   their grid ([`eda_liberty::Lut::interpolate`], as `Scl_LibLookup`).
//! * The delay is the latest rise or fall arrival at a primary output.
//!
//! Units: ps and fF.

use super::liberty::{CellSource, LibertyCells, PinTiming};
use super::netlist::{CellNetlist, Signal};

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

/// Boundary conditions and conventions of [`nldm_timing`].
#[derive(Clone, Debug, PartialEq)]
pub struct StaOptions {
    /// Slew of the primary inputs (ps), rise and fall (default 0).
    pub input_slew: f64,
    /// Load of each primary output (fF, default 0).
    pub output_load: f64,
    /// Wire-load model; `None` (default): no wire capacitance.
    pub wire_load: Option<WireLoad>,
    /// One merged arc per input as ABC (default `true`); `false`: every
    /// arc with its own sense.
    pub merge_arcs: bool,
}

impl Default for StaOptions {
    fn default() -> Self {
        Self {
            input_slew: 0.0,
            output_load: 0.0,
            wire_load: None,
            merge_arcs: true,
        }
    }
}

/// Why a netlist cannot be timed with a library.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum StaError {
    /// Instance `0` uses a cell that is not in the library.
    #[error("instance {0} uses a cell unknown to the library")]
    UnknownCell(usize),
    /// Instance `0` has a different number of fanins than its cell, or a
    /// fanin that is not an earlier instance.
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

/// The arcs of input `k` under `opts`.
fn arcs<'a>(src: &'a CellSource, k: usize, opts: &StaOptions) -> &'a [PinTiming] {
    if opts.merge_arcs {
        std::slice::from_ref(&src.merged[k])
    } else {
        &src.arcs[k]
    }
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
    /// computed slews and loads) is the latest. `net`, `cells` and `opts`
    /// must be those of the timing run.
    ///
    /// Complexity: `O(path · fanins · arcs)`.
    #[must_use]
    pub fn critical_path(
        &self,
        net: &CellNetlist,
        cells: &LibertyCells,
        opts: &StaOptions,
    ) -> Vec<usize> {
        let mut path = Vec::new();
        let mut cur = match self.critical_output.and_then(|o| net.outputs().get(o)) {
            Some(&Signal::Cell(j)) => Some(j as usize),
            _ => None,
        };
        while let Some(i) = cur {
            path.push(i);
            cur = None;
            let Some(Some(src)) = cells.sources.as_slice().get(net.cell(i).index()) else {
                break;
            };
            let mut best = f64::NEG_INFINITY;
            for (k, &s) in net.fanins(i).iter().enumerate() {
                let Signal::Cell(j) = s else { continue };
                let (a, sl) = (self.arrival[j as usize], self.slew[j as usize]);
                let (mut arr, mut slew) = ([0.0f64; 2], [0.0f64; 2]);
                for arc in arcs(src, k, opts) {
                    arc.propagate(a, sl, self.load[i], &mut arr, &mut slew);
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

/// NLDM static timing of `net`, whose cells are those of
/// `cells.library`. Conventions: see the module documentation.
///
/// Complexity: `O(instances + Σ fanins · arcs · log table)`, two passes
/// (loads, then arrivals in instance order, which is topological).
///
/// # Errors
/// [`StaError`] if an instance's cell is unknown or does not fit.
pub fn nldm_timing(
    net: &CellNetlist,
    cells: &LibertyCells,
    opts: &StaOptions,
) -> Result<NldmTiming, StaError> {
    let n = net.num_cells();
    // Validate and resolve every instance once.
    let mut srcs: Vec<Option<&CellSource>> = Vec::with_capacity(n);
    for i in 0..n {
        let src = match cells.sources.as_slice().get(net.cell(i).index()) {
            None => return Err(StaError::UnknownCell(i)),
            Some(s) => s.as_ref(),
        };
        let k = src.map_or(0, |s| s.inputs.len());
        if k != net.fanins(i).len()
            || net
                .fanins(i)
                .iter()
                .any(|s| matches!(*s, Signal::Cell(j) if j as usize >= i))
        {
            return Err(StaError::Shape(i));
        }
        srcs.push(src);
    }
    // Loads.
    let mut load = vec![[0.0f64; 2]; n];
    let mut fanouts = vec![0usize; n];
    for (i, src) in srcs.iter().enumerate() {
        let Some(src) = src else { continue };
        for (k, &s) in net.fanins(i).iter().enumerate() {
            if let Signal::Cell(j) = s {
                let [r, f] = src.caps[k];
                load[j as usize][0] += r;
                load[j as usize][1] += f;
                fanouts[j as usize] += 1;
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
    for (i, src) in srcs.iter().enumerate() {
        let Some(src) = src else { continue };
        let (mut arr, mut sl) = ([0.0f64; 2], [0.0f64; 2]);
        for (k, &s) in net.fanins(i).iter().enumerate() {
            let (a, si) = match s {
                Signal::Cell(j) => (arrival[j as usize], slew[j as usize]),
                Signal::Input(_) => ([0.0; 2], [opts.input_slew; 2]),
                Signal::Const(_) => ([0.0; 2], [0.0; 2]),
            };
            for arc in arcs(src, k, opts) {
                arc.propagate(a, si, load[i], &mut arr, &mut sl);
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
