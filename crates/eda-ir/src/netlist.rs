//! Hierarchical cell netlist IR.
//!
//! A [`Netlist`] holds *leaf cells* (library cell interfaces: pin names and
//! directions; their functions come from Liberty in `eda-liberty`) and
//! *modules* (ports, nets, instances). Instance pin connections of a module
//! are stored struct-of-arrays in two flat vectors (`conn_pin`, `conn_net`)
//! addressed by a per-instance range, so a module with `p` connections uses
//! `O(p)` memory and no per-instance allocation.
//!
//! The generic gate library ([`GENERIC_CELLS`]) gives a technology-neutral
//! bridge to and from [`Aig`]: [`Netlist::from_aig`] and
//! [`Netlist::to_aig`].

use crate::aig::{Aig, LatchInit};
use crate::error::IrError;
use crate::lit::{AigLit, AigNode};
use eda_core::hash::FxHashMap;
use eda_core::{Diagnostic, IndexVec, Interner, Symbol};

eda_core::define_index! {
    /// A module.
    pub struct ModuleId;
}
eda_core::define_index! {
    /// A leaf (library) cell.
    pub struct LeafId;
}
eda_core::define_index! {
    /// A net inside a module.
    pub struct NetId;
}
eda_core::define_index! {
    /// An instance inside a module.
    pub struct InstId;
}
eda_core::define_index! {
    /// A port of a module.
    pub struct PortId;
}

/// Pin / port direction.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum PortDir {
    /// Input.
    Input,
    /// Output.
    Output,
    /// Bidirectional.
    Inout,
}

/// A port of a module.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub struct Port {
    /// Port name.
    pub name: Symbol,
    /// Direction.
    pub dir: PortDir,
    /// The internal net the port connects to.
    pub net: NetId,
}

/// What an instance instantiates.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum CellRef {
    /// A module of the same netlist (hierarchy).
    Module(ModuleId),
    /// A leaf (library) cell.
    Leaf(LeafId),
}

/// Interface of a library cell.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LeafCell {
    /// Cell name.
    pub name: Symbol,
    /// Pins in declaration order.
    pub pins: Vec<(Symbol, PortDir)>,
    /// `true` for sequential cells (flip-flops, latches).
    pub sequential: bool,
}

/// An instance of a cell or module.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct Instance {
    /// Instance name.
    pub name: Symbol,
    /// Instantiated cell.
    pub cell: CellRef,
    conn_start: u32,
    conn_len: u32,
}

/// A module: ports, nets and instances.
#[derive(Clone, Debug)]
pub struct Module {
    /// Module name.
    pub name: Symbol,
    ports: IndexVec<PortId, Port>,
    nets: IndexVec<NetId, Symbol>,
    insts: IndexVec<InstId, Instance>,
    conn_pin: Vec<Symbol>,
    conn_net: Vec<NetId>,
}

impl Module {
    /// Ports.
    #[must_use]
    pub fn ports(&self) -> &[Port] {
        self.ports.as_slice()
    }

    /// Number of nets.
    #[must_use]
    pub fn num_nets(&self) -> usize {
        self.nets.len()
    }

    /// Name of a net.
    #[must_use]
    pub fn net_name(&self, n: NetId) -> Symbol {
        self.nets[n]
    }

    /// Instances.
    #[must_use]
    pub fn instances(&self) -> &[Instance] {
        self.insts.as_slice()
    }

    /// `(pin, net)` connections of an instance.
    #[must_use]
    pub fn connections(&self, i: InstId) -> impl ExactSizeIterator<Item = (Symbol, NetId)> + '_ {
        let inst = &self.insts[i];
        let r = inst.conn_start as usize..(inst.conn_start + inst.conn_len) as usize;
        self.conn_pin[r.clone()]
            .iter()
            .copied()
            .zip(self.conn_net[r].iter().copied())
    }

    /// Net connected to pin `pin` of instance `i`.
    #[must_use]
    pub fn pin_net(&self, i: InstId, pin: Symbol) -> Option<NetId> {
        self.connections(i).find(|&(p, _)| p == pin).map(|(_, n)| n)
    }
}

