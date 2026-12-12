//! Standard-cell mapping of AIGs with structural choices.
//!
//! The flow is that of ABC's `&nf` (`giaNf.c`, `Nf_ManPerformMapping`),
//! itself built on Mishchenko, Chatterjee, Brayton, Wang, Kam, Kravets,
//! *Technology mapping with Boolean matching, supergates and choices*
//! (2005) and the area recovery of Mishchenko, Chatterjee, Brayton,
//! *Improvements to technology mapping for LUT-based FPGAs* (FPGA 2006):
//!
//! 1. **Cuts** of every choice class are enumerated once with the shared
//!    priority-cut engine ([`crate::cuts`]), at most `C` per class of at
//!    most `K` leaves, ranked as in `Nf_CutCompareArea`: cuts whose
//!    function has no match last, then unit area flow, unit depth and
//!    size. Leaves the function ignores are dropped.
//! 2. **Both phases** of every class are mapped. For each cut, the table
//!    of the [`Matcher`] gives every gate variant implementing the cut
//!    function (positive phase) or its complement (negative phase); a
//!    variant reads each leaf in the phase it needs. A phase can also be
//!    an inverter on the other phase, charged with the inverter's area and
//!    delay. Primary inputs are available in the positive phase; their
//!    negative phase is an inverter.
//! 3. **Delay round**: every phase takes the variant with the earliest
//!    arrival (load-independent delays, [`super::Pin::delay`]); ties go to
//!    the smaller area flow.
//! 4. **Area-flow rounds**: every phase keeps its best-delay (D) and its
//!    best-area-flow (A) implementation. Required times come from the
//!    previous round's cover (the global required time is the delay of the
//!    delay round, relaxed by [`CellMapOptions::delay_relax`], or
//!    [`CellMapOptions::delay_target`]); when a variant is evaluated, each
//!    leaf contributes its A if that meets the node's required time through
//!    the variant and its D otherwise (`Nf_ManCutMatchOne`). The cover
//!    takes A where it meets the required time and D elsewhere, in one
//!    reverse topological sweep that also propagates required times and
//!    counts references; fanout estimates blend those references as in ABC
//!    (`Nf_ManSetMapRefs`).
//! 5. **Exact-area rounds**: in reverse topological order, each used phase
//!    is dereferenced and replaced by the variant with the smallest exact
//!    area of its maximum fanout-free cone (reference counting) that meets
//!    the required time (`Nf_ManComputeMappingEla`).
//!
//! The cover is turned into a [`CellNetlist`] (supergates expanded into
//! their cells). Area recovery only takes implementations that meet the
//! required times, so the cover keeps the delay of the delay round (the
//! property tests check it); with [`CellMapOptions::area_only`] there are
//! no required times (as ABC `amap`).
//!
//! All traversals are iterative; the per-node state is struct-of-arrays
//! indexed by the literal `2·node + phase`; the hot loops allocate nothing.
//! The result depends only on the graph, the library and the options.

use super::library::Library;
use super::matching::{Match, Matcher};
use super::netlist::{CellNetlist, NetlistError, Signal};
use crate::MapError;
use crate::cuts::{Cut, CutEngine, CutParams, CutRanking};
use crate::order::class_lit;
use eda_ir::tt::VAR_MASKS;
use eda_ir::{Aig, AigLit, AigNode};
use std::cmp::Ordering;

/// Why a mapping failed.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum CellError {
    /// The library cannot be used ([`super::LibraryError`]).
    #[error(transparent)]
    Library(#[from] super::LibraryError),
    /// The AIG has latches; the mapper maps combinational logic only.
    #[error("the AIG has latches; standard-cell mapping is combinational")]
    Sequential,
    /// No cut of the class has a match in either phase (only possible
    /// with a cut limit so small that the two-input cut is dropped).
    #[error("no match for the class of {0:?}")]
    Unmapped(AigNode),
    /// The mapped network could not be built or written.
    #[error(transparent)]
    Netlist(#[from] NetlistError),
}

/// Options of [`map_cells`].
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct CellMapOptions {
    /// Maximum cut size `K` (`2..=6`; ABC `&nf -K`, default 6).
    pub cut_size: usize,
    /// Cuts kept per class `C` (ABC `&nf -C`, default 16).
    pub cut_limit: usize,
    /// Area-flow rounds after the delay round (default 6; ABC `&nf -F 4`
    /// is three). More rounds keep reducing area at a small cost in time.
    pub flow_rounds: usize,
    /// Exact-area rounds (ABC `&nf -A`, default 2).
    pub exact_rounds: usize,
    /// Map for area only: no required times (as ABC `amap`).
    pub area_only: bool,
    /// Required time at the outputs; `None` = the delay of the delay
    /// round. A target below that delay is raised to it.
    pub delay_target: Option<f32>,
    /// Relaxes the required time by this fraction of the delay-optimal
    /// delay (ABC `&nf -R` / 100; default 0).
    pub delay_relax: f32,
}

impl Default for CellMapOptions {
    fn default() -> Self {
        Self {
            cut_size: 6,
            cut_limit: 16,
            flow_rounds: 6,
            exact_rounds: 2,
            area_only: false,
            delay_target: None,
            delay_relax: 0.0,
        }
    }
}

/// One mapping round.
#[derive(Clone, Debug, PartialEq)]
pub struct RoundStats {
    /// `"delay"`, `"flow"` or `"exact"`.
    pub kind: &'static str,
    /// Area of the cover after the round.
    pub area: f64,
    /// Delay of the cover after the round.
    pub delay: f64,
}

/// Statistics of a mapping.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct CellMapStats {
    /// Total cell area.
    pub area: f64,
    /// Circuit delay (load-independent).
    pub delay: f64,
    /// Number of cell instances.
    pub cells: usize,
    /// Inverters among them.
    pub inverters: usize,
    /// Classes mapped.
    pub classes: usize,
    /// Cuts stored.
    pub cuts: usize,
    /// Every round, in order.
    pub rounds: Vec<RoundStats>,
}

