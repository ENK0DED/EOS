//! The failures of the regressor and its helpers, each one an exception of the reference.

use std::fmt;

use eos_numeric::PyException;

/// The name of the estimator in the messages of scikit-learn.
const ESTIMATOR: &str = "HistGradientBoostingRegressor";

/// A `ValueError` that scikit-learn 1.9.1 or numpy 2.4.6 raises for an input of `fit`,
/// `predict` or one of the helpers.
///
/// `Display` is the message of the Python exception.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ValueError {
    /// The feature matrix has no rows (`sklearn/utils/validation.py:check_array`).
    NoSamples {
        /// Number of columns of the matrix.
        features: usize,
        /// The estimator the message names: `None` for the bin mapper, which calls
        /// `check_array` without one.
        estimator: Option<&'static str>,
    },
    /// The feature matrix has no columns (`validation.py:check_array`).
    NoFeatures {
        /// Number of rows of the matrix.
        samples: usize,
        /// The estimator the message names, `None` for the bin mapper.
        estimator: Option<&'static str>,
    },
    /// A target is NaN (`validation.py:_check_y`).
    TargetNan,
    /// A target is infinite (`validation.py:_check_y`).
    TargetInfinite,
    /// Features and targets differ in length (`validation.py:check_consistent_length`).
    InconsistentSamples {
        /// Number of rows of the feature matrix.
        features: usize,
        /// Number of targets.
        targets: usize,
    },
    /// The monotonic constraints do not name every feature
    /// (`validation.py:_check_monotonic_cst`).
    MonotonicShape {
        /// Number of constraints.
        constraints: usize,
        /// Number of columns of the feature matrix.
        features: usize,
    },
    /// A feature holds only missing values, so that there is nothing to bin
    /// (`binning.py:_find_binning_thresholds`, raised by numpy's `sliding_window_view`).
    EmptyFeature,
    /// The matrix to predict has another number of columns than the fitted one
    /// (`validation.py:_check_n_features`).
    FeatureCount {
        /// Number of columns of the matrix to predict.
        found: usize,
        /// Number of columns the model was fitted with.
        expected: usize,
    },
    /// The matrix to bin has another number of columns than the fitted one
    /// (`binning.py:_BinMapper.transform`).
    TransformFeatureCount {
        /// Number of columns the bin mapper was fitted with.
        fitted: usize,
        /// Number of columns of the matrix to bin.
        found: usize,
    },
    /// Samples are drawn from an empty population (`numpy/random/mtrand.pyx:
    /// RandomState.choice`).
    EmptyPopulation,
    /// The largest index of a draw does not fit an `int64`
    /// (`numpy/random/_bounded_integers.pyx.in:_rand_int64`).
    HighOutOfBounds,
    /// The bytes of the drawn rows (8 each) do not fit numpy's signed size, from `2^60`
    /// rows (`numpy/_core/src/multiarray/ctors.c:PyArray_NewFromDescr_int`).
    ArrayTooBig,
    /// The number of drawn rows does not fit numpy's signed size, from `2^63` rows
    /// (`numpy/_core/src/multiarray/conversion_utils.c:PyArray_IntpFromPyIntConverter`).
    DimensionExceeded,
}

impl ValueError {
    /// Returns the name of the Python exception class.
    #[must_use]
    pub const fn name(&self) -> &'static str {
        "ValueError"
    }
}

impl PyException for ValueError {
    fn class_name(&self) -> &'static str {
        self.name()
    }
}

