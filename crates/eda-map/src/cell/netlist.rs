//! Mapped networks of library cells.
//!
//! A [`CellNetlist`] is a combinational network of cell instances in
//! topological order (every instance after its fanins), over numbered
//! primary inputs, with primary outputs. It can be rebuilt as an AIG
//! ([`CellNetlist::to_aig`]) for equivalence checking with
//! `eda_verify::cec`, exported to [`eda_ir::netlist::Netlist`] and written
//! as a mapped BLIF (`.gate` lines) that ABC reads after `read_genlib`.

use super::library::{CellId, Library};
use eda_ir::netlist::{ModuleId, Netlist, PortDir};
use eda_ir::{Aig, AigLit, IrError};
use std::fmt::Write as _;

/// A signal of a [`CellNetlist`].
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum Signal {
    /// A constant.
    Const(bool),
    /// Primary input `i`.
    Input(u32),
    /// The output of instance `i`.
    Cell(u32),
}

/// A combinational network of library cells.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CellNetlist {
    num_inputs: u32,
    cells: Vec<CellId>,
    fanin_start: Vec<u32>,
    fanins: Vec<Signal>,
    outputs: Vec<Signal>,
}

/// Why a [`CellNetlist`] cannot be written.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum NetlistError {
    /// An output must be a constant, an input or a duplicate of another
    /// output, and the library has no buffer or constant cell to drive it.
    #[error("output {0} needs a {1} cell, which the library lacks")]
    MissingCell(usize, &'static str),
    /// A cell has an input count different from its fanins (a netlist
    /// built for another library).
    #[error("instance {0} does not fit its cell")]
    Shape(usize),
}

impl CellNetlist {
    /// An empty network with `num_inputs` primary inputs.
    #[must_use]
    pub fn new(num_inputs: u32) -> Self {
        Self {
            num_inputs,
            fanin_start: vec![0],
            ..Self::default()
        }
    }

    /// Adds an instance of `cell` driven by `fanins` (in pin order) and
    /// returns its output. `None` if a fanin is an input or instance that
    /// does not exist yet (instances must be added after their fanins).
    pub fn add_cell(&mut self, cell: CellId, fanins: &[Signal]) -> Option<Signal> {
        let n = self.cells.len() as u32;
        let ok = fanins.iter().all(|s| match *s {
            Signal::Const(_) => true,
            Signal::Input(i) => i < self.num_inputs,
            Signal::Cell(c) => c < n,
        });
        if !ok {
            return None;
        }
        self.cells.push(cell);
        self.fanins.extend_from_slice(fanins);
        self.fanin_start.push(self.fanins.len() as u32);
        Some(Signal::Cell(n))
    }

    /// Adds a primary output; `false` (and nothing added) if `s` does not
    /// exist.
    pub fn add_output(&mut self, s: Signal) -> bool {
        let ok = match s {
            Signal::Const(_) => true,
            Signal::Input(i) => i < self.num_inputs,
            Signal::Cell(c) => (c as usize) < self.cells.len(),
        };
        if ok {
            self.outputs.push(s);
        }
        ok
    }

    /// Number of primary inputs.
    #[must_use]
    pub fn num_inputs(&self) -> usize {
        self.num_inputs as usize
    }

    /// Number of instances.
    #[must_use]
    pub fn num_cells(&self) -> usize {
        self.cells.len()
    }

    /// The cell of instance `i`.
    #[must_use]
    pub fn cell(&self, i: usize) -> CellId {
        self.cells[i]
    }

    /// The fanins of instance `i`, in pin order.
    #[must_use]
    pub fn fanins(&self, i: usize) -> &[Signal] {
        &self.fanins[self.fanin_start[i] as usize..self.fanin_start[i + 1] as usize]
    }

    /// The primary outputs.
    #[must_use]
    pub fn outputs(&self) -> &[Signal] {
        &self.outputs
    }

    /// Total cell area. `O(cells)`.
    #[must_use]
    pub fn area(&self, lib: &Library) -> f64 {
        self.cells.iter().map(|&c| lib.cell(c).area).sum()
    }

