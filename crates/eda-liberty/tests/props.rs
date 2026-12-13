//! Property tests: expressions printed in every Liberty syntax variant
//! parse back to the same function; `Lut` interpolation is exact on grid
//! points and reproduces bilinear functions everywhere (interpolation
//! inside, linear extrapolation outside).
#![allow(clippy::unwrap_used, clippy::float_cmp)]

use eda_liberty::{BoolExpr, Lut};
use proptest::prelude::*;

const NAMES: [&str; 5] = ["A", "B1", "C_2", "d", "EN"];

fn expr() -> impl Strategy<Value = BoolExpr> {
    let leaf = prop_oneof![
        (0u32..5).prop_map(BoolExpr::Pin),
        any::<bool>().prop_map(BoolExpr::Const),
    ];
    leaf.prop_recursive(6, 48, 4, |inner| {
        prop_oneof![
            inner.clone().prop_map(|e| BoolExpr::Not(Box::new(e))),
            prop::collection::vec(inner.clone(), 2..4).prop_map(BoolExpr::And),
            prop::collection::vec(inner.clone(), 2..4).prop_map(BoolExpr::Or),
            prop::collection::vec(inner, 2..4).prop_map(BoolExpr::Xor),
        ]
    })
}

/// Precedence per the Liberty Reference Manual: inversion > XOR > AND > OR.
fn prec(e: &BoolExpr) -> u8 {
    match e {
        BoolExpr::Or(v) if v.len() > 1 => 1,
        BoolExpr::And(v) if v.len() > 1 => 2,
        BoolExpr::Xor(v) if v.len() > 1 => 3,
        BoolExpr::Not(_) => 4,
        _ => 5,
    }
}

fn next(ch: &mut dyn Iterator<Item = u8>) -> u8 {
    ch.next().unwrap_or(0)
}

/// Prints `child`, in parentheses if `need` (or at random).
fn wrap(child: &BoolExpr, need: bool, ch: &mut dyn Iterator<Item = u8>, out: &mut String) {
    let paren = need || next(ch).is_multiple_of(7);
    if paren {
        out.push('(');
    }
    print(child, ch, out);
    if paren {
        out.push(')');
    }
}

/// Test-side printer with minimal parentheses (by precedence; same-operator
/// children need none since the operators are associative) and randomly
/// chosen spellings: `!x`/`x'`, `&`/`*`/space, `|`/`+`, extra parentheses.
/// Recursive; the strategy bounds the depth.
fn print(e: &BoolExpr, ch: &mut dyn Iterator<Item = u8>, out: &mut String) {
    match e {
        BoolExpr::Const(b) => out.push(if *b { '1' } else { '0' }),
        BoolExpr::Pin(i) => out.push_str(NAMES[*i as usize]),
        BoolExpr::Not(x) => {
            if next(ch).is_multiple_of(2) {
                out.push('!');
                wrap(x, prec(x) < 4, ch, out);
            } else {
                wrap(x, prec(x) < 5, ch, out);
                out.push('\'');
            }
        }
        BoolExpr::And(v) | BoolExpr::Or(v) | BoolExpr::Xor(v) => {
            if v.is_empty() {
                out.push(if matches!(e, BoolExpr::And(_)) {
                    '1'
                } else {
                    '0'
                });
                return;
            }
            let p = prec(e);
            for (k, x) in v.iter().enumerate() {
                if k > 0 {
                    let sep = match e {
                        BoolExpr::And(_) => [" & ", "*", " "][usize::from(next(ch) % 3)],
                        BoolExpr::Or(_) => [" | ", "+"][usize::from(next(ch) % 2)],
                        _ => [" ^ ", "^"][usize::from(next(ch) % 2)],
                    };
                    out.push_str(sep);
                }
                wrap(x, prec(x) < p, ch, out);
            }
        }
    }
}

fn resolve(n: &str) -> Option<u32> {
    NAMES.iter().position(|&x| x == n).map(|i| i as u32)
}

fn reference(e: &BoolExpr) -> Vec<bool> {
    (0..32u32).map(|m| e.eval(|v| (m >> v) & 1 == 1)).collect()
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(512))]

    #[test]
    fn printed_expressions_parse_back(e in expr(), choices in prop::collection::vec(any::<u8>(), 64)) {
        let mut text = String::new();
        print(&e, &mut choices.into_iter().cycle(), &mut text);
        let back = BoolExpr::parse(&text, resolve).unwrap();
        prop_assert_eq!(reference(&back), reference(&e), "{}", text);
        prop_assert_eq!(back.truth_table(5), e.truth_table(5));
        let canon = e.to_liberty(|i| NAMES[i as usize].to_owned());
        let again = BoolExpr::parse(&canon, resolve).unwrap();
        prop_assert_eq!(again.truth_table(5), e.truth_table(5));
        let tt = e.truth_table(5);
        for (m, &b) in reference(&e).iter().enumerate() {
            prop_assert_eq!(tt.bit(m), b);
        }
    }

    #[test]
    fn lut_grid_exact_and_bilinear_reproduced(
        n1 in 1usize..5, n2 in 1usize..5,
        steps1 in prop::collection::vec(0.1f64..10.0, 4),
        steps2 in prop::collection::vec(0.1f64..10.0, 4),
        coef in prop::collection::vec(-5.0f64..5.0, 4),
        noise in prop::collection::vec(-100.0f64..100.0, 16),
        x in -20.0f64..60.0, y in -20.0f64..60.0,
    ) {
        let axis = |n: usize, steps: &[f64]| {
            let mut v = vec![1.0];
            for s in &steps[..n - 1] {
                v.push(v[v.len() - 1] + s);
            }
            v
        };
        let (i1, i2) = (axis(n1, &steps1), axis(n2, &steps2));
        // Arbitrary values: exact on grid points.
        let t = Lut { index_1: i1.clone(), index_2: i2.clone(), values: noise[..n1 * n2].to_vec(), ..Lut::default() };
        for (a, &p) in i1.iter().enumerate() {
            for (b, &q) in i2.iter().enumerate() {
                prop_assert_eq!(t.interpolate(p, q), t.values[a * n2 + b]);
            }
        }
        // Inside a cell: within the corner values.
        let (lo, hi) = t.values.iter().fold((f64::MAX, f64::MIN), |(l, h), &v| (l.min(v), h.max(v)));
        let xi = x.clamp(i1[0], i1[n1 - 1]);
        let yi = y.clamp(i2[0], i2[n2 - 1]);
        let v = t.interpolate(xi, yi);
        prop_assert!(v >= lo - 1e-9 && v <= hi + 1e-9);
        // A bilinear function is reproduced everywhere, also outside.
        let f = |p: f64, q: f64| {
            let d = if n1 > 1 && n2 > 1 { coef[3] } else { 0.0 };
            coef[0] + coef[1] * p * f64::from(u8::from(n1 > 1)) + coef[2] * q * f64::from(u8::from(n2 > 1)) + d * p * q
        };
        let mut vals = Vec::new();
        for &p in &i1 {
            for &q in &i2 {
                vals.push(f(p, q));
            }
        }
        let b = Lut { index_1: i1, index_2: i2, values: vals, ..Lut::default() };
        let got = b.interpolate(x, y);
        let want = f(x, y);
        prop_assert!((got - want).abs() <= 1e-9 * (1.0 + want.abs()), "{} vs {}", got, want);
    }
}
