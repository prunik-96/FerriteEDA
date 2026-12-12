//! Verification benchmarks: CEC of adder architectures and of a rewritten
//! multiplier, and IC3/PDR on a counter property.
#![allow(missing_docs, clippy::unwrap_used)]

use criterion::{Criterion, criterion_group, criterion_main};
use eda_ir::{Aig, AigLit};
use eda_verify::mutate::random_rewrite;
use eda_verify::{CecOptions, CecVerdict, PdrOptions, SafetyResult, cec, pdr};

fn adder(n: usize, ks: bool) -> Aig {
    let mut g = Aig::new();
    let a = g.add_word_input("a", n);
    let b = g.add_word_input("b", n);
    let (s, c) = if ks {
        g.kogge_stone_adder(&a, &b, AigLit::FALSE)
    } else {
        g.ripple_adder(&a, &b, AigLit::FALSE)
    };
    g.add_word_output("y", &s);
    g.add_output(c);
    g
}

fn multiplier(n: usize) -> Aig {
    let mut g = Aig::new();
    let a = g.add_word_input("a", n);
    let b = g.add_word_input("b", n);
    let p = g.array_multiplier(&a, &b);
    g.add_word_output("y", &p);
    g
}

fn bench(c: &mut Criterion) {
    let mut grp = c.benchmark_group("verify");
    grp.sample_size(10);
    let (r64, k64) = (adder(64, false), adder(64, true));
    grp.bench_function("cec_ripple_vs_ks_64", |b| {
        b.iter(|| {
            assert_eq!(
                cec(&r64, &k64, &CecOptions::default()).unwrap().verdict,
                CecVerdict::Equivalent
            );
        });
    });
    let m = multiplier(10);
    let mr = random_rewrite(&m, 7, 30);
    grp.bench_function("cec_mult10_rewritten", |b| {
        b.iter(|| {
            assert_eq!(
                cec(&m, &mr, &CecOptions::default()).unwrap().verdict,
                CecVerdict::Equivalent
            );
        });
    });
    let ctr = counter_property(8);
    grp.bench_function("pdr_counter8", |b| {
        b.iter(|| {
            assert!(matches!(
                pdr(&ctr, &PdrOptions::default()).unwrap(),
                SafetyResult::Safe(_)
            ));
        });
    });
    grp.finish();
}

/// `n`-bit counter wrapping at 2^(n-1)+1 that never reaches all-ones.
fn counter_property(n: usize) -> Aig {
    let mut g = Aig::new();
    let qs: Vec<_> = (0..n)
        .map(|_| g.add_latch(eda_ir::LatchInit::Zero))
        .collect();
    let bits: Vec<AigLit> = qs.iter().map(|&(_, q)| q).collect();
    let mut carry = AigLit::TRUE;
    let mut next = Vec::new();
    for &b in &bits {
        next.push(g.xor(b, carry));
        carry = g.and(b, carry);
    }
    let wrap = (1u64 << (n - 1)) + 1;
    let ls: Vec<AigLit> = bits
        .iter()
        .enumerate()
        .map(|(i, &b)| b ^ (wrap >> i & 1 == 0))
        .collect();
    let at_wrap = g.and_n(&ls);
    for (i, &(id, _)) in qs.iter().enumerate() {
        let d = g.and(next[i], !at_wrap);
        g.set_latch_next(id, d);
    }
    let all = g.and_n(&bits);
    g.add_bad(all);
    g
}

criterion_group!(benches, bench);
criterion_main!(benches);