/// The result of [`map_cells`].
#[derive(Clone, Debug)]
pub struct CellMapping {
    /// The mapped network; inputs and outputs in the order of the AIG.
    pub netlist: CellNetlist,
    /// Statistics.
    pub stats: CellMapStats,
}

/// How one phase of a class is implemented.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
enum Sel {
    /// Not implemented.
    None,
    /// A primary input (positive phase).
    Ci,
    /// An inverter on the other phase.
    Inv,
    /// The same signal as a leaf in a phase (`2·leaf + phase`).
    Wire(AigLit),
    /// A constant.
    Const(bool),
    /// Variant `mat` of the matcher on cut `cut` of the class.
    Gate { cut: u16, mat: u32 },
}

const INF: f32 = f32::INFINITY;
const EPS: f32 = 1e-3;

/// The cut ranking of `&nf`'s cut enumeration (`Nf_CutParams`,
/// `Nf_CutCompareArea`).
struct NfRanking<'a> {
    m: &'a Matcher,
    delay: Vec<u32>,
    flow: Vec<f32>,
    refs: Vec<f32>,
}

#[derive(Copy, Clone)]
struct NfCost {
    useless: bool,
    flow: f32,
    delay: u32,
    size: u8,
}

impl CutRanking for NfRanking<'_> {
    type Cost = NfCost;

    fn evaluate(&mut self, class: AigNode, cut: &Cut) -> Option<NfCost> {
        let k = cut.size();
        let mut delay = 0u32;
        let mut flow = 0.0f32;
        for l in cut.leaves() {
            delay = delay.max(self.delay[l.index()]);
            flow += self.flow[l.index()];
        }
        delay += u32::from(k > 1);
        let area = if k < 2 { 0.0 } else { k as f32 };
        let t = cut.truth();
        let useless = k >= 2 && self.m.lookup(t).is_empty() && self.m.lookup(!t).is_empty();
        Some(NfCost {
            useless,
            flow: (flow + area) / self.refs[class.index()],
            delay,
            size: k as u8,
        })
    }

    fn compare(&self, a: &NfCost, b: &NfCost) -> Ordering {
        a.useless
            .cmp(&b.useless)
            .then_with(|| {
                if a.flow < b.flow - EPS {
                    Ordering::Less
                } else if a.flow > b.flow + EPS {
                    Ordering::Greater
                } else {
                    Ordering::Equal
                }
            })
            .then(a.delay.cmp(&b.delay))
            .then(a.size.cmp(&b.size))
    }

    fn finish(&mut self, class: AigNode, _cuts: &[Cut], costs: &[NfCost]) {
        if let Some(c) = costs.first() {
            self.delay[class.index()] = c.delay;
            self.flow[class.index()] = c.flow;
        }
    }
}

struct Mapper<'a> {
    aig: &'a Aig,
    m: &'a Matcher,
    opts: CellMapOptions,
    engine: CutEngine,
    order: Vec<AigNode>,
    outputs: Vec<AigLit>,
    inv_area: f32,
    inv_delay: f32,
    const_area: [f32; 2],
    // Per literal index 2·node + phase.
    /// The cover: chosen implementation and its arrival.
    arr: Vec<f32>,
    sel: Vec<Sel>,
    /// Best-delay (D) and best-area-flow (A) implementations.
    d_arr: Vec<f32>,
    d_flow: Vec<f32>,
    d_sel: Vec<Sel>,
    a_arr: Vec<f32>,
    a_flow: Vec<f32>,
    a_sel: Vec<Sel>,
    req: Vec<f32>,
    frefs: Vec<f32>,
    refs: Vec<u32>,
    target: f32,
    stack: Vec<AigLit>,
}

/// The control and data inputs `(c, d1, d0)` if `n` is the root of a
/// multiplexer `c ? d1 : d0` (an XOR when `d1 = !d0`) in AIG form:
/// `n = !(c & d1) & !(!c & d0)` up to fanin order (ABC
/// `Gia_ObjRecognizeMux`).
fn recognize_mux(aig: &Aig, n: AigNode) -> Option<(AigLit, AigLit, AigLit)> {
    let (a, b) = aig.fanins(n)?;
    if !a.is_compl() || !b.is_compl() {
        return None;
    }
    let (a0, a1) = aig.fanins(a.node())?;
    let (b0, b1) = aig.fanins(b.node())?;
    for (x, xo) in [(a0, a1), (a1, a0)] {
        for (y, yo) in [(b0, b1), (b1, b0)] {
            if x == !y {
                // n = !(x & xo) & !(!x & yo) = x ? !xo : !yo.
                return Some((x, !xo, !yo));
            }
        }
    }
    None
}

