//! The result of LUT mapping: a network of `K`-input lookup tables.

use crate::MapError;
use eda_ir::tt::VAR_MASKS;
use eda_ir::{Aig, AigLit, LatchInit};
use eda_verify::{CecOptions, CecVerdict};
use std::fmt::Write as _;

/// What drives a LUT input, a latch input or an output.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Driver {
    /// Constant 0.
    Const0,
    /// Combinational input `i`: primary inputs first, then latch outputs,
    /// as [`eda_ir::Aig`] numbers them.
    Ci(u32),
    /// LUT `i` of the network.
    Lut(u32),
}

/// A driver, possibly complemented (only outputs and latch inputs carry a
/// complement; LUT inputs never do).
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub struct Signal {
    /// The driver.
    pub driver: Driver,
    /// Complemented.
    pub compl: bool,
}

/// One LUT: its inputs and its function.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct Lut<'a> {
    /// Inputs; input `i` is variable `i` of [`Self::truth`]. Never
    /// [`Driver::Const0`].
    pub fanins: &'a [Driver],
    /// Function over the inputs, replicated above `fanins.len()` (as in
    /// [`eda_ir::tt`]).
    pub truth: u64,
}

/// A latch of the mapped network.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LutLatch {
    /// Next-state function.
    pub next: Signal,
    /// Initial value.
    pub init: LatchInit,
    /// Name, if the AIG had one.
    pub name: Option<String>,
}

/// A network of lookup tables with at most `K` inputs each, in topological
/// order (every LUT reads only combinational inputs and earlier LUTs).
///
/// Built by [`crate::lut::map`]; [`LutNetwork::to_aig`] rebuilds its
/// function as an AIG for equivalence checking, and
/// [`LutNetwork::to_blif`] writes it as BLIF `.names` (for
/// `read_blif; cec` in ABC).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LutNetwork {
    pub(crate) num_inputs: u32,
    pub(crate) fanin_start: Vec<u32>,
    pub(crate) fanins: Vec<Driver>,
    pub(crate) truths: Vec<u64>,
    pub(crate) outputs: Vec<Signal>,
    pub(crate) latches: Vec<LutLatch>,
    pub(crate) input_names: Vec<Option<String>>,
    pub(crate) output_names: Vec<Option<String>>,
    pub(crate) model: Option<String>,
}

impl LutNetwork {
    pub(crate) fn new(num_inputs: u32) -> Self {
        Self {
            num_inputs,
            fanin_start: vec![0],
            fanins: Vec::new(),
            truths: Vec::new(),
            outputs: Vec::new(),
            latches: Vec::new(),
            input_names: Vec::new(),
            output_names: Vec::new(),
            model: None,
        }
    }

    pub(crate) fn push_lut(&mut self, fanins: &[Driver], truth: u64) -> u32 {
        let id = self.truths.len() as u32;
        self.fanins.extend_from_slice(fanins);
        self.fanin_start
            .push(eda_core::index::len_u32(self.fanins.len(), "LUT fanins"));
        self.truths.push(truth);
        id
    }

    /// Number of LUTs.
    #[must_use]
    pub fn num_luts(&self) -> usize {
        self.truths.len()
    }

    /// Number of primary inputs.
    #[must_use]
    pub fn num_inputs(&self) -> usize {
        self.num_inputs as usize
    }

    /// Number of combinational inputs (primary inputs and latch outputs).
    #[must_use]
    pub fn num_cis(&self) -> usize {
        self.num_inputs as usize + self.latches.len()
    }

