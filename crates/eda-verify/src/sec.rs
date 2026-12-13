//! Sequential equivalence checking and the safety-checking portfolio.
//!
//! [`sec`] builds the product machine ([`crate::miter::product`]) and runs
//! [`check_safety`]: a short BMC run to catch shallow bugs, k-induction for
//! easily inductive miters (e.g. designs with matching latches), then IC3/PDR
//! for a complete answer.

use eda_ir::Aig;

use crate::VerifyError;
use crate::mc::{BmcOptions, SafetyResult, bmc, k_induction};
use crate::miter::product;
use crate::pdr::{PdrOptions, pdr};

/// Options of the safety portfolio.
#[derive(Clone, Debug)]
pub struct SafetyOptions {
    /// BMC depth of the first stage.
    pub bmc_depth: usize,
    /// Maximum induction depth of the second stage (0 disables it).
    pub kind_depth: usize,
    /// IC3/PDR options of the last stage.
    pub pdr: PdrOptions,
}

impl Default for SafetyOptions {
    fn default() -> Self {
        Self {
            bmc_depth: 10,
            kind_depth: 4,
            pdr: PdrOptions::default(),
        }
    }
}

/// Checks the bad properties of `aig` (outputs if there are none) with the
/// BMC → k-induction → PDR portfolio.
///
/// # Errors
/// [`VerifyError::Ir`] if latch controls cannot be lowered.
pub fn check_safety(aig: &Aig, opts: &SafetyOptions) -> Result<SafetyResult, VerifyError> {
    let shallow = bmc(
        aig,
        &BmcOptions {
            max_depth: opts.bmc_depth,
            conflict_limit: Some(100_000),
        },
    )?;
    if !matches!(shallow, SafetyResult::Unknown { .. }) {
        return Ok(shallow);
    }
    if opts.kind_depth > 0 {
        let r = k_induction(
            aig,
            &BmcOptions {
                max_depth: opts.kind_depth,
                conflict_limit: Some(100_000),
            },
        )?;
        if !matches!(r, SafetyResult::Unknown { .. }) {
            return Ok(r);
        }
    }
    pdr(aig, &opts.pdr)
}

/// Sequential equivalence of `a` and `b` from their initial states (inputs
/// and outputs matched by position; latch counts may differ).
///
/// # Errors
/// [`VerifyError::Interface`] if input or output counts differ;
/// [`VerifyError::Unsupported`] for unlowered latch controls.
pub fn sec(a: &Aig, b: &Aig, opts: &SafetyOptions) -> Result<SafetyResult, VerifyError> {
    let p = product(a, b)?;
    check_safety(&p, opts)
}

/// Builds the product machine used by [`sec`] (exposed so that
/// counterexamples can be replayed on it).
///
/// # Errors
/// As for [`sec`].
pub fn sec_product(a: &Aig, b: &Aig) -> Result<Aig, VerifyError> {
    product(a, b)
}
