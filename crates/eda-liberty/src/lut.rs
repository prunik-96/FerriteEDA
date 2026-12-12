//! NLDM lookup tables (Liberty Reference Manual, "lu_table_template",
//! "cell_rise", "rise_constraint"; Liberty User Guide, "Nonlinear Delay
//! Model").

use eda_core::{Ff, Ps};

/// What an index of a [`Lut`] measures, after normalisation.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash, Default)]
pub enum TableVariable {
    /// The index is empty: the table does not depend on it.
    #[default]
    None,
    /// Transition time at the related (arc start) pin, in ps
    /// (`input_net_transition`, `input_transition_time`,
    /// `related_pin_transition`).
    InputTransition,
    /// Load capacitance at the output, in fF
    /// (`total_output_net_capacitance`).
    OutputLoad,
    /// Transition time at the constrained pin, in ps
    /// (`constrained_pin_transition`).
    ConstrainedTransition,
}

/// A table of at most two dimensions.
///
/// Normalised at parse time so that `index_1` is always the transition of
/// the arc's related pin (ps) and `index_2` the output load (fF) — or, in
/// constraint tables, the transition of the constrained pin (ps). Liberty
/// templates whose `variable_1` is the load are transposed. An empty index
/// means the table does not depend on that variable (1-D and scalar
/// tables). `values` is row-major (`index_1` major), length
/// `max(1, |index_1|) · max(1, |index_2|)`; indices are strictly
/// increasing. Values are ps for delay, transition and constraint tables
/// and fJ for internal-power tables.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct Lut {
    /// First index (related-pin transition, ps).
    pub index_1: Vec<f64>,
    /// Second index (output load in fF, or constrained-pin transition in
    /// ps).
    pub index_2: Vec<f64>,
    /// Table values, row-major.
    pub values: Vec<f64>,
    /// What `index_1` and `index_2` measure.
    pub variables: [TableVariable; 2],
}

/// Segment of a sorted axis containing `x` (first/last segment outside the
/// grid) and the interpolation weight `t` of its upper point; `t` is
/// exactly 0 or 1 on grid points and outside `[0, 1]` when extrapolating.
fn segment(axis: &[f64], x: f64) -> (usize, f64) {
    if axis.len() < 2 {
        return (0, 0.0);
    }
    let p = axis.partition_point(|&a| a <= x);
    let i = p.saturating_sub(1).min(axis.len() - 2);
    let (a, b) = (axis[i], axis[i + 1]);
    (i, (x - a) / (b - a))
}

impl Lut {
    /// A scalar table.
    #[must_use]
    pub fn scalar(value: f64) -> Self {
        Self {
            values: vec![value],
            ..Self::default()
        }
    }

    /// Value at `(x1, x2)` in the table's units (`x1` on `index_1`, `x2` on
    /// `index_2`; an argument for an empty index is ignored).
    ///
    /// Bilinear interpolation inside the grid, linear extrapolation from
    /// the boundary segment outside it, exact on grid points (weights are
    /// exactly 0 and 1 there; Liberty User Guide, "Nonlinear Delay Model",
    /// interpolation and extrapolation). O(log |index_1| + log |index_2|).
    /// An empty `values` gives 0.
    #[must_use]
    pub fn interpolate(&self, x1: f64, x2: f64) -> f64 {
        let n2 = self.index_2.len().max(1);
        let (i, t) = segment(&self.index_1, x1);
        let (j, u) = segment(&self.index_2, x2);
        let at = |r: usize, c: usize| self.values.get(r * n2 + c).copied().unwrap_or(0.0);
        let row = |r: usize| {
            if self.index_2.len() < 2 {
                at(r, 0)
            } else {
                (1.0 - u) * at(r, j) + u * at(r, j + 1)
            }
        };
        if self.index_1.len() < 2 {
            row(0)
        } else {
            (1.0 - t) * row(i) + t * row(i + 1)
        }
    }

    /// Delay or transition at input slew `slew` and output load `load`
    /// ([`Self::interpolate`] in ps × fF).
    #[must_use]
    pub fn lookup(&self, slew: Ps, load: Ff) -> Ps {
        Ps(self.interpolate(slew.value(), load.value()))
    }

    /// Setup/hold/recovery/removal value at related-pin transition
    /// `related` and constrained-pin transition `constrained`.
    #[must_use]
    pub fn lookup_constraint(&self, related: Ps, constrained: Ps) -> Ps {
        Ps(self.interpolate(related.value(), constrained.value()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[allow(clippy::float_cmp)]
    fn grid_bilinear_extrapolation() {
        let t = Lut {
            index_1: vec![1.0, 2.0, 4.0],
            index_2: vec![10.0, 20.0],
            values: vec![1.0, 2.0, 3.0, 5.0, 4.0, 9.0],
            variables: [TableVariable::InputTransition, TableVariable::OutputLoad],
        };
        for (r, &x) in t.index_1.iter().enumerate() {
            for (c, &y) in t.index_2.iter().enumerate() {
                assert_eq!(t.interpolate(x, y), t.values[r * 2 + c]);
            }
        }
        assert_eq!(t.interpolate(1.5, 15.0), (1.0 + 2.0 + 3.0 + 5.0) / 4.0);
        // Below the grid: extrapolate along the first segment.
        assert_eq!(t.interpolate(0.0, 10.0), -1.0);
        // Beyond: last segment.
        assert_eq!(t.interpolate(6.0, 10.0), 5.0);
        assert_eq!(t.interpolate(1.0, 30.0), 3.0);
        let one = Lut {
            index_1: vec![1.0, 3.0],
            values: vec![2.0, 6.0],
            ..Lut::default()
        };
        assert_eq!(one.interpolate(2.0, 123.0), 4.0);
        assert_eq!(Lut::scalar(7.0).lookup(Ps(1.0), Ff(1.0)), Ps(7.0));
        assert_eq!(Lut::default().interpolate(1.0, 1.0), 0.0);
        assert!(t.interpolate(f64::NAN, 1.0).is_nan());
    }
}
