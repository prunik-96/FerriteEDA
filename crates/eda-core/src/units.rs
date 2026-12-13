//! Physical units as zero-cost newtypes.
//!
//! Every quantity that crosses a crate boundary carries its unit in the type
//! system: a capacitance cannot be added to a delay, and a slew in
//! nanoseconds from a Liberty file must be converted explicitly into
//! [`Ps`] at parse time. Floating units wrap `f64`; layout coordinates use
//! the integer [`Dbu`] (database units) so geometry is exact.
//!
//! Comparisons use IEEE-754 `total_cmp`, giving a total, deterministic order
//! even in the presence of NaN (NaN sorts above +∞).
//!
//! Cross-unit products that are physically meaningful are provided
//! explicitly, e.g. `KOhm * Ff = Ps` (1 kΩ · 1 fF = 10⁻¹² s).

use std::cmp::Ordering;
use std::fmt;
use std::iter::Sum;
use std::ops::{Add, AddAssign, Div, Mul, Neg, Sub, SubAssign};

macro_rules! float_unit {
    ($(#[$meta:meta])* $name:ident, $suffix:literal) => {
        $(#[$meta])*
        #[derive(Copy, Clone, Default, PartialEq, PartialOrd)]
        #[repr(transparent)]
        pub struct $name(pub f64);

        impl $name {
            /// Zero.
            pub const ZERO: Self = Self(0.0);
            /// Positive infinity (e.g. unconstrained required time).
            pub const INFINITY: Self = Self(f64::INFINITY);
            /// Negative infinity.
            pub const NEG_INFINITY: Self = Self(f64::NEG_INFINITY);

            /// Wraps a raw value expressed in this unit.
            #[must_use]
            #[inline]
            pub const fn new(v: f64) -> Self {
                Self(v)
            }

            /// Raw value in this unit.
            #[must_use]
            #[inline]
            pub const fn value(self) -> f64 {
                self.0
            }

            /// Total order (IEEE-754 `totalOrder`).
            #[must_use]
            #[inline]
            pub fn total_cmp(&self, other: &Self) -> Ordering {
                self.0.total_cmp(&other.0)
            }

            /// Maximum under the total order.
            #[must_use]
            #[inline]
            pub fn max(self, other: Self) -> Self {
                if self.total_cmp(&other) == Ordering::Less { other } else { self }
            }

            /// Minimum under the total order.
            #[must_use]
            #[inline]
            pub fn min(self, other: Self) -> Self {
                if self.total_cmp(&other) == Ordering::Greater { other } else { self }
            }

            /// Absolute value.
            #[must_use]
            #[inline]
            pub fn abs(self) -> Self {
                Self(self.0.abs())
            }

            /// `true` if finite.
            #[must_use]
            #[inline]
            pub fn is_finite(self) -> bool {
                self.0.is_finite()
            }
        }

        impl fmt::Debug for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                write!(f, "{}{}", self.0, $suffix)
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                if let Some(p) = f.precision() {
                    write!(f, "{:.*} {}", p, self.0, $suffix)
                } else {
                    write!(f, "{} {}", self.0, $suffix)
                }
            }
        }

        impl Add for $name {
            type Output = Self;
            #[inline]
            fn add(self, rhs: Self) -> Self {
                Self(self.0 + rhs.0)
            }
        }
        impl Sub for $name {
            type Output = Self;
            #[inline]
            fn sub(self, rhs: Self) -> Self {
                Self(self.0 - rhs.0)
            }
        }
        impl Neg for $name {
            type Output = Self;
            #[inline]
            fn neg(self) -> Self {
                Self(-self.0)
            }
        }
        impl AddAssign for $name {
            #[inline]
            fn add_assign(&mut self, rhs: Self) {
                self.0 += rhs.0;
            }
        }
        impl SubAssign for $name {
            #[inline]
            fn sub_assign(&mut self, rhs: Self) {
                self.0 -= rhs.0;
            }
        }
        impl Mul<f64> for $name {
            type Output = Self;
            #[inline]
            fn mul(self, rhs: f64) -> Self {
                Self(self.0 * rhs)
            }
        }
        impl Mul<$name> for f64 {
            type Output = $name;
            #[inline]
            fn mul(self, rhs: $name) -> $name {
                $name(self * rhs.0)
            }
        }
        impl Div<f64> for $name {
            type Output = Self;
            #[inline]
            fn div(self, rhs: f64) -> Self {
                Self(self.0 / rhs)
            }
        }
        impl Div for $name {
            type Output = f64;
            #[inline]
            fn div(self, rhs: Self) -> f64 {
                self.0 / rhs.0
            }
        }
        impl Sum for $name {
            fn sum<I: Iterator<Item = Self>>(iter: I) -> Self {
                Self(iter.map(|x| x.0).sum())
            }
        }
        impl<'a> Sum<&'a $name> for $name {
            fn sum<I: Iterator<Item = &'a Self>>(iter: I) -> Self {
                Self(iter.map(|x| x.0).sum())
            }
        }
    };
}

