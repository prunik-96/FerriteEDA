//! Boolean matching of cut functions against library gates.
//!
//! As in ABC's `&nf` (`Nf_ManPrepareLibrary`, `Nf_StoDeriveMatches`),
//! every gate is expanded once into all its *variants*: every assignment
//! of the gate's inputs to the leaves of a cut (permutation) and every
//! phase of each leaf. A variant's function over the leaves is the gate's
//! truth table permuted and with the complemented leaves flipped; it is
//! the key of a hash table, so that matching a cut is one lookup of its
//! truth table (for the positive phase of the node) and one of the
//! complement (for the negative phase).
//!
//! A cut leaf may be wanted complemented; the mapper keeps both phases of
//! every node, so a complemented leaf costs the leaf's negative phase
//! (which may be an inverter; Mishchenko et al., *Technology mapping with
//! Boolean matching, supergates and choices*, 2005).
//!
//! The variants under one key are filtered for dominance: a variant is
//! dropped if another one with the same function that reads every leaf in
//! the same phase has an area and every per-leaf delay no larger (equal
//! variants keep the first, so the result is deterministic). Symmetric
//! inputs with equal pin delays therefore collapse into one variant;
//! variants reading leaves in different phases are kept apart, since the
//! phases of a leaf have different costs (`NOR(!a, !b)` does not replace
//! `AND(a, b)`).
//!
//! Building costs `O(Σ_g k_g! · 2^k_g · k_g)` truth-table operations
//! (46,080 variants for a 6-input gate); a lookup is `O(1)` expected.

use super::gate::Gate;
use super::library::{CellId, Library, MAX_CELL_INPUTS};
use eda_core::hash::FxHashMap;
use eda_ir::tt::{self, VAR_MASKS};

/// One way of implementing a function of `k` cut leaves with a gate.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct Match {
    /// Index of the gate in [`Matcher::gates`].
    pub gate: u32,
    /// `perm[j]`: the leaf that drives input `j` of the gate.
    pub perm: [u8; MAX_CELL_INPUTS],
    /// Bit `i` set: leaf `i` drives the gate complemented.
    pub phase: u8,
    /// Number of leaves (= gate inputs).
    pub num_leaves: u8,
    /// Area of the gate.
    pub area: f32,
    /// `delay[i]`: delay from leaf `i` to the output.
    pub delay: [f32; MAX_CELL_INPUTS],
}

impl Match {
    /// `true` if `self` reads the leaves in the same phases as `other` and
    /// is at least as good in area and in the delay from every leaf.
    /// (Variants that read a leaf in different phases are incomparable:
    /// the phases have different costs.)
    #[must_use]
    pub fn dominates(&self, other: &Self) -> bool {
        let k = usize::from(self.num_leaves);
        self.phase == other.phase
            && self.num_leaves == other.num_leaves
            && self.area <= other.area
            && (0..k).all(|i| self.delay[i] <= other.delay[i])
    }
}

/// `t` with gate variable `j` moved to position `perm[j]`
/// (`f(x) = g(x[perm[0]], …, x[perm[k-1]])`), by adjacent swaps.
///
/// Complexity: `O(k²)` word operations.
#[must_use]
pub fn permute(mut t: u64, perm: &[u8]) -> u64 {
    let k = perm.len();
    // cur[p] = gate variable at position p.
    let mut cur = [0u8; MAX_CELL_INPUTS];
    for (p, c) in cur.iter_mut().enumerate().take(k) {
        *c = p as u8;
    }
    for p in 0..k {
        let Some(j) = (0..k).find(|&j| usize::from(perm[j]) == p) else {
            continue;
        };
        let Some(mut q) = (p..k).find(|&q| usize::from(cur[q]) == j) else {
            continue;
        };
        while q > p {
            t = tt::swap_adjacent(t, q - 1);
            cur.swap(q - 1, q);
            q -= 1;
        }
    }
    t
}

