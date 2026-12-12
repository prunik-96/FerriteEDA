//! Arithmetic builders against native integer arithmetic.
#![allow(clippy::unwrap_used)]
mod common;

use common::{bits, eval, value};
use eda_core::DetRng;
use eda_ir::{Aig, AigLit, analysis};

#[test]
fn full_adder_exhaustive() {
    let mut g = Aig::new();
    let (a, b, c) = (g.add_input(), g.add_input(), g.add_input());
    let (s, co) = g.full_adder(a, b, c);
    g.add_output(s);
    g.add_output(co);
    let vectors: Vec<Vec<bool>> = (0..8u128).map(|m| bits(m, 3)).collect();
    for (m, out) in eval(&g, &vectors).iter().enumerate() {
        let total = (m & 1) + (m >> 1 & 1) + (m >> 2 & 1);
        assert_eq!(out[0], total & 1 == 1, "sum, m = {m}");
        assert_eq!(out[1], total >= 2, "carry, m = {m}");
    }
    g.check().unwrap();
}

#[derive(Clone, Copy)]
enum Adder {
    Ripple,
    KoggeStone,
}

fn build_adder(kind: Adder, n: usize) -> Aig {
    let mut g = Aig::new();
    let a = g.add_word_input("a", n);
    let b = g.add_word_input("b", n);
    let cin = g.add_named_input("cin");
    let (s, c) = match kind {
        Adder::Ripple => g.ripple_adder(&a, &b, cin),
        Adder::KoggeStone => g.kogge_stone_adder(&a, &b, cin),
    };
    g.add_word_output("s", &s);
    g.add_named_output("cout", c);
    g.check().unwrap();
    g
}

fn check_adder(kind: Adder, n: usize, samples: usize) {
    let g = build_adder(kind, n);
    let mut rng = DetRng::seed_from_u64(n as u64);
    let mask: u128 = if n == 128 {
        u128::MAX
    } else {
        (1u128 << n) - 1
    };
    let mut ops = Vec::new();
    // Corner cases first.
    for &(x, y, c) in &[
        (0, 0, 0),
        (mask, 1, 0),
        (mask, mask, 1),
        (mask, 0, 1),
        (1, mask, 0),
    ] {
        ops.push((x, y, c));
    }
    while ops.len() < samples {
        let x = (u128::from(rng.next_u64()) << 64 | u128::from(rng.next_u64())) & mask;
        let y = (u128::from(rng.next_u64()) << 64 | u128::from(rng.next_u64())) & mask;
        ops.push((x, y, u128::from(rng.next_bool())));
    }
    let vectors: Vec<Vec<bool>> = ops
        .iter()
        .map(|&(x, y, c)| {
            let mut v = bits(x, n);
            v.extend(bits(y, n));
            v.push(c == 1);
            v
        })
        .collect();
    for (&(x, y, c), out) in ops.iter().zip(eval(&g, &vectors)) {
        let want = x + y + c; // n ≤ 64 so no overflow in u128
        assert_eq!(
            value(&out[..n]),
            want & mask,
            "{n}-bit sum of {x} + {y} + {c}"
        );
        assert_eq!(
            out[n],
            want >> n & 1 == 1,
            "{n}-bit carry of {x} + {y} + {c}"
        );
    }
}

#[test]
fn ripple_adders_match_u128() {
    for n in [4, 16, 32, 64] {
        check_adder(Adder::Ripple, n, 300);
    }
}

#[test]
fn kogge_stone_adders_match_u128() {
    for n in [4, 16, 32, 64] {
        check_adder(Adder::KoggeStone, n, 300);
    }
}

#[test]
fn four_bit_adders_exhaustive() {
    for kind in [Adder::Ripple, Adder::KoggeStone] {
        let g = build_adder(kind, 4);
        let tts = eda_ir::sim::exhaustive(&g).unwrap();
        for m in 0..512usize {
            let (x, y, c) = (m & 15, m >> 4 & 15, m >> 8 & 1);
            let s = x + y + c;
            for (bit, tt) in tts.iter().enumerate() {
                assert_eq!(tt.bit(m), s >> bit & 1 == 1);
            }
        }
    }
}

