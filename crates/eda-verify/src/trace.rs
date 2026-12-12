//! Counterexample traces: replay and VCD output.

use std::io::{self, Write};

use eda_ir::analysis::topo_order;
use eda_ir::{Aig, AigLit, AigNode, InputId, LatchId, OutputId};

/// A finite execution of a sequential design: the initial latch values and
/// the primary-input values of every frame. A safety counterexample makes a
/// bad property true in the last frame while all constraints hold in every
/// frame.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Trace {
    /// Initial value of every latch.
    pub init: Vec<bool>,
    /// `inputs[f][i]`: value of primary input `i` in frame `f`.
    pub inputs: Vec<Vec<bool>>,
}

/// Values of a simulated trace.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TraceValues {
    /// Latch values at each frame.
    pub states: Vec<Vec<bool>>,
    /// Output values at each frame.
    pub outputs: Vec<Vec<bool>>,
    /// Bad-property values at each frame (outputs if there are no bad
    /// properties).
    pub bad: Vec<Vec<bool>>,
    /// Whether all constraints held at each frame.
    pub constraints_ok: Vec<bool>,
}

impl Trace {
    /// Number of frames.
    #[must_use]
    pub fn len(&self) -> usize {
        self.inputs.len()
    }

    /// `true` for a trace without frames.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.inputs.is_empty()
    }

    /// Cycle-accurate replay (enables and resets per [`eda_ir::Latch`];
    /// asynchronous resets sampled at the clock edge). `O(frames · n)`.
    #[must_use]
    pub fn simulate(&self, aig: &Aig) -> TraceValues {
        let order = topo_order(aig);
        let mut val = vec![false; aig.num_nodes()];
        let mut state: Vec<bool> = (0..aig.num_latches())
            .map(|i| self.init.get(i).copied().unwrap_or(false))
            .collect();
        let lv = |val: &[bool], l: AigLit| val[l.node().index()] ^ l.is_compl();
        let props = crate::miter::properties(aig);
        let mut out = TraceValues {
            states: Vec::new(),
            outputs: Vec::new(),
            bad: Vec::new(),
            constraints_ok: Vec::new(),
        };
        for frame in &self.inputs {
            for (i, &n) in aig.inputs().iter().enumerate() {
                val[n.index()] = frame.get(i).copied().unwrap_or(false);
            }
            for (i, l) in aig.latches().iter().enumerate() {
                val[l.node.index()] = state[i];
            }
            for &n in &order {
                let (a, b) = (aig.fanin0(n), aig.fanin1(n));
                val[n.index()] = lv(&val, a) && lv(&val, b);
            }
            out.states.push(state.clone());
            out.outputs
                .push(aig.outputs().iter().map(|&o| lv(&val, o)).collect());
            out.bad.push(props.iter().map(|&b| lv(&val, b)).collect());
            out.constraints_ok
                .push(aig.constraints().iter().all(|&c| lv(&val, c)));
            for (i, l) in aig.latches().iter().enumerate() {
                let mut d = lv(&val, l.next);
                if let Some(en) = l.enable
                    && !lv(&val, en)
                {
                    d = state[i];
                }
                if let Some(r) = l.reset
                    && lv(&val, r.signal)
                {
                    d = r.value;
                }
                state[i] = d;
            }
        }
        out
    }

    /// `true` if the trace is a counterexample: constraints hold in every
    /// frame, the initial values respect the latch initialisation, and some
    /// bad property holds in the last frame.
    #[must_use]
    pub fn violates(&self, aig: &Aig) -> bool {
        let init_ok = aig.latches().iter().enumerate().all(|(i, l)| {
            crate::miter::init_value(l.init)
                .is_none_or(|v| self.init.get(i).copied().unwrap_or(false) == v)
        });
        let v = self.simulate(aig);
        init_ok
            && v.constraints_ok.iter().all(|&c| c)
            && v.bad.last().is_some_and(|b| b.iter().any(|&x| x))
    }
}

fn vcd_id(mut k: usize) -> String {
    let mut s = String::new();
    loop {
        s.push(char::from(b'!' + (k % 94) as u8));
        k /= 94;
        if k == 0 {
            return s;
        }
        k -= 1;
    }
}

fn sanitize(name: &str) -> String {
    name.chars()
        .map(|c| {
            if c.is_ascii_graphic() && c != '$' {
                c
            } else {
                '_'
            }
        })
        .collect()
}

