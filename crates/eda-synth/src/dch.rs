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
//! The union is swept for equivalent nodes (ABC `Dch_ComputeChoices`, in
//! the private module `sweep`): random simulation (`-W`, 8 words) proposes
//! classes, each node is compared with the earliest node of its class,
//! first by truth tables over a common cut of at most 10 leaves (most
//! snapshot equivalences are local rewrites), then by SAT with `-C n`
//! conflicts per query (default 1000 as in ABC); every counterexample
//! refines the classes. Every reported equivalence is proven.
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
//! Complexity: the snapshot scripts, the sweep of the union (about three
//! times the input; one cut comparison or SAT query per candidate node),
//! one `O(1)`-expected rebuild per union node and one search of a
//! choice-closed fanin cone per member.

use crate::{Budget, Pass, PassCtx, PassId, PassOptions, SynthError, VerifyMode, parse_script};
use eda_core::telemetry::PhaseStats;
use eda_ir::{Aig, AigLit, IrError, analysis};
use std::time::{Duration, Instant};

mod sweep;
pub use sweep::{CALLS_RECYCLE, SAT_VAR_MAX, SweepStats};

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
    /// Equivalent nodes that [`Aig::add_choice`] refused (they would make
    /// classes cyclic, or already head a class of their own).
    pub rejected: usize,
    /// Counters of the equivalence sweep.
    pub sweep: SweepStats,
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
    /// The equivalence sweep of the union.
    pub sweep: Duration,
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
    // most optimised to the input (ABC `Dar_NewChoiceSynthesis` swaps the
    // first and the last of input, snap1, snap2: snap2, snap1, input).
    let mut t = snaps.pop().unwrap_or_else(|| aig.clone());
    for s in snaps.iter().rev() {
        import(&mut t, s);
    }
    drop(snaps);
    let mut stats = DchStats {
        union_ands: t.num_ands(),
        ..DchStats::default()
    };
    lap(&mut prof.union);
    let (equiv, sweep_stats) = sweep::sweep(
        &t,
        &sweep::SweepOptions {
            words: opts.sim_words.max(1),
            conflicts: opts.conflicts,
            seed: ctx.seed ^ 0x00f1_a1c5,
        },
    );
    stats.sweep = sweep_stats;
    lap(&mut prof.sweep);
    let mut g = derive(aig, &t, &equiv, &mut stats)?;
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

/// Builds the choice graph of the union `t` from its proven classes
/// (`equiv[n]`: the earliest node equivalent to `n`, with phase, or
/// `INVALID`; see the module documentation, "The choice graph"). The
/// result has `shell`'s inputs, latches and names and the sinks of `t`,
/// mapped; it is not compacted.
fn derive(shell: &Aig, t: &Aig, equiv: &[AigLit], stats: &mut DchStats) -> Result<Aig, IrError> {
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
    // Node of `g` → literal of the node its fanouts use instead.
    let mut repr: Vec<AigLit> = Vec::with_capacity(g.num_nodes() + t.num_ands());
    for n in t.and_nodes() {
        // n ≡ e (an earlier node) if `e` is valid.
        let e = equiv[n.index()];
        if e.is_valid() && !t.is_and(e.node()) {
            // Equivalent to an input or the constant.
            map[n.index()] = map[e.node().index()] ^ e.is_compl();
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
        if !e.is_valid() {
            continue;
        }
        // l ≡ n ≡ h ^ p, with h the (resolved) copy of the earlier node.
        let p = e.is_compl();
        let h = resolve(&repr, map[e.node().index()]);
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

    /// Same input and seed, same result, bit for bit; classes stay
    /// `check`-clean and every member has a node of its own.
    #[test]
    fn deterministic_and_compact() {
        let mut g = Aig::new();
        let a = g.add_inputs(8);
        let b = g.add_inputs(8);
        let p = g.array_multiplier(&a[..4], &b[..4]);
        for l in p {
            g.add_output(l);
        }
        let (s, c) = g.ripple_adder(&a, &b, AigLit::FALSE);
        for l in s {
            g.add_output(l);
        }
        g.add_output(c);
        let run = || {
            let mut h = g.clone();
            let st = dch(&mut h, DEFAULT_CONFLICTS, &PassCtx::new()).unwrap();
            h.check().unwrap();
            (
                eda_ir::io::to_aiger_bytes(&h, eda_ir::io::AigerFormat::Binary).unwrap(),
                st,
                h,
            )
        };
        let (b1, s1, h) = run();
        let (b2, s2, _) = run();
        assert_eq!(b1, b2);
        assert_eq!(s1, s2);
        assert!(s1.choices > 0);
        assert_eq!(s1.choices, h.num_choices());
        // Compaction after `dch` changes nothing.
        let mut k = h.clone();
        let _ = k.compact();
        assert_eq!(
            eda_ir::io::to_aiger_bytes(&k, eda_ir::io::AigerFormat::Binary).unwrap(),
            b1
        );
        assert_eq!(k.num_choices(), h.num_choices());
    }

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
