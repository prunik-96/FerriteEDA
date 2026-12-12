//! Sum-of-products covers and factored forms of functions of up to 16
//! variables, for refactoring.
//!
//! * [`isop`]: irredundant SOP of an interval `L ⊆ f ⊆ U` by the
//!   Minato–Morreale recursion (Minato, *Fast generation of prime-
//!   irredundant covers from binary decision diagrams*, IEICE 1993; ABC
//!   `Kit_TruthIsop`). `O(2^n / 64 · 3^n)` worst case, fast in practice for
//!   `n ≤ 12`.
//! * [`factor`]: algebraic factoring of a cover with quick divisors and
//!   literal factoring (Brayton, *Factoring logic functions*, IBM J. R&D
//!   1987, `GFACTOR`; ABC `Dec_Factor`).
//! * [`Form::to_gates`]: a factored form as a gate list (see `dag`),
//!   products and sums built as balanced trees.
//!
//! Truth tables are `Vec<u64>` of `max(1, 2^n / 64)` words; variable `i`
//! is bit `i` of the minterm index, and tables of fewer than six variables
//! are replicated across the word.

use eda_ir::tt::VAR_MASKS;

/// Words of an `n`-variable table.
pub(crate) fn words(n: usize) -> usize {
    if n <= 6 { 1 } else { 1 << (n - 6) }
}

/// The projection of variable `i` among `n`.
pub(crate) fn var(n: usize, i: usize) -> Vec<u64> {
    var_words(words(n), i)
}

/// A product of literals: `pos`/`neg` are the variables appearing
/// positively/negatively.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub(crate) struct Cube {
    pub(crate) pos: u16,
    pub(crate) neg: u16,
}

impl Cube {
    const ONE: Self = Self { pos: 0, neg: 0 };

    fn contains(self, other: Self) -> bool {
        other.pos & !self.pos == 0 && other.neg & !self.neg == 0
    }

    fn without(self, other: Self) -> Self {
        Self {
            pos: self.pos & !other.pos,
            neg: self.neg & !other.neg,
        }
    }

    fn lit(l: u8) -> Self {
        let bit = 1u16 << (l >> 1);
        if l & 1 == 1 {
            Self { pos: 0, neg: bit }
        } else {
            Self { pos: bit, neg: 0 }
        }
    }

    /// Literals as `2 · var + negated`, in increasing order.
    fn lits(self) -> impl Iterator<Item = u8> {
        (0..16u8).flat_map(move |v| {
            let p = (self.pos >> v) & 1 == 1;
            let n = (self.neg >> v) & 1 == 1;
            [p.then_some(2 * v), n.then_some(2 * v + 1)]
                .into_iter()
                .flatten()
        })
    }
}

/// An irredundant SOP `C` with `lower ⊆ C ⊆ upper` over `n ≤ 16`
/// variables (`upper ⊇ lower` required; tables of `words(n)` words).
pub(crate) fn isop(lower: &[u64], upper: &[u64], n: usize) -> Vec<Cube> {
    let mut cubes = Vec::new();
    if n <= 6 {
        // Tables of fewer than six variables are replicated.
        let _ = isop6(lower[0], upper[0], n, &mut cubes);
    } else {
        let mut out = vec![0u64; lower.len()];
        isop_words(lower, upper, n, &mut out, &mut cubes);
    }
    cubes
}

