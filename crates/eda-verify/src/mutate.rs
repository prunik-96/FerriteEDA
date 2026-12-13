//! Function-preserving random rewriting and fault injection, used to test
//! equivalence checkers (and synthesis passes) on realistic structural
//! diversity.
//!
//! Rewrites are applied while rebuilding the graph in topological order
//! without two-level structural hashing, so they survive: reassociation of
//! AND chains, distribution of an AND over an OR, Shannon expansion around a
//! random earlier signal, and double-rail XOR re-encoding. Each preserves
//! the function exactly.

use eda_core::DetRng;
use eda_ir::analysis::topo_order;
use eda_ir::{Aig, AigLit, AigNode, LatchId, StrashConfig};

fn rebuild(
    src: &Aig,
    seed: u64,
    mut f: impl FnMut(&mut Aig, &mut DetRng, AigNode, AigLit, AigLit, &[AigLit]) -> AigLit,
) -> Aig {
    let mut rng = DetRng::seed_from_u64(seed);
    let mut g = Aig::with_config(StrashConfig { two_level: false });
    let mut map = vec![AigLit::INVALID; src.num_nodes()];
    map[0] = AigLit::FALSE;
    for &n in src.inputs() {
        map[n.index()] = g.add_input();
    }
    let ids: Vec<LatchId> = src
        .latches()
        .iter()
        .map(|l| {
            let (id, q) = g.add_latch(l.init);
            map[l.node.index()] = q;
            id
        })
        .collect();
    let mut pool: Vec<AigLit> = map.iter().copied().filter(|l| l.is_valid()).collect();
    for n in topo_order(src) {
        let (x, y) = (src.fanin0(n), src.fanin1(n));
        let a = map[x.node().index()] ^ x.is_compl();
        let b = map[y.node().index()] ^ y.is_compl();
        let r = f(&mut g, &mut rng, n, a, b, &pool);
        map[n.index()] = r;
        pool.push(r);
    }
    let m = |l: AigLit| map[l.node().index()] ^ l.is_compl();
    for &o in src.outputs() {
        g.add_output(m(o));
    }
    for (id, l) in ids.into_iter().zip(src.latches()) {
        g.set_latch_next(id, m(l.next));
        g.set_latch_enable(id, l.enable.map(m));
        g.set_latch_reset(
            id,
            l.reset.map(|r| eda_ir::Reset {
                signal: m(r.signal),
                ..r
            }),
        );
    }
    for &b in src.bad() {
        g.add_bad(m(b));
    }
    for &c in src.constraints() {
        g.add_constraint(m(c));
    }
    g
}

/// Returns a functionally equivalent copy of `aig` in which about
/// `percent`% of the AND nodes are rewritten.
#[must_use]
pub fn random_rewrite(aig: &Aig, seed: u64, percent: u32) -> Aig {
    let p = u64::from(percent.min(100));
    rebuild(aig, seed, |g, rng, _, a, b, pool| {
        if rng.below(100) >= p {
            return g.and(a, b);
        }
        match rng.below(4) {
            // a·b = a₁·(a₂·b) when a = a₁·a₂.
            0 => match g.fanins(a.node()) {
                Some((a1, a2)) if !a.is_compl() => {
                    let t = g.and(a2, b);
                    g.and(a1, t)
                }
                _ => g.and(b, a),
            },
            // b·(p ∨ q) = b·p ∨ b·q when a = ¬(¬p·¬q).
            1 => match g.fanins(a.node()) {
                Some((np, nq)) if a.is_compl() => {
                    let l = g.and(b, !np);
                    let r = g.and(b, !nq);
                    g.or(l, r)
                }
                _ => g.and(a, b),
            },
            // Shannon expansion around an earlier signal s.
            2 => {
                let s = pool[rng.below_usize(pool.len())];
                let x = g.and(a, b);
                let hi = g.and(s, x);
                let lo = g.and(!s, x);
                g.or(hi, lo)
            }
            // a·b = (a ⊕ ¬b)·a re-encoded: a·b = a·¬(a ⊕ b).
            _ => {
                let x = g.xor(a, b);
                g.and(a, !x)
            }
        }
    })
}

/// Returns a copy of `aig` with one AND node's first fanin complemented
/// (the node is chosen pseudo-randomly), together with that node. The fault
/// may be masked; callers decide observability by simulation.
#[must_use]
pub fn inject_fault(aig: &Aig, seed: u64) -> (Aig, Option<AigNode>) {
    let ands: Vec<AigNode> = topo_order(aig);
    if ands.is_empty() {
        return (aig.clone(), None);
    }
    let mut rng = DetRng::seed_from_u64(seed);
    let victim = ands[rng.below_usize(ands.len())];
    let g = rebuild(aig, seed, |g, _, n, a, b, _| {
        if n == victim {
            g.and(!a, b)
        } else {
            g.and(a, b)
        }
    });
    (g, Some(victim))
}

#[cfg(test)]
mod tests {
    use super::*;
    use eda_ir::sim::exhaustive;

    #[test]
    fn rewrites_preserve_function() {
        let mut g = Aig::new();
        let ins: Vec<AigLit> = (0..6).map(|_| g.add_input()).collect();
        let (s, c) = g.ripple_adder(&ins[..3], &ins[3..], AigLit::FALSE);
        for o in s {
            g.add_output(o);
        }
        g.add_output(c);
        let want = exhaustive(&g).unwrap();
        for seed in 0..20 {
            let h = random_rewrite(&g, seed, 60);
            assert!(h.check().is_ok());
            assert_eq!(exhaustive(&h).unwrap(), want, "seed {seed}");
        }
        let (f, v) = inject_fault(&g, 3);
        assert!(v.is_some());
        assert_eq!(f.num_outputs(), g.num_outputs());
    }
}
