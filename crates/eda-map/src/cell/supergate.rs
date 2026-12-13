//! Supergates: trees of library cells matched as one gate.
//!
//! A supergate (Mishchenko, Chatterjee, Brayton, Wang, Kam, Kravets,
//! *Technology mapping with Boolean matching, supergates and choices*,
//! 2005; ABC `super`, `superGate.c`) is a single-output composition of
//! library gates. Matching cuts against supergates finds implementations
//! whose internal signals do not exist in the subject graph, which removes
//! part of the structural bias of tree covering.
//!
//! Generation, level by level as in ABC: level 1 is the library cells
//! (with full support and at least two inputs; inverters and buffers are
//! left out because the mapper handles phases itself). A supergate of
//! level `L` is a root cell whose pins are driven by distinct new inputs
//! or by gates of levels below `L`, at least one of level `L − 1`, with at
//! most [`SupergateOptions::max_inputs`] inputs in total. The inputs of
//! the sub-gates are distinct (the supergate is a tree), so its function
//! depends on all of them. Inputs are numbered in pin order; the matcher
//! enumerates their permutations, so pins of the root that are symmetric
//! (swapping them keeps the root's function and they have equal delays)
//! take their drivers in a fixed order only.
//!
//! Dominated supergates are dropped. Two supergates are compared within
//! the class of functions equal up to input permutation and input
//! complementation (NP class; ABC compares exact truth tables over all
//! ordered input assignments, which is the same relation): a candidate is
//! dropped if a library cell or another supergate of its class has an
//! area and a sorted vector of input delays that are no larger. Each class
//! keeps at most [`SupergateOptions::max_per_class`] supergates (smallest
//! area first). The matcher then filters the variants of the survivors
//! exactly ([`super::Matcher`]).
//!
//! Complexity: generation is bounded by
//! [`SupergateOptions::max_candidates`]; classifying a candidate of `k`
//! inputs costs `k!·2^k` truth-table operations.

use super::gate::{Gate, GateInput, GateNode};
use super::library::{Library, MAX_CELL_INPUTS};
use super::matching::{next_permutation, permute};
use eda_core::hash::FxHashMap;
use eda_ir::tt::{self, VAR_MASKS};

/// Limits of supergate generation.
#[derive(Copy, Clone, Debug, PartialEq)]
#[allow(clippy::struct_field_names)] // ABC's limit names: -I, -L, -A, -D.
pub struct SupergateOptions {
    /// Maximum number of inputs of a supergate (`2..=6`; ABC default 5).
    pub max_inputs: u8,
    /// Maximum number of levels (1 = library cells only, no supergates).
    pub max_levels: u8,
    /// Maximum area of a supergate.
    pub max_area: f32,
    /// Maximum delay from any input of a supergate to its output.
    pub max_delay: f32,
    /// Supergates kept per NP class of functions.
    pub max_per_class: usize,
    /// Generation stops after this many candidates.
    pub max_candidates: usize,
}

impl Default for SupergateOptions {
    fn default() -> Self {
        Self {
            max_inputs: 5,
            max_levels: 2,
            max_area: f32::INFINITY,
            max_delay: f32::INFINITY,
            max_per_class: 4,
            max_candidates: 200_000,
        }
    }
}

/// The NP-canonical form of a function of `k` variables (full support):
/// the smallest truth table over all input permutations and input
/// complementations.
///
/// Complexity: `O(k!·2^k + k!·k²)` word operations.
#[must_use]
pub fn np_canonical(t: u64, k: usize) -> u64 {
    let k = k.min(MAX_CELL_INPUTS);
    let mut perm = [0u8, 1, 2, 3, 4, 5];
    let mut best = u64::MAX;
    loop {
        let mut x = tt::replicate(permute(t, &perm[..k]), k);
        best = best.min(x);
        for step in 1..(1u32 << k) {
            x = tt::flip_var(x, step.trailing_zeros() as usize);
            best = best.min(x);
        }
        if !next_permutation(&mut perm[..k]) {
            break;
        }
    }
    best
}