/// Minato–Morreale on one word: `l`, `u` are functions of variables
/// below `limit` (≤ 6), replicated over the word. Returns the cover's
/// function, replicated likewise.
fn isop6(l: u64, u: u64, limit: usize, cubes: &mut Vec<Cube>) -> u64 {
    if l == 0 {
        return 0;
    }
    if u == u64::MAX {
        cubes.push(Cube::ONE);
        return u64::MAX;
    }
    let cof = |t: u64, i: usize, side: bool| {
        let (m, s) = (VAR_MASKS[i], 1u32 << i);
        if side {
            (t & m) | ((t & m) >> s)
        } else {
            (t & !m) | ((t & !m) << s)
        }
    };
    let dep = |t: u64, i: usize| cof(t, i, false) != cof(t, i, true);
    let Some(x) = (0..limit).rev().find(|&i| dep(l, i) || dep(u, i)) else {
        // A constant interval that is neither 0 nor 1 cannot occur when
        // l ⊆ u.
        cubes.push(Cube::ONE);
        return u64::MAX;
    };
    let (l0, l1, u0, u1) = (
        cof(l, x, false),
        cof(l, x, true),
        cof(u, x, false),
        cof(u, x, true),
    );
    let start = cubes.len();
    let r0 = isop6(l0 & !u1, u0, x, cubes);
    for c in &mut cubes[start..] {
        c.neg |= 1 << x;
    }
    let mid = cubes.len();
    let r1 = isop6(l1 & !u0, u1, x, cubes);
    for c in &mut cubes[mid..] {
        c.pos |= 1 << x;
    }
    let rs = isop6((l0 & !r0) | (l1 & !r1), u0 & u1, x, cubes);
    let m = VAR_MASKS[x];
    (r0 & !m) | (r1 & m) | rs
}

/// Minato–Morreale over `words(n)` words, `n > 6`: the top variable splits
/// the tables into halves. Writes the cover's function into `out`.
fn isop_words(l: &[u64], u: &[u64], n: usize, out: &mut [u64], cubes: &mut Vec<Cube>) {
    if n <= 6 {
        let r = isop6(l[0], u[0], n, cubes);
        out[0] = r;
        return;
    }
    if l.iter().all(|&w| w == 0) {
        out.fill(0);
        return;
    }
    if u.iter().all(|&w| w == u64::MAX) {
        cubes.push(Cube::ONE);
        out.fill(u64::MAX);
        return;
    }
    let h = l.len() / 2;
    let x = n - 1;
    let (l0, l1) = l.split_at(h);
    let (u0, u1) = u.split_at(h);
    if l0 == l1 && u0 == u1 {
        // Independent of the top variable.
        let (o0, o1) = out.split_at_mut(h);
        isop_words(l0, u0, n - 1, o0, cubes);
        o1.copy_from_slice(o0);
        return;
    }
    let a: Vec<u64> = l0.iter().zip(u1).map(|(a, b)| a & !b).collect();
    let mut r0 = vec![0u64; h];
    let start = cubes.len();
    isop_words(&a, u0, n - 1, &mut r0, cubes);
    for c in &mut cubes[start..] {
        c.neg |= 1 << x;
    }
    let b: Vec<u64> = l1.iter().zip(u0).map(|(a, b)| a & !b).collect();
    let mut r1 = vec![0u64; h];
    let mid = cubes.len();
    isop_words(&b, u1, n - 1, &mut r1, cubes);
    for c in &mut cubes[mid..] {
        c.pos |= 1 << x;
    }
    let ln: Vec<u64> = (0..h)
        .map(|i| (l0[i] & !r0[i]) | (l1[i] & !r1[i]))
        .collect();
    let un: Vec<u64> = (0..h).map(|i| u0[i] & u1[i]).collect();
    let mut rs = vec![0u64; h];
    isop_words(&ln, &un, n - 1, &mut rs, cubes);
    let (o0, o1) = out.split_at_mut(h);
    for i in 0..h {
        o0[i] = r0[i] | rs[i];
        o1[i] = r1[i] | rs[i];
    }
}

/// The projection of variable `x` as a table of `w` words.
fn var_words(w: usize, x: usize) -> Vec<u64> {
    if x < 6 {
        vec![VAR_MASKS[x]; w]
    } else {
        (0..w)
            .map(|j| if (j >> (x - 6)) & 1 == 1 { u64::MAX } else { 0 })
            .collect()
    }
}

/// A factored form.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Form {
    Const(bool),
    /// Literal `2 · var + negated`.
    Lit(u8),
    And(Vec<Form>),
    Or(Vec<Form>),
}

impl Form {
    /// Number of literal occurrences.
    #[cfg(test)]
    pub(crate) fn num_lits(&self) -> usize {
        match self {
            Self::Const(_) => 0,
            Self::Lit(_) => 1,
            Self::And(v) | Self::Or(v) => v.iter().map(Self::num_lits).sum(),
        }
    }

