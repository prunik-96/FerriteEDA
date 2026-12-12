//! The order in which mappers visit an AIG with structural choices.
//!
//! A mapper over a choice network (Chatterjee, Mishchenko, Brayton, Wang,
//! Kam, *Reducing structural bias in technology mapping*, ICCAD 2005;
//! ABC's `If_ManPerformMappingRound` and `Nf_ManPerformMapping`) treats a
//! choice class as one node: its cut set is the union of the cut sets of
//! all members (with the member's phase applied to the cut functions), and
//! every reference to a member is a reference to the class. Cut sets are
//! computed bottom-up, so the classes must be visited in a topological
//! order of the *class graph*: one node per class, with an edge from the
//! class of each fanin of each member to the member's class.
//! [`eda_ir::Aig::add_choice`] keeps that graph acyclic and
//! [`eda_ir::Aig::check`] verifies it; [`class_order`] computes the order.
//!
//! Without choices every AND is its own class and the order is a
//! topological order of the ANDs reachable from the sinks.

use crate::MapError;
use eda_ir::{Aig, AigLit, AigNode};

/// The class literal of `l`: `l` with its node replaced by the
/// representative of its choice class (and the member's phase applied),
/// or `l` itself if the node is a representative or in no class.
///
/// Complexity: `O(1)`.
#[must_use]
pub fn class_lit(aig: &Aig, l: AigLit) -> AigLit {
    match aig.choice_repr(l.node()) {
        Some(r) => r ^ l.is_compl(),
        None => l,
    }
}