/// `true` if `a` is at least as good as `b` in area and in the sorted
/// input delays (`b` has the same number of inputs).
fn profile_dominates(a: &Gate, b: &Gate) -> bool {
    let k = usize::from(a.num_inputs);
    if a.area > b.area || k != usize::from(b.num_inputs) {
        return false;
    }
    let mut da = a.delay;
    let mut db = b.delay;
    da[..k].sort_by(f32::total_cmp);
    db[..k].sort_by(f32::total_cmp);
    (0..k).all(|i| da[i] <= db[i])
}

/// The composition of `root` (a library-cell gate) with `subs[j]` (a gate
/// or a new input when `None`) at pin `j`; inputs in pin order.
fn compose(lib: &Library, root: &Gate, subs: &[Option<&Gate>]) -> Gate {
    let rc = root.root();
    let mut nodes: Vec<GateNode> = Vec::new();
    let mut fanins: Vec<GateInput> = Vec::with_capacity(subs.len());
    let mut words: Vec<u64> = Vec::with_capacity(subs.len());
    let mut delay = [0.0f32; MAX_CELL_INPUTS];
    let mut area = root.area;
    let mut next = 0u8;
    for (j, s) in subs.iter().enumerate() {
        match s {
            None => {
                fanins.push(GateInput::Input(next));
                words.push(VAR_MASKS[usize::from(next)]);
                delay[usize::from(next)] = root.delay[j];
                next += 1;
            }
            Some(g) => {
                let base = nodes.len() as u8;
                for n in &g.nodes {
                    nodes.push(GateNode {
                        cell: n.cell,
                        fanins: n
                            .fanins
                            .iter()
                            .map(|f| match *f {
                                GateInput::Input(i) => GateInput::Input(next + i),
                                GateInput::Node(x) => GateInput::Node(base + x),
                            })
                            .collect(),
                    });
                }
                fanins.push(GateInput::Node(nodes.len() as u8 - 1));
                let m = usize::from(g.num_inputs);
                let positions: Vec<u8> = (0..m as u8).map(|i| next + i).collect();
                words.push(tt::stretch(g.truth, &positions));
                for i in 0..m {
                    delay[usize::from(next) + i] = g.delay[i] + root.delay[j];
                }
                area += g.area;
                next += g.num_inputs;
            }
        }
    }
    nodes.push(GateNode { cell: rc, fanins });
    let truth = tt::replicate(lib.cell(rc).expr.eval_words(&words), usize::from(next));
    Gate {
        num_inputs: next,
        truth,
        area,
        delay,
        nodes,
    }
}

