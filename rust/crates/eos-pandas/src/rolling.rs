//! `Series.rolling(window, min_periods).quantile(q)` with a fixed window
//! (`pandas/_libs/window/aggregations.pyx:roll_quantile`).

use crate::column::Column;
use crate::error::Error;
use crate::series::Series;

/// Returns `series.rolling(window, min_periods=min_periods).quantile(q)` with the
/// default interpolation `linear`, float64 with the index and name of the Series.
///
/// Window `i` holds the values `max(0, i + 1 - window)..=i`. pandas keeps the values of
/// the window that are not NaN in a skip list: a value is inserted after the values
/// equal to it and removed as the first of them. With fewer than `min_periods` values
/// (default: `window`) the result is NaN; with one value that value; else at
/// `idx = q * (nobs - 1)` the value there if `idx` is whole, else `vlow + (vhigh - vlow)
/// * (idx - floor(idx))` (not numpy's `_lerp`).
///
/// # Errors
///
/// `ValueError("window must be an integer 0 or greater")` (a negative window cannot be
/// passed here), `ValueError("min_periods 3 must be <= window 2")`,
/// `ValueError("quantile value 1.5 not in [0, 1]")` (text of pandas); [`Error::NotPorted`]
/// for other dtypes than float64 and int64.
pub fn quantile(
    series: &Series,
    window: usize,
    min_periods: Option<usize>,
    q: f64,
) -> Result<Series, Error> {
    let min_periods = min_periods.unwrap_or(window);
    if min_periods > window {
        return Err(Error::Value(format!(
            "min_periods {min_periods} must be <= window {window}"
        )));
    }
    if !(0.0..=1.0).contains(&q) {
        return Err(Error::Value(format!(
            "quantile value {} not in [0, 1]",
            eos_numeric::pyfmt::float_repr(q)
        )));
    }
    let values = match &series.values {
        Column::Float64(_) | Column::Int64(_) => series.values.to_f64().unwrap_or_default(),
        other => {
            return Err(Error::NotPorted(format!(
                "rolling quantile of {}",
                other.dtype().name()
            )));
        }
    };
    let n = values.len();
    let mut skiplist: Vec<f64> = Vec::new();
    let mut output = Vec::with_capacity(n);
    let minp = min_periods.max(1);
    for i in 0..n {
        let start = (i + 1).saturating_sub(window);
        let end = i + 1;
        let prev_start = i.saturating_sub(window);
        // The values that enter and leave the window (the bounds are monotonic).
        let val = values[i];
        if !val.is_nan() {
            let at = skiplist.partition_point(|&v| v <= val);
            skiplist.insert(at, val);
        }
        if i >= window {
            for &old in &values[prev_start..start] {
                if !old.is_nan() {
                    let at = skiplist.partition_point(|&v| v < old);
                    if at < skiplist.len() && skiplist[at] == old {
                        skiplist.remove(at);
                    }
                }
            }
        }
        let _ = end;
        let nobs = skiplist.len();
        output.push(if nobs >= minp {
            if nobs == 1 {
                skiplist[0]
            } else {
                #[allow(clippy::cast_precision_loss)]
                let idx_with_fraction = q * (nobs - 1) as f64;
                #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
                let idx = idx_with_fraction as usize;
                #[allow(clippy::cast_precision_loss)]
                if idx_with_fraction == idx as f64 {
                    skiplist[idx]
                } else {
                    let (vlow, vhigh) = (skiplist[idx], skiplist[idx + 1]);
                    vlow + (vhigh - vlow) * (idx_with_fraction - idx as f64)
                }
            }
        } else {
            f64::NAN
        });
    }
    Ok(series.with_values(Column::Float64(output)))
}
