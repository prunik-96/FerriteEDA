//! Miters and product machines.
//!
//! For combinational equivalence both designs are copied into **one** AIG
//! over shared combinational inputs (primary inputs matched by position,
//! latch outputs matched by position and treated as pseudo-inputs). Structural
//! hashing then already merges identical logic, and SAT sweeping works on
//! the joint graph. For sequential equivalence the product machine keeps both
//! sets of latches and asserts that corresponding outputs differ as the bad
//! property.

use eda_ir::{Aig, AigLit, AigNode, LatchInit, NodeKind};

use crate::VerifyError;

/// Two designs over shared combinational inputs.
#[derive(Clone, Debug)]
pub struct Joint {
    /// The combined graph (outputs: `a`'s compared points then `b`'s).
    pub aig: Aig,
    /// Literal pairs to compare: outputs, then latch next-state functions.
    pub pairs: Vec<(AigLit, AigLit)>,
    /// Number of primary-output pairs (the rest are next-state pairs).
    pub num_output_pairs: usize,
}

fn check_interface(a: &Aig, b: &Aig, sequential: bool) -> Result<(), VerifyError> {
    if a.num_inputs() != b.num_inputs() {
        return Err(VerifyError::Interface(format!(
            "input counts differ: {} vs {}",
            a.num_inputs(),
            b.num_inputs()
        )));
    }
    if a.num_outputs() != b.num_outputs() {
        return Err(VerifyError::Interface(format!(
            "output counts differ: {} vs {}",
            a.num_outputs(),
            b.num_outputs()
        )));
    }
    if !sequential && a.num_latches() != b.num_latches() {
        return Err(VerifyError::Interface(format!(
            "latch counts differ: {} vs {} (combinational check needs latch correspondence; use SEC)",
            a.num_latches(),
            b.num_latches()
        )));
    }
    for (name, g) in [("first", a), ("second", b)] {
        if g.latches()
            .iter()
            .any(|l| l.enable.is_some() || l.reset.is_some())
        {
            return Err(VerifyError::Unsupported(format!(
                "{name} design has latch enables/resets; call Aig::lower_latch_controls first"
            )));
        }
    }
    Ok(())
}

/// Copies the AND logic of `src` into `dst`, given the images of `src`'s
/// combinational inputs in `map` (indexed by node). Returns the completed map.
pub(crate) fn copy_logic(src: &Aig, dst: &mut Aig, map: &mut [AigLit]) {
    let roots: Vec<AigNode> = {
        let mut r = Vec::new();
        src.for_each_sink(|l| r.push(l.node()));
        r
    };
    for n in src.dfs_post_order(&roots) {
        let (x, y) = (src.fanin0(n), src.fanin1(n));
        let a = map[x.node().index()] ^ x.is_compl();
        let b = map[y.node().index()] ^ y.is_compl();
        map[n.index()] = dst.and(a, b);
    }
}

/// Builds the joint graph for combinational equivalence checking.
///
/// # Errors
/// [`VerifyError::Interface`] if input/output/latch counts differ;
/// [`VerifyError::Unsupported`] if latch controls are not lowered.
pub fn joint(a: &Aig, b: &Aig) -> Result<Joint, VerifyError> {
    check_interface(a, b, false)?;
    let mut g = Aig::new();
    let ins: Vec<AigLit> = (0..a.num_inputs()).map(|_| g.add_input()).collect();
    let lats: Vec<AigLit> = a.latches().iter().map(|l| g.add_latch(l.init).1).collect();
    let mut maps = Vec::new();
    for src in [a, b] {
        let mut map = vec![AigLit::INVALID; src.num_nodes()];
        map[0] = AigLit::FALSE;
        for (i, &n) in src.inputs().iter().enumerate() {
            map[n.index()] = ins[i];
        }
        for (i, l) in src.latches().iter().enumerate() {
            map[l.node.index()] = lats[i];
        }
        copy_logic(src, &mut g, &mut map);
        maps.push(map);
    }
    let m = |k: usize, l: AigLit| maps[k][l.node().index()] ^ l.is_compl();
    let mut pairs: Vec<(AigLit, AigLit)> = a
        .outputs()
        .iter()
        .zip(b.outputs())
        .map(|(&x, &y)| (m(0, x), m(1, y)))
        .collect();
    let num_output_pairs = pairs.len();
    pairs.extend(
        a.latches()
            .iter()
            .zip(b.latches())
            .map(|(x, y)| (m(0, x.next), m(1, y.next))),
    );
    for &(x, y) in &pairs {
        g.add_output(x);
        g.add_output(y);
    }
    Ok(Joint {
        aig: g,
        pairs,
        num_output_pairs,
    })
}

