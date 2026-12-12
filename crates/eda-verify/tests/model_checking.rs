//! Model-checking engines cross-checked against explicit-state reachability
//! on random small sequential circuits; SEC on re-encoded state machines.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::cast_possible_truncation
)]

use eda_core::DetRng;
use eda_ir::{Aig, AigLit, LatchInit, Reset, ResetKind};
use eda_verify::mc::{BmcOptions, Certificate, SafetyResult, bmc, check_invariant, k_induction};
use eda_verify::{PdrOptions, SafetyOptions, check_safety, pdr, sec, write_vcd};
use proptest::prelude::*;

/// Random sequential AIG: `ni` inputs, `nl` latches, `na` ANDs, one bad
/// property and optionally a constraint.
fn random_seq(seed: u64, ni: usize, nl: usize, na: usize, constraint: bool) -> Aig {
    let mut rng = DetRng::seed_from_u64(seed);
    let mut g = Aig::new();
    let mut pool: Vec<AigLit> = (0..ni).map(|_| g.add_input()).collect();
    let mut ids = Vec::new();
    for _ in 0..nl {
        let init = match rng.below(5) {
            0 => LatchInit::One,
            1 => LatchInit::X,
            _ => LatchInit::Zero,
        };
        let (id, q) = g.add_latch(init);
        ids.push(id);
        pool.push(q);
    }
    for _ in 0..na {
        let a = pool[rng.below_usize(pool.len())] ^ rng.next_bool();
        let b = pool[rng.below_usize(pool.len())] ^ rng.next_bool();
        let x = g.and(a, b);
        if !x.is_const() {
            pool.push(x);
        }
    }
    let pick = |rng: &mut DetRng, pool: &[AigLit]| {
        pool[pool.len() - 1 - rng.below_usize(pool.len().min(12))] ^ rng.next_bool()
    };
    for id in ids {
        let d = pick(&mut rng, &pool);
        g.set_latch_next(id, d);
    }
    // Make the property fire rarely: AND of a few signals.
    let mut bad = AigLit::TRUE;
    for _ in 0..3 {
        let s = pick(&mut rng, &pool);
        bad = g.and(bad, s);
    }
    g.add_bad(bad);
    if constraint {
        let c = pool[rng.below_usize(pool.len())] ^ true;
        if c != AigLit::FALSE {
            g.add_constraint(c);
        }
    }
    g
}

/// Exact answer by breadth-first search over states; returns the length of
/// a shortest counterexample (frames) if the bad property is reachable.
fn explicit(g: &Aig) -> Option<usize> {
    let (ni, nl) = (g.num_inputs(), g.num_latches());
    assert!(ni <= 4 && nl <= 10);
    let eval = |state: u32, inp: u32| -> (bool, bool, u32) {
        let mut val = vec![false; g.num_nodes()];
        for (i, &n) in g.inputs().iter().enumerate() {
            val[n.index()] = inp >> i & 1 == 1;
        }
        for (j, l) in g.latches().iter().enumerate() {
            val[l.node.index()] = state >> j & 1 == 1;
        }
        for n in eda_ir::analysis::topo_order(g) {
            let (a, b) = (g.fanin0(n), g.fanin1(n));
            val[n.index()] =
                (val[a.node().index()] ^ a.is_compl()) && (val[b.node().index()] ^ b.is_compl());
        }
        let lv = |l: AigLit| val[l.node().index()] ^ l.is_compl();
        let ok = g.constraints().iter().all(|&c| lv(c));
        let bad = g.bad().iter().any(|&b| lv(b));
        let mut next = 0u32;
        for (j, l) in g.latches().iter().enumerate() {
            if lv(l.next) {
                next |= 1 << j;
            }
        }
        (ok, bad, next)
    };
    let mut frontier: Vec<u32> = Vec::new();
    for s in 0..1u32 << nl {
        let fits = g.latches().iter().enumerate().all(|(j, l)| match l.init {
            LatchInit::Zero => s >> j & 1 == 0,
            LatchInit::One => s >> j & 1 == 1,
            LatchInit::X => true,
        });
        if fits {
            frontier.push(s);
        }
    }
    let mut seen = vec![false; 1 << nl];
    for &s in &frontier {
        seen[s as usize] = true;
    }
    let mut depth = 1;
    while !frontier.is_empty() {
        let mut next_frontier = Vec::new();
        for &s in &frontier {
            for inp in 0..1u32 << ni {
                let (ok, bad, nx) = eval(s, inp);
                if !ok {
                    continue;
                }
                if bad {
                    return Some(depth);
                }
                if !seen[nx as usize] {
                    seen[nx as usize] = true;
                    next_frontier.push(nx);
                }
            }
        }
        frontier = next_frontier;
        depth += 1;
    }
    None
}