/// Generates the non-dominated supergates of `lib` (library cells are not
/// included; [`super::Matcher::new`] adds them).
///
/// Deterministic: the result depends only on the library and the options.
/// Complexity: see the module documentation.
#[must_use]
pub fn supergates(lib: &Library, opts: &SupergateOptions) -> Vec<Gate> {
    let max_inputs = opts.max_inputs.clamp(2, MAX_CELL_INPUTS as u8);
    // Level-1 gates: cells with full support and at least two inputs.
    let cells: Vec<Gate> = lib
        .cells()
        .iter_enumerated()
        .filter(|(_, c)| c.pins.len() >= 2 && c.has_full_support())
        .filter_map(|(id, _)| Gate::from_cell(lib, id))
        .collect();
    // NP class -> members (index into `pool`; cells are members too).
    let mut pool: Vec<Gate> = cells.clone();
    let mut level: Vec<u8> = vec![1; pool.len()];
    let mut alive: Vec<bool> = vec![true; pool.len()];
    let mut classes: FxHashMap<u64, Vec<usize>> = FxHashMap::default();
    for (i, g) in pool.iter().enumerate() {
        classes
            .entry(np_canonical(g.truth, usize::from(g.num_inputs)))
            .or_default()
            .push(i);
    }
    let mut candidates = 0usize;
    for lvl in 2..=opts.max_levels {
        // Drivers: live gates of lower levels, sorted by input count.
        let mut drivers: Vec<usize> = (0..pool.len())
            .filter(|&i| alive[i] && level[i] < lvl)
            .collect();
        drivers.sort_by_key(|&i| (pool[i].num_inputs, i));
        // Option 0 is a new input; option o > 0 is drivers[o - 1].
        let inputs_of = |o: usize| {
            if o == 0 {
                1
            } else {
                pool[drivers[o - 1]].num_inputs
            }
        };
        let num_opts = drivers.len() + 1;
        let mut new_gates: Vec<Gate> = Vec::new();
        for root in &cells {
            let n = usize::from(root.num_inputs);
            if n > usize::from(max_inputs) {
                continue;
            }
            let rc = lib.cell(root.root());
            // sym[j]: pins j-1 and j are interchangeable.
            let sym: Vec<bool> = (0..n)
                .map(|j| {
                    j > 0
                        && tt::swap_adjacent(root.truth, j - 1) == root.truth
                        && rc.pins[j - 1]
                            .delay()
                            .total_cmp(&rc.pins[j].delay())
                            .is_eq()
                })
                .collect();
            let mut idx = [0usize; MAX_CELL_INPUTS];
            let mut used = [0u8; MAX_CELL_INPUTS + 1];
            let mut j = 0usize;
            loop {
                if candidates >= opts.max_candidates {
                    break;
                }
                if j == n {
                    let subs: Vec<Option<&Gate>> = idx[..n]
                        .iter()
                        .map(|&o| (o > 0).then(|| &pool[drivers[o - 1]]))
                        .collect();
                    let newest = idx[..n]
                        .iter()
                        .any(|&o| o > 0 && level[drivers[o - 1]] == lvl - 1);
                    if newest {
                        candidates += 1;
                        let g = compose(lib, root, &subs);
                        let dmax = g.delay[..usize::from(g.num_inputs)]
                            .iter()
                            .copied()
                            .fold(0.0, f32::max);
                        if g.area <= opts.max_area && dmax <= opts.max_delay {
                            new_gates.push(g);
                        }
                    }
                    j -= 1;
                    idx[j] += 1;
                    continue;
                }
                let fits = idx[j] < num_opts
                    && usize::from(used[j]) + usize::from(inputs_of(idx[j])) + (n - j - 1)
                        <= usize::from(max_inputs);
                if !fits {
                    // Options are sorted by inputs: none further fits.
                    if j == 0 {
                        break;
                    }
                    j -= 1;
                    idx[j] += 1;
                    continue;
                }
                used[j + 1] = used[j] + inputs_of(idx[j]);
                j += 1;
                if j < n {
                    idx[j] = if sym[j] { idx[j - 1] } else { 0 };
                }
            }
        }
        // Classify and filter.
        for g in new_gates {
            let key = np_canonical(g.truth, usize::from(g.num_inputs));
            let members = classes.entry(key).or_default();
            if members
                .iter()
                .any(|&m| alive[m] && profile_dominates(&pool[m], &g))
            {
                continue;
            }
            for &m in members.iter() {
                if level[m] > 1 && alive[m] && profile_dominates(&g, &pool[m]) {
                    alive[m] = false;
                }
            }
            members.push(pool.len());
            pool.push(g);
            level.push(lvl);
            alive.push(true);
        }
    }
    // Cap each class, smallest area (then smallest delays) first.
    let mut keys: Vec<u64> = classes.keys().copied().collect();
    keys.sort_unstable();
    for k in keys {
        let mut m: Vec<usize> = classes[&k]
            .iter()
            .copied()
            .filter(|&i| alive[i] && level[i] > 1)
            .collect();
        m.sort_by(|&a, &b| {
            let s = |g: &Gate| g.delay[..usize::from(g.num_inputs)].iter().sum::<f32>();
            pool[a]
                .area
                .total_cmp(&pool[b].area)
                .then(s(&pool[a]).total_cmp(&s(&pool[b])))
                .then(a.cmp(&b))
        });
        for &i in m.iter().skip(opts.max_per_class) {
            alive[i] = false;
        }
    }
    pool.into_iter()
        .zip(level.iter().zip(&alive))
        .filter(|(_, (l, a))| **l > 1 && **a)
        .map(|(g, _)| g)
        .collect()
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    #[test]
    fn np_canonical_is_invariant() {
        let [a, b, c, ..] = VAR_MASKS;
        let f = tt::replicate((a & !b) | c, 3);
        let g = tt::replicate((!c & b) | a, 3);
        assert_eq!(np_canonical(f, 3), np_canonical(g, 3));
        let h = tt::replicate(a ^ b ^ c, 3);
        assert_ne!(np_canonical(f, 3), np_canonical(h, 3));
    }
}