#[inline]
fn li(node: AigNode, phase: bool) -> usize {
    node.index() * 2 + usize::from(phase)
}

impl<'a> Mapper<'a> {
    fn new(
        aig: &'a Aig,
        m: &'a Matcher,
        lib: &'a Library,
        opts: CellMapOptions,
    ) -> Result<Self, MapError> {
        let mut params = CutParams::new(opts.cut_size.clamp(2, 6), opts.cut_limit.max(2));
        params.minimize_support = true;
        params.keep_cuts = true;
        let mut engine = CutEngine::new(aig, params)?;
        let order = engine.order().to_vec();
        let n = aig.num_nodes();
        // Fanout estimate of every class (ABC `Mf_ManSetFlowRefs`): AND
        // fanouts of every member and outputs, the control of an XOR/MUX
        // structure (and its data input, for an XOR) discounted by one.
        let mut count = vec![0i64; n];
        for i in 0..order.len() {
            for (member, _, f0, f1) in engine.members(i) {
                for f in [f0, f1] {
                    if aig.is_and(f.node()) {
                        count[f.node().index()] += 1;
                    }
                }
                if let Some((ctrl, d0, d1)) = recognize_mux(aig, member) {
                    let ctrl = class_lit(aig, ctrl).node();
                    if aig.is_and(ctrl) {
                        count[ctrl.index()] -= 1;
                    }
                    let (d0, d1) = (class_lit(aig, d0).node(), class_lit(aig, d1).node());
                    if d0 == d1 && aig.is_and(d0) {
                        count[d0.index()] -= 1;
                    }
                }
            }
        }
        let mut outputs = Vec::with_capacity(aig.num_outputs());
        for &o in aig.outputs() {
            let l = class_lit(aig, o);
            if aig.is_and(l.node()) {
                count[l.node().index()] += 1;
            }
            outputs.push(l);
        }
        let refs: Vec<f32> = count.iter().map(|&c| (c as f32).max(1.0)).collect();
        let mut ranking = NfRanking {
            m,
            delay: vec![0; n],
            flow: vec![0.0; n],
            // Both phases' estimates, as `Nf_ObjMergeOrder`.
            refs: refs.iter().map(|r| 2.0 * r).collect(),
        };
        engine.run(&mut ranking)?;
        let mut frefs = vec![1.0f32; 2 * n];
        for (i, &r) in refs.iter().enumerate() {
            frefs[2 * i] = r;
            frefs[2 * i + 1] = r;
        }
        let (c0, c1) = m.constants();
        let carea = |c: Option<super::CellId>| c.map_or(0.0, |c| lib.cell(c).area as f32);
        Ok(Self {
            aig,
            m,
            opts,
            engine,
            order,
            outputs,
            inv_area: m.inverter_area(),
            inv_delay: m.inverter_delay(),
            const_area: [carea(c0), carea(c1)],
            arr: vec![0.0; 2 * n],
            sel: vec![Sel::None; 2 * n],
            d_arr: vec![INF; 2 * n],
            d_flow: vec![INF; 2 * n],
            d_sel: vec![Sel::None; 2 * n],
            a_arr: vec![INF; 2 * n],
            a_flow: vec![INF; 2 * n],
            a_sel: vec![Sel::None; 2 * n],
            req: vec![INF; 2 * n],
            frefs,
            refs: vec![0; 2 * n],
            target: if opts.area_only { INF } else { 0.0 },
            stack: Vec::new(),
        })
    }

    fn set_fixed(&mut self, idx: usize, arr: f32, flow: f32, s: Sel) {
        self.arr[idx] = arr;
        self.sel[idx] = s;
        self.d_arr[idx] = arr;
        self.d_flow[idx] = flow;
        self.d_sel[idx] = s;
        self.a_arr[idx] = arr;
        self.a_flow[idx] = flow;
        self.a_sel[idx] = s;
    }

    fn prepare_cis(&mut self) {
        for i in 0..self.aig.inputs().len() {
            let ci = self.aig.inputs()[i];
            self.set_fixed(li(ci, false), 0.0, 0.0, Sel::Ci);
            self.set_fixed(li(ci, true), self.inv_delay, self.inv_area, Sel::Inv);
        }
        let z = AigNode::CONST0;
        self.set_fixed(li(z, false), 0.0, self.const_area[0], Sel::Const(false));
        self.set_fixed(li(z, true), 0.0, self.const_area[1], Sel::Const(true));
    }

    /// Arrival and area flow of variant `x` on `cut` from the chosen cover
    /// (exact-area rounds).
    #[inline]
    fn eval_match(&self, cut: &Cut, x: &Match) -> f32 {
        let mut a = 0.0f32;
        for (i, l) in cut.leaves().iter().enumerate() {
            let idx = li(*l, x.phase >> i & 1 != 0);
            a = a.max(self.arr[idx] + x.delay[i]);
        }
        a
    }

