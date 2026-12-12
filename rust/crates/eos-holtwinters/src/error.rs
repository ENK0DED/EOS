//! The exceptions of the reference.

use std::fmt;

use eos_numeric::PyException;

/// An exception the Python reference raises on this path: its class and, through
/// `Display`, its message (`str(exception)`); or an input the port refuses although the
/// reference computes a result for it ([`NotPorted`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Error {
    /// A `ValueError`.
    Value(ValueError),
    /// A `KeyError`.
    Key(KeyError),
    /// A `MemoryError` of numpy (`_ArrayMemoryError`, which shows itself as `MemoryError`).
    Memory(MemoryError),
    /// Python's own `MemoryError`, without a message: the interpreter could not grow a list
    /// or allocate an object.
    OutOfMemory,
    /// No exception of the reference: an input the port does not compute.
    NotPorted(NotPorted),
}

impl Error {
    /// Returns the name of the Python class of the exception, `"NotPorted"` for an input
    /// the port does not compute (the reference raises nothing there).
    #[must_use]
    pub fn name(&self) -> &'static str {
        match self {
            Self::Value(_) => "ValueError",
            Self::Key(_) => "KeyError",
            Self::Memory(_) | Self::OutOfMemory => "MemoryError",
            Self::NotPorted(_) => "NotPorted",
        }
    }
}

impl fmt::Display for Error {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Value(error) => error.fmt(formatter),
            Self::Key(error) => error.fmt(formatter),
            Self::Memory(error) => error.fmt(formatter),
            Self::OutOfMemory => Ok(()),
            Self::NotPorted(error) => error.fmt(formatter),
        }
    }
}

impl std::error::Error for Error {}

impl PyException for Error {
    fn class_name(&self) -> &'static str {
        self.name()
    }
}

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

impl From<NotPorted> for Error {
    fn from(error: NotPorted) -> Self {
        Self::NotPorted(error)
    }
}

/// An input for which the reference returns a result that the port does not compute.
/// `Display` names the input and what the reference does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NotPorted {
    /// L-BFGS-B with more corrections than [`crate::openblas::MAX_ROWS_MANY_SIDES`]: the
    /// level 3 triangular solve of OpenBLAS is only ported for that many rows. scipy
    /// minimizes there, or raises for a number whose work array numpy cannot create
    /// ("Maximum allowed dimension exceeded", a `MemoryError`).
    Maxcor {
        /// The number of corrections asked for.
        maxcor: usize,
    },
}

impl fmt::Display for NotPorted {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Maxcor { maxcor } => write!(
                formatter,
                "L-BFGS-B with maxcor={maxcor} is not ported: the port keeps at most {} \
                 corrections",
                crate::openblas::MAX_ROWS_MANY_SIDES
            ),
        }
    }
}

impl std::error::Error for NotPorted {}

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

impl PyException for ValueError {
    fn class_name(&self) -> &'static str {
        "ValueError"
    }
}

/// A `KeyError` that the Python reference raises on this path. `Display` gives
/// `str(exception)`, which is the `repr` of the key.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KeyError {
    /// statsmodels `get_prediction_index`: the end of the forecast lies before the data
    /// (`hours <= -2 * len(history)`).
    PredictionEnd,
    /// scipy `_minimize_lbfgsb`: `bounds_map` has no kind of bounds for a pair whose two
    /// bounds are the same infinity after NaN became no bound. Only two pairs get here: a
    /// lower bound of inf with an upper bound of NaN (the key `(inf, inf)`), and an upper
    /// bound of -inf with a lower bound of NaN (`(-inf, -inf)`). Every other pair with a
    /// lower bound of inf or an upper bound of -inf is crossed or fixed before.
    BoundKind(Infinity),
}

/// The sign of an infinity.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Infinity {
    /// `inf`.
    Positive,
    /// `-inf`.
    Negative,
}

impl fmt::Display for KeyError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::PredictionEnd => formatter.write_str(
                "'The `end` argument could not be matched to a location related to the index of \
                 the data.'",
            ),
            Self::BoundKind(Infinity::Positive) => {
                formatter.write_str("(np.float64(inf), np.float64(inf))")
            }
            Self::BoundKind(Infinity::Negative) => {
                formatter.write_str("(np.float64(-inf), np.float64(-inf))")
            }
        }
    }
}

impl std::error::Error for KeyError {}

/// numpy's `_ArrayMemoryError`: a one-dimensional array that could not be allocated.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MemoryError {
    /// The length of the array.
    pub length: u64,
    /// The type of its elements.
    pub dtype: DataType,
}

/// The type of the elements of a numpy array, all of 8 bytes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DataType {
    /// `float64`.
    Float64,
    /// `int64`.
    Int64,
}

impl DataType {
    /// Returns numpy's name of the type.
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Self::Float64 => "float64",
            Self::Int64 => "int64",
        }
    }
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
            "Unable to allocate {} for an array with shape ({},) and data type {}",
            size_to_string(bytes),
            self.length,
            self.dtype.name()
        )
    }
}

impl std::error::Error for MemoryError {}

#[cfg(test)]
mod tests {
    use super::{DataType, Infinity, KeyError, MemoryError, size_to_string};

    /// The sizes as numpy 2.4.6 shows them (`_ArrayMemoryError._size_to_string`).
    #[test]
    fn sizes_as_numpy_shows_them() {
        for (bytes, shown) in [
            (0, "0 bytes"),
            (1, "1 bytes"),
            (1023, "1023 bytes"),
            (1024, "1.00 KiB"),
            (1536, "1.50 KiB"),
            // Ties of three digits round to even, in `#.3g` and in `#.0f`.
            (1152, "1.12 KiB"),
            (1408, "1.38 KiB"),
            (102_912, "100. KiB"),
            (1_024_512, "1000. KiB"),
            (1_025_536, "1002. KiB"),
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
                length: 1_152_921_504_606_846_975,
                dtype: DataType::Float64,
            }
            .to_string(),
            "Unable to allocate 8.00 EiB for an array with shape (1152921504606846975,) and data \
             type float64"
        );
        assert_eq!(
            MemoryError {
                length: 5_000_001,
                dtype: DataType::Int64,
            }
            .to_string(),
            "Unable to allocate 38.1 MiB for an array with shape (5000001,) and data type int64"
        );
    }

    /// Every value of the error types equals itself (found by the review: a key with a NaN
    /// did not, although the type claimed `Eq`).
    #[test]
    fn errors_equal_themselves() {
        for error in [
            KeyError::PredictionEnd,
            KeyError::BoundKind(Infinity::Positive),
            KeyError::BoundKind(Infinity::Negative),
        ] {
            assert_eq!(error, error);
        }
        assert_eq!(
            KeyError::BoundKind(Infinity::Negative).to_string(),
            "(np.float64(-inf), np.float64(-inf))"
        );
    }
}