    /// Arrival time of every instance output under the load-independent
    /// model (inputs and constants arrive at 0; an instance's output
    /// arrives at the maximum over its pins of the fanin's arrival plus
    /// [`super::Pin::delay`]). `O(cells + fanins)`.
    #[must_use]
    pub fn arrivals(&self, lib: &Library) -> Vec<f64> {
        let mut arr = vec![0.0f64; self.cells.len()];
        for i in 0..self.cells.len() {
            let c = lib.cell(self.cells[i]);
            let mut a = 0.0f64;
            for (p, s) in c.pins.iter().zip(self.fanins(i)) {
                let t = match *s {
                    Signal::Cell(j) => arr[j as usize],
                    _ => 0.0,
                };
                a = a.max(t + p.delay());
            }
            arr[i] = a;
        }
        arr
    }

    /// The circuit delay: the latest output arrival ([`Self::arrivals`]).
    #[must_use]
    pub fn delay(&self, lib: &Library) -> f64 {
        let arr = self.arrivals(lib);
        self.outputs
            .iter()
            .map(|s| match *s {
                Signal::Cell(j) => arr[j as usize],
                _ => 0.0,
            })
            .fold(0.0, f64::max)
    }

    /// Instance counts per cell, by cell id.
    #[must_use]
    pub fn cell_counts(&self, lib: &Library) -> Vec<usize> {
        let mut n = vec![0usize; lib.len()];
        for &c in &self.cells {
            n[c.index()] += 1;
        }
        n
    }

    /// The network as an AIG: inputs and outputs in order, each instance
    /// built from its cell's expression. With `names`, inputs and outputs
    /// are named `pi<i>` and `po<i>`.
    ///
    /// Complexity: `O(Σ expression sizes)` AIG operations.
    ///
    /// # Errors
    /// [`NetlistError::Shape`] if an instance's fanin count differs from
    /// its cell's input count.
    pub fn to_aig(&self, lib: &Library) -> Result<Aig, NetlistError> {
        let mut aig = Aig::new();
        let ins: Vec<AigLit> = (0..self.num_inputs)
            .map(|i| aig.add_named_input(&format!("pi{i}")))
            .collect();
        let mut vals: Vec<AigLit> = Vec::with_capacity(self.cells.len());
        let mut buf: Vec<AigLit> = Vec::new();
        let lit = |s: Signal, vals: &[AigLit]| match s {
            Signal::Const(v) => {
                if v {
                    AigLit::TRUE
                } else {
                    AigLit::FALSE
                }
            }
            Signal::Input(i) => ins[i as usize],
            Signal::Cell(j) => vals[j as usize],
        };
        for i in 0..self.cells.len() {
            let c = lib.cell(self.cells[i]);
            if c.pins.len() != self.fanins(i).len() {
                return Err(NetlistError::Shape(i));
            }
            buf.clear();
            buf.extend(self.fanins(i).iter().map(|&s| lit(s, &vals)));
            let v = c.expr.build(&mut aig, &buf);
            vals.push(v);
        }
        for (i, &s) in self.outputs.iter().enumerate() {
            let l = lit(s, &vals);
            aig.add_named_output(&format!("po{i}"), l);
        }
        Ok(aig)
    }

