//! Structural choices (ABC `dch`): several optimised versions of the
//! graph are merged into one, and nodes proven equivalent become choice
//! classes ([`eda_ir::Aig::add_choice`]) for a choice-aware mapper.
//!
//! Three snapshots: the input, `resyn2` of it, and `resyn2` of that (ABC
//! `Dar_ManChoiceSynthesis`, which runs `Dar_ManCompress2`, the same
//! sequence). The most optimised snapshot comes first, so its nodes
//! represent their classes and the outputs keep its structure (ABC swaps
//! the first and last snapshot for the same reason). The others are
//! imported over the same inputs and latches, the union is reduced
//! functionally ([`eda_verify::fraig()`], which proves every equivalence
//! by simulation and SAT; `-C n` conflicts per query, default 1000 as in
//! ABC), and every node is added to the class of the first node with the
//! same function, with its phase. A member that would make classes cyclic
//! is left out (ABC `Dch_ObjCheckTfi`); classes equivalent to an input or
//! a constant are not formed.
//!
//! Unlike the other passes the result is larger than the input: the
//! alternatives stay in the graph as choice members until a later pass
//! clears them (every other pass starts with
//! [`eda_ir::Aig::clear_choices`]), so `dch` belongs at the end of a
//! script, right before mapping.
//!
//! Sources: Chatterjee, Mishchenko, Brayton, Wang, Kam, *Reducing
//! structural bias in technology mapping*, ICCAD 2005; ABC `Dch_ComputeChoices`,
//! `Dch_DeriveChoiceAig` (`src/proof/dch`).
//!
//! Complexity: two `resyn2` runs, a FRAIG of the union (about three times
//! the input) and one cycle check per member (`O(cone)` each).

use crate::{Budget, Pass, PassCtx, PassId, PassOptions, SynthError, VerifyMode, parse_script};
use eda_core::hash::FxHashMap;
use eda_core::telemetry::PhaseStats;
use eda_ir::{Aig, AigLit, AigNode, IrError, analysis};
use eda_verify::FraigOptions;
use std::collections::hash_map::Entry;

/// The script that produces each further snapshot.
pub const SNAPSHOT_SCRIPT: &str = "resyn2";

/// Default conflict limit per equivalence query (ABC `dch -C`).
pub const DEFAULT_CONFLICTS: u64 = 1000;

/// The choice-computation pass, `dch` (`-C n`: conflicts per query).
#[derive(Copy, Clone, Debug, Default)]
pub struct Dch;

impl Pass for Dch {
    fn id(&self) -> PassId {
        PassId::Dch
    }

    fn name(&self) -> &'static str {
        "dch"
    }

    fn flags(&self) -> &'static str {
        "C"
    }

    fn run(&self, aig: &mut Aig, opts: &PassOptions, ctx: &mut PassCtx) -> Result<(), SynthError> {
        let conflicts = opts
            .conflicts
            .or(ctx.budget.conflicts)
            .unwrap_or(DEFAULT_CONFLICTS);
        dch(aig, conflicts, ctx).map(|_| ())
    }
}

/// Counters of one [`dch`] run.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DchStats {
    /// Nodes of the union of the snapshots before reduction.
    pub union_ands: usize,
    /// Classes with at least one member.
    pub classes: usize,
    /// Members added to classes.
    pub choices: usize,
    /// Equivalent nodes left out because they would make classes cyclic.
    pub rejected: usize,
}

/// Copies the AND nodes of `src` into `dst`, over `dst`'s inputs and
/// latches (matched by position); returns nothing, the copies stay as
/// dangling nodes until they join choice classes.
fn import(dst: &mut Aig, src: &Aig) {
    let mut map = vec![AigLit::INVALID; src.num_nodes()];
    map[0] = AigLit::FALSE;
    for (i, &n) in src.inputs().iter().enumerate() {
        map[n.index()] = dst.inputs()[i].lit();
    }
    for (i, l) in src.latches().iter().enumerate() {
        map[l.node.index()] = dst.latches()[i].node.lit();
    }
    for n in analysis::topo_order(src) {
        let (a, b) = (src.fanin0(n), src.fanin1(n));
        let x = map[a.node().index()] ^ a.is_compl();
        let y = map[b.node().index()] ^ b.is_compl();
        map[n.index()] = dst.and(x, y);
    }
}

