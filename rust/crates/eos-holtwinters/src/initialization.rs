//! Initial level and seasonal values of an exponential smoothing model.
//!
//! Port of `statsmodels/tsa/exponential_smoothing/initialization.py` of statsmodels
//! 0.15.0 for an additive seasonal component without trend (`trend=False`,
//! `seasonal="add"`), the model of the price fallback. Golden cases:
//! `holtwinters/initialization/*`.

use eos_numeric::np;

use crate::error::ValueError;
use crate::openblas::{Sign, dgemv_transposed};
use crate::rolling::rolling_mean;

/// `np.linalg.pinv(np.c_[np.ones(10), np.arange(10) + 1])`: the two rows that map ten
/// values to the intercept and the slope of their regression line. The bits are those of
/// numpy's LAPACK (golden case `holtwinters/openblas/trend_design_pinv`).
pub const TREND_DESIGN_PINV: [f64; 20] = [
    0.4,
    0.333_333_333_333_333_04,
    0.266_666_666_666_666_5,
    0.199_999_999_999_999_84,
    0.133_333_333_333_333_25,
    0.066_666_666_666_666_61,
    -1.895_189_676_806_841_2e-17,
    -0.066_666_666_666_666_64,
    -0.133_333_333_333_333_25,
    -0.199_999_999_999_999_84,
    -0.054_545_454_545_454_57,
    -0.042_424_242_424_242_39,
    -0.030_303_030_303_030_287,
    -0.018_181_818_181_818_167,
    -0.006_060_606_060_606_054,
    0.006_060_606_060_606_069,
    0.018_181_818_181_818_188,
    0.030_303_030_303_030_307,
    0.042_424_242_424_242_43,
    0.054_545_454_545_454_536,
];

/// The initial values of a model without trend.
#[derive(Clone, Debug, PartialEq)]
pub struct Initial {
    /// The initial level.
    pub level: f64,
    /// The initial seasonal values, one per position of the cycle.
    pub seasonal: Vec<f64>,
}

/// Returns `_initialization_simple(endog, False, "add", seasonal_periods)`: the mean of
/// the first cycle as level, and the first cycle minus it as seasonal values.
///
/// # Errors
///
/// [`ValueError::TwoSeasonalCycles`] for fewer values than two cycles.
pub fn initialization_simple(
    endog: &[f64],
    seasonal_periods: usize,
) -> Result<Initial, ValueError> {
    let m = seasonal_periods;
    if m.checked_mul(2).is_none_or(|cycles| endog.len() < cycles) {
        return Err(ValueError::TwoSeasonalCycles);
    }
    let level = np::mean(&endog[..m]);
    Ok(Initial {
        level,
        seasonal: endog[..m].iter().map(|value| value - level).collect(),
    })
}

/// Returns `_initialization_heuristic(endog, False, "add", seasonal_periods)`.
///
/// The first cycles of the series (up to 5) are smoothed with a centered moving average of
/// one cycle (pandas, see [`rolling_mean`]). The seasonal values are the means of the
/// series minus that average per position of the cycle, shifted to a mean of 0. The level
/// is the intercept of the regression line through the first ten values of the average.
///
/// # Errors
///
/// [`ValueError::TenObservations`], [`ValueError::TwoSeasonalCycles`] and
/// [`ValueError::SeasonalAndLevel`] for a series that is too short, and
/// [`ValueError::TrendNotAligned`] if the moving average has fewer than ten values, which
/// a NaN or an infinite value in the series causes.
///
/// # Panics
///
/// If `seasonal_periods` is 0.
pub fn initialization_heuristic(
    endog: &[f64],
    seasonal_periods: usize,
) -> Result<Initial, ValueError> {
    let m = seasonal_periods;
    assert!(m > 0, "a seasonal period of 0");
    let nobs = endog.len();
    if nobs < 10 {
        return Err(ValueError::TenObservations);
    }
    if m.checked_mul(2).is_none_or(|cycles| nobs < cycles) {
        return Err(ValueError::TwoSeasonalCycles);
    }
    // 10 values are needed for the level, and m // 2 are lost at each end.
    let min_obs = 10 + 2 * (m / 2);
    if nobs < min_obs {
        return Err(ValueError::SeasonalAndLevel);
    }
    // The number of full cycles to use; `int(np.ceil(min_obs / m))` in integers.
    let k_cycles = (nobs / m).min(5).max(min_obs.div_ceil(m));

    // The moving average.
    let series = &endog[..nobs.min(m * k_cycles)];
    let mut trend = rolling_mean(series, m, true);
    if m.is_multiple_of(2) {
        // `.shift(-1).rolling(2).mean()`
        trend.remove(0);
        trend.push(f64::NAN);
        trend = rolling_mean(&trend, 2, false);
    }

    // The mean seasonal effect per position: `np.nanmean` over the cycles. numpy adds the
    // cycles one after the other (the array is a transposed copy) and counts what is not NaN.
    let mut seasonal = Vec::with_capacity(m);
    for position in 0..m {
        let mut total: Option<f64> = None;
        let mut count = 0_u32;
        for cycle in 0..k_cycles {
            let index = cycle * m + position;
            let detrended = if index < series.len() {
                series[index] - trend[index]
            } else {
                f64::NAN
            };
            let value = if detrended.is_nan() {
                0.0
            } else {
                count += 1;
                detrended
            };
            total = Some(total.map_or(value, |sum| sum + value));
        }
        seasonal.push(total.unwrap_or(0.0) / f64::from(count));
    }
    // Normalize the seasonal values.
    let mean = np::mean(&seasonal);
    for value in &mut seasonal {
        *value -= mean;
    }

    // The level: `np.linalg.pinv(exog).dot(endog[:10])` on the moving average without NaN.
    let smoothed: Vec<f64> = trend
        .into_iter()
        .filter(|value| !value.is_nan())
        .take(10)
        .collect();
    if smoothed.len() < 10 {
        return Err(ValueError::TrendNotAligned {
            rows: smoothed.len(),
        });
    }
    let mut beta = [0.0; 2];
    dgemv_transposed(
        10,
        2,
        Sign::Plus,
        &TREND_DESIGN_PINV,
        10,
        &smoothed,
        &mut beta,
    );
    Ok(Initial {
        level: beta[0],
        seasonal,
    })
}