    /// LUT `i`.
    ///
    /// # Panics
    /// If `i >= num_luts()`.
    #[must_use]
    pub fn lut(&self, i: usize) -> Lut<'_> {
        let r = self.fanin_start[i] as usize..self.fanin_start[i + 1] as usize;
        Lut {
            fanins: &self.fanins[r],
            truth: self.truths[i],
        }
    }

    /// All LUTs in topological order.
    #[must_use = "iterators are lazy"]
    pub fn luts(&self) -> impl ExactSizeIterator<Item = Lut<'_>> + '_ {
        (0..self.num_luts()).map(|i| self.lut(i))
    }

    /// Total number of LUT inputs (edges).
    #[must_use]
    pub fn num_edges(&self) -> usize {
        self.fanins.len()
    }

    /// Outputs, in the order of the AIG's outputs.
    #[must_use]
    pub fn outputs(&self) -> &[Signal] {
        &self.outputs
    }

    /// Latches, in the order of the AIG's latches.
    #[must_use]
    pub fn latches(&self) -> &[LutLatch] {
        &self.latches
    }

    /// Number of LUTs with `k` inputs, for `k = 0..=6`.
    #[must_use]
    pub fn size_histogram(&self) -> [usize; 7] {
        let mut h = [0; 7];
        for l in self.luts() {
            h[l.fanins.len().min(6)] += 1;
        }
        h
    }

    /// Level of every LUT (1 + the largest level of its LUT inputs;
    /// combinational inputs are at level 0). `O(edges)`.
    #[must_use]
    pub fn levels(&self) -> Vec<u32> {
        let mut lv = vec![0u32; self.num_luts()];
        for i in 0..self.num_luts() {
            let l = self
                .lut(i)
                .fanins
                .iter()
                .map(|d| match *d {
                    Driver::Lut(j) => lv[j as usize],
                    _ => 0,
                })
                .max()
                .unwrap_or(0);
            lv[i] = l + 1;
        }
        lv
    }

    /// Depth: the largest LUT level over outputs and latch inputs.
    /// `O(edges)`.
    #[must_use]
    pub fn depth(&self) -> u32 {
        let lv = self.levels();
        self.outputs
            .iter()
            .copied()
            .chain(self.latches.iter().map(|l| l.next))
            .map(|s| match s.driver {
                Driver::Lut(j) => lv[j as usize],
                _ => 0,
            })
            .max()
            .unwrap_or(0)
    }

    /// Rebuilds the network's function as an AIG with the same inputs,
    /// latches and outputs (in order, with the AIG's names). Each LUT is
    /// built from the smaller irredundant sum of products of its function
    /// or its complement (Minato–Morreale ISOP).
    ///
    /// Complexity: `O(Σ cubes · K)` AND nodes before strashing.
    #[must_use]
    pub fn to_aig(&self) -> Aig {
        let mut g = Aig::new();
        let mut ci = Vec::with_capacity(self.num_cis());
        for i in 0..self.num_inputs() {
            ci.push(match self.input_names.get(i).and_then(Option::as_ref) {
                Some(n) => g.add_named_input(n),
                None => g.add_input(),
            });
        }
        let mut latch_ids = Vec::with_capacity(self.latches.len());
        for l in &self.latches {
            let (id, out) = g.add_latch(l.init);
            if let Some(n) = &l.name {
                g.set_node_name(out.node(), n);
            }
            latch_ids.push(id);
            ci.push(out);
        }
        let mut lut_lit: Vec<AigLit> = Vec::with_capacity(self.num_luts());
        let lit_of = |d: Driver, lut_lit: &[AigLit]| match d {
            Driver::Const0 => AigLit::FALSE,
            Driver::Ci(i) => ci[i as usize],
            Driver::Lut(i) => lut_lit[i as usize],
        };
        let mut cubes = Vec::new();
        let mut ins = Vec::with_capacity(6);
        for lut in self.luts() {
            ins.clear();
            ins.extend(lut.fanins.iter().map(|&d| lit_of(d, &lut_lit)));
            let y = build_function(&mut g, lut.truth, &ins, &mut cubes);
            lut_lit.push(y);
        }
        for (i, o) in self.outputs.iter().enumerate() {
            let l = lit_of(o.driver, &lut_lit) ^ o.compl;
            match self.output_names.get(i).and_then(Option::as_ref) {
                Some(n) => g.add_named_output(n, l),
                None => g.add_output(l),
            };
        }
        for (id, l) in latch_ids.into_iter().zip(&self.latches) {
            let next = lit_of(l.next.driver, &lut_lit) ^ l.next.compl;
            g.set_latch_next(id, next);
        }
        g
    }

    /// Proves the network equivalent to `aig` (outputs and next-state
    /// functions) with [`eda_verify::cec()`].
    ///
    /// # Errors
    /// The checker's errors.
    pub fn check_equivalence(&self, aig: &Aig) -> Result<CecVerdict, MapError> {
        let mut reference = aig.clone();
        reference.clear_choices();
        let report = eda_verify::cec(&reference, &self.to_aig(), &CecOptions::default())?;
        Ok(report.verdict)
    }

    /// Writes the network as BLIF: `.inputs`, `.outputs`, `.latch` and one
    /// `.names` per LUT (an irredundant cover of its on-set), plus one
    /// `.names` per output or latch input that is complemented, constant
    /// or a combinational input. Signal names are the AIG's names where it
    /// had them, else `pi<i>`, `po<i>`, `lo<i>`; LUTs are `n<i>`.
    ///
    /// Complexity: `O(Σ cubes · K)`.
    #[must_use]
    pub fn to_blif(&self) -> String {
        let mut s = String::new();
        let model = self.model.as_deref().unwrap_or("lut_network");
        let _ = writeln!(s, ".model {}", blif_name(model));
        let ci_name = |i: usize| -> String {
            if i < self.num_inputs() {
                self.input_names
                    .get(i)
                    .and_then(Option::as_ref)
                    .map_or_else(|| format!("pi{i}"), |n| blif_name(n))
            } else {
                let j = i - self.num_inputs();
                self.latches[j]
                    .name
                    .as_ref()
                    .map_or_else(|| format!("lo{j}"), |n| blif_name(n))
            }
        };
        let po_name = |i: usize| -> String {
            self.output_names
                .get(i)
                .and_then(Option::as_ref)
                .map_or_else(|| format!("po{i}"), |n| blif_name(n))
        };
        let driver_name = |d: Driver| -> String {
            match d {
                Driver::Const0 => "const0".to_owned(),
                Driver::Ci(i) => ci_name(i as usize),
                Driver::Lut(i) => format!("n{i}"),
            }
        };
        s.push_str(".inputs");
        for i in 0..self.num_inputs() {
            let _ = write!(s, " {}", ci_name(i));
        }
        s.push_str("\n.outputs");
        for i in 0..self.outputs.len() {
            let _ = write!(s, " {}", po_name(i));
        }
        s.push('\n');
        for (j, l) in self.latches.iter().enumerate() {
            let init = match l.init {
                LatchInit::Zero => 0,
                LatchInit::One => 1,
                LatchInit::X => 2,
            };
            let _ = writeln!(s, ".latch li{j} {} {init}", ci_name(self.num_inputs() + j));
        }
        let mut cubes = Vec::new();
        for (i, lut) in self.luts().enumerate() {
            s.push_str(".names");
            for &d in lut.fanins {
                let _ = write!(s, " {}", driver_name(d));
            }
            let _ = writeln!(s, " n{i}");
            let k = lut.fanins.len();
            cubes.clear();
            isop(lut.truth, lut.truth, k, &mut cubes);
            for &(pos, neg) in &cubes {
                for v in 0..k {
                    s.push(if pos >> v & 1 == 1 {
                        '1'
                    } else if neg >> v & 1 == 1 {
                        '0'
                    } else {
                        '-'
                    });
                }
                if k > 0 {
                    s.push(' ');
                }
                s.push_str("1\n");
            }
        }
        let emit = |s: &mut String, name: String, sig: Signal| {
            if sig.driver == Driver::Const0 {
                let _ = writeln!(s, ".names {name}");
                if sig.compl {
                    s.push_str("1\n");
                }
            } else {
                let _ = writeln!(s, ".names {} {name}", driver_name(sig.driver));
                s.push_str(if sig.compl { "0 1\n" } else { "1 1\n" });
            }
        };
        for (i, &o) in self.outputs.iter().enumerate() {
            emit(&mut s, po_name(i), o);
        }
        for (j, l) in self.latches.iter().enumerate() {
            emit(&mut s, format!("li{j}"), l.next);
        }
        s.push_str(".end\n");
        s
    }
}

