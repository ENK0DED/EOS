//! The failures of the regressor: each stands for a `ValueError` of the reference.

use std::fmt;

/// A `ValueError` that scikit-learn 1.9.1 raises for an input of `fit` or `predict`.
///
/// `Display` is the message of the Python exception.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ValueError {
    /// The feature matrix has no rows (`sklearn/utils/validation.py:check_array`).
    NoSamples {
        /// Number of columns of the matrix.
        features: usize,
    },
    /// The feature matrix has no columns (`validation.py:check_array`).
    NoFeatures {
        /// Number of rows of the matrix.
        samples: usize,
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
}

impl ValueError {
    /// Name of the Python exception class.
    pub const NAME: &'static str = "ValueError";
}

impl fmt::Display for ValueError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        const ESTIMATOR: &str = "HistGradientBoostingRegressor";
        match *self {
            Self::NoSamples { features } => write!(
                formatter,
                "Found array with 0 sample(s) (shape=(0, {features})) while a minimum of 1 is \
                 required by {ESTIMATOR}."
            ),
            Self::NoFeatures { samples } => write!(
                formatter,
                "Found array with 0 feature(s) (shape=({samples}, 0)) while a minimum of 1 is \
                 required by {ESTIMATOR}."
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
        }
    }
}

impl std::error::Error for ValueError {}