/// The choice classes reachable from the sinks of `aig`, named by their
/// representatives, in topological order of the class graph: every class
/// comes after the classes of the fanins of all its members.
///
/// The order is a DFS post-order from the sinks in
/// [`Aig::for_each_sink`] order, visiting for each class the representative
/// and then its members in [`Aig::choices`] order, fanin 0 before fanin 1;
/// it depends only on the graph. Members of a class are not listed
/// (iterate them with [`Aig::choices`]). Classes reached only through
/// constants and inputs are not ANDs and are not listed. Iterative.
///
/// Complexity: `O(n + m)` time and `O(n)` memory for `n` nodes and `m`
/// choice members.
///
/// # Errors
/// [`MapError::CyclicChoices`] if the class graph has a cycle, which
/// [`Aig::check`] also reports.
pub fn class_order(aig: &Aig) -> Result<Vec<AigNode>, MapError> {
    const NEW: u8 = 0;
    const OPEN: u8 = 1;
    const DONE: u8 = 2;
    let mut state = vec![NEW; aig.num_nodes()];
    let mut order = Vec::new();
    // Each frame is an open class and the start of its pending children
    // in `kids`; a frame's children sit above those of the frames below.
    let mut frames: Vec<(AigNode, usize)> = Vec::new();
    let mut kids: Vec<AigNode> = Vec::new();
    let open = |c: AigNode,
                state: &mut [u8],
                frames: &mut Vec<(AigNode, usize)>,
                kids: &mut Vec<AigNode>| {
        state[c.index()] = OPEN;
        let base = kids.len();
        for m in std::iter::once(c).chain(aig.choices(c).map(AigLit::node)) {
            if let Some((a, b)) = aig.fanins(m) {
                for f in [a, b] {
                    let k = class_lit(aig, f).node();
                    if aig.is_and(k) {
                        kids.push(k);
                    }
                }
            }
        }
        // Popped from the end: reverse so fanin 0 of the representative
        // is visited first.
        kids[base..].reverse();
        frames.push((c, base));
    };
    let mut roots = Vec::new();
    aig.for_each_sink(|l| roots.push(class_lit(aig, l).node()));
    for r in roots {
        if !aig.is_and(r) || state[r.index()] != NEW {
            continue;
        }
        open(r, &mut state, &mut frames, &mut kids);
        while let Some(&(c, base)) = frames.last() {
            if kids.len() > base {
                let Some(k) = kids.pop() else { break };
                match state[k.index()] {
                    NEW => open(k, &mut state, &mut frames, &mut kids),
                    OPEN => return Err(MapError::CyclicChoices(k)),
                    _ => {}
                }
            } else {
                frames.pop();
                state[c.index()] = DONE;
                order.push(c);
            }
        }
    }
    Ok(order)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    /// Checks that `order` lists each reachable class once, after the
    /// classes of all fanins of all its members.
    fn check_order(aig: &Aig, order: &[AigNode]) {
        let mut pos = vec![usize::MAX; aig.num_nodes()];
        for (i, &c) in order.iter().enumerate() {
            assert_eq!(pos[c.index()], usize::MAX, "{c:?} listed twice");
            assert!(aig.choice_repr(c).is_none(), "{c:?} is a member");
            pos[c.index()] = i;
        }
        for (i, &c) in order.iter().enumerate() {
            for m in std::iter::once(c).chain(aig.choices(c).map(AigLit::node)) {
                let (a, b) = aig.fanins(m).unwrap();
                for f in [a, b] {
                    let k = class_lit(aig, f).node();
                    if aig.is_and(k) {
                        assert!(pos[k.index()] < i, "{k:?} not before {c:?}");
                    }
                }
            }
        }
        aig.for_each_sink(|l| {
            let k = class_lit(aig, l).node();
            assert!(!aig.is_and(k) || pos[k.index()] != usize::MAX);
        });
    }

    #[test]
    fn without_choices_it_is_a_topological_order_of_the_live_cone() {
        let mut g = Aig::new();
        let x = g.add_inputs(4);
        let a = g.xor(x[0], x[1]);
        let b = g.maj(a, x[2], x[3]);
        let _dangling = g.and(x[0], x[3]);
        g.add_output(!b);
        g.add_output(x[2]);
        let order = class_order(&g).unwrap();
        check_order(&g, &order);
        // The dangling AND is not reachable from a sink.
        assert_eq!(order.len(), g.dfs_from_sinks(false).len());
        assert_eq!(order, g.dfs_from_sinks(false));
    }

    #[test]
    fn classes_come_after_the_fanins_of_all_members() {
        // Two structures of the same 3-input XOR; the second becomes a
        // choice of the first, and an output uses the member.
        let mut g = Aig::new();
        let x = g.add_inputs(4);
        let p = g.xor(x[0], x[1]);
        let r = g.xor(p, x[2]);
        let q = g.xor(x[1], x[2]);
        let m = g.xor(x[0], q);
        let top = g.and(m, x[3]);
        g.add_output(r);
        g.add_output(top);
        // xor() may return a complemented literal; normalise to `repr ≡ alt`.
        let alt = m ^ r.is_compl();
        g.add_choice(r.node(), alt).unwrap();
        g.check().unwrap();
        let order = class_order(&g).unwrap();
        check_order(&g, &order);
        // The member's own cone (q) is mapped too, before the class.
        let pos = |n: AigNode| order.iter().position(|&c| c == n).unwrap();
        assert!(pos(q.node()) < pos(r.node()));
        assert!(pos(r.node()) < pos(top.node()));
        assert!(!order.contains(&m.node()));
        // The member's literal maps to the class literal of the same function.
        assert_eq!(class_lit(&g, m), r);
        assert_eq!(class_lit(&g, !m), !r);
    }

    #[test]
    fn a_cyclic_class_graph_is_an_error() {
        // y joins x's class; then x is rewired to depend on y through z,
        // which `Aig::replace` allows and `Aig::check` reports.
        let mut g = Aig::new();
        let i = g.add_inputs(6);
        let w = g.and(i[0], i[1]);
        let x = g.and(w, i[2]);
        let y = g.and(i[3], i[4]);
        g.add_output(x);
        g.add_choice(x.node(), y).unwrap();
        let z = g.and(y, i[5]);
        g.add_output(z);
        g.replace(w.node(), z).unwrap();
        assert!(g.check().is_err());
        assert!(matches!(class_order(&g), Err(MapError::CyclicChoices(_))));
    }

    #[test]
    fn dch_output_is_ordered_and_deterministic() {
        let mut g = Aig::new();
        let x = g.add_inputs(8);
        let y = g.add_inputs(8);
        let (sum, carry) = g.ripple_adder(&x, &y, AigLit::FALSE);
        for l in sum {
            g.add_output(l);
        }
        g.add_output(carry);
        let mut ctx = eda_synth::PassCtx::new();
        ctx.verify = eda_synth::VerifyMode::Off;
        eda_synth::run(&mut g, "dch", &mut ctx).unwrap();
        assert!(g.num_choices() > 0);
        let order = class_order(&g).unwrap();
        check_order(&g, &order);
        assert_eq!(order, class_order(&g.clone()).unwrap());
    }
}