/// A BLIF-safe name: whitespace and `#`, `\`, `=` replaced by `_`.
fn blif_name(n: &str) -> String {
    let t: String = n
        .chars()
        .map(|c| {
            if c.is_whitespace() || matches!(c, '#' | '\\' | '=') {
                '_'
            } else {
                c
            }
        })
        .collect();
    if t.is_empty() { "_".to_owned() } else { t }
}

/// Builds `truth` over `ins` (variable `i` = `ins[i]`) as the smaller ISOP
/// of the function or its complement.
pub(crate) fn build_function(
    g: &mut Aig,
    truth: u64,
    ins: &[AigLit],
    cubes: &mut Vec<(u8, u8)>,
) -> AigLit {
    let k = ins.len();
    let full = eda_ir::tt::replicate(truth, k);
    if full == 0 {
        return AigLit::FALSE;
    }
    if full == u64::MAX {
        return AigLit::TRUE;
    }
    cubes.clear();
    isop(full, full, k, cubes);
    let on = cubes.len();
    let mut neg = Vec::new();
    isop(!full, !full, k, &mut neg);
    let (cover, compl) = if neg.len() < on {
        (&neg[..], true)
    } else {
        (&cubes[..], false)
    };
    let mut terms = Vec::with_capacity(cover.len());
    for &(p, n) in cover {
        let mut t = AigLit::TRUE;
        for (v, &x) in ins.iter().enumerate() {
            if p >> v & 1 == 1 {
                t = g.and(t, x);
            } else if n >> v & 1 == 1 {
                t = g.and(t, !x);
            }
        }
        terms.push(t);
    }
    let y = g.or_n(&terms);
    y ^ compl
}

