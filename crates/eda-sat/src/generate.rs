//! Generators of classic CNF families for tests, benchmarks and fuzzing.

use eda_core::DetRng;

use crate::dimacs::Cnf;
use crate::types::{Lit, Var};

/// Uniform random `k`-SAT with `n` variables and `m` clauses (distinct
/// variables within a clause). The threshold ratio for 3-SAT is ≈ 4.26.
#[must_use]
pub fn random_ksat(n: usize, m: usize, k: usize, seed: u64) -> Cnf {
    let mut rng = DetRng::seed_from_u64(seed);
    let k = k.min(n);
    let mut cnf = Cnf {
        num_vars: n,
        clauses: Vec::with_capacity(m),
    };
    let mut vars: Vec<u32> = Vec::with_capacity(k);
    for _ in 0..m {
        vars.clear();
        while vars.len() < k {
            let v = rng.below_usize(n) as u32;
            if !vars.contains(&v) {
                vars.push(v);
            }
        }
        cnf.clauses.push(
            vars.iter()
                .map(|&v| Var::new(v).lit(rng.next_bool()))
                .collect(),
        );
    }
    cnf
}

/// Pigeonhole principle `PHP(p, h)`: `p` pigeons in `h` holes; UNSAT iff
/// `p > h`, and exponentially hard for resolution (Haken 1985).
#[must_use]
pub fn pigeonhole(pigeons: usize, holes: usize) -> Cnf {
    let x = |p: usize, h: usize| Var::new((p * holes + h) as u32);
    let mut cnf = Cnf {
        num_vars: pigeons * holes,
        clauses: Vec::new(),
    };
    for p in 0..pigeons {
        cnf.clauses
            .push((0..holes).map(|h| x(p, h).pos()).collect());
    }
    for h in 0..holes {
        for p in 0..pigeons {
            for q in p + 1..pigeons {
                cnf.clauses.push(vec![x(p, h).neg(), x(q, h).neg()]);
            }
        }
    }
    cnf
}

/// Appends clauses for `out ↔ a ⊕ b`.
pub fn xor_gate(cnf: &mut Cnf, out: Lit, a: Lit, b: Lit) {
    cnf.add_clause(&[!out, a, b]);
    cnf.add_clause(&[!out, !a, !b]);
    cnf.add_clause(&[out, !a, b]);
    cnf.add_clause(&[out, a, !b]);
}

/// Two XOR chains over the same `n` inputs in different orders, asserted
/// to differ — an UNSAT equivalence-checking miter. With a random order this
/// is a parity (Tseitin-like) family whose resolution refutations grow
/// exponentially (Urquhart 1987); CDCL without Gaussian elimination needs
/// roughly 3× more conflicts per four extra inputs, which makes it a good
/// scaling benchmark.
#[must_use]
pub fn xor_chain_miter(n: usize, seed: u64) -> Cnf {
    let mut rng = DetRng::seed_from_u64(seed);
    let mut cnf = Cnf {
        num_vars: n,
        clauses: Vec::new(),
    };
    let mut next = n as u32;
    let mut fresh = |cnf: &mut Cnf| {
        let v = Var::new(next);
        next += 1;
        cnf.num_vars = cnf.num_vars.max(next as usize);
        v.pos()
    };
    let inputs: Vec<Lit> = (0..n as u32).map(|v| Var::new(v).pos()).collect();
    let mut perm = inputs.clone();
    rng.shuffle(&mut perm);
    let mut chain = |cnf: &mut Cnf, xs: &[Lit]| {
        let mut acc = xs[0];
        for &x in &xs[1..] {
            let o = fresh(cnf);
            xor_gate(cnf, o, acc, x);
            acc = o;
        }
        acc
    };
    let a = chain(&mut cnf, &inputs);
    let b = chain(&mut cnf, &perm);
    let d = fresh(&mut cnf);
    xor_gate(&mut cnf, d, a, b);
    cnf.add_clause(&[d]);
    cnf
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shapes() {
        let r = random_ksat(20, 50, 3, 1);
        assert_eq!(r.clauses.len(), 50);
        assert!(r.clauses.iter().all(|c| c.len() == 3));
        let p = pigeonhole(3, 2);
        assert_eq!(p.num_vars, 6);
        assert_eq!(p.clauses.len(), 3 + 2 * 3);
        let m = xor_chain_miter(5, 3);
        assert_eq!(m.num_vars, 5 + 4 + 4 + 1);
    }
}
