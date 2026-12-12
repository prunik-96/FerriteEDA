//! Structural choices (ABC `dch`): several optimised versions of the
//! graph are merged into one, and nodes proven equivalent become choice
//! classes ([`eda_ir::Aig::add_choice`]) for a choice-aware mapper.
//!
//! ## Snapshots
//! Three versions of the graph, as ABC's `Dar_NewChoiceSynthesis` (the
//! synthesis step of `dch`): the input, a light script of it
//! ([`SNAPSHOT_SCRIPTS`]`[0]`, ABC `Dar_NewCompress`: `rw; rf; b; rwz`) and
//! `resyn2` of that ([`SNAPSHOT_SCRIPTS`]`[1]`, ABC `Dar_NewCompress2`).
//! The most optimised snapshot comes first, so its nodes represent their
//! classes and the outputs keep its structure (ABC swaps the first and the
//! last snapshot for the same reason). The others are imported over the
//! same inputs and latches.
//!
//! ## Equivalences
//! The union is reduced functionally ([`eda_verify::fraig()`], which proves
//! every equivalence by simulation and SAT; `-C n` conflicts per query,
//! default 1000 as in ABC). Its node map gives the proven classes: every
//! node of the union belongs to the class of its image.
//!
//! ## The choice graph
//! As ABC's `Dch_DeriveChoiceAig`, the result is built afresh, visiting
//! the union in topological order:
//!
//! * a node equivalent to an input or a constant becomes that literal;
//! * every other node is rebuilt over the *representatives* of its
//!   fanins' classes, so equivalent fanins are shared and members that
//!   differ from another member only in which equivalent fanins they use
//!   collapse by structural hashing: what remains are the members a mapper
//!   can tell apart (different fanin classes or phases);
//! * the first node of a class becomes its representative; a later node
//!   whose rebuilt copy is new joins the class, and every node of the
//!   result that refers to it refers to the representative instead.
//!
//! Because the graph is built in topological order, a new member has no
//! fanouts when it joins, so only one direction can close a cycle in the
//! class graph (the representative's class in the member's choice-closed
//! fanin cone); [`eda_ir::Aig::add_choice`] checks just that one with
//! reusable marks, and rejects the member if so (ABC `Dch_ObjCheckTfi`).
//! The final compaction renumbers without merging, so it carries the
//! classes over unchecked.
//!
//! Unlike the other passes the result can be larger than the input: the
//! alternatives stay in the graph as choice members until a later pass
//! clears them (every other pass starts with
//! [`eda_ir::Aig::clear_choices`]), so `dch` belongs at the end of a
//! script, right before mapping.
//!
//! Sources: Chatterjee, Mishchenko, Brayton, Wang, Kam, *Reducing
//! structural bias in technology mapping*, ICCAD 2005; Mishchenko, Chatterjee,
//! Brayton, Een, *Integrating logic synthesis, technology mapping, and
//! retiming*, IWLS 2006; ABC `Dar_NewChoiceSynthesis` (`src/opt/dar`),
//! `Dch_ComputeChoices`, `Dch_DeriveChoiceAig` (`src/proof/dch`).
//!
//! Complexity: the snapshot scripts, a FRAIG of the union (about three
//! times the input), one `O(1)`-expected rebuild per union node and one
//! search of a choice-closed fanin cone per member.

use crate::{Budget, Pass, PassCtx, PassId, PassOptions, SynthError, VerifyMode, parse_script};
use eda_core::telemetry::PhaseStats;
use eda_ir::{Aig, AigLit, IrError, analysis};
use eda_verify::{FraigOptions, FraigResult};
use std::time::{Duration, Instant};

/// The scripts that produce the second and the third snapshot, each run
/// on the previous one (ABC `Dar_NewCompress` and `Dar_NewCompress2`).
pub const SNAPSHOT_SCRIPTS: [&str; 2] = ["rw; rf; b; rwz", "resyn2"];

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

/// Options of [`dch_with`].
#[derive(Clone, Debug)]
pub struct DchOptions {
    /// Conflict limit per equivalence query (ABC `dch -C`, default 1000).
    pub conflicts: u64,
    /// Scripts producing the further snapshots, each run on the previous
    /// snapshot (default [`SNAPSHOT_SCRIPTS`]).
    pub scripts: Vec<String>,
    /// 64-bit words of random simulation before SAT sweeping (ABC
    /// `dch -W`, default 8).
    pub sim_words: usize,
}

