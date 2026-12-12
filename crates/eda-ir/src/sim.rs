//! Bit-parallel simulation.
//!
//! ## Layout and parallelism (ADR-006)
//! Simulation values are processed in **blocks** of [`BLOCK`] = 4 words
//! (256 patterns). A block of one node is a `[u64; 4]`; the AND operation
//! on blocks is written as a fixed-length loop that LLVM vectorises to
//! AVX2/NEON without `unsafe` or nightly `std::simd`. Blocks are
//! independent, so rayon parallelises over blocks (`par_chunks_mut`), and
//! the result is bit-identical for any thread count.
//!
//! Combinational inputs (CIs) are ordered: primary inputs, then latch
//! outputs. Pattern word `w` of CI `i` is `patterns.word(i, w)`.

use crate::aig::{Aig, LatchInit, NodeKind};
use crate::analysis::topo_order;
use crate::error::IrError;
use crate::lit::{AigLit, AigNode};
use crate::tt::TruthTable;
use eda_core::DetRng;
use eda_core::hash::{FxHashMap, mix64};
use rayon::prelude::*;

/// Words per SIMD block.
pub const BLOCK: usize = 4;
type Block = [u64; BLOCK];

#[inline]
fn and_block(a: &Block, ca: u64, b: &Block, cb: u64) -> Block {
    let mut r = [0u64; BLOCK];
    for i in 0..BLOCK {
        r[i] = (a[i] ^ ca) & (b[i] ^ cb);
    }
    r
}

#[inline]
const fn mask(l: AigLit) -> u64 {
    if l.is_compl() { u64::MAX } else { 0 }
}

/// Input patterns: `words` 64-bit words per combinational input.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Patterns {
    cis: usize,
    words: usize,
    data: Vec<u64>,
}

impl Patterns {
    /// All-zero patterns.
    #[must_use]
    pub fn zeros(cis: usize, words: usize) -> Self {
        Self {
            cis,
            words,
            data: vec![0; cis * words],
        }
    }

    /// Uniformly random patterns from a deterministic seed. Each CI uses
    /// its own forked stream, so CI `i` gets the same patterns regardless
    /// of how many CIs exist.
    #[must_use]
    pub fn random(cis: usize, words: usize, seed: u64) -> Self {
        let base = DetRng::seed_from_u64(seed);
        let mut data = vec![0u64; cis * words];
        for (i, chunk) in data.chunks_mut(words.max(1)).enumerate().take(cis) {
            base.fork(i as u64).fill_u64(chunk);
        }
        Self { cis, words, data }
    }

    /// Patterns for the AIG's CIs (inputs then latches).
    #[must_use]
    pub fn random_for(aig: &Aig, words: usize, seed: u64) -> Self {
        Self::random(aig.num_inputs() + aig.num_latches(), words, seed)
    }

    /// Number of combinational inputs.
    #[must_use]
    pub fn num_cis(&self) -> usize {
        self.cis
    }

    /// Words per CI.
    #[must_use]
    pub fn words(&self) -> usize {
        self.words
    }

    /// Word `w` of CI `i`.
    #[must_use]
    pub fn word(&self, ci: usize, w: usize) -> u64 {
        self.data[ci * self.words + w]
    }

    /// Mutable words of CI `i`.
    pub fn ci_words_mut(&mut self, ci: usize) -> &mut [u64] {
        &mut self.data[ci * self.words..(ci + 1) * self.words]
    }

    /// Words of CI `i`.
    #[must_use]
    pub fn ci_words(&self, ci: usize) -> &[u64] {
        &self.data[ci * self.words..(ci + 1) * self.words]
    }

    /// Appends `extra` words per CI (e.g. counterexample patterns).
    #[must_use]
    pub fn extended(&self, extra: &[Vec<u64>]) -> Self {
        let add = extra.first().map_or(0, Vec::len);
        let words = self.words + add;
        let mut data = Vec::with_capacity(self.cis * words);
        for i in 0..self.cis {
            data.extend_from_slice(self.ci_words(i));
            data.extend(extra.get(i).map_or_else(|| vec![0; add], Clone::clone));
        }
        Self {
            cis: self.cis,
            words,
            data,
        }
    }
}