    /// The form as gates over `inputs` variables (see `dag`): returns the
    /// gate list and output literal; `complement` negates the output.
    pub(crate) fn to_gates(&self, inputs: usize, complement: bool) -> (Vec<[u32; 2]>, u32) {
        let mut gates = Vec::new();
        let out = self.emit(inputs as u32, &mut gates);
        (gates, out ^ u32::from(complement))
    }

    fn emit(&self, k: u32, gates: &mut Vec<[u32; 2]>) -> u32 {
        match self {
            Self::Const(b) => u32::from(*b),
            Self::Lit(l) => 2 * (1 + u32::from(l >> 1)) + u32::from(l & 1),
            Self::And(v) => {
                let lits: Vec<u32> = v.iter().map(|f| f.emit(k, gates)).collect();
                and_tree(k, lits, gates)
            }
            Self::Or(v) => {
                let lits: Vec<u32> = v.iter().map(|f| f.emit(k, gates) ^ 1).collect();
                and_tree(k, lits, gates) ^ 1
            }
        }
    }
}

/// AND of `lits` as a balanced tree (constants folded): the first half
/// and the second half recursively, as ABC's `Kit_SopFactorTrivial_rec`,
/// so sub-sums of consecutive cubes appear as nodes.
fn and_tree(k: u32, mut lits: Vec<u32>, gates: &mut Vec<[u32; 2]>) -> u32 {
    if lits.contains(&0) {
        return 0;
    }
    lits.retain(|&l| l != 1);
    if lits.is_empty() {
        return 1;
    }
    halves(k, &lits, gates)
}

fn halves(k: u32, lits: &[u32], gates: &mut Vec<[u32; 2]>) -> u32 {
    if lits.len() == 1 {
        return lits[0];
    }
    let (a, b) = lits.split_at(lits.len() / 2);
    let x = halves(k, a, gates);
    let y = halves(k, b, gates);
    gates.push([x, y]);
    2 * (k + gates.len() as u32)
}

fn lit_counts(f: &[Cube]) -> [u32; 32] {
    let mut c = [0u32; 32];
    for cube in f {
        let mut p = cube.pos;
        while p != 0 {
            c[2 * p.trailing_zeros() as usize] += 1;
            p &= p - 1;
        }
        let mut q = cube.neg;
        while q != 0 {
            c[2 * q.trailing_zeros() as usize + 1] += 1;
            q &= q - 1;
        }
    }
    c
}

/// The most frequent literal occurring in at least two cubes (smallest on
/// ties).
fn best_literal(f: &[Cube]) -> Option<u8> {
    let c = lit_counts(f);
    let mut best = (1u32, None);
    for (l, &n) in c.iter().enumerate() {
        if n > best.0 {
            best = (n, Some(l as u8));
        }
    }
    best.1
}

fn common_cube(f: &[Cube]) -> Cube {
    f.iter().fold(
        Cube {
            pos: u16::MAX,
            neg: u16::MAX,
        },
        |a, c| Cube {
            pos: a.pos & c.pos,
            neg: a.neg & c.neg,
        },
    )
}

fn make_cube_free(f: &[Cube]) -> Vec<Cube> {
    let c = common_cube(f);
    f.iter().map(|x| x.without(c)).collect()
}

/// Algebraic division: `f = q · d + r`.
fn divide(f: &[Cube], d: &[Cube]) -> (Vec<Cube>, Vec<Cube>) {
    let mut q: Option<Vec<Cube>> = None;
    for &dc in d {
        let mut part: Vec<Cube> = f
            .iter()
            .filter(|c| c.contains(dc))
            .map(|c| c.without(dc))
            .collect();
        part.sort_unstable();
        part.dedup();
        q = Some(match q {
            None => part,
            Some(prev) => prev.into_iter().filter(|c| part.contains(c)).collect(),
        });
    }
    let q = q.unwrap_or_default();
    let mut prod = Vec::with_capacity(q.len() * d.len());
    for &a in &q {
        for &b in d {
            prod.push(Cube {
                pos: a.pos | b.pos,
                neg: a.neg | b.neg,
            });
        }
    }
    let r = f.iter().copied().filter(|c| !prod.contains(c)).collect();
    (q, r)
}

