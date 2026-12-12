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
/// `q = 0` and `q = 1` are `roll_min` and `roll_max` instead (`Rolling.quantile`): of
/// equal values (`0.0` and `-0.0`) the last one in the window is the result, where the
/// skip list gives the first. An empty Series returns before q is checked. Infinities
/// count as NaN (`_prep_values`).
///
/// # Errors
///
/// `ValueError("window must be an integer 0 or greater")` (a negative window cannot be
/// passed here), `ValueError("min_periods 3 must be <= window 2")`,
/// `ValueError("quantile value 1.5 not in [0, 1]")` (text of pandas); [`Error::NotPorted`]
/// for other dtypes than float64 and int64 and for a NaN `q`.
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
    let values = match &series.values {
        Column::Float64(_) | Column::Int64(_) => series.values.to_f64().unwrap_or_default(),
        other => {
            return Err(Error::NotPorted(format!(
                "rolling quantile of {}",
                other.dtype().name()
            )));
        }
    };
    // `_prep_values`: infinities are NaN for the kernels.
    let values: Vec<f64> = values
        .into_iter()
        .map(|x| if x.is_infinite() { f64::NAN } else { x })
        .collect();
    let n = values.len();
    // `_apply`: an empty Series returns before the kernel checks q.
    if n == 0 {
        return Ok(series.with_values(Column::Float64(Vec::new())));
    }
    if q == 0.0 || q == 1.0 {
        // `Rolling.quantile` takes `roll_min` for 0 and `roll_max` for 1.
        let output = roll_min_max(&values, window, min_periods.max(1), q == 1.0);
        return Ok(series.with_values(Column::Float64(output)));
    }
    if q <= 0.0 || q >= 1.0 {
        return Err(Error::Value(format!(
            "quantile value {} not in [0, 1]",
            eos_numeric::pyfmt::float_repr(q)
        )));
    }
    if q.is_nan() {
        // `roll_quantile` lets NaN through and casts `NaN * (nobs - 1)` to a C int.
        return Err(Error::NotPorted("a rolling quantile of NaN".to_owned()));
    }
    let mut skiplist: Vec<f64> = Vec::new();
    let mut output = Vec::with_capacity(n);
    let minp = min_periods.max(1);
    for i in 0..n {
        let start = (i + 1).saturating_sub(window);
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

/// `_roll_min_max` of `aggregations.pyx` for a fixed window (window `i` is
/// `i + 1 - window..=i`): a deque of the positions of candidates, from which a new value
/// removes the candidates it is not greater than (max: not less than), so of equal values
/// the last one is the extreme; NaN below `minp` values present.
fn roll_min_max(values: &[f64], window: usize, minp: usize, is_max: bool) -> Vec<f64> {
    let n = values.len();
    let mut candidates: std::collections::VecDeque<usize> = std::collections::VecDeque::new();
    let mut output = Vec::with_capacity(n);
    // `valid_start` reaches the position of the `minp`-th value present.
    let mut valid_start = -isize::try_from(minp).unwrap_or(isize::MAX);
    let is_nan_at = |p: isize| {
        usize::try_from(p)
            .ok()
            .and_then(|p| values.get(p))
            .is_some_and(|x| x.is_nan())
    };
    let mut last_end = 0;
    for i in 0..n {
        let this_start = (i + 1).saturating_sub(window);
        let this_end = i + 1;
        while candidates.front().is_some_and(|&front| front < this_start) {
            candidates.pop_front();
        }
        for (k, &value) in values.iter().enumerate().take(this_end).skip(last_end) {
            if value.is_nan() {
                continue;
            }
            valid_start += 1;
            while valid_start >= 0 && is_nan_at(valid_start) {
                valid_start += 1;
            }
            while let Some(&back) = candidates.back() {
                let dominated = if is_max {
                    value >= values[back]
                } else {
                    value <= values[back]
                };
                if !dominated {
                    break;
                }
                candidates.pop_back();
            }
            candidates.push_back(k);
        }
        let start = isize::try_from(this_start).unwrap_or(isize::MAX);
        output.push(match candidates.front() {
            Some(&front) if start <= valid_start && front >= this_start => values[front],
            Some(_) if start <= valid_start => {
                // `bisect_left(candidates, this_start, lo=1)`; a fixed window does not
                // get here, as the candidates before the window left the deque above.
                let at = candidates
                    .iter()
                    .skip(1)
                    .position(|&c| c >= this_start)
                    .map_or(candidates.len(), |p| p + 1);
                candidates.get(at).map_or(f64::NAN, |&c| values[c])
            }
            _ => f64::NAN,
        });
        last_end = this_end;
    }
    output
}