/// Generic gate library used by the AIG bridge:
/// `(name, inputs, output, sequential)`.
pub const GENERIC_CELLS: &[(&str, &[&str], &str, bool)] = &[
    ("TIELO", &[], "Y", false),
    ("TIEHI", &[], "Y", false),
    ("BUF", &["A"], "Y", false),
    ("INV", &["A"], "Y", false),
    ("AND2", &["A", "B"], "Y", false),
    ("NAND2", &["A", "B"], "Y", false),
    ("OR2", &["A", "B"], "Y", false),
    ("NOR2", &["A", "B"], "Y", false),
    ("XOR2", &["A", "B"], "Y", false),
    ("XNOR2", &["A", "B"], "Y", false),
    ("MUX2", &["S", "A", "B"], "Y", false),
    ("DFF", &["D"], "Q", true),
    ("DFF1", &["D"], "Q", true),
];

/// A design: leaf cells and modules.
#[derive(Clone, Debug, Default)]
pub struct Netlist {
    names: Interner,
    leaves: IndexVec<LeafId, LeafCell>,
    modules: IndexVec<ModuleId, Module>,
    leaf_by_name: FxHashMap<Symbol, LeafId>,
    module_by_name: FxHashMap<Symbol, ModuleId>,
    top: Option<ModuleId>,
}

fn nerr(m: impl Into<String>) -> IrError {
    IrError::Invariant(m.into())
}

impl Netlist {
    /// Creates an empty netlist.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Interns a name.
    pub fn intern(&mut self, s: &str) -> Symbol {
        self.names.intern(s)
    }

    /// Resolves a name.
    #[must_use]
    pub fn name(&self, s: Symbol) -> &str {
        self.names.resolve(s)
    }

    /// Adds a library cell interface.
    ///
    /// # Errors
    /// [`IrError::Invariant`] if a cell of that name exists.
    pub fn add_leaf_cell(
        &mut self,
        name: &str,
        pins: &[(&str, PortDir)],
        sequential: bool,
    ) -> Result<LeafId, IrError> {
        let sym = self.names.intern(name);
        if self.leaf_by_name.contains_key(&sym) {
            return Err(nerr(format!("leaf cell `{name}` already defined")));
        }
        let pins = pins
            .iter()
            .map(|&(p, d)| (self.names.intern(p), d))
            .collect();
        let id = self.leaves.push(LeafCell {
            name: sym,
            pins,
            sequential,
        });
        self.leaf_by_name.insert(sym, id);
        Ok(id)
    }

    /// Adds the [`GENERIC_CELLS`] library (idempotent).
    pub fn add_generic_library(&mut self) {
        for &(name, ins, out, seq) in GENERIC_CELLS {
            if self.leaf(name).is_none() {
                let mut pins: Vec<(&str, PortDir)> =
                    ins.iter().map(|&p| (p, PortDir::Input)).collect();
                pins.push((out, PortDir::Output));
                let _ = self.add_leaf_cell(name, &pins, seq);
            }
        }
    }

    /// Looks up a leaf cell by name.
    #[must_use]
    pub fn leaf(&self, name: &str) -> Option<LeafId> {
        self.names
            .get(name)
            .and_then(|s| self.leaf_by_name.get(&s).copied())
    }

    /// Leaf cell interface.
    #[must_use]
    pub fn leaf_cell(&self, id: LeafId) -> &LeafCell {
        &self.leaves[id]
    }

    /// Adds an empty module.
    ///
    /// # Errors
    /// [`IrError::Invariant`] if a module of that name exists.
    pub fn add_module(&mut self, name: &str) -> Result<ModuleId, IrError> {
        let sym = self.names.intern(name);
        if self.module_by_name.contains_key(&sym) {
            return Err(nerr(format!("module `{name}` already defined")));
        }
        let id = self.modules.push(Module {
            name: sym,
            ports: IndexVec::new(),
            nets: IndexVec::new(),
            insts: IndexVec::new(),
            conn_pin: Vec::new(),
            conn_net: Vec::new(),
        });
        self.module_by_name.insert(sym, id);
        Ok(id)
    }