impl fmt::Display for ValueError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match *self {
            Self::NoSamples {
                features,
                estimator,
            } => write!(
                formatter,
                "Found array with 0 sample(s) (shape=(0, {features})) while a minimum of 1 is \
                 required{}.",
                Context(estimator)
            ),
            Self::NoFeatures { samples, estimator } => write!(
                formatter,
                "Found array with 0 feature(s) (shape=({samples}, 0)) while a minimum of 1 is \
                 required{}.",
                Context(estimator)
            ),
            Self::TargetNan => formatter.write_str("Input y contains NaN."),
            Self::TargetInfinite => formatter
                .write_str("Input y contains infinity or a value too large for dtype('float64')."),
            Self::InconsistentSamples { features, targets } => write!(
                formatter,
                "Found input variables with inconsistent numbers of samples: \
                 [{features}, {targets}]"
            ),
            Self::MonotonicShape {
                constraints,
                features,
            } => write!(
                formatter,
                "monotonic_cst has shape ({constraints},) but the input data X has {features} \
                 features."
            ),
            Self::EmptyFeature => {
                formatter.write_str("window shape cannot be larger than input array shape")
            }
            Self::FeatureCount { found, expected } => write!(
                formatter,
                "X has {found} features, but {ESTIMATOR} is expecting {expected} features as \
                 input."
            ),
            Self::TransformFeatureCount { fitted, found } => write!(
                formatter,
                "This estimator was fitted with {fitted} features but {found} got passed to \
                 transform()"
            ),
            Self::EmptyPopulation => {
                formatter.write_str("a must be greater than 0 unless no samples are taken")
            }
            Self::HighOutOfBounds => formatter.write_str("high is out of bounds for int64"),
            Self::ArrayTooBig => formatter.write_str(
                "array is too big; `arr.size * arr.dtype.itemsize` is larger than the maximum \
                 possible size.",
            ),
            Self::DimensionExceeded => formatter.write_str("Maximum allowed dimension exceeded"),
        }
    }
}

impl std::error::Error for ValueError {}

/// The end of a message of `check_array`: ` by <estimator>` if it names one.
struct Context(Option<&'static str>);

impl fmt::Display for Context {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.0 {
            Some(estimator) => write!(formatter, " by {estimator}"),
            None => Ok(()),
        }
    }
}

/// A parameter of the regressor outside its range: scikit-learn's `InvalidParameterError`
/// (`sklearn/utils/_param_validation.py`, a subclass of `ValueError` and `TypeError`).
///
/// Each variant holds the value that was given. `Display` is the message of the Python
/// exception, which ends with Python's `repr` of the value.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum InvalidParameterError {
    /// `l2_regularization` is not a float in `[0.0, inf)`.
    L2Regularization(f64),
    /// `learning_rate` is not a float in `(0.0, inf)`.
    LearningRate(f64),
    /// `max_iter` is not an int in `[1, inf)`.
    MaxIter(usize),
    /// `max_leaf_nodes` is not an int in `[2, inf)` or `None`.
    MaxLeafNodes(usize),
    /// `min_samples_leaf` is not an int in `[1, inf)`.
    MinSamplesLeaf(u32),
}

impl InvalidParameterError {
    /// Returns the name of the Python exception class.
    #[must_use]
    pub const fn name(&self) -> &'static str {
        "InvalidParameterError"
    }
}

impl PyException for InvalidParameterError {
    fn class_name(&self) -> &'static str {
        self.name()
    }
}

impl fmt::Display for InvalidParameterError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        // `validate_parameter_constraints`: the name, the constraints as `Interval.__str__`
        // writes them, joined by " or ", and the `repr` of the value.
        let (parameter, constraints, value) = match *self {
            Self::L2Regularization(value) => (
                "l2_regularization",
                "a float in the range [0.0, inf)",
                float_repr(value),
            ),
            Self::LearningRate(value) => (
                "learning_rate",
                "a float in the range (0.0, inf)",
                float_repr(value),
            ),
            Self::MaxIter(value) => (
                "max_iter",
                "an int in the range [1, inf)",
                value.to_string(),
            ),
            Self::MaxLeafNodes(value) => (
                "max_leaf_nodes",
                "an int in the range [2, inf) or None",
                value.to_string(),
            ),
            Self::MinSamplesLeaf(value) => (
                "min_samples_leaf",
                "an int in the range [1, inf)",
                value.to_string(),
            ),
        };
        write!(
            formatter,
            "The '{parameter}' parameter of {ESTIMATOR} must be {constraints}. Got {value} \
             instead."
        )
    }
}

impl std::error::Error for InvalidParameterError {}

/// A failure of `HistGradientBoostingRegressor.fit`: an invalid parameter, found before
/// any check of the data, or a `ValueError` of the data.
#[derive(Debug, Clone, PartialEq)]
pub enum FitError {
    /// A parameter is outside its range.
    InvalidParameter(InvalidParameterError),
    /// The data or the constraints are not valid.
    Value(ValueError),
}

