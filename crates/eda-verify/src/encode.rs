//! Tseitin encoding of AIGs into a [`SatBackend`].
//!
//! Encoding is *lazy*: only the transitive fanin of the literals actually
//! queried is translated, each AND node contributing three clauses
//! (Tseitin 1968). [`Encoder`] handles one copy of a graph whose combinational
//! inputs are bound by the caller; [`Unroller`] handles time-frame expansion
//! for bounded model checking and induction. All created variables are
//! frozen so the solver never eliminates them between incremental calls.
//!
//! Cost: `O(|TFI|)` clauses and time per first query of a cone.

use eda_ir::{Aig, AigLit, AigNode, LatchInit, NodeKind};
use eda_sat::{Lit, SatBackend};

const NONE: u32 = u32::MAX;

/// Creates a fresh frozen variable and returns its positive literal.
pub fn fresh<S: SatBackend + ?Sized>(s: &mut S) -> Lit {
    let v = s.new_var();
    s.freeze(v);
    v.pos()
}

/// Adds clauses for `x ↔ a ∧ b`.
pub fn and_clauses<S: SatBackend + ?Sized>(s: &mut S, x: Lit, a: Lit, b: Lit) {
    s.add_clause(&[!x, a]);
    s.add_clause(&[!x, b]);
    s.add_clause(&[x, !a, !b]);
}

/// Adds clauses for `x ↔ a ⊕ b`.
pub fn xor_clauses<S: SatBackend + ?Sized>(s: &mut S, x: Lit, a: Lit, b: Lit) {
    s.add_clause(&[!x, a, b]);
    s.add_clause(&[!x, !a, !b]);
    s.add_clause(&[x, !a, b]);
    s.add_clause(&[x, a, !b]);
}

/// Returns a literal equivalent to the disjunction of `lits` (a fresh
/// variable with `x ↔ ∨ lits`, or the constant false literal when empty).
pub fn or_lit<S: SatBackend + ?Sized>(s: &mut S, lits: &[Lit], const_true: Lit) -> Lit {
    match lits {
        [] => !const_true,
        [l] => *l,
        _ => {
            let x = fresh(s);
            let mut big = vec![!x];
            big.extend_from_slice(lits);
            s.add_clause(&big);
            for &l in lits {
                s.add_clause(&[x, !l]);
            }
            x
        }
    }
}

/// A literal that is true in every model (created on first use).
#[derive(Clone, Copy, Debug, Default)]
pub struct ConstTrue(Option<Lit>);

impl ConstTrue {
    /// The literal, creating it with a unit clause if needed.
    pub fn get<S: SatBackend + ?Sized>(&mut self, s: &mut S) -> Lit {
        if let Some(t) = self.0 {
            return t;
        }
        let t = fresh(s);
        s.add_clause(&[t]);
        self.0 = Some(t);
        t
    }
}

/// Lazy encoder for one copy of an AIG.
#[derive(Clone, Debug, Default)]
pub struct Encoder {
    map: Vec<u32>,
    t: ConstTrue,
}

