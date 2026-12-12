//! The exceptions of the reference.

use std::fmt;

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
    /// statsmodels `_get_prediction_index`: no forecast steps.
    PredictionEnd,
    /// scipy `approx_derivative`: the point is outside its bounds.
    BoundsViolated,
    /// scipy `minimize`: a lower bound above its upper bound.
    UpperBelowLower,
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
                2 * seasonal_periods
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
            Self::BoundsViolated => formatter.write_str("`x0` violates bound constraints."),
            Self::UpperBelowLower => {
                formatter.write_str("An upper bound is less than the corresponding lower bound.")
            }
        }
    }
}

impl std::error::Error for ValueError {}