/// A level-0 kernel reached by repeatedly dividing by the most frequent
/// literal (`QUICK_DIVISOR`).
fn quick_divisor(f: &[Cube]) -> Option<Vec<Cube>> {
    let mut d = make_cube_free(f);
    best_literal(&d)?;
    while let Some(l) = best_literal(&d) {
        let lc = Cube::lit(l);
        d = d
            .iter()
            .filter(|c| c.contains(lc))
            .map(|c| c.without(lc))
            .collect();
        d = make_cube_free(&d);
    }
    (d.len() >= 2).then_some(d)
}

fn product(c: Cube) -> Form {
    let lits: Vec<Form> = c.lits().map(Form::Lit).collect();
    match lits.len() {
        0 => Form::Const(true),
        1 => lits.into_iter().next().unwrap_or(Form::Const(true)),
        _ => Form::And(lits),
    }
}

fn or2(a: Form, b: Form) -> Form {
    match (a, b) {
        (Form::Const(false), x) | (x, Form::Const(false)) => x,
        (Form::Const(true), _) | (_, Form::Const(true)) => Form::Const(true),
        (Form::Or(mut x), Form::Or(y)) => {
            x.extend(y);
            Form::Or(x)
        }
        (Form::Or(mut x), y) | (y, Form::Or(mut x)) => {
            x.push(y);
            Form::Or(x)
        }
        (x, y) => Form::Or(vec![x, y]),
    }
}

fn and2(a: Form, b: Form) -> Form {
    match (a, b) {
        (Form::Const(true), x) | (x, Form::Const(true)) => x,
        (Form::Const(false), _) | (_, Form::Const(false)) => Form::Const(false),
        (Form::And(mut x), Form::And(y)) => {
            x.extend(y);
            Form::And(x)
        }
        (Form::And(mut x), y) | (y, Form::And(mut x)) => {
            x.push(y);
            Form::And(x)
        }
        (x, y) => Form::And(vec![x, y]),
    }
}

/// Factors the cover `f` (`GFACTOR` with quick divisors).
pub(crate) fn factor(f: &[Cube]) -> Form {
    if f.is_empty() {
        return Form::Const(false);
    }
    if f.contains(&Cube::ONE) {
        return Form::Const(true);
    }
    if f.len() == 1 {
        return product(f[0]);
    }
    let common = common_cube(f);
    if common != Cube::ONE {
        return and2(product(common), factor(&make_cube_free(f)));
    }
    let Some(d) = quick_divisor(f) else {
        // No literal is shared: a plain sum of products.
        return f.iter().map(|&c| product(c)).fold(Form::Const(false), or2);
    };
    let (q, _) = divide(f, &d);
    if q.len() == 1 {
        return literal_factor(f, q[0]);
    }
    let q = make_cube_free(&q);
    let (d2, r2) = divide(f, &q);
    if d2.is_empty() || r2.len() >= f.len() {
        return literal_factor(f, common_cube(f));
    }
    if common_cube(&d2) == Cube::ONE {
        or2(and2(factor(&q), factor(&d2)), factor(&r2))
    } else {
        literal_factor(f, common_cube(&d2))
    }
}

/// `f = l · (f / l) + r` for the literal of `c` most frequent in `f`.
fn literal_factor(f: &[Cube], c: Cube) -> Form {
    let counts = lit_counts(f);
    let l = c
        .lits()
        .max_by_key(|&l| (counts[usize::from(l)], std::cmp::Reverse(l)))
        .or_else(|| best_literal(f));
    let Some(l) = l.filter(|&l| counts[usize::from(l)] >= 2) else {
        return f.iter().map(|&c| product(c)).fold(Form::Const(false), or2);
    };
    let (q, r) = divide(f, &[Cube::lit(l)]);
    or2(and2(Form::Lit(l), factor(&q)), factor(&r))
}