    /// Arrival and area flow of variant `x` on `cut` from the best-delay
    /// (D) implementations of the leaves.
    #[inline]
    fn eval_match_d(&self, cut: &Cut, x: &Match) -> (f32, f32) {
        let mut a = 0.0f32;
        let mut f = x.area;
        for (i, l) in cut.leaves().iter().enumerate() {
            let idx = li(*l, x.phase >> i & 1 != 0);
            a = a.max(self.d_arr[idx] + x.delay[i]);
            f += self.d_flow[idx];
        }
        (a, f)
    }

    /// Arrival and area flow of variant `x` on `cut` when each leaf takes
    /// its best-area (A) implementation if that meets the node's required
    /// time `req` through this variant (always, if `req` is infinite) and
    /// its best-delay (D) implementation otherwise (`Nf_ManCutMatchOne`).
    #[inline]
    fn eval_match_a(&self, cut: &Cut, x: &Match, req: f32) -> (f32, f32) {
        let mut a = 0.0f32;
        let mut f = x.area;
        for (i, l) in cut.leaves().iter().enumerate() {
            let idx = li(*l, x.phase >> i & 1 != 0);
            let d = x.delay[i];
            if self.a_arr[idx] + d <= req + EPS {
                a = a.max(self.a_arr[idx] + d);
                f += self.a_flow[idx];
            } else {
                a = a.max(self.d_arr[idx] + d);
                f += self.d_flow[idx];
            }
        }
        (a, f)
    }

    /// A forward round: computes for both phases of every class the
    /// best-delay (D) and best-area-flow (A) implementations, with leaf
    /// costs taken as in [`Self::eval_match_da`]; required times are those
    /// of the previous cover (none in the first round).
    #[allow(clippy::needless_range_loop)] // `c` indexes several per-phase arrays.
    fn match_round(&mut self, first: bool) -> Result<(), MapError> {
        for oi in 0..self.order.len() {
            let n = self.order[oi];
            let mut bd = [(INF, INF, Sel::None); 2];
            let mut ba = [(INF, INF, Sel::None); 2];
            let req = if first {
                [INF, INF]
            } else {
                [self.req[li(n, false)], self.req[li(n, true)]]
            };
            let cuts = self.engine.cuts(n);
            for (ci, cut) in cuts.iter().enumerate() {
                let t = cut.truth();
                let consider_d =
                    |bd: &mut [(f32, f32, Sel); 2], c: usize, a: f32, f: f32, s: Sel| {
                        let d = &mut bd[c];
                        if a < d.0 - EPS || (a <= d.0 + EPS && f < d.1 - EPS) {
                            *d = (a, f, s);
                        }
                    };
                let consider_a =
                    |ba: &mut [(f32, f32, Sel); 2], c: usize, a: f32, f: f32, s: Sel| {
                        let b = &mut ba[c];
                        if f < b.1 - EPS || (f <= b.1 + EPS && a < b.0 - EPS) {
                            *b = (a, f, s);
                        }
                    };
                match if t == 0 || t == u64::MAX {
                    0
                } else {
                    cut.size()
                } {
                    0 => {
                        let v = t != 0;
                        for c in 0..2 {
                            let val = v ^ (c == 1);
                            let s = Sel::Const(val);
                            let f = self.const_area[usize::from(val)];
                            consider_d(&mut bd, c, 0.0, f, s);
                            consider_a(&mut ba, c, 0.0, f, s);
                        }
                    }
                    1 => {
                        let l = cut.leaves()[0];
                        let compl = t != VAR_MASKS[0];
                        for c in 0..2 {
                            let lit = l.lit_with(compl ^ (c == 1));
                            let idx = lit.raw() as usize;
                            let s = Sel::Wire(lit);
                            consider_d(&mut bd, c, self.d_arr[idx], self.d_flow[idx], s);
                            if self.a_arr[idx] <= req[c] + EPS {
                                consider_a(&mut ba, c, self.a_arr[idx], self.a_flow[idx], s);
                            } else {
                                consider_a(&mut ba, c, self.d_arr[idx], self.d_flow[idx], s);
                            }
                        }
                    }
                    _ => {
                        for c in 0..2 {
                            let key = if c == 0 { t } else { !t };
                            for mi in self.m.lookup_range(key) {
                                let x = &self.m.matches()[mi as usize];
                                let s = Sel::Gate {
                                    cut: ci as u16,
                                    mat: mi,
                                };
                                if first {
                                    let (a, f) = self.eval_match_d(cut, x);
                                    consider_d(&mut bd, c, a, f, s);
                                    consider_a(&mut ba, c, a, f, s);
                                } else {
                                    // As `Nf_ManCutMatchOne`, D and A both
                                    // see the leaves' A where it meets the
                                    // required time.
                                    let (a, f) = self.eval_match_a(cut, x, req[c]);
                                    consider_d(&mut bd, c, a, f, s);
                                    consider_a(&mut ba, c, a, f, s);
                                }
                            }
                        }
                    }
                }
            }
            for c in 0..2 {
                let r = self.frefs[li(n, c == 1)];
                bd[c].1 /= r;
                ba[c].1 /= r;
            }
            if bd[0].2 == Sel::None && bd[1].2 == Sel::None {
                return Err(CellError::Unmapped(n).into());
            }
            let (invd, inva) = (self.inv_delay, self.inv_area);
            // Inverters for delay.
            for c in 0..2 {
                let o = 1 - c;
                if bd[o].2 != Sel::None && bd[o].2 != Sel::Inv && bd[c].0 > bd[o].0 + invd + EPS {
                    bd[c] = (bd[o].0 + invd, bd[o].1 + inva, Sel::Inv);
                    if ba[c].2 == Sel::None {
                        ba[c] = bd[c];
                    }
                    break;
                }
            }
            // Inverters for area (only within the required time).
            for c in 0..2 {
                let o = 1 - c;
                let req_inv = if first { f32::NEG_INFINITY } else { req[c] };
                let replace = ba[c].2 == Sel::None
                    || (ba[o].2 != Sel::None
                        && ba[o].2 != Sel::Inv
                        && ba[c].1 > ba[o].1 + inva + EPS
                        && ba[o].0 + invd <= req_inv + EPS);
                if replace && ba[o].2 != Sel::None && ba[o].2 != Sel::Inv {
                    ba[c] = (ba[o].0 + invd, ba[o].1 + inva, Sel::Inv);
                    if bd[c].2 == Sel::None {
                        bd[c] = ba[c];
                    }
                    break;
                }
            }
            for c in 0..2 {
                let idx = li(n, c == 1);
                (self.d_arr[idx], self.d_flow[idx], self.d_sel[idx]) = bd[c];
                (self.a_arr[idx], self.a_flow[idx], self.a_sel[idx]) = ba[c];
            }
        }
        Ok(())
    }

