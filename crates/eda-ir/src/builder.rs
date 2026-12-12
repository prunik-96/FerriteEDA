//! Logic builders on top of [`Aig::and`].
//!
//! Word-level operands are slices of literals, **least-significant bit
//! first**. All builders go through structural hashing, so building the
//! same function twice yields the same literals.
//!
//! | Builder | ANDs | Depth |
//! |---|---|---|
//! | `or`, `and` | 1 | 1 |
//! | `xor`, `xnor`, `mux` | 3 | 2 |
//! | `maj` | 4 | 3 |
//! | `and_n`/`or_n` (balanced) | n−1 | ⌈log₂ n⌉ |
//! | ripple adder (n bits) | ≈7n | Θ(n) |
//! | Kogge–Stone adder (Kogge & Stone, IEEE TC 1973) | Θ(n log n) | Θ(log n) |
//! | array multiplier (n×m) | Θ(n·m) | Θ(n + m) |

use crate::aig::Aig;
use crate::lit::AigLit;

impl Aig {
    /// `a ∨ b`.
    pub fn or(&mut self, a: AigLit, b: AigLit) -> AigLit {
        !self.and(!a, !b)
    }

    /// `a ⊕ b` as `(a∧¬b) ∨ (¬a∧b)`.
    pub fn xor(&mut self, a: AigLit, b: AigLit) -> AigLit {
        let x = self.and(a, !b);
        let y = self.and(!a, b);
        self.or(x, y)
    }

    /// `¬(a ⊕ b)`.
    pub fn xnor(&mut self, a: AigLit, b: AigLit) -> AigLit {
        !self.xor(a, b)
    }

    /// `s ? t : e`.
    pub fn mux(&mut self, s: AigLit, t: AigLit, e: AigLit) -> AigLit {
        let x = self.and(s, t);
        let y = self.and(!s, e);
        self.or(x, y)
    }

    /// Majority of three: `(a∧b) ∨ (c∧(a∨b))`.
    pub fn maj(&mut self, a: AigLit, b: AigLit, c: AigLit) -> AigLit {
        let ab = self.and(a, b);
        let aob = self.or(a, b);
        let t = self.and(c, aob);
        self.or(ab, t)
    }

    /// Balanced N-input AND (`TRUE` for an empty slice).
    pub fn and_n(&mut self, lits: &[AigLit]) -> AigLit {
        self.reduce_balanced(lits, AigLit::TRUE, Self::and)
    }

    /// Balanced N-input OR (`FALSE` for an empty slice).
    pub fn or_n(&mut self, lits: &[AigLit]) -> AigLit {
        self.reduce_balanced(lits, AigLit::FALSE, Self::or)
    }

    /// Balanced N-input XOR / parity (`FALSE` for an empty slice).
    pub fn xor_n(&mut self, lits: &[AigLit]) -> AigLit {
        self.reduce_balanced(lits, AigLit::FALSE, Self::xor)
    }

    fn reduce_balanced(
        &mut self,
        lits: &[AigLit],
        empty: AigLit,
        op: fn(&mut Self, AigLit, AigLit) -> AigLit,
    ) -> AigLit {
        if lits.is_empty() {
            return empty;
        }
        let mut layer = lits.to_vec();
        let mut next = Vec::with_capacity(layer.len().div_ceil(2));
        while layer.len() > 1 {
            next.clear();
            for pair in layer.chunks(2) {
                next.push(if pair.len() == 2 {
                    op(self, pair[0], pair[1])
                } else {
                    pair[0]
                });
            }
            std::mem::swap(&mut layer, &mut next);
        }
        layer[0]
    }

    /// Half adder: `(a ⊕ b, a ∧ b)`.
    pub fn half_adder(&mut self, a: AigLit, b: AigLit) -> (AigLit, AigLit) {
        (self.xor(a, b), self.and(a, b))
    }

    /// Full adder: `(a ⊕ b ⊕ c, maj(a, b, c))`.
    pub fn full_adder(&mut self, a: AigLit, b: AigLit, c: AigLit) -> (AigLit, AigLit) {
        let ab = self.xor(a, b);
        let sum = self.xor(ab, c);
        let g = self.and(a, b);
        let p = self.and(ab, c);
        (sum, self.or(g, p))
    }

    /// Ripple-carry adder. Operands are zero-extended to the longer width.
    /// Returns `(sum, carry_out)`, `sum.len() = max(a.len(), b.len())`.
    pub fn ripple_adder(
        &mut self,
        a: &[AigLit],
        b: &[AigLit],
        cin: AigLit,
    ) -> (Vec<AigLit>, AigLit) {
        let n = a.len().max(b.len());
        let mut carry = cin;
        let mut sum = Vec::with_capacity(n);
        for i in 0..n {
            let x = a.get(i).copied().unwrap_or(AigLit::FALSE);
            let y = b.get(i).copied().unwrap_or(AigLit::FALSE);
            let (s, c) = self.full_adder(x, y, carry);
            sum.push(s);
            carry = c;
        }
        (sum, carry)
    }