/// Factored forms of `f` and of its complement (the flag marks the
/// complement); callers evaluate both, since which one reuses existing
/// logic depends on the graph.
pub(crate) fn forms(f: &[u64], n: usize) -> [(Form, bool); 2] {
    let nf: Vec<u64> = f.iter().map(|w| !w).collect();
    [
        (factor(&isop(f, f, n)), false),
        (factor(&isop(&nf, &nf, n)), true),
    ]
}

/// The form of [`forms`] with fewer literals (`f` on ties).
#[cfg(test)]
pub(crate) fn best_form(f: &[u64], n: usize) -> (Form, bool) {
    let [pos, neg] = forms(f, n);
    if neg.0.num_lits() < pos.0.num_lits() {
        neg
    } else {
        pos
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;
    use eda_core::DetRng;

    fn eval_cover(c: &[Cube], n: usize) -> Vec<u64> {
        let mut out = vec![0u64; words(n)];
        for cube in c {
            let mut t = vec![u64::MAX; words(n)];
            for v in 0..n {
                let x = var(n, v);
                for (w, x) in t.iter_mut().zip(&x) {
                    if (cube.pos >> v) & 1 == 1 {
                        *w &= x;
                    }
                    if (cube.neg >> v) & 1 == 1 {
                        *w &= !x;
                    }
                }
            }
            for (o, w) in out.iter_mut().zip(&t) {
                *o |= w;
            }
        }
        out
    }

    fn eval_gates(gates: &[[u32; 2]], out: u32, n: usize) -> Vec<u64> {
        let mut vals: Vec<Vec<u64>> = vec![vec![0; words(n)]];
        for v in 0..n {
            vals.push(var(n, v));
        }
        let lit = |vals: &[Vec<u64>], l: u32| -> Vec<u64> {
            let t = &vals[(l >> 1) as usize];
            if l & 1 == 1 {
                t.iter().map(|w| !w).collect()
            } else {
                t.clone()
            }
        };
        for g in gates {
            let (a, b) = (lit(&vals, g[0]), lit(&vals, g[1]));
            vals.push(a.iter().zip(&b).map(|(a, b)| a & b).collect());
        }
        lit(&vals, out)
    }

    fn random_table(rng: &mut DetRng, n: usize) -> Vec<u64> {
        let mut t: Vec<u64> = (0..words(n)).map(|_| rng.next_u64()).collect();
        if n < 6 {
            t[0] = eda_ir::tt::replicate(t[0], n);
        }
        t
    }

    #[test]
    fn covers_and_forms_compute_the_function() {
        let mut rng = DetRng::seed_from_u64(3);
        for n in 1..=9 {
            for _ in 0..40 {
                let mut f = random_table(&mut rng, n);
                if rng.next_bool() {
                    // Sparser functions factor more.
                    let g = random_table(&mut rng, n);
                    for (a, b) in f.iter_mut().zip(&g) {
                        *a &= b;
                    }
                }
                let c = isop(&f, &f, n);
                assert_eq!(eval_cover(&c, n), f, "isop, n = {n}");
                let (form, compl) = best_form(&f, n);
                let (gates, out) = form.to_gates(n, compl);
                assert_eq!(eval_gates(&gates, out, n), f, "form, n = {n}");
            }
        }
    }

    #[test]
    fn factoring_shares_literals() {
        // ab + ac + ad = a(b + c + d): 4 literals instead of 6.
        let n = 4;
        let x: Vec<Vec<u64>> = (0..n).map(|i| var(n, i)).collect();
        let f: Vec<u64> = (0..1)
            .map(|w| x[0][w] & (x[1][w] | x[2][w] | x[3][w]))
            .collect();
        let (form, compl) = best_form(&f, n);
        assert_eq!(form.num_lits(), 4, "{form:?} {compl}");
        // (a + b)(c + d) = ac + ad + bc + bd: factored back to 4 literals.
        let g: Vec<u64> = (0..1)
            .map(|w| (x[0][w] | x[1][w]) & (x[2][w] | x[3][w]))
            .collect();
        let (form, _) = best_form(&g, n);
        assert_eq!(form.num_lits(), 4, "{form:?}");
    }
}