/// Values of all nodes for all patterns.
#[derive(Clone, Debug)]
pub struct SimValues {
    nodes: usize,
    words: usize,
    blocks: Vec<Block>,
}

impl SimValues {
    /// Number of simulated words (a multiple of [`BLOCK`] may have been
    /// allocated; only the first `words` are meaningful).
    #[must_use]
    pub fn words(&self) -> usize {
        self.words
    }

    /// Word `w` of node `n`.
    #[must_use]
    #[inline]
    pub fn word(&self, n: AigNode, w: usize) -> u64 {
        self.blocks[(w / BLOCK) * self.nodes + n.index()][w % BLOCK]
    }

    /// Word `w` of literal `l`.
    #[must_use]
    #[inline]
    pub fn lit_word(&self, l: AigLit, w: usize) -> u64 {
        self.word(l.node(), w) ^ mask(l)
    }

    /// All words of literal `l`.
    #[must_use]
    pub fn lit_words(&self, l: AigLit) -> Vec<u64> {
        (0..self.words).map(|w| self.lit_word(l, w)).collect()
    }

    /// Value of literal `l` under pattern `p` (bit index).
    #[must_use]
    pub fn bit(&self, l: AigLit, p: usize) -> bool {
        self.lit_word(l, p / 64) >> (p % 64) & 1 == 1
    }
}

fn ci_index(aig: &Aig, n: AigNode) -> Option<usize> {
    match aig.kind(n) {
        NodeKind::Input => aig.input_index(n).map(crate::aig::InputId::index),
        NodeKind::Latch => aig.latch_index(n).map(|i| aig.num_inputs() + i.index()),
        _ => None,
    }
}

fn check_shape(aig: &Aig, p: &Patterns) -> Result<(), IrError> {
    let need = aig.num_inputs() + aig.num_latches();
    if p.cis == need {
        Ok(())
    } else {
        Err(IrError::Shape(format!(
            "patterns have {} CIs, graph has {need}",
            p.cis
        )))
    }
}

/// Simulates every live node. Memory: `nodes × words × 8` bytes.
/// `O(nodes × words / threads)`.
///
/// # Errors
/// [`IrError::Shape`] if the pattern CI count does not match.
pub fn simulate(aig: &Aig, patterns: &Patterns) -> Result<SimValues, IrError> {
    check_shape(aig, patterns)?;
    let order = topo_order(aig);
    let n = aig.num_nodes();
    let nblocks = patterns.words.div_ceil(BLOCK);
    let cis: Vec<(AigNode, usize)> = aig
        .live_nodes()
        .filter_map(|v| ci_index(aig, v).map(|i| (v, i)))
        .collect();
    let mut blocks = vec![[0u64; BLOCK]; nblocks * n];
    if n > 0 {
        blocks.par_chunks_mut(n).enumerate().for_each(|(bi, vals)| {
            for &(v, ci) in &cis {
                let mut b = [0u64; BLOCK];
                for (k, slot) in b.iter_mut().enumerate() {
                    let w = bi * BLOCK + k;
                    if w < patterns.words {
                        *slot = patterns.word(ci, w);
                    }
                }
                vals[v.index()] = b;
            }
            for &v in &order {
                let (a, b) = (aig.fanin0(v), aig.fanin1(v));
                vals[v.index()] = and_block(
                    &vals[a.node().index()],
                    mask(a),
                    &vals[b.node().index()],
                    mask(b),
                );
            }
        });
    }
    Ok(SimValues {
        nodes: n,
        words: patterns.words,
        blocks,
    })
}