/// Minato–Morreale irredundant SOP of an interval `l ⊆ f ⊆ u` over `k ≤ 6`
/// variables; appends cubes as `(positive literals, negative literals)`
/// bit masks and returns the cover's function. Recursion depth `≤ k`.
pub(crate) fn isop(l: u64, u: u64, k: usize, cubes: &mut Vec<(u8, u8)>) -> u64 {
    if l == 0 {
        return 0;
    }
    if u == u64::MAX {
        cubes.push((0, 0));
        return u64::MAX;
    }
    // Highest variable either bound depends on.
    let mut x = k;
    while x > 0 {
        let v = x - 1;
        if eda_ir::tt::has_var(l, v) || eda_ir::tt::has_var(u, v) {
            break;
        }
        x -= 1;
    }
    debug_assert!(x > 0, "a non-constant interval depends on a variable");
    let v = x - 1;
    let (l0, l1) = (eda_ir::tt::cofactor0(l, v), eda_ir::tt::cofactor1(l, v));
    let (u0, u1) = (eda_ir::tt::cofactor0(u, v), eda_ir::tt::cofactor1(u, v));
    let start0 = cubes.len();
    let r0 = isop(l0 & !u1, u0, v, cubes);
    for c in &mut cubes[start0..] {
        c.1 |= 1 << v;
    }
    let start1 = cubes.len();
    let r1 = isop(l1 & !u0, u1, v, cubes);
    for c in &mut cubes[start1..] {
        c.0 |= 1 << v;
    }
    let rs = isop((l0 & !r0) | (l1 & !r1), u0 & u1, v, cubes);
    let m = VAR_MASKS[v];
    (r0 & !m) | (r1 & m) | rs
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    fn eval_cover(cubes: &[(u8, u8)], k: usize) -> u64 {
        let mut f = 0;
        for &(p, n) in cubes {
            let mut t = u64::MAX;
            for (v, m) in VAR_MASKS.iter().enumerate().take(k) {
                if p >> v & 1 == 1 {
                    t &= m;
                }
                if n >> v & 1 == 1 {
                    t &= !m;
                }
            }
            f |= t;
        }
        f
    }

    #[test]
    fn isop_covers_exactly() {
        let mut rng = eda_core::DetRng::seed_from_u64(7);
        for k in 0..=6 {
            for _ in 0..200 {
                let f = eda_ir::tt::replicate(rng.next_u64(), k);
                let mut c = Vec::new();
                let r = isop(f, f, k, &mut c);
                assert_eq!(r, f);
                assert_eq!(eval_cover(&c, k), f, "k = {k}");
            }
        }
    }

    #[test]
    fn build_function_matches_the_truth_table() {
        let mut rng = eda_core::DetRng::seed_from_u64(11);
        for k in 0..=6 {
            for _ in 0..50 {
                let f = eda_ir::tt::replicate(rng.next_u64(), k);
                let mut g = Aig::new();
                let ins = g.add_inputs(k);
                let mut cubes = Vec::new();
                let y = build_function(&mut g, f, &ins, &mut cubes);
                g.add_output(y);
                let tts = eda_ir::sim::exhaustive(&g).unwrap();
                let got = tts[0].words()[0];
                let want = if k == 0 { f & 1 } else { f };
                let width = 1u32 << k;
                let mask = if width >= 64 {
                    u64::MAX
                } else {
                    (1u64 << width) - 1
                };
                assert_eq!(got & mask, want & mask, "k = {k}");
            }
        }
    }
}
