//! The exceptions of the reference.

use std::fmt;

/// An exception the Python reference raises on this path: its class and, through
/// `Display`, its message (`str(exception)`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Error {
    /// A `ValueError`.
    Value(ValueError),
    /// A `KeyError`.
    Key(KeyError),
    /// A `MemoryError` of numpy (`_ArrayMemoryError`, which shows itself as `MemoryError`).
    Memory(MemoryError),
}

impl Error {
    /// Returns the name of the Python class of the exception.
    #[must_use]
    pub fn name(&self) -> &'static str {
        match self {
            Self::Value(_) => "ValueError",
            Self::Key(_) => "KeyError",
            Self::Memory(_) => "MemoryError",
        }
    }
}

impl fmt::Display for Error {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Value(error) => error.fmt(formatter),
            Self::Key(error) => error.fmt(formatter),
            Self::Memory(error) => error.fmt(formatter),
        }
    }
}

impl std::error::Error for Error {}

impl From<ValueError> for Error {
    fn from(error: ValueError) -> Self {
        Self::Value(error)
    }
}

impl From<KeyError> for Error {
    fn from(error: KeyError) -> Self {
        Self::Key(error)
    }
}

impl From<MemoryError> for Error {
    fn from(error: MemoryError) -> Self {
        Self::Memory(error)
    }
}

/// A `ValueError` that the Python reference raises on this path. `Display` gives the
/// message of the Python exception.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ValueError {
    /// `priceabc.py:_predict_ets`: the history is shorter than two seasonal cycles.
    NotEnoughHistory {
        /// The seasonal period asked for.
        seasonal_periods: i64,
        /// The number of values in the history.
        observations: usize,
    },
    /// statsmodels `ExponentialSmoothing.__init__`: the seasonal period is below 2.
    SeasonalPeriods,
    /// statsmodels `_initialization_simple` and `_initialization_heuristic`: fewer values
    /// than two seasonal cycles.
    TwoSeasonalCycles,
    /// statsmodels `_initialization_heuristic`: fewer than 10 values.
    TenObservations,
    /// statsmodels `_initialization_heuristic`: fewer than `10 + 2 * (seasonal_periods // 2)`
    /// values.
    SeasonalAndLevel,
    /// numpy's `dot` in `_initialization_heuristic`: the moving average has fewer than 10
    /// values that are not NaN, which happens for a history with NaN or infinite values.
    TrendNotAligned {
        /// The number of values of the moving average that are not NaN.
        rows: usize,
    },
    /// statsmodels `get_prediction_index`: the forecast ends before it starts (no steps).
    PredictionEnd,
    /// numpy: an array dimension above the largest `intp`, `2**63 - 1`.
    MaximumDimension,
    /// numpy: an array of more than `2**63 - 1` bytes.
    ArrayTooBig,
    /// scipy `approx_derivative`: the point is outside its bounds.
    BoundsViolated,
    /// scipy `minimize`: a lower bound above its upper bound.
    UpperBelowLower,
    /// scipy `minimize`: neither one pair of bounds nor one per variable.
    BoundsCount,
    /// scipy `_minimize_lbfgsb`: the option `maxls` is not positive.
    MaxlsNotPositive,
}

impl fmt::Display for ValueError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotEnoughHistory {
                seasonal_periods,
                observations,
            } => write!(
                formatter,
                "Not enough history for ETS with seasonal_periods={seasonal_periods}: got \
                 {observations}, need at least {}",
                // Python's ints do not overflow.
                2 * i128::from(*seasonal_periods)
            ),
            Self::SeasonalPeriods => formatter.write_str("seasonal_periods must be larger than 1."),
            Self::TwoSeasonalCycles => formatter.write_str(
                "Cannot compute initial seasonals using heuristic method with less than two full \
                 seasonal cycles in the data.",
            ),
            Self::TenObservations => {
                formatter.write_str("Cannot use heuristic method with less than 10 observations.")
            }
            Self::SeasonalAndLevel => formatter.write_str(
                "Cannot use heuristic method to compute initial seasonal and levels with less \
                 than 10 + 2 * (seasonal_periods // 2) datapoints.",
            ),
            Self::TrendNotAligned { rows } => write!(
                formatter,
                "shapes (2,10) and ({rows},1) not aligned: 10 (dim 1) != {rows} (dim 0)"
            ),
            Self::PredictionEnd => formatter.write_str("Prediction must have `end` after `start`."),
            Self::MaximumDimension => formatter.write_str("Maximum allowed dimension exceeded"),
            Self::ArrayTooBig => formatter.write_str(
                "array is too big; `arr.size * arr.dtype.itemsize` is larger than the maximum \
                 possible size.",
            ),
            Self::BoundsViolated => formatter.write_str("`x0` violates bound constraints."),
            Self::UpperBelowLower => {
                formatter.write_str("An upper bound is less than the corresponding lower bound.")
            }
            Self::BoundsCount => formatter
                .write_str("The number of bounds is not compatible with the length of `x0`."),
            Self::MaxlsNotPositive => formatter.write_str("maxls must be positive."),
        }
    }
}