    /// The literals a selection reads (pushed onto `out`).
    fn deps(&self, n: AigNode, c: bool, s: Sel, mut out: impl FnMut(AigLit)) {
        match s {
            Sel::Inv => out(n.lit_with(!c)),
            Sel::Wire(l) => out(l),
            Sel::Gate { cut, mat } => {
                let cut = &self.engine.cuts(n)[usize::from(cut)];
                let x = &self.m.matches()[mat as usize];
                for (i, l) in cut.leaves().iter().enumerate() {
                    out(l.lit_with(x.phase >> i & 1 != 0));
                }
            }
            Sel::None | Sel::Ci | Sel::Const(_) => {}
        }
    }

    /// Own area of a selection.
    fn sel_area(&self, s: Sel) -> f32 {
        match s {
            Sel::Inv => self.inv_area,
            Sel::Const(v) => self.const_area[usize::from(v)],
            Sel::Gate { mat, .. } => self.m.matches()[mat as usize].area,
            Sel::None | Sel::Ci | Sel::Wire(_) => 0.0,
        }
    }

    /// Delay from dependency `i` (in [`Self::deps`] order) to the output.
    fn dep_delay(&self, s: Sel, i: usize) -> f32 {
        match s {
            Sel::Inv => self.inv_delay,
            Sel::Gate { mat, .. } => self.m.matches()[mat as usize].delay[i],
            _ => 0.0,
        }
    }

    /// Arrival of a selection from the current fanin arrivals.
    fn sel_arrival(&self, n: AigNode, c: bool, s: Sel) -> f32 {
        let mut a = 0.0f32;
        let mut i = 0;
        self.deps(n, c, s, |l| {
            a = a.max(self.arr[l.raw() as usize] + self.dep_delay(s, i));
            i += 1;
        });
        a
    }

    /// Recomputes all arrivals of the current cover (topological order).
    fn update_arrivals(&mut self) {
        for oi in 0..self.order.len() {
            let n = self.order[oi];
            for c in [false, true] {
                let s = self.sel[li(n, c)];
                if s != Sel::Inv {
                    self.arr[li(n, c)] = self.sel_arrival(n, c, s);
                }
            }
            for c in [false, true] {
                if self.sel[li(n, c)] == Sel::Inv {
                    self.arr[li(n, c)] = self.arr[li(n, !c)] + self.inv_delay;
                }
            }
        }
    }

    fn cover_delay(&self) -> f32 {
        self.outputs
            .iter()
            .map(|l| self.arr[l.raw() as usize])
            .fold(0.0, f32::max)
    }

    /// Resets required times to the target at the outputs.
    fn reset_required(&mut self) {
        self.req.fill(INF);
        for &l in &self.outputs {
            let i = l.raw() as usize;
            self.req[i] = self.req[i].min(self.target);
        }
    }

    /// Propagates the required time of phase `c` of `n` to its
    /// dependencies.
    fn propagate_required(&mut self, n: AigNode, c: bool) {
        let s = self.sel[li(n, c)];
        let r = self.req[li(n, c)];
        let mut i = 0;
        let mut upd: [(usize, f32); 7] = [(0, 0.0); 7];
        let mut k = 0;
        self.deps(n, c, s, |l| {
            upd[k] = (l.raw() as usize, r - self.dep_delay(s, i));
            k += 1;
            i += 1;
        });
        for &(idx, t) in &upd[..k] {
            self.req[idx] = self.req[idx].min(t);
        }
    }