float_unit!(
    /// Time in picoseconds.
    Ps,
    "ps"
);
float_unit!(
    /// Capacitance in femtofarads.
    Ff,
    "fF"
);
float_unit!(
    /// Length in micrometres.
    Um,
    "um"
);
float_unit!(
    /// Power in milliwatts.
    Mw,
    "mW"
);
float_unit!(
    /// Resistance in kilo-ohms.
    KOhm,
    "kOhm"
);
float_unit!(
    /// Voltage in volts.
    Volt,
    "V"
);
float_unit!(
    /// Frequency in gigahertz.
    Ghz,
    "GHz"
);

impl Ps {
    /// Converts from nanoseconds.
    #[must_use]
    #[inline]
    pub fn from_ns(ns: f64) -> Self {
        Self(ns * 1e3)
    }
    /// Value in nanoseconds.
    #[must_use]
    #[inline]
    pub fn as_ns(self) -> f64 {
        self.0 * 1e-3
    }
    /// The frequency whose period is `self`.
    #[must_use]
    #[inline]
    pub fn to_frequency(self) -> Ghz {
        Ghz(1e3 / self.0)
    }
}

impl Ff {
    /// Converts from picofarads.
    #[must_use]
    #[inline]
    pub fn from_pf(pf: f64) -> Self {
        Self(pf * 1e3)
    }
    /// Value in picofarads.
    #[must_use]
    #[inline]
    pub fn as_pf(self) -> f64 {
        self.0 * 1e-3
    }
}

impl Mw {
    /// Converts from microwatts.
    #[must_use]
    #[inline]
    pub fn from_uw(uw: f64) -> Self {
        Self(uw * 1e-3)
    }
    /// Converts from nanowatts.
    #[must_use]
    #[inline]
    pub fn from_nw(nw: f64) -> Self {
        Self(nw * 1e-6)
    }
    /// Value in microwatts.
    #[must_use]
    #[inline]
    pub fn as_uw(self) -> f64 {
        self.0 * 1e3
    }

    /// Switching power `α · C · V² · f` in mW (`α` = toggle rate per cycle,
    /// counting both edges so that energy per toggle is `½·C·V²`).
    ///
    /// Units: fF · V² · GHz = 10⁻¹⁵ · 10⁹ W = 1 µW = 10⁻³ mW.
    #[must_use]
    #[inline]
    pub fn switching(alpha: f64, cap: Ff, vdd: Volt, freq: Ghz) -> Self {
        Self(0.5 * alpha * cap.0 * vdd.0 * vdd.0 * freq.0 * 1e-3)
    }
}

impl Ghz {
    /// Period of this frequency.
    #[must_use]
    #[inline]
    pub fn period(self) -> Ps {
        Ps(1e3 / self.0)
    }
}

/// 1 kΩ · 1 fF = 1 ps.
impl Mul<Ff> for KOhm {
    type Output = Ps;
    #[inline]
    fn mul(self, rhs: Ff) -> Ps {
        Ps(self.0 * rhs.0)
    }
}

/// 1 fF · 1 kΩ = 1 ps.
impl Mul<KOhm> for Ff {
    type Output = Ps;
    #[inline]
    fn mul(self, rhs: KOhm) -> Ps {
        Ps(self.0 * rhs.0)
    }
}

/// Integer layout coordinate in database units.
///
/// The conversion factor (`dbu_per_um`, typically 1000 or 2000) comes from
/// the technology LEF/DEF; it is carried explicitly to [`Dbu::to_um`] /
/// [`Dbu::from_um`] rather than hidden in a global.
#[derive(Copy, Clone, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[repr(transparent)]
pub struct Dbu(pub i64);

impl Dbu {
    /// Zero.
    pub const ZERO: Self = Self(0);