    /// Looks up a module by name.
    #[must_use]
    pub fn module_by_name(&self, name: &str) -> Option<ModuleId> {
        self.names
            .get(name)
            .and_then(|s| self.module_by_name.get(&s).copied())
    }

    /// Module `m`.
    #[must_use]
    pub fn module(&self, m: ModuleId) -> &Module {
        &self.modules[m]
    }

    /// Number of modules.
    #[must_use]
    pub fn num_modules(&self) -> usize {
        self.modules.len()
    }

    /// Sets the top module.
    pub fn set_top(&mut self, m: ModuleId) {
        self.top = Some(m);
    }

    /// The top module.
    #[must_use]
    pub fn top(&self) -> Option<ModuleId> {
        self.top
    }

    /// Adds a net to module `m`.
    pub fn add_net(&mut self, m: ModuleId, name: &str) -> NetId {
        let sym = self.names.intern(name);
        self.modules[m].nets.push(sym)
    }

    /// Adds a port to module `m`, connected to `net`.
    pub fn add_port(&mut self, m: ModuleId, name: &str, dir: PortDir, net: NetId) -> PortId {
        let sym = self.names.intern(name);
        self.modules[m].ports.push(Port {
            name: sym,
            dir,
            net,
        })
    }

    /// Adds an instance with `(pin, net)` connections.
    pub fn add_instance(
        &mut self,
        m: ModuleId,
        name: &str,
        cell: CellRef,
        conns: &[(&str, NetId)],
    ) -> InstId {
        let sym = self.names.intern(name);
        let pins: Vec<Symbol> = conns.iter().map(|&(p, _)| self.names.intern(p)).collect();
        let module = &mut self.modules[m];
        let start = eda_core::index::len_u32(module.conn_pin.len(), "netlist connections");
        module.conn_pin.extend(pins);
        module.conn_net.extend(conns.iter().map(|&(_, n)| n));
        module.insts.push(Instance {
            name: sym,
            cell,
            conn_start: start,
            conn_len: conns.len() as u32,
        })
    }

    fn cell_pins(&self, cell: CellRef) -> Vec<(Symbol, PortDir)> {
        match cell {
            CellRef::Leaf(l) => self.leaves[l].pins.clone(),
            CellRef::Module(m) => self.modules[m]
                .ports
                .iter()
                .map(|p| (p.name, p.dir))
                .collect(),
        }
    }