impl FitError {
    /// Returns the name of the Python exception class.
    #[must_use]
    pub const fn name(&self) -> &'static str {
        match self {
            Self::InvalidParameter(error) => error.name(),
            Self::Value(error) => error.name(),
        }
    }
}

impl PyException for FitError {
    fn class_name(&self) -> &'static str {
        self.name()
    }
}

impl fmt::Display for FitError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidParameter(error) => error.fmt(formatter),
            Self::Value(error) => error.fmt(formatter),
        }
    }
}

impl std::error::Error for FitError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::InvalidParameter(error) => Some(error),
            Self::Value(error) => Some(error),
        }
    }
}

impl From<InvalidParameterError> for FitError {
    fn from(error: InvalidParameterError) -> Self {
        Self::InvalidParameter(error)
    }
}

impl From<ValueError> for FitError {
    fn from(error: ValueError) -> Self {
        Self::Value(error)
    }
}

/// Returns the digits of `_Py_dg_dtoa` in mode 0 as `d.ddde<exponent>`: the shortest that
/// read back as the same float, and of those the nearest to it, with the even last digit
/// if two are equally near.
fn shortest_digits(value: f64) -> String {
    // Rust's `{:e}` writes shortest round-trip digits, but not the even ones of a tie.
    let shortest = format!("{value:e}");
    let (mantissa, _) = shortest.split_once('e').expect("`{:e}` writes an exponent");
    let decimals = mantissa
        .split_once('.')
        .map_or(0, |(_, decimals)| decimals.len());
    // With a precision Rust rounds the exact value, halves to even. That is the nearest
    // string of this length; it reads back as the float unless only the other string of a
    // tie does (the float is a power of two, whose neighbours are not equally far).
    let nearest = format!("{value:.decimals$e}");
    if nearest.parse::<f64>().map(f64::to_bits) == Ok(value.to_bits()) {
        nearest
    } else {
        shortest
    }
}

/// Returns Python's `repr` of a float.
///
/// Port of `Objects/floatobject.c:float_repr` (`PyOS_double_to_string` with mode `'r'`):
/// the shortest digits that read back as the same float, in positional notation when the
/// decimal point falls at most 16 digits after the first digit and at most 4 places before
/// it (`0.0001`, `1e-05`, `9999999999999998.0`, `1e+16`), else in scientific notation with
/// a signed exponent of at least two digits. A whole number in positional notation ends in
/// `.0`. NaN of either sign is `nan`.
///
/// Where two strings of the shortest length read back as the float and are equally near
/// it, Python takes the one with the even last digit (`1000000000000000.25` is
/// `1000000000000000.2`); Rust's shortest digits take the larger one.
fn float_repr(value: f64) -> String {
    if value.is_nan() {
        return "nan".to_owned();
    }
    if value.is_infinite() {
        return if value > 0.0 { "inf" } else { "-inf" }.to_owned();
    }
    let scientific = shortest_digits(value);
    let (mantissa, exponent) = scientific
        .split_once('e')
        .expect("`{:e}` writes an exponent");
    let exponent: i32 = exponent.parse().expect("the exponent is an integer");
    let (sign, mantissa) = mantissa
        .strip_prefix('-')
        .map_or(("", mantissa), |unsigned| ("-", unsigned));
    let digits: String = mantissa.chars().filter(|&c| c != '.').collect();
    let count = i32::try_from(digits.len()).expect("at most 17 digits");
    // The position of the decimal point after the first digit, as `_Py_dg_dtoa` counts.
    let point = exponent + 1;
    if (-4 < point) && (point <= 16) {
        let body = if point <= 0 {
            let zeros = usize::try_from(-point).expect("a positive count");
            format!("0.{}{digits}", "0".repeat(zeros))
        } else if point >= count {
            let zeros = usize::try_from(point - count).expect("a positive count");
            format!("{digits}{}.0", "0".repeat(zeros))
        } else {
            let split = usize::try_from(point).expect("a positive position");
            format!("{}.{}", &digits[..split], &digits[split..])
        };
        format!("{sign}{body}")
    } else {
        let fraction = if count > 1 {
            format!(".{}", &digits[1..])
        } else {
            String::new()
        };
        let exponent_sign = if exponent < 0 { '-' } else { '+' };
        format!(
            "{sign}{}{fraction}e{exponent_sign}{:02}",
            &digits[..1],
            exponent.abs()
        )
    }
}
