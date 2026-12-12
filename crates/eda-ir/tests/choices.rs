//! Choice classes: the fast acyclicity checks of `Aig::add_choice` agree
//! with a reference search, classes survive `compact` and
//! `remove_dangling` unchanged, and `Aig::check` holds throughout.
#![allow(clippy::unwrap_used)]

mod common;

use common::random_aig;
use eda_core::DetRng;
use eda_core::hash::FxHashSet;
use eda_ir::{Aig, AigLit, AigNode, ChoiceScratch};
use proptest::prelude::*;

/// Reference: `target`'s class reached from `from` through fanins and
/// whole classes, with a hash set and only the public API.
fn reaches(g: &Aig, target: AigNode, from: AigNode) -> bool {
    let class = |n: AigNode| g.choice_repr(n).map_or(n, AigLit::node);
    let goal = class(target);
    let mut seen = FxHashSet::default();
    let mut stack = vec![from];
    seen.insert(from);
    while let Some(n) = stack.pop() {
        if class(n) == goal {
            return true;
        }
        let mut next = vec![];
        if let Some((a, b)) = g.fanins(n) {
            next.extend([a.node(), b.node()]);
        }
        let c = class(n);
        next.push(c);
        next.extend(g.choices(c).map(AigLit::node));
        for m in next {
            if seen.insert(m) {
                stack.push(m);
            }
        }
    }
    false
}

/// The classes of `g` as (representative, members) pairs, sorted.
fn classes(g: &Aig) -> Vec<(AigNode, Vec<AigLit>)> {
    g.and_nodes()
        .filter(|&n| g.is_choice_repr(n))
        .map(|n| (n, g.choices(n).collect()))
        .collect()
}

/// Random choice attempts on a random graph (structure only: the tests
/// here do not need the members to be equivalent).
fn with_choices(seed: u64, inputs: usize, ands: usize, attempts: usize) -> (Aig, usize) {
    let mut g = random_aig(seed, inputs, ands, 3, true);
    let mut rng = DetRng::seed_from_u64(seed ^ 0xc401);
    let nodes: Vec<AigNode> = g.and_nodes().collect();
    let mut added = 0;
    if nodes.len() < 2 {
        return (g, 0);
    }
    for _ in 0..attempts {
        let r = nodes[rng.below_usize(nodes.len())];
        let m = nodes[rng.below_usize(nodes.len())];
        let ok_ref = r != m
            && g.choice_repr(r).is_none()
            && g.choice_repr(m).is_none()
            && !g.is_choice_repr(m)
            && !reaches(&g, r, m)
            && !reaches(&g, m, r);
        let res = g.add_choice(r, m.lit() ^ rng.next_bool());
        assert_eq!(res.is_ok(), ok_ref, "add_choice({r:?}, {m:?})");
        added += usize::from(res.is_ok());
        g.check().unwrap();
    }
    (g, added)
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(64))]

    /// `add_choice` accepts exactly the members a reference search
    /// accepts, and the graph stays `check`-clean.
    #[test]
    fn add_choice_matches_reference(seed in any::<u64>(), inputs in 2usize..=6, ands in 2usize..=40) {
        let (g, added) = with_choices(seed, inputs, ands, 30);
        prop_assert_eq!(g.num_choices(), added);
    }

    /// `in_choice_tfi_with` (reused marks) equals `in_choice_tfi` (fresh
    /// hash set) and the reference.
    #[test]
    fn scratch_search_matches(seed in any::<u64>(), ands in 2usize..=40) {
        let (g, _) = with_choices(seed, 4, ands, 20);
        let nodes: Vec<AigNode> = g.and_nodes().collect();
        let mut sc = ChoiceScratch::new();
        for &a in &nodes {
            for &b in &nodes {
                let r = g.in_choice_tfi(a, b);
                prop_assert_eq!(g.in_choice_tfi_with(a, b, &mut sc), r);
                prop_assert_eq!(reaches(&g, a, b), r);
            }
        }
    }

    /// Compaction renumbers without merging, so it carries every class
    /// over with its members in order; `remove_dangling` keeps classes.
    #[test]
    fn compact_carries_classes(seed in any::<u64>(), inputs in 2usize..=6, ands in 2usize..=40) {
        let (mut g, _) = with_choices(seed, inputs, ands, 30);
        let _ = g.remove_dangling();
        g.check().unwrap();
        // Every class left is referenced (a dangling class dies whole).
        for (r, _) in classes(&g) {
            prop_assert!(g.refs(r) > 0, "{:?}", r);
        }
        let before = classes(&g);
        let remap = g.compact();
        g.check().unwrap();
        let after = classes(&g);
        prop_assert_eq!(before.len(), after.len());
        let mapped: Vec<(AigNode, Vec<AigLit>)> = before
            .iter()
            .map(|(r, ms)| {
                let rl = remap.node(*r).unwrap();
                (rl.node(), ms.iter().map(|&m| remap.lit(m).unwrap() ^ rl.is_compl()).collect())
            })
            .collect();
        let mut mapped = mapped;
        mapped.sort();
        let mut after = after;
        after.sort();
        prop_assert_eq!(mapped, after);
    }
}

/// A replacement can close a cycle between classes; `compact` then
/// re-adds members with checks and drops the one that closes it.
#[test]
fn compact_repairs_cyclic_classes() {
    let mut h = Aig::new();
    let [a, b, c, d] = [0; 4].map(|_| h.add_input());
    let r = h.and(a, b);
    let x = h.and(c, d);
    let m = h.and(x, a);
    h.add_output(r);
    h.add_output(m);
    h.add_choice(r.node(), m).unwrap();
    h.check().unwrap();
    h.replace(c.node(), r).unwrap();
    assert!(h.check().is_err());
    let _ = h.compact();
    h.check().unwrap();
    assert_eq!(h.num_choices(), 0);
}

/// Members added in topological order, each before it has fanouts, need
/// only the one search; the result is the same as with both.
#[test]
fn fresh_members_in_topological_order() {
    let mut g = Aig::new();
    let x = g.add_inputs(4);
    let ab = g.and(x[0], x[1]);
    let r = g.and(ab, x[2]);
    g.add_output(r);
    // The same function built the other way round, no fanouts yet.
    let bc = g.and(x[1], x[2]);
    let m = g.and(x[0], bc);
    g.add_choice(r.node(), m).unwrap();
    // A node above the class cannot join it.
    let top = g.and(r, x[3]);
    assert!(g.add_choice(r.node(), top).is_err());
    g.check().unwrap();
    assert_eq!(g.choices(r.node()).collect::<Vec<_>>(), vec![m]);
}