/// Builds the sequential product machine of `a` and `b` over shared
/// primary inputs. Its single bad property is "some output pair differs";
/// the outputs of the product are `a`'s outputs followed by `b`'s.
///
/// # Errors
/// [`VerifyError::Interface`] / [`VerifyError::Unsupported`] as for [`joint`].
pub fn product(a: &Aig, b: &Aig) -> Result<Aig, VerifyError> {
    check_interface(a, b, true)?;
    let mut g = Aig::new();
    let ins: Vec<AigLit> = (0..a.num_inputs()).map(|_| g.add_input()).collect();
    let mut outs = Vec::new();
    for src in [a, b] {
        let mut map = vec![AigLit::INVALID; src.num_nodes()];
        map[0] = AigLit::FALSE;
        for (i, &n) in src.inputs().iter().enumerate() {
            map[n.index()] = ins[i];
        }
        let mut ids = Vec::new();
        for l in src.latches() {
            let (id, q) = g.add_latch(l.init);
            map[l.node.index()] = q;
            ids.push(id);
        }
        copy_logic(src, &mut g, &mut map);
        let m = |l: AigLit| map[l.node().index()] ^ l.is_compl();
        for (id, l) in ids.into_iter().zip(src.latches()) {
            g.set_latch_next(id, m(l.next));
        }
        outs.push(src.outputs().iter().map(|&o| m(o)).collect::<Vec<_>>());
    }
    let diffs: Vec<AigLit> = outs[0]
        .iter()
        .zip(&outs[1])
        .map(|(&x, &y)| g.xor(x, y))
        .collect();
    let bad = g.or_n(&diffs);
    for o in outs.concat() {
        g.add_output(o);
    }
    g.add_bad(bad);
    Ok(g)
}

/// The bad-state literals checked by the model-checking engines: the
/// explicit bad properties, or — AIGER 1.0 convention — the outputs when
/// there are none.
#[must_use]
pub fn properties(aig: &Aig) -> Vec<AigLit> {
    if aig.bad().is_empty() {
        aig.outputs().to_vec()
    } else {
        aig.bad().to_vec()
    }
}

/// A copy of `aig` with latch controls lowered (async resets treated as
/// synchronous) and every bad property merged into one, ready for the
/// model-checking engines.
///
/// # Errors
/// Propagates [`eda_ir::IrError`] from lowering.
pub fn prepare(aig: &Aig) -> Result<(Aig, AigLit), VerifyError> {
    let mut g = aig.clone();
    g.lower_latch_controls(true)?;
    let props = properties(&g);
    let bad = g.or_n(&props);
    Ok((g, bad))
}

/// `true` if `n` is a combinational input of `aig`.
#[must_use]
pub fn is_ci(aig: &Aig, n: AigNode) -> bool {
    matches!(aig.kind(n), NodeKind::Input | NodeKind::Latch)
}

/// Initial value of latch `i` as an optional Boolean (`None` for `X`).
#[must_use]
pub fn init_value(init: LatchInit) -> Option<bool> {
    match init {
        LatchInit::Zero => Some(false),
        LatchInit::One => Some(true),
        LatchInit::X => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn joint_shares_structure() {
        let mut a = Aig::new();
        let x = a.add_input();
        let y = a.add_input();
        let o = a.and(x, !y);
        a.add_output(o);
        let b = a.clone();
        let j = joint(&a, &b).unwrap();
        assert_eq!(j.pairs.len(), 1);
        assert_eq!(j.pairs[0].0, j.pairs[0].1, "strash merges identical copies");
        let mut c = Aig::new();
        c.add_input();
        assert!(matches!(joint(&a, &c), Err(VerifyError::Interface(_))));
    }

    #[test]
    fn product_has_one_bad() {
        let mut a = Aig::new();
        let x = a.add_input();
        let (l, q) = a.add_latch(LatchInit::Zero);
        a.set_latch_next(l, x);
        a.add_output(q);
        let p = product(&a, &a).unwrap();
        assert_eq!(p.num_latches(), 2);
        assert_eq!(p.bad().len(), 1);
        assert_eq!(p.num_outputs(), 2);
        assert_eq!(properties(&p), p.bad());
    }
}