/// Advances `a` to the next permutation in lexicographic order; `false`
/// after the last one.
pub(crate) fn next_permutation(a: &mut [u8]) -> bool {
    let n = a.len();
    if n < 2 {
        return false;
    }
    let mut i = n - 1;
    while i > 0 && a[i - 1] >= a[i] {
        i -= 1;
    }
    if i == 0 {
        return false;
    }
    let mut j = n - 1;
    while a[j] <= a[i - 1] {
        j -= 1;
    }
    a.swap(i - 1, j);
    a[i..].reverse();
    true
}

/// The support of `t` moved to the lowest variables: returns the
/// compacted truth table (replicated) and, for each new variable, the
/// old one.
///
/// Complexity: `O(6²)` word operations.
#[must_use]
pub fn shrink_support(t: u64) -> (u64, [u8; MAX_CELL_INPUTS], usize) {
    let mut vars = [0u8; MAX_CELL_INPUTS];
    let mut k = 0;
    let mut t2 = t;
    for v in 0..MAX_CELL_INPUTS {
        if tt::has_var(t, v) {
            // Move variable v down to position k (variables between are
            // not in the support, so swapping through them is sound).
            let mut q = v;
            while q > k {
                t2 = tt::swap_adjacent(t2, q - 1);
                q -= 1;
            }
            vars[k] = v as u8;
            k += 1;
        }
    }
    (tt::replicate(t2, k), vars, k)
}

/// A library expanded for matching: gates, special cells and the table of
/// variants by function.
#[derive(Clone, Debug)]
pub struct Matcher {
    pin_permutations: bool,
    gates: Vec<Gate>,
    /// Per function: first variant, number of variants, number of them
    /// that are library cells' (they come first).
    table: FxHashMap<u64, (u32, u32, u32)>,
    num_cell_gates: u32,
    matches: Vec<Match>,
    inverter: CellId,
    inv_area: f32,
    inv_delay: f32,
    buffer: Option<CellId>,
    const0: Option<CellId>,
    const1: Option<CellId>,
}

/// Why a library cannot be used for mapping.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum LibraryError {
    /// The library has no inverter.
    #[error("the library has no inverter")]
    NoInverter,
    /// No gate implements a two-input AND in any input and output phase
    /// (AND, NAND, OR, NOR, ...), so not every AIG can be mapped.
    #[error("the library has no two-input AND-like gate (AND/NAND/OR/NOR in some phase)")]
    NoAnd2,
}

impl Matcher {
    /// Expands the cells of `lib` (each as a [`Gate`] of one cell) and the
    /// given extra gates (supergates) into the matching table.
    ///
    /// Cells without full support (a pin the function ignores), the
    /// constants, buffers and inverters are not indexed (the mapper uses
    /// the special cells directly).
    ///
    /// Complexity: see the module documentation.
    ///
    /// # Errors
    /// [`LibraryError`] if the library has no inverter or no AND-like
    /// two-input gate.
    pub fn new(lib: &Library, extra: Vec<Gate>) -> Result<Self, LibraryError> {
        Self::with_pin_permutations(lib, extra, true)
    }