/// Computes structural choices for `aig` in place (see the module
/// documentation); the result is compacted and keeps the function of
/// every sink.
///
/// # Errors
/// [`SynthError::Verify`] if the reduction cannot run; errors of the
/// snapshot passes.
pub fn dch(aig: &mut Aig, conflicts: u64, ctx: &PassCtx) -> Result<DchStats, SynthError> {
    aig.clear_choices();
    let _ = aig.compact();
    let steps = parse_script(SNAPSHOT_SCRIPT)?;
    let mut sub = PassCtx {
        seed: ctx.seed,
        budget: Budget {
            time: None,
            conflicts: ctx.budget.conflicts,
        },
        verify: VerifyMode::Off,
        stats: PhaseStats::default(),
        cancel: ctx.cancel.clone(),
        deadline: ctx.deadline,
    };
    let mut snapshot = |g: &Aig| -> Result<Aig, SynthError> {
        let mut h = g.clone();
        for s in &steps {
            s.pass.pass().run(&mut h, &s.options, &mut sub)?;
        }
        Ok(h)
    };
    let s1 = snapshot(aig)?;
    let s2 = snapshot(&s1)?;
    // The most optimised snapshot first: its nodes come first in index
    // order and become the representatives.
    let mut t = s2;
    import(&mut t, &s1);
    import(&mut t, aig);
    let mut stats = DchStats {
        union_ands: t.num_ands(),
        ..DchStats::default()
    };
    let o = FraigOptions {
        seed: ctx.seed ^ FraigOptions::default().seed,
        conflict_limit: Some(conflicts),
        ..FraigOptions::default()
    };
    let r = eda_verify::fraig(&t, &o)?;
    // Reduced node → (representative, its phase relative to the node).
    let mut first: FxHashMap<AigNode, (AigNode, bool)> = FxHashMap::default();
    let nodes: Vec<AigNode> = t.and_nodes().collect();
    for n in nodes {
        let m = r.map[n.index()];
        if !m.is_valid() || !r.aig.is_and(m.node()) {
            continue;
        }
        match first.entry(m.node()) {
            Entry::Vacant(e) => {
                e.insert((n, m.is_compl()));
            }
            Entry::Occupied(e) => {
                let (repr, phase) = *e.get();
                let alt = n.lit() ^ (m.is_compl() != phase);
                match t.add_choice(repr, alt) {
                    Ok(()) => stats.choices += 1,
                    Err(IrError::InvalidChoice { .. }) => stats.rejected += 1,
                    Err(e) => return Err(e.into()),
                }
            }
        }
    }
    let _ = t.compact();
    stats.classes = t.and_nodes().filter(|&n| t.is_choice_repr(n)).count();
    *aig = t;
    Ok(stats)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;
    use eda_ir::sim::{self, Patterns};

    #[test]
    fn choices_are_equivalent_and_outputs_keep_their_function() {
        // A ripple-carry adder: rewriting changes its structure, so the
        // snapshots differ and classes form.
        let mut g = Aig::new();
        let a = g.add_inputs(6);
        let b = g.add_inputs(6);
        let mut c = AigLit::FALSE;
        for i in 0..6 {
            let p = g.xor(a[i], b[i]);
            let s = g.xor(p, c);
            let gn = g.and(a[i], b[i]);
            let prop = g.and(p, c);
            c = g.or(gn, prop);
            g.add_output(s);
        }
        g.add_output(c);
        let before = sim::exhaustive(&g).unwrap();
        let mut h = g.clone();
        let stats = dch(&mut h, DEFAULT_CONFLICTS, &PassCtx::new()).unwrap();
        h.check().unwrap();
        assert_eq!(sim::exhaustive(&h).unwrap(), before);
        assert!(stats.union_ands >= g.num_ands());
        let pats = Patterns::random_for(&h, 4, 7);
        let v = sim::simulate(&h, &pats).unwrap();
        let mut members = 0;
        for n in h.and_nodes().collect::<Vec<_>>() {
            if !h.is_choice_repr(n) {
                continue;
            }
            for m in h.choices(n).collect::<Vec<_>>() {
                members += 1;
                for w in 0..4 {
                    assert_eq!(v.lit_word(m, w), v.word(n, w), "{n:?} vs {m:?}");
                }
            }
        }
        assert_eq!(members, h.num_choices());
    }
}