impl Default for DchOptions {
    fn default() -> Self {
        Self {
            conflicts: DEFAULT_CONFLICTS,
            scripts: SNAPSHOT_SCRIPTS.iter().map(|s| (*s).to_string()).collect(),
            sim_words: 8,
        }
    }
}

/// Counters of one [`dch`] run.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DchStats {
    /// Nodes of the union of the snapshots before reduction.
    pub union_ands: usize,
    /// Classes with at least one member, in the result.
    pub classes: usize,
    /// Members of those classes (representatives not counted).
    pub choices: usize,
    /// Equivalent nodes left out because they would make classes cyclic.
    pub rejected: usize,
}

/// Wall-clock time of the phases of one [`dch_profiled`] run.
#[derive(Clone, Debug, Default)]
pub struct DchProfile {
    /// The first snapshot script.
    pub snapshot1: Duration,
    /// The second snapshot script.
    pub snapshot2: Duration,
    /// Building the union of the snapshots.
    pub union: Duration,
    /// Functional reduction of the union.
    pub fraig: Duration,
    /// Building the choice graph.
    pub choices: Duration,
    /// Final compaction.
    pub compact: Duration,
}

/// Copies the AND nodes of `src` into `dst`, over `dst`'s inputs and
/// latches (matched by position); the copies stay as dangling nodes.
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
/// documentation) with ABC's defaults and `conflicts` per query; the
/// result is compacted and keeps the function of every sink.
///
/// # Errors
/// [`SynthError::Verify`] if the reduction cannot run; errors of the
/// snapshot passes.
pub fn dch(aig: &mut Aig, conflicts: u64, ctx: &PassCtx) -> Result<DchStats, SynthError> {
    let opts = DchOptions {
        conflicts,
        ..DchOptions::default()
    };
    dch_with(aig, &opts, ctx).map(|(s, _)| s)
}

/// [`dch`] that also reports the time of each phase.
///
/// # Errors
/// As [`dch`].
pub fn dch_profiled(
    aig: &mut Aig,
    conflicts: u64,
    ctx: &PassCtx,
) -> Result<(DchStats, DchProfile), SynthError> {
    let opts = DchOptions {
        conflicts,
        ..DchOptions::default()
    };
    dch_with(aig, &opts, ctx)
}

/// [`dch`] with explicit options; reports the time of each phase.
///
/// # Errors
/// As [`dch`].
pub fn dch_with(
    aig: &mut Aig,
    opts: &DchOptions,
    ctx: &PassCtx,
) -> Result<(DchStats, DchProfile), SynthError> {
    let mut prof = DchProfile::default();
    let mut clock = Instant::now();
    let mut lap = |slot: &mut Duration| {
        let now = Instant::now();
        *slot += now - clock;
        clock = now;
    };
    aig.clear_choices();
    let _ = aig.compact();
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
    // snaps[0] is the input, each further one the script applied to the
    // previous one.
    let mut snaps: Vec<Aig> = vec![aig.clone()];
    for (k, script) in opts.scripts.iter().enumerate() {
        let steps = parse_script(script)?;
        let mut h = snaps[snaps.len() - 1].clone();
        for s in &steps {
            s.pass.pass().run(&mut h, &s.options, &mut sub)?;
        }
        snaps.push(h);
        lap(if k == 0 {
            &mut prof.snapshot1
        } else {
            &mut prof.snapshot2
        });
    }
    // The most optimised snapshot first: its nodes come first in index
    // order and become the representatives; then the others, from the
    // input on (ABC's order after its swap).
    let last = snaps.len() - 1;
    let mut t = snaps.swap_remove(last);
    for s in &snaps {
        import(&mut t, s);
    }
    drop(snaps);
    let mut stats = DchStats {
        union_ands: t.num_ands(),
        ..DchStats::default()
    };
    lap(&mut prof.union);
    let o = FraigOptions {
        sim_words: opts.sim_words.max(1),
        seed: ctx.seed ^ FraigOptions::default().seed,
        conflict_limit: Some(opts.conflicts),
        ..FraigOptions::default()
    };
    let r = eda_verify::fraig(&t, &o)?;
    lap(&mut prof.fraig);
    let mut g = derive(aig, &t, &r, &mut stats)?;
    lap(&mut prof.choices);
    let _ = g.compact();
    lap(&mut prof.compact);
    stats.classes = g.and_nodes().filter(|&n| g.is_choice_repr(n)).count();
    stats.choices = g.num_choices();
    *aig = g;
    Ok((stats, prof))
}