/// Writes the trace as a Value Change Dump (IEEE 1364 §18): a clock, every
/// primary input, latch, output and bad property. Frame `f` occupies times
/// `[10f, 10f + 10)`, with the rising clock edge at `10f + 5`.
///
/// # Errors
/// I/O errors of `w`.
pub fn write_vcd(aig: &Aig, trace: &Trace, w: &mut impl Write) -> io::Result<()> {
    let vals = trace.simulate(aig);
    let mut names: Vec<String> = vec!["clk".into()];
    for i in 0..aig.num_inputs() {
        names.push(
            aig.input_name(InputId::from_raw(i as u32))
                .map_or_else(|| format!("i{i}"), sanitize),
        );
    }
    for i in 0..aig.num_latches() {
        names.push(
            aig.latch_name(LatchId::from_raw(i as u32))
                .map_or_else(|| format!("l{i}"), sanitize),
        );
    }
    for i in 0..aig.num_outputs() {
        names.push(
            aig.output_name(OutputId::from_raw(i as u32))
                .map_or_else(|| format!("o{i}"), sanitize),
        );
    }
    let nbad = vals.bad.first().map_or(0, Vec::len);
    for i in 0..nbad {
        names.push(format!("bad{i}"));
    }
    writeln!(w, "$version FerriteEDA eda-verify $end")?;
    writeln!(w, "$timescale 1ns $end")?;
    writeln!(
        w,
        "$scope module {} $end",
        sanitize(aig.model_name().unwrap_or("top"))
    )?;
    for (k, n) in names.iter().enumerate() {
        writeln!(w, "$var wire 1 {} {} $end", vcd_id(k), n)?;
    }
    writeln!(w, "$upscope $end")?;
    writeln!(w, "$enddefinitions $end")?;
    let mut prev: Vec<Option<bool>> = vec![None; names.len()];
    for f in 0..trace.len() {
        let mut cur = vec![false];
        cur.extend(
            trace.inputs[f]
                .iter()
                .copied()
                .chain(std::iter::repeat(false))
                .take(aig.num_inputs()),
        );
        cur.extend_from_slice(&vals.states[f]);
        cur.extend_from_slice(&vals.outputs[f]);
        cur.extend_from_slice(&vals.bad[f]);
        writeln!(w, "#{}", 10 * f)?;
        for (k, &v) in cur.iter().enumerate() {
            if prev[k] != Some(v) {
                writeln!(w, "{}{}", u8::from(v), vcd_id(k))?;
                prev[k] = Some(v);
            }
        }
        writeln!(w, "#{}", 10 * f + 5)?;
        writeln!(w, "1{}", vcd_id(0))?;
        prev[0] = Some(true);
    }
    writeln!(w, "#{}", 10 * trace.len())?;
    Ok(())
}

/// Ternary (0/1/X) simulation used to lift concrete states to cubes
/// (Eén, Mishchenko & Brayton, "Efficient implementation of property
/// directed reachability", FMCAD 2011, §4).
#[derive(Debug)]
pub(crate) struct Ternary {
    order: Vec<AigNode>,
    val: Vec<u8>,
}

pub(crate) const T0: u8 = 0;
pub(crate) const T1: u8 = 1;
pub(crate) const TX: u8 = 2;

impl Ternary {
    pub(crate) fn new(aig: &Aig, roots: &[AigLit]) -> Self {
        let nodes: Vec<AigNode> = roots.iter().map(|l| l.node()).collect();
        Self {
            order: aig.dfs_post_order(&nodes),
            val: vec![T0; aig.num_nodes()],
        }
    }

    #[inline]
    fn lit(&self, l: AigLit) -> u8 {
        let v = self.val[l.node().index()];
        if v == TX || !l.is_compl() { v } else { 1 - v }
    }

    pub(crate) fn set(&mut self, n: AigNode, v: u8) {
        self.val[n.index()] = v;
    }

    pub(crate) fn eval(&mut self, aig: &Aig) {
        for i in 0..self.order.len() {
            let n = self.order[i];
            let (a, b) = (self.lit(aig.fanin0(n)), self.lit(aig.fanin1(n)));
            self.val[n.index()] = if a == T0 || b == T0 {
                T0
            } else if a == T1 && b == T1 {
                T1
            } else {
                TX
            };
        }
    }

    pub(crate) fn value(&self, l: AigLit) -> u8 {
        self.lit(l)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use eda_ir::LatchInit;

    #[test]
    fn replay_and_vcd() {
        let mut g = Aig::new();
        let en = g.add_named_input("en");
        let (l, q) = g.add_latch(LatchInit::Zero);
        let nx = g.xor(q, en);
        g.set_latch_next(l, nx);
        g.add_output(q);
        let t = Trace {
            init: vec![false],
            inputs: vec![vec![true], vec![false], vec![false]],
        };
        let v = t.simulate(&g);
        assert_eq!(v.states, vec![vec![false], vec![true], vec![true]]);
        assert!(t.violates(&g));
        let t0 = Trace {
            init: vec![false],
            inputs: vec![vec![false]],
        };
        assert!(!t0.violates(&g));
        let mut buf = Vec::new();
        write_vcd(&g, &t, &mut buf).unwrap();
        let s = String::from_utf8(buf).unwrap();
        assert!(s.contains("$var wire 1 \" en $end"));
        assert!(s.contains("#25"));
        assert_eq!(vcd_id(0), "!");
        assert_eq!(vcd_id(94), "!!");
    }

    #[test]
    fn ternary_propagates_x() {
        let mut g = Aig::new();
        let a = g.add_input();
        let b = g.add_input();
        let o = g.and(a, b);
        let mut t = Ternary::new(&g, &[o]);
        t.set(a.node(), T0);
        t.set(b.node(), TX);
        t.eval(&g);
        assert_eq!(t.value(o), T0);
        assert_eq!(t.value(!o), T1);
        t.set(a.node(), T1);
        t.eval(&g);
        assert_eq!(t.value(o), TX);
    }
}