/// Simulates and returns only the values of `lits` (e.g. outputs), using
/// one `nodes`-sized scratch block per worker instead of storing all nodes.
/// Result is `lits.len() × words`, literal-major.
///
/// # Errors
/// [`IrError::Shape`] if the pattern CI count does not match.
pub fn simulate_lits(aig: &Aig, patterns: &Patterns, lits: &[AigLit]) -> Result<Vec<u64>, IrError> {
    check_shape(aig, patterns)?;
    let order = topo_order(aig);
    let n = aig.num_nodes();
    let words = patterns.words;
    let nblocks = words.div_ceil(BLOCK);
    let cis: Vec<(AigNode, usize)> = aig
        .live_nodes()
        .filter_map(|v| ci_index(aig, v).map(|i| (v, i)))
        .collect();
    let per_block: Vec<Vec<Block>> = (0..nblocks)
        .into_par_iter()
        .map_init(
            || vec![[0u64; BLOCK]; n],
            |vals, bi| {
                for &(v, ci) in &cis {
                    let mut b = [0u64; BLOCK];
                    for (k, slot) in b.iter_mut().enumerate() {
                        let w = bi * BLOCK + k;
                        if w < words {
                            *slot = patterns.word(ci, w);
                        }
                    }
                    vals[v.index()] = b;
                }
                for &v in &order {
                    let (a, b) = (aig.fanin0(v), aig.fanin1(v));
                    vals[v.index()] = and_block(
                        &vals[a.node().index()],
                        mask(a),
                        &vals[b.node().index()],
                        mask(b),
                    );
                }
                lits.iter()
                    .map(|&l| {
                        let mut b = vals[l.node().index()];
                        for x in &mut b {
                            *x ^= mask(l);
                        }
                        b
                    })
                    .collect()
            },
        )
        .collect();
    let mut out = vec![0u64; lits.len() * words];
    for (bi, blk) in per_block.iter().enumerate() {
        for (li, b) in blk.iter().enumerate() {
            for (k, &x) in b.iter().enumerate() {
                let w = bi * BLOCK + k;
                if w < words {
                    out[li * words + w] = x;
                }
            }
        }
    }
    Ok(out)
}

/// Simulates the primary outputs. Result is `outputs × words`.
///
/// # Errors
/// [`IrError::Shape`] if the pattern CI count does not match.
pub fn simulate_outputs(aig: &Aig, patterns: &Patterns) -> Result<Vec<u64>, IrError> {
    simulate_lits(aig, patterns, aig.outputs())
}

/// Exhaustive simulation: truth tables of all primary outputs over all CIs
/// (inputs then latch outputs). At most [`TruthTable::MAX_VARS`] CIs.
///
/// # Errors
/// [`IrError::TooManyInputs`] if there are more than 16 CIs.
pub fn exhaustive(aig: &Aig) -> Result<Vec<TruthTable>, IrError> {
    let k = aig.num_inputs() + aig.num_latches();
    if k > TruthTable::MAX_VARS as usize {
        return Err(IrError::TooManyInputs {
            inputs: k,
            limit: TruthTable::MAX_VARS as usize,
        });
    }
    let vars = k as u32;
    let words = TruthTable::words_for(vars);
    let mut p = Patterns::zeros(k, words);
    for i in 0..k {
        let tt = TruthTable::var(vars, i as u32);
        let full = if vars < 6 { crate::tt::VAR_MASKS[i] } else { 0 };
        let dst = p.ci_words_mut(i);
        if vars < 6 {
            dst[0] = full;
        } else {
            dst.copy_from_slice(tt.words());
        }
    }
    let out = simulate_outputs(aig, &p)?;
    Ok(out
        .chunks(words.max(1))
        .take(aig.num_outputs())
        .map(|c| TruthTable::from_words(vars, c.to_vec()))
        .collect())
}

/// Policy for latches with `X` initial value in sequential simulation.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum XPolicy {
    /// Treat X as 0.
    Zero,
    /// Treat X as 1.
    One,
    /// Random value per pattern from the given seed.
    Random(u64),
}

/// Trace of a sequential simulation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SeqTrace {
    /// Words per frame.
    pub words: usize,
    /// `outputs[frame][o * words + w]`.
    pub outputs: Vec<Vec<u64>>,
    /// `states[frame][l * words + w]`: latch values *at* each frame.
    pub states: Vec<Vec<u64>>,
}