#[test]
fn kogge_stone_depth_is_logarithmic_ripple_linear() {
    let mut ks = Vec::new();
    let mut rc = Vec::new();
    for n in [4usize, 8, 16, 32, 64] {
        let dk = analysis::depth(&build_adder(Adder::KoggeStone, n));
        let dr = analysis::depth(&build_adder(Adder::Ripple, n));
        let log = n.ilog2();
        // Prefix tree: 2 levels per stage + xor/generate overhead.
        assert!(dk <= 2 * log + 6, "KS depth {dk} for n = {n}");
        assert!(dr >= n as u32, "ripple depth {dr} for n = {n}");
        ks.push(dk);
        rc.push(dr);
    }
    // Doubling the width adds a constant to KS depth but doubles ripple depth.
    for w in ks.windows(2) {
        assert!(w[1] - w[0] <= 2, "{ks:?}");
    }
    for w in rc.windows(2) {
        assert!(w[1] >= 2 * w[0] - 4, "{rc:?}");
    }
}

#[test]
fn comparators_match_native() {
    let mut rng = DetRng::seed_from_u64(99);
    for n in [1usize, 5, 16, 32] {
        let mut g = Aig::new();
        let a = g.add_word_input("a", n);
        let b = g.add_word_input("b", n);
        let ltu = g.less_than(&a, &b, false);
        let lts = g.less_than(&a, &b, true);
        let eq = g.equal(&a, &b);
        g.add_output(ltu);
        g.add_output(lts);
        g.add_output(eq);
        let mask = (1u128 << n) - 1;
        let ops: Vec<(u128, u128)> = (0..200)
            .map(|i| {
                let x = u128::from(rng.next_u64()) & mask;
                let y = if i % 7 == 0 {
                    x
                } else {
                    u128::from(rng.next_u64()) & mask
                };
                (x, y)
            })
            .collect();
        let vectors: Vec<Vec<bool>> = ops
            .iter()
            .map(|&(x, y)| {
                let mut v = bits(x, n);
                v.extend(bits(y, n));
                v
            })
            .collect();
        let sext = |x: u128| -> i128 {
            let sign = 1u128 << (n - 1);
            if x & sign != 0 {
                x.cast_signed() - (1i128 << n)
            } else {
                x.cast_signed()
            }
        };
        for (&(x, y), out) in ops.iter().zip(eval(&g, &vectors)) {
            assert_eq!(out[0], x < y, "unsigned {x} < {y}, n = {n}");
            assert_eq!(out[1], sext(x) < sext(y), "signed {x} < {y}, n = {n}");
            assert_eq!(out[2], x == y);
        }
    }
}

#[test]
fn array_multiplier_matches_u128() {
    let mut rng = DetRng::seed_from_u64(5);
    for n in [4usize, 16, 32, 64] {
        let mut g = Aig::new();
        let a = g.add_word_input("a", n);
        let b = g.add_word_input("b", n);
        let p = g.array_multiplier(&a, &b);
        assert_eq!(p.len(), 2 * n);
        g.add_word_output("p", &p);
        let mask = if n == 64 {
            u128::from(u64::MAX)
        } else {
            (1u128 << n) - 1
        };
        let ops: Vec<(u128, u128)> = (0..128)
            .map(|_| {
                (
                    u128::from(rng.next_u64()) & mask,
                    u128::from(rng.next_u64()) & mask,
                )
            })
            .chain([(mask, mask), (0, mask), (1, mask)])
            .collect();
        let vectors: Vec<Vec<bool>> = ops
            .iter()
            .map(|&(x, y)| {
                let mut v = bits(x, n);
                v.extend(bits(y, n));
                v
            })
            .collect();
        for (&(x, y), out) in ops.iter().zip(eval(&g, &vectors)) {
            assert_eq!(value(&out), x * y, "{x} * {y}, n = {n}");
        }
    }
}

#[test]
fn balanced_gates() {
    let mut g = Aig::new();
    let ins = g.add_inputs(9);
    let and = g.and_n(&ins);
    let or = g.or_n(&ins);
    let par = g.xor_n(&ins);
    let maj = g.maj(ins[0], ins[1], ins[2]);
    for l in [and, or, par, maj] {
        g.add_output(l);
    }
    assert_eq!(analysis::depth(&g), 8); // xor_n: ⌈log₂ 9⌉ = 4 levels × 2
    let tts = eda_ir::sim::exhaustive(&g).unwrap();
    for m in 0..512usize {
        assert_eq!(tts[0].bit(m), m == 511);
        assert_eq!(tts[1].bit(m), m != 0);
        assert_eq!(tts[2].bit(m), m.count_ones() % 2 == 1);
        assert_eq!(tts[3].bit(m), (m & 7).count_ones() >= 2);
    }
    let _ = AigLit::TRUE;
}
