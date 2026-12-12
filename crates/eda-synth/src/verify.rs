//! The per-pass equivalence check of [`crate::VerifyMode`].

use crate::{SynthError, VerifyMode};
use eda_ir::sim::{Patterns, simulate_lits};
use eda_ir::{Aig, AigLit};
use eda_verify::{CecOptions, CecVerdict, cec};

fn has_controls(g: &Aig) -> bool {
    g.latches()
        .iter()
        .any(|l| l.enable.is_some() || l.reset.is_some())
}

fn sinks(g: &Aig) -> Vec<AigLit> {
    let mut v = Vec::new();
    g.for_each_sink(|l| v.push(l));
    v
}

/// Compares `after` with `reference` sink by sink. `O(n · words)` for
/// simulation, plus a CEC for [`VerifyMode::Full`] (latch enables and
/// resets folded into the next-state functions on both sides first).
pub(crate) fn check(
    reference: &Aig,
    after: &Aig,
    mode: VerifyMode,
    seed: u64,
    pass: &'static str,
) -> Result<(), SynthError> {
    let fail = |message: String| Err(SynthError::Verification { pass, message });
    let words = match mode {
        VerifyMode::Off => return Ok(()),
        VerifyMode::Sampled { words } => words.max(1),
        VerifyMode::Full => 4,
    };
    let (sa, sb) = (sinks(reference), sinks(after));
    if sa.len() != sb.len()
        || reference.num_inputs() != after.num_inputs()
        || reference.num_latches() != after.num_latches()
    {
        return fail("the inputs, latches or sinks changed".into());
    }
    let p = Patterns::random_for(reference, words, seed);
    let va = simulate_lits(reference, &p, &sa)?;
    let vb = simulate_lits(after, &p, &sb)?;
    if let Some(i) =
        (0..sa.len()).find(|&i| va[i * words..(i + 1) * words] != vb[i * words..(i + 1) * words])
    {
        return fail(format!("sink {i} differs under random simulation"));
    }
    if mode == VerifyMode::Full {
        let r = if has_controls(reference) || has_controls(after) {
            // CEC compares plain next-state functions: fold enables and
            // resets into them the same way on both sides.
            let (mut a, mut b) = (reference.clone(), after.clone());
            a.lower_latch_controls(true)?;
            b.lower_latch_controls(true)?;
            cec(&a, &b, &CecOptions::default())?
        } else {
            cec(reference, after, &CecOptions::default())?
        };
        if !matches!(r.verdict, CecVerdict::Equivalent) {
            return fail(format!("CEC verdict {:?}", r.verdict));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;
    use eda_ir::LatchInit;

    fn pair() -> (Aig, Aig) {
        let mut g = Aig::new();
        let x = g.add_inputs(3);
        let (l, q) = g.add_latch(LatchInit::Zero);
        let a = g.and(x[0], x[1]);
        let o = g.and(a, q);
        g.add_output(o);
        g.set_latch_next(l, a);
        g.set_latch_enable(l, Some(x[2]));
        let mut h = g.clone();
        // The bug: one fanin of the output's AND is complemented.
        let wrong = h.and(a, !q);
        h.set_output(eda_ir::OutputId::from_raw(0), wrong);
        (g, h)
    }

    #[test]
    fn changed_functions_are_caught() {
        let (g, h) = pair();
        for mode in [VerifyMode::Sampled { words: 1 }, VerifyMode::Full] {
            check(&g, &g.clone(), mode, 1, "t").unwrap();
            let e = check(&g, &h, mode, 1, "t").unwrap_err();
            assert!(
                matches!(e, SynthError::Verification { pass: "t", .. }),
                "{e}"
            );
        }
        check(&g, &h, VerifyMode::Off, 1, "t").unwrap();
        let mut fewer = g.clone();
        fewer.add_output(AigLit::TRUE);
        assert!(check(&g, &fewer, VerifyMode::Full, 1, "t").is_err());
    }
}