    /// As [`Matcher::new`]; with `pin_permutations == false` only the first
    /// pin assignment (in permutation order) of each gate is kept per
    /// function and leaf phases, as ABC `&nf` without `-p`: fewer variants,
    /// pin delays ignored.
    ///
    /// # Errors
    /// As [`Matcher::new`].
    pub fn with_pin_permutations(
        lib: &Library,
        extra: Vec<Gate>,
        pin_permutations: bool,
    ) -> Result<Self, LibraryError> {
        let inverter = lib.inverter().ok_or(LibraryError::NoInverter)?;
        let inv = lib.cell(inverter);
        let mut gates: Vec<Gate> = Vec::new();
        for (id, c) in lib.cells().iter_enumerated() {
            if c.pins.len() >= 2
                && c.has_full_support()
                && let Some(g) = Gate::from_cell(lib, id)
            {
                gates.push(g);
            }
        }
        let num_cell_gates = gates.len() as u32;
        gates.extend(extra);
        let mut m = Self {
            pin_permutations,
            gates,
            table: FxHashMap::default(),
            num_cell_gates,
            matches: Vec::new(),
            inverter,
            inv_area: inv.area as f32,
            inv_delay: inv.pins.first().map_or(0.0, |p| p.delay() as f32),
            buffer: lib.buffer(),
            const0: lib.const0(),
            const1: lib.const1(),
        };
        m.build();
        // An AND of two leaves in some phase, as either output phase.
        let and2 = (0..4u8).any(|ph| {
            let a = if ph & 1 != 0 {
                !VAR_MASKS[0]
            } else {
                VAR_MASKS[0]
            };
            let b = if ph & 2 != 0 {
                !VAR_MASKS[1]
            } else {
                VAR_MASKS[1]
            };
            !m.lookup(a & b).is_empty() || !m.lookup(!(a & b)).is_empty()
        });
        if !and2 {
            return Err(LibraryError::NoAnd2);
        }
        Ok(m)
    }

    fn build(&mut self) {
        let mut buckets: FxHashMap<u64, Vec<Match>> = FxHashMap::default();
        let mut keys: Vec<u64> = Vec::new();
        for (gi, g) in self.gates.iter().enumerate() {
            let k = usize::from(g.num_inputs);
            if k == 0 || k > MAX_CELL_INPUTS {
                continue;
            }
            let mut perm = [0u8, 1, 2, 3, 4, 5];
            loop {
                let base = permute(g.truth, &perm[..k]);
                let mut delay = [0.0f32; MAX_CELL_INPUTS];
                for j in 0..k {
                    delay[usize::from(perm[j])] = g.delay[j];
                }
                let mut t = tt::replicate(base, k);
                let mut phase = 0u8;
                for step in 0..(1u32 << k) {
                    if step > 0 {
                        let v = step.trailing_zeros() as usize;
                        t = tt::flip_var(t, v);
                        phase ^= 1 << v;
                    }
                    let cand = Match {
                        gate: gi as u32,
                        perm,
                        phase,
                        num_leaves: k as u8,
                        area: g.area,
                        delay,
                    };
                    let b = buckets.entry(t).or_insert_with(|| {
                        keys.push(t);
                        Vec::new()
                    });
                    if !self.pin_permutations
                        && b.iter()
                            .any(|x| x.gate == cand.gate && x.phase == cand.phase)
                    {
                        continue;
                    }
                    if !b.iter().any(|x| x.dominates(&cand)) {
                        b.retain(|x| !cand.dominates(x));
                        b.push(cand);
                    }
                }
                if !next_permutation(&mut perm[..k]) {
                    break;
                }
            }
        }
        keys.sort_unstable();
        for t in keys {
            if let Some(b) = buckets.remove(&t) {
                let start = self.matches.len() as u32;
                // Variants are pushed in gate order and the dominance
                // filter keeps their order, so the cells' variants come
                // before the extra gates'.
                let cells = b
                    .iter()
                    .take_while(|x| x.gate < self.num_cell_gates)
                    .count() as u32;
                self.matches.extend_from_slice(&b);
                self.table.insert(t, (start, b.len() as u32, cells));
            }
        }
    }

    /// The variants whose function over the leaves is `truth` (a
    /// replicated table of `k` variables with full support).
    ///
    /// Complexity: `O(1)` expected.
    #[must_use]
    pub fn lookup(&self, truth: u64) -> &[Match] {
        match self.table.get(&truth) {
            Some(&(s, n, _)) => &self.matches[s as usize..(s + n) as usize],
            None => &[],
        }
    }

