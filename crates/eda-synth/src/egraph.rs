//! Equality-saturation rewriting as a pass (`eg`), through the
//! `eda-egraph` API (owned by track C; ADR-016).
//!
//! Runs [`eda_egraph::optimize`] with default options and the
//! `AreaKeepDepth` cost model (fewer ANDs, depth not increased); `-l`
//! switches to `AreaCost` (depth may grow). The seed comes from the
//! context. Every window result is checked inside `eda-egraph`; the
//! pass's own [`crate::VerifyMode`] check applies on top.
//!
//! Complexity: as `eda_egraph::optimize` (bounded saturation per window).

use crate::{Pass, PassCtx, PassId, PassOptions, SynthError};
use eda_egraph::{AreaCost, AreaKeepDepth, CostModel, EgraphOptions, optimize};
use eda_ir::Aig;

/// The e-graph rewriting pass, `eg` (`-l`: allow the depth to grow).
#[derive(Copy, Clone, Debug, Default)]
pub struct Egraph;

impl Pass for Egraph {
    fn id(&self) -> PassId {
        PassId::Egraph
    }

    fn name(&self) -> &'static str {
        "eg"
    }

    fn flags(&self) -> &'static str {
        "l"
    }

    fn run(&self, aig: &mut Aig, opts: &PassOptions, ctx: &mut PassCtx) -> Result<(), SynthError> {
        let o = EgraphOptions {
            seed: ctx.seed,
            ..EgraphOptions::default()
        };
        let model: &dyn CostModel = if opts.keep_levels {
            &AreaKeepDepth
        } else {
            &AreaCost
        };
        aig.clear_choices();
        let (g, _) = optimize(aig, &o, model)?;
        *aig = g;
        let _ = aig.compact();
        Ok(())
    }
}
