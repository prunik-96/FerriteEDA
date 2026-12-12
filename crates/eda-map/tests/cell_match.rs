//! Boolean matching against brute force: every variant in the table
//! computes its key, and every (gate, permutation, phase) that implements
//! a function is dominated by a variant stored under that function.

#![allow(clippy::unwrap_used)]

use eda_core::{DetRng, FileId};
use eda_ir::tt::{self, VAR_MASKS};
use eda_map::cell::{Library, Match, Matcher, read_genlib};

fn library() -> Library {
    read_genlib(include_str!("data/cells.genlib"), FileId::from_raw(0))
        .unwrap()
        .0
}

/// The function of `gate` with input `j` driven by leaf `perm[j]`,
/// complemented if bit `perm[j]` of `phase` is set, computed by
/// evaluating the gate's cells (independently of the table's
/// truth-table permutation).
fn variant_truth(lib: &Library, m: &Matcher, gate: usize, perm: &[u8], phase: u8) -> u64 {
    let g = &m.gates()[gate];
    let ins: Vec<u64> = perm
        .iter()
        .map(|&l| {
            let v = VAR_MASKS[usize::from(l)];
            if phase >> l & 1 != 0 { !v } else { v }
        })
        .collect();
    tt::replicate(g.eval_words(lib, &ins), usize::from(g.num_inputs))
}

fn all_perms(k: usize) -> Vec<Vec<u8>> {
    let mut out = vec![vec![]];
    for _ in 0..k {
        let mut next = Vec::new();
        for p in &out {
            for v in 0..k as u8 {
                if !p.contains(&v) {
                    let mut q = p.clone();
                    q.push(v);
                    next.push(q);
                }
            }
        }
        out = next;
    }
    out
}

/// Brute force: all variants of all gates implementing `f` (`k` leaves).
fn brute(lib: &Library, m: &Matcher, f: u64, k: usize) -> Vec<Match> {
    let mut out = Vec::new();
    for (gi, g) in m.gates().iter().enumerate() {
        if usize::from(g.num_inputs) != k {
            continue;
        }
        for p in all_perms(k) {
            for phase in 0..(1u8 << k) {
                if variant_truth(lib, m, gi, &p, phase) == f {
                    let mut perm = [0u8; 6];
                    perm[..k].copy_from_slice(&p);
                    let mut delay = [0.0f32; 6];
                    for j in 0..k {
                        delay[usize::from(p[j])] = g.delay[j];
                    }
                    out.push(Match {
                        gate: gi as u32,
                        perm,
                        phase,
                        num_leaves: k as u8,
                        area: g.area,
                        delay,
                    });
                }
            }
        }
    }
    out
}

fn check(lib: &Library, m: &Matcher, f: u64, k: usize) {
    let table = m.lookup(f);
    for x in table {
        let k = usize::from(x.num_leaves);
        assert_eq!(
            variant_truth(lib, m, x.gate as usize, &x.perm[..k], x.phase),
            f,
            "{x:?}"
        );
        // The table is an antichain.
        for y in table {
            assert!(
                std::ptr::eq(x, y) || !y.dominates(x),
                "{x:?} dominated by {y:?}"
            );
        }
    }
    for b in brute(lib, m, f, k) {
        assert!(
            table.iter().any(|x| x.dominates(&b)),
            "{b:?} not covered for {f:#x}"
        );
    }
}

#[test]
fn table_equals_brute_force_on_library_functions() {
    let lib = library();
    let m = Matcher::new(&lib, Vec::new()).unwrap();
    assert!(m.num_matches() > 0);
    let mut rng = DetRng::seed_from_u64(7);
    // Functions of the gates themselves under random variants (≤ 4 inputs
    // keeps the brute force fast), and their complements.
    for _ in 0..200 {
        let gi = rng.below_usize(m.gates().len());
        let k = usize::from(m.gates()[gi].num_inputs);
        if k > 4 {
            continue;
        }
        let mut perm: Vec<u8> = (0..k as u8).collect();
        rng.shuffle(&mut perm);
        let phase = (rng.next_u32() & ((1 << k) - 1)) as u8;
        let f = variant_truth(&lib, &m, gi, &perm, phase);
        check(&lib, &m, f, k);
        check(&lib, &m, tt::replicate(!f, k), k);
    }
}

#[test]
fn random_functions_match_exactly_as_brute_force() {
    let lib = library();
    let m = Matcher::new(&lib, Vec::new()).unwrap();
    let mut rng = DetRng::seed_from_u64(11);
    for _ in 0..300 {
        let k = 2 + rng.below_usize(2);
        let f = tt::replicate(rng.next_u64(), k);
        if u32::from(tt::support(f)) != (1 << k) - 1 {
            continue;
        }
        let t = m.lookup(f);
        let b = brute(&lib, &m, f, k);
        assert_eq!(t.is_empty(), b.is_empty(), "{f:#x}");
        check(&lib, &m, f, k);
    }
}

#[test]
fn six_input_gates_have_all_variants() {
    let lib = library();
    let m = Matcher::new(&lib, Vec::new()).unwrap();
    let aoi = lib.cell_by_name("aoi222").unwrap();
    let gi = m.gates().iter().position(|g| g.root() == aoi).unwrap();
    let mut rng = DetRng::seed_from_u64(3);
    for _ in 0..50 {
        let mut perm: Vec<u8> = (0..6).collect();
        rng.shuffle(&mut perm);
        let phase = (rng.next_u32() & 63) as u8;
        let f = variant_truth(&lib, &m, gi, &perm, phase);
        let t = m.lookup(f);
        assert!(t.iter().any(|x| x.gate as usize == gi), "{f:#x}");
        for x in t {
            assert_eq!(
                variant_truth(&lib, &m, x.gate as usize, &x.perm, x.phase),
                f
            );
        }
    }
}

#[test]
fn incomplete_libraries_are_rejected() {
    let no_inv = "GATE nand2 1 Y=!(A*B); PIN * INV 1 9 1 0 1 0\n";
    let lib = read_genlib(no_inv, FileId::from_raw(0)).unwrap().0;
    assert!(Matcher::new(&lib, Vec::new()).is_err());
    let no_and = "GATE inv 1 Y=!A; PIN * INV 1 9 1 0 1 0\nGATE x 1 Y=A^B; PIN * INV 1 9 1 0 1 0\n";
    let lib = read_genlib(no_and, FileId::from_raw(0)).unwrap().0;
    assert!(Matcher::new(&lib, Vec::new()).is_err());
    let ok = "GATE inv 1 Y=!A; PIN * INV 1 9 1 0 1 0\nGATE o 1 Y=A+B; PIN * INV 1 9 1 0 1 0\n";
    let lib = read_genlib(ok, FileId::from_raw(0)).unwrap().0;
    assert!(Matcher::new(&lib, Vec::new()).is_ok());
}