impl Encoder {
    /// Empty encoder.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    fn ensure(&mut self, n: usize) {
        if self.map.len() < n {
            self.map.resize(n, NONE);
        }
    }

    /// Binds a combinational input (or any node) to a solver literal.
    pub fn bind(&mut self, n: AigNode, l: Lit) {
        self.ensure(n.index() + 1);
        self.map[n.index()] = l.code();
    }

    /// The literal of `n` if already encoded.
    #[must_use]
    pub fn get(&self, n: AigNode) -> Option<Lit> {
        self.map
            .get(n.index())
            .filter(|&&c| c != NONE)
            .map(|&c| Lit::from_code(c))
    }

    /// The constant-true literal.
    pub fn const_true<S: SatBackend + ?Sized>(&mut self, s: &mut S) -> Lit {
        self.t.get(s)
    }

    /// Encodes `l` (and its cone). Unbound inputs and latches get fresh
    /// variables. `O(|new cone|)`.
    pub fn lit<S: SatBackend + ?Sized>(&mut self, aig: &Aig, s: &mut S, l: AigLit) -> Lit {
        self.ensure(aig.num_nodes());
        let root = l.node();
        if self.map[root.index()] == NONE {
            let mut stack = vec![(root, false)];
            while let Some((n, expanded)) = stack.pop() {
                if self.map[n.index()] != NONE {
                    continue;
                }
                match aig.kind(n) {
                    NodeKind::Const0 => {
                        let t = self.t.get(s);
                        self.map[0] = (!t).code();
                    }
                    NodeKind::And => {
                        let (a, b) = (aig.fanin0(n), aig.fanin1(n));
                        if expanded {
                            let la = Lit::from_code(self.map[a.node().index()]);
                            let lb = Lit::from_code(self.map[b.node().index()]);
                            let la = if a.is_compl() { !la } else { la };
                            let lb = if b.is_compl() { !lb } else { lb };
                            let x = fresh(s);
                            and_clauses(s, x, la, lb);
                            self.map[n.index()] = x.code();
                        } else {
                            stack.push((n, true));
                            for c in [b.node(), a.node()] {
                                if self.map[c.index()] == NONE {
                                    stack.push((c, false));
                                }
                            }
                        }
                    }
                    _ => {
                        let x = fresh(s);
                        self.map[n.index()] = x.code();
                    }
                }
            }
        }
        let x = Lit::from_code(self.map[root.index()]);
        if l.is_compl() { !x } else { x }
    }
}

/// How latches are initialised in frame 0 of an [`Unroller`].
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum InitMode {
    /// Latches take their reset values (`X` stays free): BMC base case.
    Reset,
    /// Latches are unconstrained: induction step case.
    Free,
}

/// Time-frame expansion of a sequential AIG with plain latches (enables and
/// resets lowered; see [`eda_ir::Aig::lower_latch_controls`]).
#[derive(Clone, Debug)]
pub struct Unroller {
    frames: Vec<Vec<u32>>,
    init: InitMode,
    t: ConstTrue,
}

impl Unroller {
    /// New unroller.
    #[must_use]
    pub fn new(init: InitMode) -> Self {
        Self {
            frames: Vec::new(),
            init,
            t: ConstTrue::default(),
        }
    }

    /// Number of frames created so far.
    #[must_use]
    pub fn num_frames(&self) -> usize {
        self.frames.len()
    }

    /// Constant-true literal.
    pub fn const_true<S: SatBackend + ?Sized>(&mut self, s: &mut S) -> Lit {
        self.t.get(s)
    }

    /// Literal of `n` in frame `f` if encoded.
    #[must_use]
    pub fn get(&self, f: usize, n: AigNode) -> Option<Lit> {
        self.frames
            .get(f)
            .and_then(|fr| fr.get(n.index()))
            .filter(|&&c| c != NONE)
            .map(|&c| Lit::from_code(c))
    }