    /// Kogge–Stone parallel-prefix adder (Kogge & Stone, IEEE Trans.
    /// Computers C-22(8), 1973). Depth `O(log n)`, size `O(n log n)`.
    /// Returns `(sum, carry_out)`.
    pub fn kogge_stone_adder(
        &mut self,
        a: &[AigLit],
        b: &[AigLit],
        cin: AigLit,
    ) -> (Vec<AigLit>, AigLit) {
        let n = a.len().max(b.len());
        if n == 0 {
            return (Vec::new(), cin);
        }
        let bit = |v: &[AigLit], i: usize| v.get(i).copied().unwrap_or(AigLit::FALSE);
        let p: Vec<AigLit> = (0..n).map(|i| self.xor(bit(a, i), bit(b, i))).collect();
        let mut g: Vec<AigLit> = (0..n).map(|i| self.and(bit(a, i), bit(b, i))).collect();
        // Fold the carry-in into position 0: G0 = g0 ∨ (p0 ∧ cin).
        let t = self.and(p[0], cin);
        g[0] = self.or(g[0], t);
        let mut pp = p.clone();
        let mut d = 1;
        while d < n {
            let (gp, ppp) = (g.clone(), pp.clone());
            for i in d..n {
                let t = self.and(ppp[i], gp[i - d]);
                g[i] = self.or(gp[i], t);
                pp[i] = self.and(ppp[i], ppp[i - d]);
            }
            d *= 2;
        }
        // c_0 = cin, c_{i+1} = G_i.
        let mut sum = Vec::with_capacity(n);
        sum.push(self.xor(p[0], cin));
        for i in 1..n {
            sum.push(self.xor(p[i], g[i - 1]));
        }
        (sum, g[n - 1])
    }

    /// Two's complement subtraction `a − b`. Returns `(difference, no_borrow)`
    /// where `no_borrow` is the adder's carry out (1 iff `a ≥ b` unsigned).
    pub fn subtract(&mut self, a: &[AigLit], b: &[AigLit]) -> (Vec<AigLit>, AigLit) {
        let n = a.len().max(b.len());
        let nb: Vec<AigLit> = (0..n)
            .map(|i| !b.get(i).copied().unwrap_or(AigLit::FALSE))
            .collect();
        self.ripple_adder(a, &nb, AigLit::TRUE)
    }

    /// Word equality.
    pub fn equal(&mut self, a: &[AigLit], b: &[AigLit]) -> AigLit {
        let n = a.len().max(b.len());
        let bits: Vec<AigLit> = (0..n)
            .map(|i| {
                let x = a.get(i).copied().unwrap_or(AigLit::FALSE);
                let y = b.get(i).copied().unwrap_or(AigLit::FALSE);
                self.xnor(x, y)
            })
            .collect();
        self.and_n(&bits)
    }

    /// Magnitude comparator `a < b` (unsigned, or two's complement if
    /// `signed`). Operands are extended to equal width (zero- or
    /// sign-extended respectively).
    pub fn less_than(&mut self, a: &[AigLit], b: &[AigLit], signed: bool) -> AigLit {
        let n = a.len().max(b.len());
        if n == 0 {
            return AigLit::FALSE;
        }
        let ext = |v: &[AigLit], i: usize| {
            v.get(i).copied().unwrap_or_else(|| {
                if signed {
                    v.last().copied().unwrap_or(AigLit::FALSE)
                } else {
                    AigLit::FALSE
                }
            })
        };
        let mut x: Vec<AigLit> = (0..n).map(|i| ext(a, i)).collect();
        let mut y: Vec<AigLit> = (0..n).map(|i| ext(b, i)).collect();
        if signed {
            // Flipping the sign bits maps two's complement order to unsigned order.
            x[n - 1] = !x[n - 1];
            y[n - 1] = !y[n - 1];
        }
        // Serial comparator from LSB: lt_{i+1} = (¬x_i ∧ y_i) ∨ (¬(x_i ⊕ y_i) ∧ lt_i).
        let mut lt = AigLit::FALSE;
        for i in 0..n {
            let strictly = self.and(!x[i], y[i]);
            let same = self.xnor(x[i], y[i]);
            let keep = self.and(same, lt);
            lt = self.or(strictly, keep);
        }
        lt
    }

    /// Array multiplier (row-wise accumulation of partial products with
    /// ripple adders; Baugh–Wooley is not needed for unsigned operands).
    /// Returns `a.len() + b.len()` product bits.
    pub fn array_multiplier(&mut self, a: &[AigLit], b: &[AigLit]) -> Vec<AigLit> {
        let (n, m) = (a.len(), b.len());
        let mut acc: Vec<AigLit> = vec![AigLit::FALSE; n + m];
        for (i, &bi) in b.iter().enumerate() {
            let row: Vec<AigLit> = a.iter().map(|&aj| self.and(aj, bi)).collect();
            // acc[i .. i+n+1] += row
            let window: Vec<AigLit> = acc[i..i + n].to_vec();
            let (s, c) = self.ripple_adder(&window, &row, AigLit::FALSE);
            acc[i..i + n].copy_from_slice(&s);
            if i + n < n + m {
                acc[i + n] = c;
            }
        }
        acc
    }

    /// Adds word inputs: `n` fresh primary inputs named `name[i]`.
    pub fn add_word_input(&mut self, name: &str, n: usize) -> Vec<AigLit> {
        (0..n)
            .map(|i| self.add_named_input(&format!("{name}[{i}]")))
            .collect()
    }

    /// Adds word outputs named `name[i]`.
    pub fn add_word_output(&mut self, name: &str, bits: &[AigLit]) {
        for (i, &b) in bits.iter().enumerate() {
            self.add_named_output(&format!("{name}[{i}]"), b);
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::Aig;
    use crate::lit::AigLit;

    #[test]
    fn small_gate_counts() {
        let mut g = Aig::new();
        let (a, b, c) = (g.add_input(), g.add_input(), g.add_input());
        let x = g.xor(a, b);
        assert_eq!(g.num_ands(), 3);
        let _ = g.mux(c, a, b);
        assert_eq!(g.num_ands(), 6);
        assert_eq!(g.and_n(&[]), AigLit::TRUE);
        assert_eq!(g.or_n(&[x]), x);
        g.check().unwrap();
    }
}