impl std::error::Error for ValueError {}

/// A `KeyError` that the Python reference raises on this path. `Display` gives
/// `str(exception)`, which is the `repr` of the key.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum KeyError {
    /// statsmodels `get_prediction_index`: the end of the forecast lies before the data
    /// (`hours <= -2 * len(history)`).
    PredictionEnd,
    /// scipy `_minimize_lbfgsb`: `bounds_map` has no kind of bounds for the pair. Each
    /// bound is the value scipy looks up: the bound if it is infinite, else 1.
    BoundKind {
        /// The lower bound, `+inf` for the pair that fails.
        lower: f64,
        /// The upper bound, `-inf` for the pair that fails.
        upper: f64,
    },
}

impl Eq for KeyError {}

/// Returns how Python shows a key of `bounds_map`: `np.float64(inf)` for an infinite
/// bound, `1` for a finite one.
fn bound_key(bound: f64) -> &'static str {
    if bound == f64::INFINITY {
        "np.float64(inf)"
    } else if bound == f64::NEG_INFINITY {
        "np.float64(-inf)"
    } else {
        "1"
    }
}

impl fmt::Display for KeyError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::PredictionEnd => formatter.write_str(
                "'The `end` argument could not be matched to a location related to the index of \
                 the data.'",
            ),
            Self::BoundKind { lower, upper } => {
                write!(formatter, "({}, {})", bound_key(*lower), bound_key(*upper))
            }
        }
    }
}

impl std::error::Error for KeyError {}

/// numpy's `_ArrayMemoryError`: an array of doubles that could not be allocated.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MemoryError {
    /// The length of the one-dimensional array of `float64`.
    pub length: u64,
}

/// Returns `_ArrayMemoryError._size_to_string(num_bytes)` of numpy: the size in binary
/// units with three significant digits.
fn size_to_string(num_bytes: u64) -> String {
    const UNITS: [&str; 7] = ["bytes", "KiB", "MiB", "GiB", "TiB", "PiB", "EiB"];
    let bit_length = 64 - num_bytes.leading_zeros();
    let mut unit = (bit_length.saturating_sub(1).max(1) / 10) as usize;
    // Python's int / int is rounded once; so is the conversion here, the division by a
    // power of two is exact.
    #[allow(clippy::cast_precision_loss)]
    let mut units = num_bytes as f64 / (1_u64 << (10 * unit)) as f64;
    #[allow(clippy::float_cmp)]
    if units.round_ties_even() == 1024.0 {
        unit += 1;
        units /= 1024.0;
    }
    if unit >= UNITS.len() {
        let shift = 10 * (unit - (UNITS.len() - 1));
        units *= f64::from(1_u32 << shift);
        unit = UNITS.len() - 1;
    }
    let name = UNITS[unit];
    if unit == 0 {
        format!("{units:.0} {name}")
    } else if units.round_ties_even() < 1000.0 {
        // `f"{n_units:#.3g}"`: three significant digits, the point kept.
        let scientific = format!("{units:.2e}");
        let (mantissa, exponent) = scientific.split_once('e').expect("Rust writes an exponent");
        let digits: String = mantissa.chars().filter(char::is_ascii_digit).collect();
        let point = usize::try_from(exponent.parse::<i32>().expect("an exponent") + 1)
            .expect("at least one unit")
            .min(digits.len());
        format!("{}.{} {name}", &digits[..point], &digits[point..])
    } else {
        format!("{units:.0}. {name}")
    }
}

impl fmt::Display for MemoryError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let bytes = self.length.saturating_mul(8);
        write!(
            formatter,
            "Unable to allocate {} for an array with shape ({},) and data type float64",
            size_to_string(bytes),
            self.length
        )
    }
}

impl std::error::Error for MemoryError {}

#[cfg(test)]
mod tests {
    use super::{MemoryError, size_to_string};

    /// The sizes as numpy 2.4.6 shows them (`_ArrayMemoryError._size_to_string`).
    #[test]
    fn sizes_as_numpy_shows_them() {
        for (bytes, shown) in [
            (0, "0 bytes"),
            (1, "1 bytes"),
            (1023, "1023 bytes"),
            (1024, "1.00 KiB"),
            (1536, "1.50 KiB"),
            (10_240, "10.0 KiB"),
            (262_144, "256. KiB"),
            (1_048_064, "1.00 MiB"),
            (1_022_976, "999. KiB"),
            (1_023_488, "1000. KiB"),
            (1_023_999, "1000. KiB"),
            (2_178_048, "2.08 MiB"),
            (9_223_372_036_854_775_800, "8.00 EiB"),
            (72_057_594_037_927_985 * 8, "512. PiB"),
        ] {
            assert_eq!(size_to_string(bytes), shown, "{bytes}");
        }
        assert_eq!(
            MemoryError {
                length: 1_152_921_504_606_846_975
            }
            .to_string(),
            "Unable to allocate 8.00 EiB for an array with shape (1152921504606846975,) and data \
             type float64"
        );
    }
}