    /// Checks the design and returns diagnostics: unknown or repeated pins,
    /// multiply-driven nets (errors), undriven loads and floating
    /// instance pins (warnings), and recursive hierarchy (error).
    #[must_use]
    pub fn validate(&self) -> Vec<Diagnostic> {
        let mut out = Vec::new();
        // Hierarchy cycles (iterative DFS with colours).
        let mut color = vec![0u8; self.modules.len()];
        for root in self.modules.indices() {
            if color[root.index()] != 0 {
                continue;
            }
            let mut stack = vec![(root, false)];
            while let Some((m, done)) = stack.pop() {
                if done {
                    color[m.index()] = 2;
                    continue;
                }
                if color[m.index()] != 0 {
                    continue;
                }
                color[m.index()] = 1;
                stack.push((m, true));
                for inst in &self.modules[m].insts {
                    if let CellRef::Module(c) = inst.cell {
                        if color[c.index()] == 1 {
                            out.push(Diagnostic::error(format!(
                                "recursive instantiation of module `{}`",
                                self.name(self.modules[c].name)
                            )));
                        } else if color[c.index()] == 0 {
                            stack.push((c, false));
                        }
                    }
                }
            }
        }
        for (_, module) in self.modules.iter_enumerated() {
            let mname = self.name(module.name);
            let mut drivers = vec![0u32; module.nets.len()];
            let mut loads = vec![0u32; module.nets.len()];
            for p in &module.ports {
                match p.dir {
                    PortDir::Input => drivers[p.net.index()] += 1,
                    PortDir::Output => loads[p.net.index()] += 1,
                    PortDir::Inout => {}
                }
            }
            for (iid, inst) in module.insts.iter_enumerated() {
                let iname = self.name(inst.name);
                let pins = self.cell_pins(inst.cell);
                let mut seen = Vec::new();
                for (pin, net) in module.connections(iid) {
                    if seen.contains(&pin) {
                        out.push(Diagnostic::error(format!(
                            "{mname}/{iname}: pin `{}` connected twice",
                            self.name(pin)
                        )));
                    }
                    seen.push(pin);
                    match pins.iter().find(|(p, _)| *p == pin) {
                        None => out.push(Diagnostic::error(format!(
                            "{mname}/{iname}: cell has no pin `{}`",
                            self.name(pin)
                        ))),
                        Some((_, PortDir::Output)) => drivers[net.index()] += 1,
                        Some((_, PortDir::Input)) => loads[net.index()] += 1,
                        Some((_, PortDir::Inout)) => {}
                    }
                }
                for (p, _) in &pins {
                    if !seen.contains(p) {
                        out.push(Diagnostic::warning(format!(
                            "{mname}/{iname}: pin `{}` is unconnected",
                            self.name(*p)
                        )));
                    }
                }
            }
            for (n, &d) in drivers.iter().enumerate() {
                let net = self.name(module.nets[NetId::from_raw(n as u32)]);
                if d > 1 {
                    out.push(Diagnostic::error(format!(
                        "{mname}: net `{net}` has {d} drivers"
                    )));
                } else if d == 0 && loads[n] > 0 {
                    out.push(Diagnostic::warning(format!(
                        "{mname}: net `{net}` is undriven"
                    )));
                }
            }
        }
        out
    }

    /// Flattens the hierarchy below `top` into a new netlist with a single
    /// module containing only leaf instances. Instance and net names become
    /// hierarchical paths joined with `/`. Iterative (no recursion).
    ///
    /// # Errors
    /// [`IrError::Invariant`] on recursive hierarchy or a module port that
    /// is not connected by its parent instance.
    pub fn flatten(&self, top: ModuleId) -> Result<Self, IrError> {
        /// A module instance being expanded: its module, hierarchical
        /// prefix and the map from its local nets to flat nets.
        struct Ctx {
            module: ModuleId,
            prefix: String,
            net_map: Vec<NetId>,
        }
        if self
            .validate()
            .iter()
            .any(|d| d.message.contains("recursive"))
        {
            return Err(nerr("recursive hierarchy"));
        }
        let mut flat = Self::new();
        for leaf in &self.leaves {
            let pins: Vec<(&str, PortDir)> =
                leaf.pins.iter().map(|&(p, d)| (self.name(p), d)).collect();
            flat.add_leaf_cell(self.name(leaf.name), &pins, leaf.sequential)?;
        }
        let fm = flat.add_module(self.name(self.modules[top].name))?;
        flat.set_top(fm);
        let top_mod = &self.modules[top];
        let mut top_map = Vec::with_capacity(top_mod.nets.len());
        for &n in &top_mod.nets {
            top_map.push(flat.add_net(fm, self.name(n)));
        }
        for p in &top_mod.ports {
            flat.add_port(fm, self.name(p.name), p.dir, top_map[p.net.index()]);
        }
        let mut stack = vec![Ctx {
            module: top,
            prefix: String::new(),
            net_map: top_map,
        }];
        while let Some(ctx) = stack.pop() {
            let module = &self.modules[ctx.module];
            for (iid, inst) in module.insts.iter_enumerated() {
                let path = format!("{}{}", ctx.prefix, self.name(inst.name));
                match inst.cell {
                    CellRef::Leaf(l) => {
                        let conns: Vec<(&str, NetId)> = module
                            .connections(iid)
                            .map(|(p, n)| (self.name(p), ctx.net_map[n.index()]))
                            .collect();
                        let fl = flat
                            .leaf(self.name(self.leaves[l].name))
                            .map_or(CellRef::Leaf(l), CellRef::Leaf);
                        flat.add_instance(fm, &path, fl, &conns);
                    }
                    CellRef::Module(c) => {
                        let child = &self.modules[c];
                        let mut map = vec![NetId::INVALID; child.nets.len()];
                        for port in &child.ports {
                            let Some(outer) = module.pin_net(iid, port.name) else {
                                return Err(nerr(format!(
                                    "{path}: port `{}` is not connected",
                                    self.name(port.name)
                                )));
                            };
                            map[port.net.index()] = ctx.net_map[outer.index()];
                        }
                        for (n, slot) in map.iter_mut().enumerate() {
                            if !slot.is_valid() {
                                let nm = format!(
                                    "{path}/{}",
                                    self.name(child.nets[NetId::from_raw(n as u32)])
                                );
                                *slot = flat.add_net(fm, &nm);
                            }
                        }
                        stack.push(Ctx {
                            module: c,
                            prefix: format!("{path}/"),
                            net_map: map,
                        });
                    }
                }
            }
        }
        Ok(flat)
    }