/// Cycle-based sequential simulation of `64 · words` independent runs.
/// `inputs[f]` holds the primary-input words for frame `f`
/// (`num_inputs × words`, input-major). All clock domains tick every
/// frame; enables and resets follow [`crate::Latch`] semantics, with async
/// resets sampled at the edge.
///
/// # Errors
/// [`IrError::Shape`] if a frame has the wrong size.
pub fn simulate_sequential(
    aig: &Aig,
    inputs: &[Vec<u64>],
    words: usize,
    x: XPolicy,
) -> Result<SeqTrace, IrError> {
    let (ni, nl) = (aig.num_inputs(), aig.num_latches());
    let mut state = vec![0u64; nl * words];
    let mut rng = match x {
        XPolicy::Random(s) => Some(DetRng::seed_from_u64(s)),
        _ => None,
    };
    for (i, l) in aig.latches().iter().enumerate() {
        for w in 0..words {
            state[i * words + w] = match (l.init, x) {
                (LatchInit::Zero, _) | (LatchInit::X, XPolicy::Zero) => 0,
                (LatchInit::One, _) | (LatchInit::X, XPolicy::One) => u64::MAX,
                (LatchInit::X, XPolicy::Random(_)) => rng.as_mut().map_or(0, DetRng::next_u64),
            };
        }
    }
    // Sinks needed per frame: outputs, then per latch next/enable/reset.
    let mut lits: Vec<AigLit> = aig.outputs().to_vec();
    for l in aig.latches() {
        lits.push(l.next);
        lits.push(l.enable.unwrap_or(AigLit::TRUE));
        lits.push(l.reset.map_or(AigLit::FALSE, |r| r.signal));
    }
    let no = aig.num_outputs();
    let mut trace = SeqTrace {
        words,
        outputs: Vec::new(),
        states: Vec::new(),
    };
    for (f, frame) in inputs.iter().enumerate() {
        if frame.len() != ni * words {
            return Err(IrError::Shape(format!(
                "frame {f} has {} words, expected {}",
                frame.len(),
                ni * words
            )));
        }
        let mut p = Patterns::zeros(ni + nl, words);
        p.data[..ni * words].copy_from_slice(frame);
        p.data[ni * words..].copy_from_slice(&state);
        let vals = simulate_lits(aig, &p, &lits)?;
        trace.outputs.push(vals[..no * words].to_vec());
        trace.states.push(state.clone());
        for (i, l) in aig.latches().iter().enumerate() {
            let base = (no + 3 * i) * words;
            for w in 0..words {
                let q = state[i * words + w];
                let d = vals[base + w];
                let en = vals[base + words + w];
                let rst = vals[base + 2 * words + w];
                let rv = if l.reset.is_some_and(|r| r.value) {
                    u64::MAX
                } else {
                    0
                };
                let mut next = (en & d) | (!en & q);
                next = (rst & rv) | (!rst & next);
                state[i * words + w] = next;
            }
        }
    }
    Ok(trace)
}

/// A per-node simulation signature: a 64-bit hash of the node's simulation
/// words, normalised so that a node and its complement get the same hash.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub struct Signature {
    /// Phase-normalised hash.
    pub hash: u64,
    /// `true` if the node's first pattern bit is 1 (the words were
    /// complemented before hashing).
    pub phase: bool,
}

/// Signatures of all live nodes from `words` random words.
///
/// # Errors
/// Propagates simulation errors (none for matching shapes).
pub fn signatures(aig: &Aig, words: usize, seed: u64) -> Result<Vec<Signature>, IrError> {
    let p = Patterns::random_for(aig, words, seed);
    let sim = simulate(aig, &p)?;
    Ok(signatures_from(aig, &sim))
}

/// Signatures computed from existing simulation values.
#[must_use]
pub fn signatures_from(aig: &Aig, sim: &SimValues) -> Vec<Signature> {
    (0..aig.num_nodes())
        .map(|i| {
            let n = AigNode::from_raw(i as u32);
            if !aig.is_live(n) {
                return Signature {
                    hash: 0,
                    phase: false,
                };
            }
            let phase = sim.words > 0 && sim.word(n, 0) & 1 == 1;
            let flip = if phase { u64::MAX } else { 0 };
            let mut h = 0x9e37_79b9_7f4a_7c15u64;
            for w in 0..sim.words {
                h = mix64(h ^ (sim.word(n, w) ^ flip)).wrapping_add(w as u64);
            }
            Signature { hash: h, phase }
        })
        .collect()
}