fn check_result(g: &Aig, r: &SafetyResult, truth: Option<usize>, engine: &str, seed: u64) {
    match (r, truth) {
        (SafetyResult::Unsafe(t), Some(_)) => {
            assert!(t.violates(g), "{engine} seed {seed}: invalid trace {t:?}");
        }
        (SafetyResult::Safe(cert), None) => {
            if let Certificate::Invariant(inv) = cert {
                assert!(
                    check_invariant(g, inv).unwrap(),
                    "{engine} seed {seed}: bad invariant"
                );
            }
        }
        (SafetyResult::Unknown { depth }, Some(d)) => {
            assert!(*depth < d, "{engine} seed {seed}: missed cex at {d}");
        }
        (SafetyResult::Unknown { .. }, None) => {}
        (r, t) => panic!("{engine} seed {seed}: got {r:?}, truth {t:?}"),
    }
}

#[test]
fn engines_agree_with_explicit_state_search() {
    let (mut safe, mut unsafe_) = (0, 0);
    for seed in 0..150u64 {
        let nl = 2 + (seed % 7) as usize;
        let g = random_seq(seed, 1 + (seed % 3) as usize, nl, 8 + 2 * nl, seed % 4 == 0);
        let truth = explicit(&g);
        if truth.is_some() {
            unsafe_ += 1;
        } else {
            safe += 1;
        }
        let opts = BmcOptions {
            max_depth: 1 << nl.min(6),
            conflict_limit: None,
        };
        let r = bmc(&g, &opts).unwrap();
        check_result(&g, &r, truth, "bmc", seed);
        if let (SafetyResult::Unsafe(t), Some(d)) = (&r, truth) {
            assert_eq!(t.len(), d, "bmc seed {seed}: not a shortest trace");
        }
        let r = k_induction(
            &g,
            &BmcOptions {
                max_depth: 1 << nl,
                conflict_limit: None,
            },
        )
        .unwrap();
        check_result(&g, &r, truth, "k-induction", seed);
        let r = pdr(&g, &PdrOptions::default()).unwrap();
        check_result(&g, &r, truth, "pdr", seed);
        assert!(
            !matches!(r, SafetyResult::Unknown { .. }),
            "pdr seed {seed} undecided"
        );
        let r = pdr(
            &g,
            &PdrOptions {
                generalize: false,
                ..PdrOptions::default()
            },
        )
        .unwrap();
        check_result(&g, &r, truth, "pdr-nogen", seed);
    }
    assert!(
        safe > 20 && unsafe_ > 20,
        "unbalanced: {safe} safe / {unsafe_} unsafe"
    );
}