    /// The implementation of phase `idx` for required time `req`: A if it
    /// meets `req`, D otherwise (`Nf_ManSetMapRefs`).
    fn choose(&self, idx: usize, req: f32) -> (f32, Sel) {
        if self.a_sel[idx] != Sel::None && self.a_arr[idx] <= req + EPS {
            (self.a_arr[idx], self.a_sel[idx])
        } else {
            (self.d_arr[idx], self.d_sel[idx])
        }
    }

    /// Visits class `n` of the reverse topological sweep: fixes the
    /// implementation of its referenced phases (choosing between D and A
    /// when `pick`), references their dependencies and propagates required
    /// times. Returns the area added.
    fn visit_refs(&mut self, n: AigNode, pick: bool) -> f64 {
        let (i0, i1) = (li(n, false), li(n, true));
        let used = [self.refs[i0] > 0, self.refs[i1] > 0];
        if !used[0] && !used[1] {
            if pick {
                // Unused phases keep their D implementation, so that an
                // exact-area round that pulls them into the cover finds
                // one (never both inverters).
                for i in [i0, i1] {
                    self.sel[i] = self.d_sel[i];
                    self.arr[i] = self.d_arr[i];
                }
            }
            return 0.0;
        }
        let idx = [i0, i1];
        if pick {
            let mut m = [(0.0f32, Sel::None); 2];
            for c in 0..2 {
                m[c] = if used[c] {
                    self.choose(idx[c], self.req[idx[c]])
                } else {
                    (self.d_arr[idx[c]], self.d_sel[idx[c]])
                };
            }
            if used[0] && used[1] && m[0].1 == Sel::Inv && m[1].1 == Sel::Inv {
                for c in 0..2 {
                    m[c] = (self.d_arr[idx[c]], self.d_sel[idx[c]]);
                }
            }
            if let Some(c) = (0..2).find(|&c| used[c] && m[c].1 == Sel::Inv) {
                let o = 1 - c;
                let r = self.req[idx[c]] - self.inv_delay;
                let ro = self.req[idx[o]].min(r);
                m[o] = self.choose(idx[o], ro);
                if m[o].1 == Sel::Inv {
                    m[o] = (self.d_arr[idx[o]], self.d_sel[idx[o]]);
                }
                if m[o].1 == Sel::Inv {
                    // Both D phases cannot be inverters; implement `c`
                    // with its own D instead.
                    m[c] = (self.d_arr[idx[c]], self.d_sel[idx[c]]);
                    m[o] = if used[o] {
                        self.choose(idx[o], self.req[idx[o]])
                    } else {
                        (self.d_arr[idx[o]], self.d_sel[idx[o]])
                    };
                }
            }
            for c in 0..2 {
                self.sel[idx[c]] = m[c].1;
                self.arr[idx[c]] = m[c].0;
            }
        }
        let mut area = 0.0f64;
        // The inverter phase first: it references the other phase.
        for c in [false, true] {
            if self.refs[li(n, c)] > 0 && self.sel[li(n, c)] == Sel::Inv {
                self.refs[li(n, !c)] += 1;
                area += f64::from(self.inv_area);
                self.propagate_required(n, c);
            }
        }
        for c in [false, true] {
            let s = self.sel[li(n, c)];
            if self.refs[li(n, c)] > 0 && s != Sel::Inv {
                area += f64::from(self.sel_area(s));
                let mut deps = [AigLit::FALSE; 6];
                let mut k = 0;
                self.deps(n, c, s, |l| {
                    deps[k] = l;
                    k += 1;
                });
                for d in &deps[..k] {
                    self.refs[d.raw() as usize] += 1;
                }
                self.propagate_required(n, c);
            }
        }
        area
    }

    /// References of the cover from the outputs, required times, and the
    /// cover's area, in one reverse topological sweep. With `pick`, each
    /// referenced phase first chooses its A or D implementation by its
    /// required time; otherwise the current implementations are kept.
    /// Blends the fanout estimates when `blend` (`Nf_ManSetMapRefs`).
    fn set_refs(&mut self, round: usize, pick: bool, blend: bool) -> f64 {
        self.refs.fill(0);
        self.reset_required();
        for &l in &self.outputs {
            self.refs[l.raw() as usize] += 1;
        }
        let mut area = 0.0f64;
        for oi in (0..self.order.len()).rev() {
            let n = self.order[oi];
            area += self.visit_refs(n, pick);
        }
        for i in 0..self.aig.inputs().len() {
            let ci = self.aig.inputs()[i];
            area += self.visit_refs(ci, pick);
        }
        area += self.visit_refs(AigNode::CONST0, pick);
        if blend {
            let r = (round + 1) as f32;
            let coef = 1.0 / (1.0 + r * r);
            for (f, &m) in self.frefs.iter_mut().zip(&self.refs) {
                *f = (coef * *f + (1.0 - coef) * (m as f32).max(1.0)).max(1.0);
            }
        }
        area
    }