/// Candidate equivalence classes: nodes (CIs, ANDs and the constant) with
/// identical phase-normalised simulation words. Each class is a list of
/// literals that are pairwise equal on all patterns, sorted by node index;
/// classes are sorted by their first member. Singletons are omitted.
#[must_use]
pub fn equivalence_classes(aig: &Aig, sim: &SimValues) -> Vec<Vec<AigLit>> {
    let sigs = signatures_from(aig, sim);
    let mut buckets: FxHashMap<u64, Vec<AigNode>> = FxHashMap::default();
    for n in aig.live_nodes() {
        buckets.entry(sigs[n.index()].hash).or_default().push(n);
    }
    let mut classes = Vec::new();
    let mut keys: Vec<u64> = buckets.keys().copied().collect();
    keys.sort_unstable();
    for key in keys {
        let members = &buckets[&key];
        if members.len() < 2 {
            continue;
        }
        // Split the bucket by exact word comparison (hash collisions).
        let mut groups: Vec<Vec<AigLit>> = Vec::new();
        for &m in members {
            let lit = m.lit_with(sigs[m.index()].phase);
            if let Some(g) = groups.iter_mut().find(|g| {
                let r = g[0];
                (0..sim.words).all(|w| sim.lit_word(r, w) == sim.lit_word(lit, w))
            }) {
                g.push(lit);
            } else {
                groups.push(vec![lit]);
            }
        }
        classes.extend(groups.into_iter().filter(|g| g.len() > 1));
    }
    for c in &mut classes {
        c.sort_by_key(|l| l.node());
    }
    classes.sort_by_key(|c| c[0].node());
    classes
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn simulate_xor() {
        let mut g = Aig::new();
        let (a, b) = (g.add_input(), g.add_input());
        let x = g.xor(a, b);
        g.add_output(x);
        let tts = exhaustive(&g).unwrap();
        assert_eq!(tts[0].words(), &[0b0110]);
        let p = Patterns::random_for(&g, 9, 3);
        let s = simulate(&g, &p).unwrap();
        let o = simulate_outputs(&g, &p).unwrap();
        for (w, &ow) in o.iter().enumerate() {
            assert_eq!(s.lit_word(x, w), p.word(0, w) ^ p.word(1, w));
            assert_eq!(ow, s.lit_word(x, w));
        }
    }

    #[test]
    fn thread_count_independent() {
        let mut g = Aig::new();
        let a = g.add_word_input("a", 8);
        let b = g.add_word_input("b", 8);
        let p = g.array_multiplier(&a, &b);
        g.add_word_output("p", &p);
        let pats = Patterns::random_for(&g, 37, 5);
        let one = rayon::ThreadPoolBuilder::new()
            .num_threads(1)
            .build()
            .unwrap();
        let four = rayon::ThreadPoolBuilder::new()
            .num_threads(4)
            .build()
            .unwrap();
        let r1 = one.install(|| simulate_outputs(&g, &pats).unwrap());
        let r4 = four.install(|| simulate_outputs(&g, &pats).unwrap());
        assert_eq!(r1, r4);
    }

    #[test]
    fn sequential_counter() {
        // 2-bit counter with enable.
        let mut g = Aig::new();
        let en = g.add_input();
        let (l0, q0) = g.add_latch(LatchInit::Zero);
        let (l1, q1) = g.add_latch(LatchInit::Zero);
        let n0 = g.xor(q0, en);
        let c = g.and(q0, en);
        let n1 = g.xor(q1, c);
        g.set_latch_next(l0, n0);
        g.set_latch_next(l1, n1);
        g.add_output(q0);
        g.add_output(q1);
        let frames = vec![vec![u64::MAX]; 5];
        let t = simulate_sequential(&g, &frames, 1, XPolicy::Zero).unwrap();
        let vals: Vec<u64> = t
            .outputs
            .iter()
            .map(|o| (o[0] & 1) | ((o[1] & 1) << 1))
            .collect();
        assert_eq!(vals, vec![0, 1, 2, 3, 0]);
    }

    #[test]
    fn classes_find_duplicates() {
        let mut g = Aig::with_config(crate::aig::StrashConfig { two_level: false });
        let (a, b) = (g.add_input(), g.add_input());
        let x = g.and(a, b);
        let nab = g.and(!a, !b);
        let y = g.or(x, nab); // xnor
        let z = g.xor(a, b); // ¬y
        g.add_output(y);
        g.add_output(z);
        let p = Patterns::random_for(&g, 4, 1);
        let s = simulate(&g, &p).unwrap();
        let cls = equivalence_classes(&g, &s);
        assert!(
            cls.iter().any(|c| c.iter().any(|l| l.node() == y.node())
                && c.iter().any(|l| l.node() == z.node()))
        );
    }
}