    /// Builds a flat netlist of [`GENERIC_CELLS`] from an AIG: one `AND2`
    /// per AND node, `INV` per complemented use, `DFF`/`DFF1` per latch,
    /// `TIELO`/`TIEHI` for constants. Latch enables/resets must be lowered.
    ///
    /// # Errors
    /// [`IrError::Unsupported`] for latches with enable/reset or X init.
    pub fn from_aig(aig: &Aig, module_name: &str) -> Result<Self, IrError> {
        for l in aig.latches() {
            if l.enable.is_some() || l.reset.is_some() || l.init == LatchInit::X {
                return Err(IrError::Unsupported {
                    format: "generic netlist",
                    message: "latch with enable/reset or X init".into(),
                });
            }
        }
        let mut nl = Self::new();
        nl.add_generic_library();
        let m = nl.add_module(module_name)?;
        nl.set_top(m);
        let leaf = |nl: &Self, n: &str| {
            nl.leaf(n)
                .map_or(CellRef::Leaf(LeafId::INVALID), CellRef::Leaf)
        };
        let mut pos: FxHashMap<AigNode, NetId> = FxHashMap::default();
        let mut neg: FxHashMap<AigNode, NetId> = FxHashMap::default();
        let n0 = nl.add_net(m, "const0");
        let c = leaf(&nl, "TIELO");
        nl.add_instance(m, "tie0", c, &[("Y", n0)]);
        pos.insert(AigNode::CONST0, n0);
        for (i, &n) in aig.inputs().iter().enumerate() {
            let name = aig
                .node_name(n)
                .map_or_else(|| format!("pi{i}"), str::to_string);
            let net = nl.add_net(m, &name);
            nl.add_port(m, &name, PortDir::Input, net);
            pos.insert(n, net);
        }
        for (i, l) in aig.latches().iter().enumerate() {
            let name = aig
                .node_name(l.node)
                .map_or_else(|| format!("q{i}"), str::to_string);
            pos.insert(l.node, nl.add_net(m, &name));
        }
        for n in aig.dfs_from_sinks(false) {
            let net = nl.add_net(m, &format!("n{}", n.raw()));
            pos.insert(n, net);
        }
        let mut lit_net = |nl: &mut Self, l: AigLit| -> NetId {
            let p = pos[&l.node()];
            if !l.is_compl() {
                return p;
            }
            if let Some(&q) = neg.get(&l.node()) {
                return q;
            }
            let q = nl.add_net(m, &format!("n{}_n", l.node().raw()));
            let c = leaf(nl, "INV");
            nl.add_instance(
                m,
                &format!("inv{}", l.node().raw()),
                c,
                &[("A", p), ("Y", q)],
            );
            neg.insert(l.node(), q);
            q
        };
        for n in aig.dfs_from_sinks(false) {
            let a = lit_net(&mut nl, aig.fanin0(n));
            let b = lit_net(&mut nl, aig.fanin1(n));
            let y = pos[&n];
            let c = leaf(&nl, "AND2");
            nl.add_instance(
                m,
                &format!("and{}", n.raw()),
                c,
                &[("A", a), ("B", b), ("Y", y)],
            );
        }
        for (i, l) in aig.latches().iter().enumerate() {
            let d = lit_net(&mut nl, l.next);
            let q = pos[&l.node];
            let cell = if l.init == LatchInit::One {
                "DFF1"
            } else {
                "DFF"
            };
            let c = leaf(&nl, cell);
            nl.add_instance(m, &format!("ff{i}"), c, &[("D", d), ("Q", q)]);
        }
        for (i, &o) in aig.outputs().iter().enumerate() {
            let name = aig
                .output_name(crate::aig::OutputId::from_raw(i as u32))
                .map_or_else(|| format!("po{i}"), str::to_string);
            let src = lit_net(&mut nl, o);
            let net = nl.add_net(m, &name);
            let c = leaf(&nl, "BUF");
            nl.add_instance(m, &format!("obuf{i}"), c, &[("A", src), ("Y", net)]);
            nl.add_port(m, &name, PortDir::Output, net);
        }
        Ok(nl)
    }