    /// Adds `delta` to the references of the dependencies of `(n, c, s)`
    /// and, recursively, of every phase whose count crosses zero; returns
    /// the area of the cells that come in (`delta = +1`) or go out (`-1`).
    fn ref_cone(&mut self, n: AigNode, c: bool, s: Sel, up: bool) -> f32 {
        let mut area = self.sel_area(s);
        let mut stack = std::mem::take(&mut self.stack);
        stack.clear();
        let mut cur = (n, c, s);
        loop {
            let mut deps = [AigLit::FALSE; 6];
            let mut k = 0;
            self.deps(cur.0, cur.1, cur.2, |l| {
                deps[k] = l;
                k += 1;
            });
            for d in &deps[..k] {
                let r = &mut self.refs[d.raw() as usize];
                if up {
                    *r += 1;
                    if *r == 1 {
                        stack.push(*d);
                    }
                } else {
                    *r = r.saturating_sub(1);
                    if *r == 0 {
                        stack.push(*d);
                    }
                }
            }
            let Some(l) = stack.pop() else { break };
            let s = self.sel[l.raw() as usize];
            area += self.sel_area(s);
            cur = (l.node(), l.is_compl(), s);
        }
        self.stack = stack;
        area
    }

    /// An exact-area round.
    fn exact_round(&mut self) {
        self.update_arrivals();
        let _ = self.set_refs(0, false, false);
        self.reset_required();
        let mut memo: Vec<(u32, u8, f32)> = Vec::new();
        for oi in (0..self.order.len()).rev() {
            let n = self.order[oi];
            for c in [false, true] {
                if self.refs[li(n, c)] > 0 && self.sel[li(n, c)] == Sel::Inv {
                    self.propagate_required(n, c);
                }
            }
            for c in [false, true] {
                let idx = li(n, c);
                let cur = self.sel[idx];
                if self.refs[idx] == 0 || cur == Sel::Inv {
                    continue;
                }
                let req = self.req[idx];
                let _ = self.ref_cone(n, c, cur, false);
                let mut best = (INF, self.sel_arrival(n, c, cur), cur);
                let ncuts = self.engine.cuts(n).len();
                for ci in 0..ncuts {
                    let cut = self.engine.cuts(n)[ci];
                    let t = cut.truth();
                    memo.clear();
                    let try_sel = |me: &mut Self, s: Sel, a: f32, best: &mut (f32, f32, Sel)| {
                        if a > req + EPS {
                            return;
                        }
                        let area = me.ref_cone(n, c, s, true);
                        let _ = me.ref_cone(n, c, s, false);
                        if area < best.0 - EPS || (area <= best.0 + EPS && a < best.1) {
                            *best = (area, a, s);
                        }
                    };
                    match if t == 0 || t == u64::MAX {
                        0
                    } else {
                        cut.size()
                    } {
                        0 => {
                            let v = (t != 0) ^ c;
                            try_sel(self, Sel::Const(v), 0.0, &mut best);
                        }
                        1 => {
                            let compl = t != VAR_MASKS[0];
                            let lit = cut.leaves()[0].lit_with(compl ^ c);
                            let a = self.arr[lit.raw() as usize];
                            try_sel(self, Sel::Wire(lit), a, &mut best);
                        }
                        _ => {
                            let key = if c { !t } else { t };
                            for mi in self.m.lookup_range(key) {
                                let x = self.m.matches()[mi as usize];
                                if x.area > best.0 + EPS {
                                    continue;
                                }
                                let a = self.eval_match(&cut, &x);
                                if a > req + EPS {
                                    continue;
                                }
                                let s = Sel::Gate {
                                    cut: ci as u16,
                                    mat: mi,
                                };
                                // Variants differing only in the pin
                                // assignment have the same cone area.
                                let area = if let Some(&(_, _, ar)) =
                                    memo.iter().find(|&&(g, p, _)| g == x.gate && p == x.phase)
                                {
                                    ar
                                } else {
                                    let ar = self.ref_cone(n, c, s, true);
                                    let _ = self.ref_cone(n, c, s, false);
                                    memo.push((x.gate, x.phase, ar));
                                    ar
                                };
                                if area < best.0 - EPS || (area <= best.0 + EPS && a < best.1) {
                                    best = (area, a, s);
                                }
                            }
                        }
                    }
                }
                let _ = self.ref_cone(n, c, best.2, true);
                self.sel[idx] = best.2;
                self.arr[idx] = best.1;
                self.propagate_required(n, c);
            }
        }
        self.update_arrivals();
    }

    fn round_stats(&mut self, kind: &'static str, round: usize, pick: bool) -> RoundStats {
        let area = self.set_refs(round, pick, pick);
        self.update_arrivals();
        let delay = self.cover_delay();
        RoundStats {
            kind,
            area,
            delay: f64::from(delay),
        }
    }