    /// Encodes `l` at frame `f` (creating frames as needed).
    /// `O(|new cone across frames|)`.
    pub fn lit<S: SatBackend + ?Sized>(
        &mut self,
        aig: &Aig,
        s: &mut S,
        f: usize,
        l: AigLit,
    ) -> Lit {
        let n = aig.num_nodes();
        while self.frames.len() <= f {
            self.frames.push(vec![NONE; n]);
        }
        let root = l.node();
        if self.frames[f][root.index()] == NONE {
            let mut stack = vec![(f, root, false)];
            while let Some((fr, node, expanded)) = stack.pop() {
                if self.frames[fr][node.index()] != NONE {
                    continue;
                }
                let lit_of = |frames: &[Vec<u32>], fr: usize, x: AigLit| {
                    let b = Lit::from_code(frames[fr][x.node().index()]);
                    if x.is_compl() { !b } else { b }
                };
                match aig.kind(node) {
                    NodeKind::Const0 => {
                        let t = self.t.get(s);
                        self.frames[fr][0] = (!t).code();
                    }
                    NodeKind::Input | NodeKind::Dead | NodeKind::Pending => {
                        let x = fresh(s);
                        self.frames[fr][node.index()] = x.code();
                    }
                    NodeKind::Latch => {
                        let Some(id) = aig.latch_index(node) else {
                            let x = fresh(s);
                            self.frames[fr][node.index()] = x.code();
                            continue;
                        };
                        let latch = aig.latch(id);
                        if fr == 0 {
                            let x = match (self.init, latch.init) {
                                (InitMode::Reset, LatchInit::Zero) => !self.t.get(s),
                                (InitMode::Reset, LatchInit::One) => self.t.get(s),
                                _ => fresh(s),
                            };
                            self.frames[0][node.index()] = x.code();
                        } else if expanded {
                            let x = lit_of(&self.frames, fr - 1, latch.next);
                            self.frames[fr][node.index()] = x.code();
                        } else {
                            stack.push((fr, node, true));
                            if self.frames[fr - 1][latch.next.node().index()] == NONE {
                                stack.push((fr - 1, latch.next.node(), false));
                            }
                        }
                    }
                    NodeKind::And => {
                        let (a, b) = (aig.fanin0(node), aig.fanin1(node));
                        if expanded {
                            let la = lit_of(&self.frames, fr, a);
                            let lb = lit_of(&self.frames, fr, b);
                            let x = fresh(s);
                            and_clauses(s, x, la, lb);
                            self.frames[fr][node.index()] = x.code();
                        } else {
                            stack.push((fr, node, true));
                            for c in [b.node(), a.node()] {
                                if self.frames[fr][c.index()] == NONE {
                                    stack.push((fr, c, false));
                                }
                            }
                        }
                    }
                }
            }
        }
        let x = Lit::from_code(self.frames[f][root.index()]);
        if l.is_compl() { !x } else { x }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use eda_sat::{SolveResult, Solver};

    #[test]
    fn encoder_matches_simulation() {
        let mut g = Aig::new();
        let a = g.add_input();
        let b = g.add_input();
        let c = g.add_input();
        let x = g.xor(a, b);
        let m = g.mux(c, x, !a);
        let mut s = Solver::new();
        let mut e = Encoder::new();
        let lm = e.lit(&g, &mut s, m);
        for bits in 0..8u32 {
            let ins: Vec<Lit> = [a, b, c]
                .iter()
                .enumerate()
                .map(|(i, &l)| {
                    let v = e.lit(&g, &mut s, l);
                    if bits >> i & 1 == 1 { v } else { !v }
                })
                .collect();
            let (va, vb, vc) = (bits & 1 == 1, bits & 2 != 0, bits & 4 != 0);
            let want = if vc { va ^ vb } else { !va };
            assert_eq!(s.solve_with(&ins), SolveResult::Sat);
            assert_eq!(s.value(lm), Some(want));
        }
    }

    #[test]
    fn unroller_counts() {
        // 2-bit counter; bit1 is 1 first at frame 2.
        let mut g = Aig::new();
        let (l0, q0) = g.add_latch(LatchInit::Zero);
        let (l1, q1) = g.add_latch(LatchInit::Zero);
        g.set_latch_next(l0, !q0);
        let n1 = g.xor(q1, q0);
        g.set_latch_next(l1, n1);
        let mut s = Solver::new();
        let mut u = Unroller::new(InitMode::Reset);
        for f in 0..4 {
            let b = u.lit(&g, &mut s, f, q1);
            let r = s.solve_with(&[b]);
            assert_eq!(r == SolveResult::Sat, f == 2 || f == 3, "frame {f}");
        }
        assert_eq!(u.num_frames(), 4);
    }
}
