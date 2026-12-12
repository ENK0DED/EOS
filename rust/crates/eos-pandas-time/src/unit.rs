//! Units of datetime64 and timedelta64 values: `NPY_DATETIMEUNIT` and pandas' supported
//! resolutions (`dtypes.pyx`, `np_datetime.pyx`).

use crate::error::{PdError, PdResult};
use eos_time::pyint::{floor_div, modulo};

/// The value that stands for `NaT` in every unit: `NPY_NAT`, the smallest `int64`.
pub const NAT: i64 = i64::MIN;

/// `NPY_DATETIMEUNIT` in the order of numpy (coarse to fine), and the generic unit.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum NpyUnit {
    /// `Y`.
    Year,
    /// `M`.
    Month,
    /// `W`.
    Week,
    /// `D`.
    Day,
    /// `h`.
    Hour,
    /// `m`.
    Minute,
    /// `s`.
    Second,
    /// `ms`.
    Milli,
    /// `us`.
    Micro,
    /// `ns`.
    Nano,
    /// `ps`.
    Pico,
    /// `fs`.
    Femto,
    /// `as`.
    Atto,
    /// `NPY_FR_GENERIC`: no unit.
    Generic,
}

/// A resolution pandas supports for `Timestamp`, `Timedelta` and their arrays.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Reso {
    /// Seconds.
    S,
    /// Milliseconds.
    Ms,
    /// Microseconds.
    Us,
    /// Nanoseconds.
    Ns,
}

impl Reso {
    /// All supported resolutions, coarse to fine.
    pub const ALL: [Reso; 4] = [Reso::S, Reso::Ms, Reso::Us, Reso::Ns];

    /// `npy_unit_to_abbrev`: `s`, `ms`, `us` or `ns`.
    pub fn abbrev(self) -> &'static str {
        match self {
            Reso::S => "s",
            Reso::Ms => "ms",
            Reso::Us => "us",
            Reso::Ns => "ns",
        }
    }

    /// `npy_unit_to_attrname`.
    pub fn attrname(self) -> &'static str {
        match self {
            Reso::S => "second",
            Reso::Ms => "millisecond",
            Reso::Us => "microsecond",
            Reso::Ns => "nanosecond",
        }
    }

    /// The resolution of an abbreviation `s`, `ms`, `us` or `ns`.
    pub fn from_abbrev(abbrev: &str) -> Option<Reso> {
        Some(match abbrev {
            "s" => Reso::S,
            "ms" => Reso::Ms,
            "us" => Reso::Us,
            "ns" => Reso::Ns,
            _ => return None,
        })
    }

    /// The `NPY_DATETIMEUNIT` of the resolution.
    pub fn npy(self) -> NpyUnit {
        match self {
            Reso::S => NpyUnit::Second,
            Reso::Ms => NpyUnit::Milli,
            Reso::Us => NpyUnit::Micro,
            Reso::Ns => NpyUnit::Nano,
        }
    }

    /// Units per second (`periods_per_second`).
    pub fn per_second(self) -> i64 {
        match self {
            Reso::S => 1,
            Reso::Ms => 1_000,
            Reso::Us => 1_000_000,
            Reso::Ns => 1_000_000_000,
        }
    }

    /// Units per day (`periods_per_day`).
    pub fn per_day(self) -> i64 {
        self.per_second() * 86_400
    }

    /// Nanoseconds per unit.
    pub fn nanos(self) -> i64 {
        1_000_000_000 / self.per_second()
    }

    /// The factor from the coarser `self` to `finer` (`get_conversion_factor`).
    pub fn factor_to(self, finer: Reso) -> i64 {
        finer.per_second() / self.per_second()
    }
}

impl NpyUnit {
    /// `abbrev_to_npy_unit` (`None` stands for Python's `None`: the generic unit).
    ///
    /// # Errors
    ///
    /// `ValueError("Unrecognized unit {abbrev}")`.
    pub fn from_abbrev(abbrev: Option<&str>) -> PdResult<NpyUnit> {
        let Some(abbrev) = abbrev else {
            return Ok(NpyUnit::Generic);
        };
        Ok(match abbrev {
            "Y" => NpyUnit::Year,
            "M" => NpyUnit::Month,
            "W" => NpyUnit::Week,
            "D" | "d" => NpyUnit::Day,
            "h" => NpyUnit::Hour,
            "m" => NpyUnit::Minute,
            "s" => NpyUnit::Second,
            "ms" => NpyUnit::Milli,
            "us" => NpyUnit::Micro,
            "ns" => NpyUnit::Nano,
            "ps" => NpyUnit::Pico,
            "fs" => NpyUnit::Femto,
            "as" => NpyUnit::Atto,
            _ => return Err(PdError::value(format!("Unrecognized unit {abbrev}"))),
        })
    }

    /// `npy_unit_to_abbrev`.
    pub fn abbrev(self) -> &'static str {
        match self {
            NpyUnit::Year => "Y",
            NpyUnit::Month => "M",
            NpyUnit::Week => "W",
            NpyUnit::Day => "D",
            NpyUnit::Hour => "h",
            NpyUnit::Minute => "m",
            NpyUnit::Second => "s",
            NpyUnit::Milli => "ms",
            NpyUnit::Micro => "us",
            NpyUnit::Nano | NpyUnit::Generic => "ns",
            NpyUnit::Pico => "ps",
            NpyUnit::Femto => "fs",
            NpyUnit::Atto => "as",
        }
    }

    /// `get_supported_reso`: the nearest supported resolution (generic: ns).
    pub fn supported(self) -> Reso {
        match self {
            NpyUnit::Generic => Reso::Ns,
            NpyUnit::Milli => Reso::Ms,
            NpyUnit::Micro => Reso::Us,
            u if u <= NpyUnit::Second => Reso::S,
            _ => Reso::Ns,
        }
    }

    /// `get_default_reso`: microseconds or nanoseconds.
    pub fn default_reso(self) -> Reso {
        match self {
            NpyUnit::Nano | NpyUnit::Pico | NpyUnit::Femto | NpyUnit::Atto | NpyUnit::Generic => {
                Reso::Ns
            }
            _ => Reso::Us,
        }
    }
}

/// Python's `divmod` of `int64` values (Cython without `cdivision`) for the constant
/// divisors of this crate (`d > 0`; a zero divisor panics, so it is not public).
pub(crate) fn floor_divmod(n: i64, d: i64) -> (i64, i64) {
    (floor_div(n, d), modulo(n, d))
}

/// `convert_reso(value, from_reso, to_reso, round_ok)`.
///
/// # Errors
///
/// `ValueError("Cannot losslessly convert units")` for a lossy conversion without
/// `round_ok`, `OverflowError("result would overflow")` for one out of the `int64` range.
pub fn convert_reso(value: i64, from: Reso, to: Reso, round_ok: bool) -> PdResult<i64> {
    if from == to {
        Ok(value)
    } else if to < from {
        let (div, rem) = floor_divmod(value, to.factor_to(from));
        if rem > 0 && !round_ok {
            return Err(PdError::value("Cannot losslessly convert units"));
        }
        Ok(div)
    } else {
        let mult = from.factor_to(to);
        let limit = i64::MAX / mult;
        if value > limit || value < -limit {
            return Err(PdError::overflow("result would overflow"));
        }
        Ok(value * mult)
    }
}