/// Mod-`m` counter with output "count == m - 1", in binary or one-hot.
fn mod_counter(m: usize, one_hot: bool, bug: bool) -> Aig {
    let mut g = Aig::new();
    let en = g.add_input();
    if one_hot {
        let qs: Vec<_> = (0..m)
            .map(|i| {
                g.add_latch(if i == 0 {
                    LatchInit::One
                } else {
                    LatchInit::Zero
                })
            })
            .collect();
        for i in 0..m {
            let prev = qs[(i + m - 1) % m].1;
            let d = g.mux(en, prev, qs[i].1);
            g.set_latch_next(qs[i].0, d);
        }
        let last = if bug { qs[m - 2].1 } else { qs[m - 1].1 };
        g.add_output(last);
    } else {
        let n = usize::BITS as usize - (m - 1).leading_zeros() as usize;
        let qs: Vec<_> = (0..n).map(|_| g.add_latch(LatchInit::Zero)).collect();
        let bits: Vec<AigLit> = qs.iter().map(|&(_, q)| q).collect();
        let is = |g: &mut Aig, v: usize| {
            let ls: Vec<AigLit> = bits
                .iter()
                .enumerate()
                .map(|(i, &b)| b ^ (v >> i & 1 == 0))
                .collect();
            g.and_n(&ls)
        };
        let at_end = is(&mut g, m - 1);
        let mut carry = AigLit::TRUE;
        for (i, &(id, q)) in qs.iter().enumerate() {
            let inc = g.xor(q, carry);
            carry = g.and(q, carry);
            let wrapped = g.and(inc, !at_end);
            let d = g.mux(en, wrapped, q);
            g.set_latch_next(id, d);
            let _ = i;
        }
        g.add_output(at_end);
    }
    g
}

#[test]
fn sec_binary_vs_one_hot() {
    for m in [3, 5, 6, 9] {
        let a = mod_counter(m, false, false);
        let b = mod_counter(m, true, false);
        let r = sec(&a, &b, &SafetyOptions::default()).unwrap();
        assert!(matches!(r, SafetyResult::Safe(_)), "m={m}: {r:?}");
        let c = mod_counter(m, true, true);
        let r = sec(&a, &c, &SafetyOptions::default()).unwrap();
        let SafetyResult::Unsafe(t) = r else {
            panic!("m={m}: {r:?}")
        };
        let p = sec::sec_product(&a, &c).unwrap();
        assert!(t.violates(&p));
        let mut vcd = Vec::new();
        write_vcd(&p, &t, &mut vcd).unwrap();
        assert!(String::from_utf8(vcd).unwrap().contains("$enddefinitions"));
    }
}

#[test]
fn latch_controls_are_honoured() {
    // A register with enable and synchronous reset: q' = rst ? 0 : (en ? d : q).
    // Property: q is never 1 while rst was asserted in the previous cycle.
    let mut g = Aig::new();
    let d = g.add_input();
    let en = g.add_input();
    let rst = g.add_input();
    let (l, q) = g.add_latch(LatchInit::Zero);
    g.set_latch_next(l, d);
    g.set_latch_enable(l, Some(en));
    g.set_latch_reset(
        l,
        Some(Reset {
            signal: rst,
            kind: ResetKind::Sync,
            value: false,
        }),
    );
    let (pl, prev_rst) = g.add_latch(LatchInit::Zero);
    g.set_latch_next(pl, rst);
    let bad = g.and(prev_rst, q);
    g.add_bad(bad);
    let r = check_safety(&g, &SafetyOptions::default()).unwrap();
    assert!(matches!(r, SafetyResult::Safe(_)), "{r:?}");
    // Without the reset the property fails, and the trace replays on the
    // original (unlowered) design.
    let mut h = g.clone();
    h.set_latch_reset(l, None);
    let r = check_safety(&h, &SafetyOptions::default()).unwrap();
    let SafetyResult::Unsafe(t) = r else {
        panic!("{r:?}")
    };
    assert!(t.violates(&h));
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(60))]

    #[test]
    fn prop_pdr_matches_explicit(seed in any::<u64>(), nl in 2usize..8, ni in 1usize..4) {
        let g = random_seq(seed, ni, nl, 3 * nl + 4, seed % 3 == 0);
        let truth = explicit(&g);
        let r = pdr(&g, &PdrOptions::default()).unwrap();
        match (&r, truth) {
            (SafetyResult::Unsafe(t), Some(_)) => prop_assert!(t.violates(&g)),
            (SafetyResult::Safe(Certificate::Invariant(inv)), None) => prop_assert!(check_invariant(&g, inv).unwrap()),
            (SafetyResult::Safe(Certificate::Combinational), None) => {}
            _ => prop_assert!(false, "pdr {:?} vs truth {:?}", r, truth),
        }
    }
}