    /// Converts a flat module of [`GENERIC_CELLS`] into an AIG. Input ports
    /// become inputs (in port order), output ports outputs, `DFF`/`DFF1`
    /// latches (init 0/1).
    ///
    /// # Errors
    /// [`IrError::Unsupported`] for hierarchy or non-generic cells,
    /// [`IrError::Invariant`] for undriven nets or combinational cycles.
    pub fn to_aig(&self, m: ModuleId) -> Result<Aig, IrError> {
        let module = &self.modules[m];
        let mut aig = Aig::new();
        let mut val: Vec<Option<AigLit>> = vec![None; module.nets.len()];
        let mut driver: Vec<Option<InstId>> = vec![None; module.nets.len()];
        let mut latches = Vec::new();
        for p in &module.ports {
            if p.dir == PortDir::Input {
                val[p.net.index()] = Some(aig.add_named_input(self.name(p.name)));
            }
        }
        for (iid, inst) in module.insts.iter_enumerated() {
            let CellRef::Leaf(l) = inst.cell else {
                return Err(IrError::Unsupported {
                    format: "generic netlist",
                    message: "hierarchy".into(),
                });
            };
            let cname = self.name(self.leaves[l].name);
            let out_pin = GENERIC_CELLS
                .iter()
                .find(|c| c.0 == cname)
                .map(|c| c.2)
                .ok_or_else(|| IrError::Unsupported {
                    format: "generic netlist",
                    message: format!("cell `{cname}`"),
                })?;
            let out_sym = self.names.get(out_pin).unwrap_or(Symbol::INVALID);
            let Some(onet) = module.pin_net(iid, out_sym) else {
                continue;
            };
            if cname.starts_with("DFF") {
                let init = if cname == "DFF1" {
                    LatchInit::One
                } else {
                    LatchInit::Zero
                };
                let (id, q) = aig.add_latch(init);
                aig.set_node_name(q.node(), self.name(module.nets[onet]));
                val[onet.index()] = Some(q);
                latches.push((id, iid));
            } else {
                if driver[onet.index()].is_some() {
                    return Err(nerr(format!(
                        "net `{}` has multiple drivers",
                        self.name(module.nets[onet])
                    )));
                }
                driver[onet.index()] = Some(iid);
            }
        }
        // Evaluate nets on demand (iterative DFS, cycle detection).
        let pin = |iid: InstId, p: &str| self.names.get(p).and_then(|s| module.pin_net(iid, s));
        let eval = |aig: &mut Aig,
                    val: &mut Vec<Option<AigLit>>,
                    root: NetId|
         -> Result<AigLit, IrError> {
            let mut stack = vec![(root, false)];
            let mut on_path = vec![false; module.nets.len()];
            while let Some((net, expanded)) = stack.pop() {
                if val[net.index()].is_some() {
                    continue;
                }
                let Some(iid) = driver[net.index()] else {
                    return Err(nerr(format!(
                        "net `{}` is undriven",
                        self.name(module.nets[net])
                    )));
                };
                let CellRef::Leaf(l) = module.insts[iid].cell else {
                    return Err(IrError::Unsupported {
                        format: "generic netlist",
                        message: "hierarchy".into(),
                    });
                };
                let cname = self.name(self.leaves[l].name);
                let ins: Vec<NetId> = ["S", "A", "B"].iter().filter_map(|p| pin(iid, p)).collect();
                if expanded {
                    let get = |p: &str| {
                        pin(iid, p)
                            .and_then(|n| val[n.index()])
                            .unwrap_or(AigLit::FALSE)
                    };
                    let (a, b, s) = (get("A"), get("B"), get("S"));
                    let r = match cname {
                        "TIELO" => AigLit::FALSE,
                        "TIEHI" => AigLit::TRUE,
                        "BUF" => a,
                        "INV" => !a,
                        "AND2" => aig.and(a, b),
                        "NAND2" => !aig.and(a, b),
                        "OR2" => aig.or(a, b),
                        "NOR2" => !aig.or(a, b),
                        "XOR2" => aig.xor(a, b),
                        "XNOR2" => aig.xnor(a, b),
                        "MUX2" => aig.mux(s, b, a),
                        other => {
                            return Err(IrError::Unsupported {
                                format: "generic netlist",
                                message: format!("cell `{other}`"),
                            });
                        }
                    };
                    val[net.index()] = Some(r);
                    on_path[net.index()] = false;
                    continue;
                }
                if on_path[net.index()] {
                    return Err(nerr("combinational cycle"));
                }
                on_path[net.index()] = true;
                stack.push((net, true));
                for i in ins {
                    if val[i.index()].is_none() {
                        if on_path[i.index()] {
                            return Err(nerr("combinational cycle"));
                        }
                        stack.push((i, false));
                    }
                }
            }
            val[root.index()].ok_or_else(|| nerr("evaluation failed"))
        };
        for (id, iid) in latches {
            let d = pin(iid, "D").ok_or_else(|| nerr("DFF without D"))?;
            let l = eval(&mut aig, &mut val, d)?;
            aig.set_latch_next(id, l);
        }
        for p in &module.ports {
            if p.dir == PortDir::Output {
                let l = eval(&mut aig, &mut val, p.net)?;
                aig.add_named_output(self.name(p.name), l);
            }
        }
        Ok(aig)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn aig_netlist_roundtrip() {
        let mut g = Aig::new();
        let a = g.add_word_input("a", 4);
        let b = g.add_word_input("b", 4);
        let (s, c) = g.kogge_stone_adder(&a, &b, AigLit::FALSE);
        g.add_word_output("s", &s);
        g.add_named_output("c", c);
        let (l, q) = g.add_latch(LatchInit::One);
        g.set_latch_next(l, !q);
        g.add_named_output("q", q);
        let nl = Netlist::from_aig(&g, "adder").unwrap();
        assert!(
            nl.validate()
                .iter()
                .all(|d| d.severity != eda_core::Severity::Error),
            "{:?}",
            nl.validate()
        );
        let h = nl.to_aig(nl.top().unwrap()).unwrap();
        assert_eq!(
            crate::sim::exhaustive(&g).unwrap(),
            crate::sim::exhaustive(&h).unwrap()
        );
    }

    #[test]
    fn flatten_hierarchy() {
        let mut nl = Netlist::new();
        nl.add_generic_library();
        // half adder module
        let ha = nl.add_module("ha").unwrap();
        let (x, y, s, c) = (
            nl.add_net(ha, "x"),
            nl.add_net(ha, "y"),
            nl.add_net(ha, "s"),
            nl.add_net(ha, "c"),
        );
        nl.add_port(ha, "x", PortDir::Input, x);
        nl.add_port(ha, "y", PortDir::Input, y);
        nl.add_port(ha, "s", PortDir::Output, s);
        nl.add_port(ha, "c", PortDir::Output, c);
        let xor = CellRef::Leaf(nl.leaf("XOR2").unwrap());
        let and = CellRef::Leaf(nl.leaf("AND2").unwrap());
        nl.add_instance(ha, "u_xor", xor, &[("A", x), ("B", y), ("Y", s)]);
        nl.add_instance(ha, "u_and", and, &[("A", x), ("B", y), ("Y", c)]);
        // top: two half adders in series
        let top = nl.add_module("top").unwrap();
        let ns: Vec<NetId> = ["a", "b", "k", "s1", "c1", "s2", "c2"]
            .iter()
            .map(|n| nl.add_net(top, n))
            .collect();
        nl.add_port(top, "a", PortDir::Input, ns[0]);
        nl.add_port(top, "b", PortDir::Input, ns[1]);
        nl.add_port(top, "k", PortDir::Input, ns[2]);
        nl.add_port(top, "s2", PortDir::Output, ns[5]);
        nl.add_port(top, "c1", PortDir::Output, ns[4]);
        nl.add_port(top, "c2", PortDir::Output, ns[6]);
        nl.add_instance(
            top,
            "h1",
            CellRef::Module(ha),
            &[("x", ns[0]), ("y", ns[1]), ("s", ns[3]), ("c", ns[4])],
        );
        nl.add_instance(
            top,
            "h2",
            CellRef::Module(ha),
            &[("x", ns[3]), ("y", ns[2]), ("s", ns[5]), ("c", ns[6])],
        );
        nl.set_top(top);
        assert!(
            nl.validate()
                .iter()
                .all(|d| d.severity != eda_core::Severity::Error)
        );
        let flat = nl.flatten(top).unwrap();
        let fm = flat.top().unwrap();
        assert_eq!(flat.module(fm).instances().len(), 4);
        assert!(
            flat.module(fm)
                .instances()
                .iter()
                .any(|i| flat.name(i.name) == "h2/u_xor")
        );
        let g = flat.to_aig(fm).unwrap();
        let tts = crate::sim::exhaustive(&g).unwrap();
        for m in 0..8usize {
            let (a, b, k) = (m & 1, (m >> 1) & 1, (m >> 2) & 1);
            assert_eq!(tts[0].bit(m), (a ^ b ^ k) == 1);
            assert_eq!(tts[1].bit(m), (a & b) == 1);
            assert_eq!(tts[2].bit(m), ((a ^ b) & k) == 1);
        }
    }

    #[test]
    fn validate_reports_problems() {
        let mut nl = Netlist::new();
        nl.add_generic_library();
        let m = nl.add_module("m").unwrap();
        let (a, y) = (nl.add_net(m, "a"), nl.add_net(m, "y"));
        let inv = CellRef::Leaf(nl.leaf("INV").unwrap());
        nl.add_instance(m, "u1", inv, &[("A", a), ("Y", y)]);
        nl.add_instance(m, "u2", inv, &[("A", a), ("Y", y), ("Z", a)]);
        let d = nl.validate();
        assert!(d.iter().any(|d| d.message.contains("2 drivers")));
        assert!(d.iter().any(|d| d.message.contains("no pin `Z`")));
        assert!(d.iter().any(|d| d.message.contains("undriven")));
        let r = nl.add_module("r").unwrap();
        nl.add_instance(r, "self", CellRef::Module(r), &[]);
        assert!(
            nl.validate()
                .iter()
                .any(|d| d.message.contains("recursive"))
        );
        assert!(nl.flatten(r).is_err());
    }
}