    /// The positions in [`Self::matches`] of the variants whose function
    /// is `truth` (see [`Self::lookup`]).
    ///
    /// Complexity: `O(1)` expected.
    #[must_use]
    pub fn lookup_range(&self, truth: u64) -> std::ops::Range<u32> {
        match self.table.get(&truth) {
            Some(&(s, n, _)) => s..s + n,
            None => 0..0,
        }
    }

    /// As [`Self::lookup_range`], split into the variants of library cells
    /// and those of the extra gates (supergates), in this order: the
    /// mapper's area-flow rounds look at supergates only where cells are
    /// not fast enough ([`super::CellMapOptions::lazy_supergates`]).
    ///
    /// Complexity: `O(1)` expected.
    #[must_use]
    pub fn lookup_split(&self, truth: u64) -> [std::ops::Range<u32>; 2] {
        match self.table.get(&truth) {
            Some(&(s, n, c)) => [s..s + c, s + c..s + n],
            None => [0..0, 0..0],
        }
    }

    /// Number of gates that are library cells (the first ones of
    /// [`Self::gates`]; the extra gates follow).
    #[must_use]
    pub fn num_cell_gates(&self) -> usize {
        self.num_cell_gates as usize
    }

    /// All variants, grouped by function.
    #[must_use]
    pub fn matches(&self) -> &[Match] {
        &self.matches
    }

    /// The gates (cells first, in library order, then supergates).
    #[must_use]
    pub fn gates(&self) -> &[Gate] {
        &self.gates
    }

    /// The gate of a match.
    #[must_use]
    pub fn gate(&self, m: &Match) -> &Gate {
        &self.gates[m.gate as usize]
    }

    /// Number of variants in the table.
    #[must_use]
    pub fn num_matches(&self) -> usize {
        self.matches.len()
    }

    /// Number of distinct functions in the table.
    #[must_use]
    pub fn num_functions(&self) -> usize {
        self.table.len()
    }

    /// The inverter used for phase changes.
    #[must_use]
    pub fn inverter(&self) -> CellId {
        self.inverter
    }

    /// Area of the inverter.
    #[must_use]
    pub fn inverter_area(&self) -> f32 {
        self.inv_area
    }

    /// Delay of the inverter.
    #[must_use]
    pub fn inverter_delay(&self) -> f32 {
        self.inv_delay
    }

    /// The buffer, if the library has one.
    #[must_use]
    pub fn buffer(&self) -> Option<CellId> {
        self.buffer
    }

    /// The constant cells, if the library has them.
    #[must_use]
    pub fn constants(&self) -> (Option<CellId>, Option<CellId>) {
        (self.const0, self.const1)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn permute_moves_variables() {
        let [a, b, c, ..] = VAR_MASKS;
        // g(y0, y1, y2) = y0 & !y1 | y2.
        let g = (a & !b) | c;
        // f(x) = g(x2, x0, x1) = x2 & !x0 | x1.
        assert_eq!(permute(g, &[2, 0, 1]), (c & !a) | b);
        assert_eq!(permute(g, &[0, 1, 2]), g);
        assert_eq!(permute(g, &[1, 0, 2]), (b & !a) | c);
    }

    #[test]
    fn permutations_are_enumerated_in_order() {
        let mut p = [0u8, 1, 2, 3];
        let mut n = 1;
        while next_permutation(&mut p) {
            n += 1;
        }
        assert_eq!(n, 24);
        assert_eq!(p, [3, 2, 1, 0]);
    }

    #[test]
    fn shrink_support_compacts() {
        let [a, _, c, _, _, f] = VAR_MASKS;
        let (t, vars, k) = shrink_support(a ^ (c & f));
        assert_eq!(k, 3);
        assert_eq!(&vars[..3], &[0, 2, 5]);
        let [x, y, z, ..] = VAR_MASKS;
        assert_eq!(t, x ^ (y & z));
        let (t, _, k) = shrink_support(u64::MAX);
        assert_eq!((t, k), (u64::MAX, 0));
    }
}
