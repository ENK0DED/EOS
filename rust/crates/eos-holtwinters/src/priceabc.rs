//! The Holt-Winters forecast of the price predictions.
//!
//! Port of `akkudoktoreos/prediction/priceabc.py`: `PricePredictionProviderBase.
//! _cap_outliers` and `_predict_ets`. Golden cases: `holtwinters/priceabc/*`.
//!
//! Not ported: `_predict`, which picks the seasonal period from the length of the history,
//! and `_predict_median`.

use eos_numeric::np;

use crate::error::{Error, ValueError};
use crate::model::{ExponentialSmoothing, HoltWintersResults};

/// Returns `data.std()` of numpy: the root of the mean squared distance to the mean, both
/// sums added pairwise.
fn std(data: &[f64]) -> f64 {
    let mean = np::mean(data);
    let squares: Vec<f64> = data
        .iter()
        .map(|value| (value - mean) * (value - mean))
        .collect();
    #[allow(clippy::cast_precision_loss)]
    let count = data.len() as f64;
    (np::sum(&squares) / count).sqrt()
}

/// Returns `_cap_outliers(data, sigma)`: the values clipped to `sigma` standard deviations
/// around their mean.
#[must_use]
pub fn cap_outliers(data: &[f64], sigma: i32) -> Vec<f64> {
    let mean = np::mean(data);
    let std = std(data);
    let lower_bound = mean - f64::from(sigma) * std;
    let upper_bound = mean + f64::from(sigma) * std;
    data.iter()
        .map(|&value| np::clip(value, lower_bound, upper_bound))
        .collect()
}

/// Fits the model of `_predict_ets` to a history: the steps before the forecast.
///
/// # Errors
///
/// See [`predict_ets`].
pub fn fit_ets(history: &[f64], seasonal_periods: i64) -> Result<HoltWintersResults, Error> {
    // Python's ints do not overflow: `2 * seasonal_periods` of any i64 fits 128 bits.
    let required_observations = 2 * i128::from(seasonal_periods);
    if i128::try_from(history.len()).is_ok_and(|count| count < required_observations) {
        return Err(ValueError::NotEnoughHistory {
            seasonal_periods,
            observations: history.len(),
        }
        .into());
    }
    let clean_history = cap_outliers(history, 2);
    ExponentialSmoothing::new(&clean_history, seasonal_periods)?.fit()
}

/// Returns `_predict_ets(history, seasonal_periods, hours)`: the forecast of `hours` values
/// after the history from a Holt-Winters model with an additive seasonal component, fitted
/// to the history clipped to two standard deviations.
///
/// A history with a NaN or an infinite value gives NaN for a short history (simple initial
/// values) and an error for a longer one, as in the reference.
///
/// The arguments are Python ints: every `i64` gives what the reference gives, without
/// overflow.
///
/// # Errors
///
/// [`ValueError::NotEnoughHistory`] for fewer values than two seasonal cycles,
/// [`ValueError::SeasonalPeriods`] for a period below 2, [`ValueError::TrendNotAligned`] for
/// values that are not finite, and the errors of [`HoltWintersResults::forecast`] for the
/// horizon (raised after the fit, like in the reference): a `KeyError` or `ValueError` for
/// `hours < 1`, a `ValueError` or `MemoryError` for horizons numpy cannot allocate.
pub fn predict_ets(history: &[f64], seasonal_periods: i64, hours: i64) -> Result<Vec<f64>, Error> {
    fit_ets(history, seasonal_periods)?.forecast(hours)
}