/// Follows `l` through `repr` (node → equivalent literal of an earlier
/// node, `INVALID` if none) to the literal fanouts must use.
#[inline]
fn resolve(repr: &[AigLit], mut l: AigLit) -> AigLit {
    while let Some(&r) = repr.get(l.node().index()) {
        if !r.is_valid() {
            break;
        }
        l = r ^ l.is_compl();
    }
    l
}

/// Builds the choice graph of the union `t` from the classes of its
/// reduction `r` (see the module documentation, "The choice graph"); the
/// result has `shell`'s inputs, latches, names and sinks (those of `t`,
/// mapped), and is not compacted.
fn derive(shell: &Aig, t: &Aig, r: &FraigResult, stats: &mut DchStats) -> Result<Aig, IrError> {
    // An empty copy of the interface: every AND dies once no sink uses it.
    let mut g = shell.clone();
    let _ = g.map_sinks(|_| AigLit::FALSE)?;
    g.reserve(t.num_ands());
    // Union node → equivalent literal of `g` (before resolution).
    let mut map = vec![AigLit::INVALID; t.num_nodes()];
    map[0] = AigLit::FALSE;
    for (i, &n) in t.inputs().iter().enumerate() {
        map[n.index()] = g.inputs()[i].lit();
    }
    for (i, l) in t.latches().iter().enumerate() {
        map[l.node.index()] = g.latches()[i].node.lit();
    }
    // Reduced node (class) → literal of `g` equivalent to it.
    let mut head = vec![AigLit::INVALID; r.aig.num_nodes()];
    head[0] = AigLit::FALSE;
    for (i, &n) in r.aig.inputs().iter().enumerate() {
        head[n.index()] = g.inputs()[i].lit();
    }
    for (i, l) in r.aig.latches().iter().enumerate() {
        head[l.node.index()] = g.latches()[i].node.lit();
    }
    // Node of `g` → literal of the node its fanouts use instead.
    let mut repr: Vec<AigLit> = Vec::with_capacity(g.num_nodes() + t.num_ands());
    for n in t.and_nodes() {
        let m = r.map[n.index()];
        if m.is_valid() && !r.aig.is_and(m.node()) {
            // Equivalent to an input or a constant.
            map[n.index()] = head[m.node().index()] ^ m.is_compl();
            continue;
        }
        let (a, b) = (t.fanin0(n), t.fanin1(n));
        let x = resolve(&repr, map[a.node().index()] ^ a.is_compl());
        let y = resolve(&repr, map[b.node().index()] ^ b.is_compl());
        let l = resolve(&repr, g.and(x, y));
        if repr.len() < g.num_nodes() {
            repr.resize(g.num_nodes(), AigLit::INVALID);
        }
        map[n.index()] = l;
        if !m.is_valid() {
            continue;
        }
        // n ≡ class ^ p, l ≡ n.
        let (class, p) = (m.node().index(), m.is_compl());
        let h = resolve(&repr, head[class]);
        if !h.is_valid() {
            head[class] = l ^ p;
            continue;
        }
        // l ≡ h ^ p: the node of `l` becomes a member of the class of `h`.
        let (rn, xn) = (h.node(), l.node());
        if rn == xn || !g.is_and(xn) || xn.index() < rn.index() {
            // The same node, a literal, or an older node: nothing to add.
            continue;
        }
        let phase = p ^ l.is_compl();
        // xn ≡ h ^ phase: fanouts use the class from now on.
        repr[xn.index()] = h ^ phase;
        map[n.index()] = h ^ p;
        if !g.is_and(rn) {
            continue;
        }
        match g.add_choice(rn, xn.lit() ^ (phase ^ h.is_compl())) {
            Ok(()) => {}
            Err(IrError::InvalidChoice(_)) => stats.rejected += 1,
            Err(e) => return Err(e),
        }
    }
    let mut sinks = Vec::new();
    t.for_each_sink(|l| sinks.push(resolve(&repr, map[l.node().index()] ^ l.is_compl())));
    let mut it = sinks.into_iter();
    let _ = g.map_sinks(|l| it.next().unwrap_or(l))?;
    Ok(g)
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