    /// Writes the network as a mapped BLIF model: inputs `pi<i>`, outputs
    /// `po<i>`, one `.gate <cell> <pin>=<net> ... <out>=<net>` per
    /// instance. An output that is a constant, an input or a signal that
    /// already drives an earlier output gets a constant or buffer cell of
    /// its own; the second value is the number of cells added that way
    /// (their area is not in [`Self::area`]).
    ///
    /// Complexity: `O(cells + fanins)`.
    ///
    /// # Errors
    /// [`NetlistError::MissingCell`] if such an output needs a buffer or
    /// constant cell the library lacks; [`NetlistError::Shape`] for an
    /// instance that does not fit its cell.
    pub fn to_blif(&self, lib: &Library, model: &str) -> Result<(String, usize), NetlistError> {
        // The net of each instance: the first output it drives, else n<i>.
        let mut net: Vec<String> = (0..self.cells.len()).map(|i| format!("n{i}")).collect();
        let mut named = vec![false; self.cells.len()];
        let mut extra: Vec<(usize, Signal)> = Vec::new();
        for (o, &s) in self.outputs.iter().enumerate() {
            match s {
                Signal::Cell(j) if !named[j as usize] => {
                    named[j as usize] = true;
                    net[j as usize] = format!("po{o}");
                }
                _ => extra.push((o, s)),
            }
        }
        let mut out = String::new();
        let _ = writeln!(out, ".model {model}");
        let _ = write!(out, ".inputs");
        for i in 0..self.num_inputs {
            let _ = write!(out, " pi{i}");
        }
        let _ = write!(out, "\n.outputs");
        for o in 0..self.outputs.len() {
            let _ = write!(out, " po{o}");
        }
        out.push('\n');
        let name = |s: Signal, net: &[String]| match s {
            Signal::Input(i) => format!("pi{i}"),
            Signal::Cell(j) => net[j as usize].clone(),
            Signal::Const(_) => String::new(),
        };
        let gate = |out: &mut String, cell: CellId, ins: &[String], y: &str| {
            let c = lib.cell(cell);
            let _ = write!(out, ".gate {}", c.name);
            for (p, n) in c.pins.iter().zip(ins) {
                let _ = write!(out, " {}={n}", p.name);
            }
            let _ = writeln!(out, " {}={y}", c.output);
        };
        // Constant fanins of instances get one constant cell each value.
        let mut const_net = [None::<String>, None::<String>];
        let mut added = 0usize;
        for i in 0..self.cells.len() {
            let c = lib.cell(self.cells[i]);
            if c.pins.len() != self.fanins(i).len() {
                return Err(NetlistError::Shape(i));
            }
            let mut ins = Vec::with_capacity(c.pins.len());
            for &s in self.fanins(i) {
                if let Signal::Const(v) = s {
                    let slot = &mut const_net[usize::from(v)];
                    if slot.is_none() {
                        let cid = if v { lib.const1() } else { lib.const0() };
                        let cid = cid.ok_or(NetlistError::MissingCell(i, "constant"))?;
                        let nm = format!("const{}", u8::from(v));
                        gate(&mut out, cid, &[], &nm);
                        added += 1;
                        *slot = Some(nm);
                    }
                    ins.push(slot.clone().unwrap_or_default());
                } else {
                    ins.push(name(s, &net));
                }
            }
            gate(&mut out, self.cells[i], &ins, &net[i]);
        }
        for (o, s) in extra {
            let y = format!("po{o}");
            if let Signal::Const(v) = s {
                let cid = if v { lib.const1() } else { lib.const0() };
                let cid = cid.ok_or(NetlistError::MissingCell(o, "constant"))?;
                gate(&mut out, cid, &[], &y);
            } else {
                let b = lib.buffer().ok_or(NetlistError::MissingCell(o, "buffer"))?;
                gate(&mut out, b, &[name(s, &net)], &y);
            }
            added += 1;
        }
        out.push_str(".end\n");
        Ok((out, added))
    }