    /// Converts to micrometres.
    #[must_use]
    #[inline]
    pub fn to_um(self, dbu_per_um: u32) -> Um {
        Um(self.0 as f64 / f64::from(dbu_per_um))
    }

    /// Converts from micrometres, rounding to the nearest unit (ties away
    /// from zero). Returns `None` if the result does not fit in `i64` or the
    /// input is not finite.
    #[must_use]
    pub fn from_um(um: Um, dbu_per_um: u32) -> Option<Self> {
        let v = (um.0 * f64::from(dbu_per_um)).round();
        // i64::MAX is not exactly representable; compare against 2^63.
        if v.is_finite() && v.abs() < 9.223_372_036_854_776e18 {
            #[allow(clippy::cast_possible_wrap, clippy::cast_sign_loss)]
            Some(Self(v as i64))
        } else {
            None
        }
    }

    /// Absolute value.
    #[must_use]
    #[inline]
    pub fn abs(self) -> Self {
        Self(self.0.abs())
    }
}

impl fmt::Debug for Dbu {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}dbu", self.0)
    }
}

impl fmt::Display for Dbu {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} dbu", self.0)
    }
}

impl Add for Dbu {
    type Output = Self;
    #[inline]
    fn add(self, rhs: Self) -> Self {
        Self(self.0 + rhs.0)
    }
}
impl Sub for Dbu {
    type Output = Self;
    #[inline]
    fn sub(self, rhs: Self) -> Self {
        Self(self.0 - rhs.0)
    }
}
impl Neg for Dbu {
    type Output = Self;
    #[inline]
    fn neg(self) -> Self {
        Self(-self.0)
    }
}
impl AddAssign for Dbu {
    #[inline]
    fn add_assign(&mut self, rhs: Self) {
        self.0 += rhs.0;
    }
}
impl SubAssign for Dbu {
    #[inline]
    fn sub_assign(&mut self, rhs: Self) {
        self.0 -= rhs.0;
    }
}
impl Mul<i64> for Dbu {
    type Output = Self;
    #[inline]
    fn mul(self, rhs: i64) -> Self {
        Self(self.0 * rhs)
    }
}
impl Sum for Dbu {
    fn sum<I: Iterator<Item = Self>>(iter: I) -> Self {
        Self(iter.map(|x| x.0).sum())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn arithmetic_and_conversions() {
        let d = Ps::from_ns(1.5) + Ps(20.0);
        assert!((d.value() - 1520.0).abs() < 1e-9);
        assert!((Ff::from_pf(0.002).value() - 2.0).abs() < 1e-12);
        assert_eq!(KOhm(2.0) * Ff(3.0), Ps(6.0));
        assert!((Ghz(1.0).period().value() - 1000.0).abs() < 1e-9);
        assert!((Ps(500.0).to_frequency().value() - 2.0).abs() < 1e-12);
        assert_eq!(Ps(3.0) / Ps(1.5), 2.0);
        assert_eq!([Ps(1.0), Ps(2.0)].iter().sum::<Ps>(), Ps(3.0));
    }

    #[test]
    fn total_order_handles_nan() {
        let nan = Ps(f64::NAN);
        assert!(Ps(1.0).max(nan).value().is_nan());
        assert_eq!(Ps(1.0).min(Ps(-1.0)), Ps(-1.0));
        assert_eq!(Ps::NEG_INFINITY.total_cmp(&Ps::ZERO), Ordering::Less);
    }

    #[test]
    fn switching_power_units() {
        // 1 fF, 1 V, 1 GHz, alpha = 2 (one full charge/discharge per cycle)
        // -> C V^2 f = 1 uW = 1e-3 mW.
        let p = Mw::switching(2.0, Ff(1.0), Volt(1.0), Ghz(1.0));
        assert!((p.as_uw() - 1.0).abs() < 1e-12);
    }

    #[test]
    fn dbu_roundtrip() {
        let x = Dbu::from_um(Um(1.2345), 1000).unwrap();
        assert_eq!(x, Dbu(1235));
        assert!((x.to_um(1000).value() - 1.235).abs() < 1e-12);
        assert!(Dbu::from_um(Um(f64::NAN), 1000).is_none());
        assert!(Dbu::from_um(Um(1e30), 1000).is_none());
    }

    #[test]
    fn display_precision() {
        assert_eq!(format!("{:.2}", Ps(1.234)), "1.23 ps");
        assert_eq!(format!("{:?}", Ff(2.0)), "2fF");
    }
}
