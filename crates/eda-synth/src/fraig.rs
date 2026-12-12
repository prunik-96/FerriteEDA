//! Functional reduction (ABC `fraig`): nodes proven equivalent up to
//! complementation by simulation and SAT are merged.
//!
//! A thin pass over [`eda_verify::fraig()`] (random simulation classes
//! refined by incremental SAT queries, Mishchenko, Chatterjee, Jiang,
//! Brayton, *FRAIGs: a unifying representation for logic synthesis and
//! verification*, ERL TR 2005). Latch outputs are free variables, so the
//! reduction is sound for every initial state. `-C n` sets the conflict
//! limit per query (default: [`crate::Budget::conflicts`], else 1000); an
//! undecided pair is simply not merged. The graph is compacted first, so
//! every representative is already in use and the AND count never grows.
//! Merging does not look at levels, so the depth can change either way.
//!
//! Complexity: as `eda_verify::fraig` — simulation `O(n · w)` plus one SAT
//! query per candidate pair, each bounded by the conflict limit.

use crate::{Pass, PassCtx, PassId, PassOptions, SynthError};
use eda_ir::Aig;
use eda_verify::FraigOptions;

/// The functional-reduction pass, `fraig` (`-C n`: conflicts per query).
#[derive(Copy, Clone, Debug, Default)]
pub struct Fraig;

impl Pass for Fraig {
    fn id(&self) -> PassId {
        PassId::Fraig
    }

    fn name(&self) -> &'static str {
        "fraig"
    }

    fn flags(&self) -> &'static str {
        "C"
    }

    fn run(&self, aig: &mut Aig, opts: &PassOptions, ctx: &mut PassCtx) -> Result<(), SynthError> {
        let conflicts = opts.conflicts.or(ctx.budget.conflicts).unwrap_or(1000);
        let o = FraigOptions {
            seed: ctx.seed ^ FraigOptions::default().seed,
            conflict_limit: Some(conflicts),
            ..FraigOptions::default()
        };
        aig.clear_choices();
        // The sweeper also visits dangling ANDs: one of them could become a
        // class representative and bring its cone back to life.
        let _ = aig.compact();
        let r = eda_verify::fraig(aig, &o)?;
        *aig = r.aig;
        let _ = aig.compact();
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;
    use eda_ir::sim;

    #[test]
    fn equivalent_structures_merge() {
        let mut g = Aig::new();
        let x = g.add_inputs(4);
        // Two adders of the same bits in different association orders.
        let a = g.xor(x[0], x[1]);
        let a = g.xor(a, x[2]);
        let b = g.xor(x[2], x[0]);
        let b = g.xor(x[1], b);
        let o1 = g.and(a, x[3]);
        let o2 = g.and(b, !x[3]);
        g.add_output(o1);
        g.add_output(o2);
        let before = sim::exhaustive(&g).unwrap();
        let n = g.num_ands();
        Fraig
            .run(&mut g, &PassOptions::default(), &mut PassCtx::new())
            .unwrap();
        assert!(g.num_ands() < n);
        assert_eq!(sim::exhaustive(&g).unwrap(), before);
    }
}