    /// Exports the network to a generic netlist: one leaf cell per used
    /// library cell (input pins, then the output pin), a top module
    /// `module` with ports `pi<i>`/`po<i>`, one net per signal and one
    /// instance per cell. Constant signals are driven by the library's
    /// constant cells (one instance per value); an output that is an input
    /// or repeats a signal is connected to that net (the port shares it).
    ///
    /// # Errors
    /// [`IrError`] from the netlist builder; [`IrError::Unsupported`] if a
    /// constant is needed and the library has no constant cell.
    pub fn to_netlist(&self, lib: &Library, module: &str) -> Result<(Netlist, ModuleId), IrError> {
        let mut nl = Netlist::new();
        let mut leaf = vec![None; lib.len()];
        let mut want = vec![false; lib.len()];
        for &c in &self.cells {
            want[c.index()] = true;
        }
        let uses_const = |v: bool| {
            self.outputs.contains(&Signal::Const(v)) || self.fanins.contains(&Signal::Const(v))
        };
        let consts = [uses_const(false), uses_const(true)];
        for (v, &needed) in consts.iter().enumerate() {
            if needed {
                let c = if v == 1 { lib.const1() } else { lib.const0() };
                let c = c.ok_or_else(|| IrError::Unsupported {
                    format: "cell netlist",
                    message: "a constant signal without a constant cell".into(),
                })?;
                want[c.index()] = true;
            }
        }
        for (id, c) in lib.cells().iter_enumerated() {
            if want[id.index()] {
                let mut pins: Vec<(&str, PortDir)> = c
                    .pins
                    .iter()
                    .map(|p| (p.name.as_str(), PortDir::Input))
                    .collect();
                pins.push((c.output.as_str(), PortDir::Output));
                leaf[id.index()] = Some(nl.add_leaf_cell(&c.name, &pins, false)?);
            }
        }
        let m = nl.add_module(module)?;
        nl.set_top(m);
        let ins: Vec<_> = (0..self.num_inputs)
            .map(|i| {
                let n = nl.add_net(m, &format!("pi{i}"));
                nl.add_port(m, &format!("pi{i}"), PortDir::Input, n);
                n
            })
            .collect();
        let mut const_net = [None, None];
        for (v, &needed) in consts.iter().enumerate() {
            if needed {
                let c = if v == 1 { lib.const1() } else { lib.const0() };
                if let Some(c) = c
                    && let Some(l) = leaf[c.index()]
                {
                    let n = nl.add_net(m, &format!("const{v}"));
                    let out = lib.cell(c).output.clone();
                    nl.add_instance(
                        m,
                        &format!("tie{v}"),
                        eda_ir::netlist::CellRef::Leaf(l),
                        &[(&out, n)],
                    );
                    const_net[v] = Some(n);
                }
            }
        }
        let mut nets = Vec::with_capacity(self.cells.len());
        for i in 0..self.cells.len() {
            nets.push(nl.add_net(m, &format!("n{i}")));
        }
        let net_of = |s: Signal| match s {
            Signal::Const(v) => const_net[usize::from(v)],
            Signal::Input(i) => Some(ins[i as usize]),
            Signal::Cell(j) => Some(nets[j as usize]),
        };
        for i in 0..self.cells.len() {
            let c = lib.cell(self.cells[i]);
            let Some(l) = leaf[self.cells[i].index()] else {
                continue;
            };
            let mut conns: Vec<(&str, eda_ir::netlist::NetId)> = Vec::new();
            for (p, &s) in c.pins.iter().zip(self.fanins(i)) {
                if let Some(n) = net_of(s) {
                    conns.push((p.name.as_str(), n));
                }
            }
            conns.push((c.output.as_str(), nets[i]));
            nl.add_instance(
                m,
                &format!("g{i}"),
                eda_ir::netlist::CellRef::Leaf(l),
                &conns,
            );
        }
        for (o, &s) in self.outputs.iter().enumerate() {
            if let Some(n) = net_of(s) {
                nl.add_port(m, &format!("po{o}"), PortDir::Output, n);
            }
        }
        Ok((nl, m))
    }
}

/// Reads back a BLIF written by [`CellNetlist::to_blif`] (used in tests and
/// examples to cross-check); `None` if the text is not such a BLIF.
/// Constant cells (no inputs) are read as [`Signal::Const`], so a network
/// whose only added cells are constants reads back unchanged.
///
/// Complexity: `O(n)` for `n` bytes plus a name lookup per pin.
#[must_use]
pub fn read_mapped_blif(text: &str, lib: &Library) -> Option<CellNetlist> {
    let mut num_inputs = 0u32;
    let mut outputs: Vec<String> = Vec::new();
    let mut nl = CellNetlist::new(0);
    let mut nets: eda_core::hash::FxHashMap<String, Signal> = eda_core::hash::FxHashMap::default();
    for line in text.lines() {
        let mut w = line.split_whitespace();
        match w.next() {
            Some(".inputs") => {
                for n in w {
                    nets.insert(n.to_string(), Signal::Input(num_inputs));
                    num_inputs += 1;
                }
                nl = CellNetlist::new(num_inputs);
            }
            Some(".outputs") => outputs = w.map(str::to_string).collect(),
            Some(".gate") => {
                let cid = lib.cell_by_name(w.next()?)?;
                let c = lib.cell(cid);
                let conns: Vec<(&str, &str)> = w.filter_map(|x| x.split_once('=')).collect();
                let mut ins = Vec::with_capacity(c.pins.len());
                for p in &c.pins {
                    let (_, n) = conns.iter().find(|(q, _)| *q == p.name)?;
                    ins.push(*nets.get(*n)?);
                }
                let (_, y) = conns.iter().find(|(q, _)| *q == c.output)?;
                // Constant cells become constant signals, as written.
                let s = if c.pins.is_empty() {
                    Signal::Const(c.truth != 0)
                } else {
                    nl.add_cell(cid, &ins)?
                };
                nets.insert((*y).to_string(), s);
            }
            _ => {}
        }
    }
    for o in &outputs {
        let s = *nets.get(o)?;
        nl.add_output(s);
    }
    Some(nl)
}