    fn run(&mut self) -> Result<Vec<RoundStats>, MapError> {
        self.prepare_cis();
        let mut rounds = Vec::new();
        // Round 0: delay (D implementations; A without required times).
        self.match_round(true)?;
        if self.opts.area_only {
            self.target = INF;
        } else {
            let d = self
                .outputs
                .iter()
                .map(|l| self.d_arr[l.raw() as usize])
                .fold(0.0, f32::max);
            let relaxed = d * (1.0 + self.opts.delay_relax.max(0.0));
            self.target = self.opts.delay_target.map_or(relaxed, |t| t.max(d));
        }
        // The first cover takes D everywhere (A only in area-only mode,
        // where the required time is infinite).
        rounds.push(self.round_stats(if self.opts.area_only { "flow" } else { "delay" }, 0, true));
        for r in 0..self.opts.flow_rounds {
            self.match_round(false)?;
            rounds.push(self.round_stats("flow", r + 1, true));
        }
        for _ in 0..self.opts.exact_rounds {
            self.exact_round();
            rounds.push(self.round_stats("exact", 0, false));
        }
        Ok(rounds)
    }

    /// Builds the network of the cover (iterative post-order from the
    /// outputs).
    fn derive(&self) -> Result<(CellNetlist, usize), MapError> {
        let mut nl = CellNetlist::new(self.aig.num_inputs() as u32);
        let mut sig: Vec<Option<Signal>> = vec![None; self.sel.len()];
        let mut inverters = 0usize;
        let mut stack: Vec<(AigLit, bool)> = Vec::new();
        let inv = self.m.inverter();
        for &out in &self.outputs {
            stack.push((out, false));
            while let Some((l, expanded)) = stack.pop() {
                let idx = l.raw() as usize;
                if sig[idx].is_some() {
                    continue;
                }
                let (n, c) = (l.node(), l.is_compl());
                let s = self.sel[idx];
                if !expanded {
                    stack.push((l, true));
                    self.deps(n, c, s, |d| {
                        if sig[d.raw() as usize].is_none() {
                            stack.push((d, false));
                        }
                    });
                    continue;
                }
                let get = |d: AigLit, sig: &[Option<Signal>]| {
                    sig[d.raw() as usize].unwrap_or(Signal::Const(false))
                };
                let v = match s {
                    Sel::None => return Err(CellError::Unmapped(n).into()),
                    Sel::Ci => {
                        let i = self.aig.input_index(n).map_or(0, |i| i.index() as u32);
                        Signal::Input(i)
                    }
                    Sel::Const(v) => Signal::Const(v),
                    Sel::Wire(d) => get(d, &sig),
                    Sel::Inv => {
                        inverters += 1;
                        let a = get(n.lit_with(!c), &sig);
                        nl.add_cell(inv, &[a]).ok_or(CellError::Unmapped(n))?
                    }
                    Sel::Gate { cut, mat } => {
                        let cut = &self.engine.cuts(n)[usize::from(cut)];
                        let x = &self.m.matches()[mat as usize];
                        let g = self.m.gate(x);
                        let leaf = |j: usize| {
                            let p = usize::from(x.perm[j]);
                            cut.leaves()[p].lit_with(x.phase >> p & 1 != 0)
                        };
                        let mut node_sig: Vec<Signal> = Vec::with_capacity(g.nodes.len());
                        for gn in &g.nodes {
                            let ins: Vec<Signal> = gn
                                .fanins
                                .iter()
                                .map(|f| match *f {
                                    super::GateInput::Input(j) => get(leaf(usize::from(j)), &sig),
                                    super::GateInput::Node(k) => node_sig[usize::from(k)],
                                })
                                .collect();
                            let o = nl.add_cell(gn.cell, &ins).ok_or(CellError::Unmapped(n))?;
                            if Some(gn.cell) == Some(inv) {
                                inverters += 1;
                            }
                            node_sig.push(o);
                        }
                        node_sig.last().copied().unwrap_or(Signal::Const(false))
                    }
                };
                sig[idx] = Some(v);
            }
            let v = sig[out.raw() as usize].unwrap_or(Signal::Const(false));
            nl.add_output(v);
        }
        Ok((nl, inverters))
    }
}

/// Maps the combinational AIG `aig` (with or without choices) onto the
/// gates of `matcher`, built from `lib`.
///
/// Complexity: one cut enumeration (`O(n·C²)` merges) and
/// `1 + flow_rounds + exact_rounds` rounds of `O(n·C·v)` match
/// evaluations for `v` variants per function (exact rounds also walk the
/// fanout-free cone of every candidate).
///
/// # Errors
/// [`CellError::Sequential`] for an AIG with latches; errors of the cut
/// engine ([`MapError::Cuts`], [`MapError::CyclicChoices`]);
/// [`CellError::Unmapped`] if a class has no implementation.
pub fn map_cells(
    aig: &Aig,
    matcher: &Matcher,
    lib: &Library,
    opts: &CellMapOptions,
) -> Result<CellMapping, MapError> {
    if aig.num_latches() > 0 {
        return Err(CellError::Sequential.into());
    }
    let mut mp = Mapper::new(aig, matcher, lib, *opts)?;
    let rounds = mp.run()?;
    let (netlist, inverters) = mp.derive()?;
    let mut cuts = 0;
    for &n in &mp.order {
        cuts += mp.engine.cuts(n).len();
    }
    let stats = CellMapStats {
        area: netlist.area(lib),
        delay: netlist.delay(lib),
        cells: netlist.num_cells(),
        inverters,
        classes: mp.order.len(),
        cuts,
        rounds,
    };
    Ok(CellMapping { netlist, stats })
}
