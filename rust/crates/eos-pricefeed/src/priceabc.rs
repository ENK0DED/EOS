//! `prediction/priceabc.py`: `PricePredictionProviderBase`, the base that the electricity
//! price providers and the feed-in tariff providers share.
//!
//! Ported: `_resolution_seconds`, `_predict_median`, `_predict`, `_apply_fees` and
//! `_store_gross_series`. `_cap_outliers` and `_predict_ets` are those of
//! `eos-holtwinters` (`eos_holtwinters::priceabc`). The identity hooks of a subclass
//! (`_raw_key`, `_gross_key`, `_fee_keys`, `_compute_gross`) are a [`PriceKeys`].
//!
//! A series is what Python holds in a `pandas.Series` with a `DatetimeIndex`: instants in
//! microseconds since 1970-01-01 UTC and one float per instant
//! ([`eos_data::series::Series`]).

use std::collections::HashMap;

use eos_data::error::{DataError, Result};
use eos_data::sequence::{DataSequence, SeriesQuery};
use eos_data::series::{Column, Series};
use eos_data::timestamp::{DbTimestamp, datetime_utc, duration_us, instant_us};
use eos_numeric::{py, pyfmt};
use eos_time::datetime::DateTime;
use eos_time::datetimeutil::{Formatted, Input, to_duration};
use eos_time::duration::Duration;

/// Microseconds per second.
pub const US_PER_SECOND: i64 = 1_000_000;

/// The most forecast slots, and the most slots of a grid the port builds (a leap year of
/// quarter-hours plus over six weeks of forecast and adjacent records). Python allocates
/// whatever the configuration or a provider answer
/// asks for; beyond this bound the port refuses with `NotSupported` instead.
pub const MAX_SLOTS: usize = 40_000;

/// The identity hooks of a subclass of `PricePredictionProviderBase`.
#[derive(Clone, Copy)]
pub struct PriceKeys {
    /// `_raw_key`: the record key of the fee-free raw series.
    pub raw: &'static str,
    /// `_gross_key`: the record key of the fee-inclusive series.
    pub gross: &'static str,
    /// `_fee_keys`: the prediction keys of the fees.
    pub fees: &'static [&'static str],
    /// `_compute_gross(raw, df_fee)` for one slot: the raw value and the fees in the order
    /// of `fees`.
    pub compute_gross: fn(f64, &[f64]) -> f64,
}

/// The error of an input beyond a bound of the port.
fn not_supported(what: impl std::fmt::Display) -> DataError {
    DataError::not_supported(what.to_string())
}

/// An error of `eos-holtwinters` as the exception of the reference.
#[must_use]
pub fn holtwinters_error(error: &eos_holtwinters::error::Error) -> DataError {
    DataError::new(error.name(), error.to_string())
}

/// The median of numpy (`np.median`, `Series.median` without NaN): NaN if any value is
/// NaN, else the middle value of the sorted values or the mean of the two middle ones.
#[must_use]
pub fn median(values: &[f64]) -> f64 {
    if values.is_empty() || values.iter().any(|v| v.is_nan()) {
        return f64::NAN;
    }
    let mut sorted = values.to_vec();
    sorted.sort_by(f64::total_cmp);
    let middle = sorted.len() / 2;
    if sorted.len() % 2 == 1 {
        return 0.0 + sorted.get(middle).copied().unwrap_or(f64::NAN);
    }
    match (sorted.get(middle - 1), sorted.get(middle)) {
        (Some(a), Some(b)) => (0.0 + a + b) / 2.0,
        _ => f64::NAN,
    }
}

/// The seconds between two instants as `Timedelta.total_seconds()` gives them.
#[allow(clippy::cast_precision_loss)]
#[must_use]
pub fn delta_seconds(from_us: i64, to_us: i64) -> f64 {
    (i128::from(to_us) - i128::from(from_us)) as f64 / 1e6
}

/// The sorted index without repeated instants (`sort_index().index.drop_duplicates()`).
#[must_use]
pub fn sorted_unique(index: &[i64]) -> Vec<i64> {
    let mut sorted = index.to_vec();
    sorted.sort_unstable();
    sorted.dedup();
    sorted
}

/// `_resolution_seconds(series)`: the slot size in seconds of a series, the median of the
/// last 96 positive differences of its sorted unique instants, rounded; 3600 for fewer
/// than two values, no positive difference, or a size that does not divide an hour.
#[must_use]
pub fn resolution_seconds(index: &[i64]) -> i64 {
    if index.len() < 2 {
        return 3600;
    }
    let unique = sorted_unique(index);
    let deltas: Vec<f64> = unique
        .windows(2)
        .filter_map(|pair| match pair {
            [a, b] => Some(delta_seconds(*a, *b)),
            _ => None,
        })
        .filter(|d| *d > 0.0)
        .collect();
    let tail = &deltas[deltas.len().saturating_sub(96)..];
    if tail.is_empty() {
        return 3600;
    }
    match py::round(median(tail)) {
        Some(resolution) if resolution > 0 && 3600 % resolution == 0 => resolution,
        _ => 3600,
    }
}

/// `_predict_median(history, hours)`: `hours` times the median of the history clipped to
/// two standard deviations.
///
/// # Errors
///
/// `NotSupported` for more than [`MAX_SLOTS`] values.
pub fn predict_median(history: &[f64], hours: usize) -> Result<Vec<f64>> {
    if hours > MAX_SLOTS || history.len() > MAX_SLOTS {
        return Err(not_supported(format!(
            "a forecast of {hours} slots (the port computes at most {MAX_SLOTS})"
        )));
    }
    let clean_history = eos_holtwinters::priceabc::cap_outliers(history, 2);
    Ok(vec![median(&clean_history); hours])
}

/// `_predict(history, hours, slots_per_hour)`: weekly-seasonal Holt-Winters for at least
/// two weeks of history, daily-seasonal for at least two days, else the median.
///
/// # Errors
///
/// `ValueError("No data available")` for an empty history, the errors of the
/// Holt-Winters forecast, `NotSupported` for more than [`MAX_SLOTS`] forecast slots or
/// history values.
pub fn predict(history: &[f64], hours: i64, slots_per_hour: i64) -> Result<Vec<f64>> {
    if usize::try_from(hours).is_ok_and(|h| h > MAX_SLOTS) || history.len() > MAX_SLOTS {
        return Err(not_supported(format!(
            "a forecast of {hours} slots from {} values (the port computes at most \
             {MAX_SLOTS} of each)",
            history.len()
        )));
    }
    let weekly_periods = 168 * i128::from(slots_per_hour);
    let daily_periods = 24 * i128::from(slots_per_hour);
    let history_length = i128::try_from(history.len()).unwrap_or(i128::MAX);
    let ets = |periods: i128| -> Result<Vec<f64>> {
        if periods > 672 {
            return Err(not_supported("seasonal period beyond 672 slots"));
        }
        let periods = i64::try_from(periods).map_err(not_supported)?;
        eos_holtwinters::priceabc::predict_ets(history, periods, hours)
            .map_err(|e| holtwinters_error(&e))
    };
    if history_length >= 2 * weekly_periods {
        ets(weekly_periods)
    } else if history_length >= 2 * daily_periods {
        ets(daily_periods)
    } else if history_length > 0 {
        // `np.full(hours, ...)`: a negative count is numpy's ValueError.
        let count = usize::try_from(hours)
            .map_err(|_| DataError::value("negative dimensions are not allowed"))?;
        predict_median(history, count)
    } else {
        Err(DataError::value("No data available"))
    }
}

/// `to_duration(f"{seconds} seconds")` of a float number of seconds.
///
/// # Errors
///
/// What `to_duration` raises for the text.
pub fn duration_of_seconds(text: &str) -> Result<Duration> {
    match to_duration(&Input::Str(format!("{text} seconds")), &Input::None)? {
        Formatted::Value(duration) => Ok(duration),
        Formatted::Text(_) => Err(DataError::runtime("to_duration returned text")),
    }
}

/// The values of a series as floats (NaN for a missing value).
#[must_use]
pub fn floats(series: &Series) -> Vec<f64> {
    series.values.as_floats()
}

// WAITING (eos-data): key_to_series expands its context all the way to the
// neighbouring records. Bound that span before it allocates the resampled grid.
/// Bound the history plus the adjacent samples used by context resampling.
pub fn check_span(sequence: &mut DataSequence, query: &SeriesQuery) -> Result<()> {
    let Some(end) = &query.end else { return Ok(()) };
    let first = if let Some(start) = &query.start {
        sequence
            .db_previous_timestamp(DbTimestamp::from_datetime(start)?)?
            .map_or(instant_us(start)?, DbTimestamp::instant)
    } else if let Some(first) = sequence.min_datetime()? {
        instant_us(&first)?
    } else {
        return Ok(());
    };
    let last = sequence
        .db_next_timestamp(DbTimestamp::from_datetime(end)?)?
        .map_or(instant_us(end)?, DbTimestamp::instant);
    let step = query
        .interval
        .as_ref()
        .map_or(3600 * US_PER_SECOND, duration_us);
    if step <= 0 || (last - first) / step > MAX_SLOTS as i64 + 1 {
        return Err(not_supported("sparse resampling context"));
    }
    Ok(())
}

// WAITING (eos-data): key_from_series currently inserts into a sorted Vec.
// Count the records that would move before accepting a large interleaved write.
// Appending a history or replacing existing values requires no shifts.
/// Write a sorted series after bounding the work of interleaving it with stored prices.
pub fn write_series(sequence: &mut DataSequence, key: &str, series: &Series) -> Result<()> {
    if series.len() > MAX_SLOTS {
        return Err(not_supported("too many price records"));
    }
    if let Some(last) = sequence.max_datetime()? {
        let last = instant_us(&last)?;
        let mut shifts = 0;
        for &stamp in series.index.iter().take_while(|&&t| t < last) {
            let t = datetime_utc(stamp)?;
            if sequence.position_at(&t)?.is_none() {
                let records = sequence.records()?;
                let pos = records.partition_point(|r| {
                    r.date_time()
                        .and_then(|d| instant_us(d).ok())
                        .is_some_and(|us| us < stamp)
                });
                shifts += records.len() - pos;
                if shifts > 4_000_000 {
                    return Err(not_supported("too many interleaved record insertions"));
                }
            }
        }
    }
    sequence.key_from_series(key, series)
}

/// The fees of `_apply_fees` for the instants of `index`: `keys_to_dataframe(keys,
/// start_datetime, end_datetime, interval, fill_method="linear", resample_method="mean",
/// dropna=False, boundary="context", align_to_interval=True)` of the prediction, then
/// `reindex(index).fillna(0.0)`; zeros where no enabled provider has a key.
///
/// `fees` is the enabled provider whose records hold the fee keys (`None`: none is
/// enabled, the `KeyError` of the container).
fn fee_columns(
    fees: Option<&mut DataSequence>,
    keys: &[&str],
    index: &[i64],
    query: &SeriesQuery,
) -> Result<Vec<Vec<f64>>> {
    let zeros = || vec![vec![0.0; index.len()]; keys.len()];
    let Some(provider) = fees else {
        return Ok(zeros());
    };
    check_span(provider, query)?;
    let mut reference: Option<Vec<i64>> = None;
    let mut columns = Vec::with_capacity(keys.len());
    for key in keys {
        let series = match provider.key_to_series(key, query) {
            Ok(series) => series,
            // The container tries the next provider, and the frame of no provider is a
            // `KeyError` that `_apply_fees` turns into zeros.
            Err(error) if error.is_key_error() => return Ok(zeros()),
            Err(error) => return Err(error),
        };
        match &reference {
            None => reference = Some(series.index.clone()),
            Some(reference) if *reference != series.index => {
                return Err(DataError::value(format!(
                    "Time index mismatch for key '{key}'."
                )));
            }
            Some(_) => {}
        }
        let values = series.values.as_floats();
        let by_instant: HashMap<i64, f64> = series.index.iter().copied().zip(values).collect();
        columns.push(
            index
                .iter()
                .map(|us| match by_instant.get(us) {
                    Some(value) if !value.is_nan() => *value,
                    _ => 0.0,
                })
                .collect(),
        );
    }
    Ok(columns)
}

/// `_apply_fees(raw_price_amt_wh)`: the gross series of a raw series.
///
/// The raw series is sorted (a repeated instant is refused as pandas refuses it, unless
/// the series is sorted already: then the later value wins); a series whose
/// differences are not all equal is resampled to a 15-minute grid from its first to its
/// last instant, each slot taking the last value at or before it. The fees are read for
/// `[first, last + interval)` at the interval of the series and combined with
/// [`PriceKeys::compute_gross`].
///
/// # Errors
///
/// `ValueError` for fewer than two values, the errors of the fee query, `NotSupported`
/// for a 15-minute grid of more than [`MAX_SLOTS`] slots.
pub fn apply_fees(
    raw: &Series,
    fees: Option<&mut DataSequence>,
    keys: &PriceKeys,
) -> Result<Series> {
    if raw.len() > MAX_SLOTS {
        return Err(not_supported("too many raw prices"));
    }
    if raw.is_empty() {
        return Err(DataError::value("raw_price_amt_wh must not be empty."));
    }
    if raw.len() < 2 {
        return Err(DataError::value(
            "raw_price_amt_wh must have at least two entries to derive the interval.",
        ));
    }
    // `raw.reindex(raw.index.sort_values())` refuses a repeated instant unless the index
    // is sorted already (then the reindex is a copy); `duplicated(keep="last")` then keeps
    // the later value. The records of a sequence have no repeated instant.
    let already_sorted = raw.index.windows(2).all(|pair| match pair {
        [a, b] => a <= b,
        _ => true,
    });
    let values = floats(raw);
    let mut order: Vec<usize> = (0..raw.index.len()).collect();
    order.sort_by_key(|&i| raw.index.get(i).copied().unwrap_or(i64::MAX));
    let mut index: Vec<i64> = Vec::with_capacity(order.len());
    let mut sorted_values: Vec<f64> = Vec::with_capacity(order.len());
    for i in order {
        let (Some(us), Some(value)) = (raw.index.get(i), values.get(i)) else {
            continue;
        };
        if index.last() == Some(us) {
            if !already_sorted {
                return Err(DataError::value(
                    "cannot reindex on an axis with duplicate labels",
                ));
            }
            if let Some(last) = sorted_values.last_mut() {
                *last = *value;
            }
            continue;
        }
        index.push(*us);
        sorted_values.push(*value);
    }
    let mut diffs: Vec<i64> = index
        .windows(2)
        .filter_map(|pair| match pair {
            [a, b] => Some(b.saturating_sub(*a)),
            _ => None,
        })
        .collect();
    diffs.sort_unstable();
    diffs.dedup();
    let (index, values, diff0_us) = if let [diff] = diffs.as_slice() {
        (index, sorted_values, *diff)
    } else {
        let diff0 = 15 * 60 * US_PER_SECOND;
        let (Some(first), Some(last)) = (index.first().copied(), index.last().copied()) else {
            return Err(DataError::value("raw_price_amt_wh must not be empty."));
        };
        let slots = (i128::from(last) - i128::from(first)) / i128::from(diff0) + 1;
        if usize::try_from(slots).map_or(true, |s| s > MAX_SLOTS) {
            return Err(not_supported(format!(
                "a 15-minute grid of {slots} slots (the port builds at most {MAX_SLOTS})"
            )));
        }
        let mut grid = Vec::new();
        let mut grid_values = Vec::new();
        let mut position = 0;
        let mut current = f64::NAN;
        let mut stamp = first;
        while stamp <= last {
            while let Some(us) = index.get(position) {
                if *us > stamp {
                    break;
                }
                if let Some(value) = sorted_values.get(position).filter(|v| !v.is_nan()) {
                    current = *value;
                }
                position += 1;
            }
            grid.push(stamp);
            grid_values.push(current);
            let Some(next) = stamp.checked_add(diff0) else {
                break;
            };
            stamp = next;
        }
        (grid, grid_values, diff0)
    };
    let (Some(first), Some(last)) = (index.first().copied(), index.last().copied()) else {
        return Err(DataError::value("raw_price_amt_wh must not be empty."));
    };
    let start = datetime_utc(first)?;
    let end = datetime_utc(last.saturating_add(diff0_us))?;
    #[allow(clippy::cast_precision_loss)]
    let interval = duration_of_seconds(&pyfmt::float_repr(diff0_us as f64 / 1e6))?;
    let query = SeriesQuery {
        start: Some(start),
        end: Some(end),
        interval: Some(interval),
        fill_method: Some("linear".to_owned()),
        resample_method: "mean".to_owned(),
        dropna: false,
        boundary: "context".to_owned(),
        align_to_interval: true,
    };
    let fee_values = fee_columns(fees, keys.fees, &index, &query)?;
    let mut slot_fees = vec![0.0; fee_values.len()];
    let gross: Vec<f64> = values
        .iter()
        .enumerate()
        .map(|(i, raw_value)| {
            for (slot, column) in slot_fees.iter_mut().zip(&fee_values) {
                *slot = column.get(i).copied().unwrap_or(0.0);
            }
            (keys.compute_gross)(*raw_value, &slot_fees)
        })
        .collect();
    Ok(Series::new(raw.name.clone(), index, Column::Float(gross)))
}

/// `_store_gross_series(start_datetime, end_datetime)`: the gross series of the raw
/// records in `[start, end)`, written under the gross key.
///
/// # Errors
///
/// The errors of [`apply_fees`] and of the sequence.
pub fn store_gross_series(
    sequence: &mut DataSequence,
    keys: &PriceKeys,
    fees: Option<&mut DataSequence>,
    start: Option<&DateTime>,
    end: Option<&DateTime>,
) -> Result<()> {
    let raw = sequence.key_to_raw_series(keys.raw, start, end, true)?;
    let gross = apply_fees(&raw, fees, keys)?;
    write_series(sequence, keys.gross, &gross)
}

#[cfg(test)]
mod tests {
    use super::*;

    const KEYS: PriceKeys = PriceKeys {
        raw: "raw",
        gross: "gross",
        fees: &[],
        compute_gross: |price, _| price,
    };

    #[test]
    fn mixed_grid_and_missing_price() -> Result<()> {
        let q = 900 * US_PER_SECOND;
        let series = Series::new(
            None,
            vec![0, q, 3 * q],
            Column::Float(vec![-0.1, f64::NAN, 0.2]),
        );
        let gross = apply_fees(&series, None, &KEYS)?;
        assert_eq!(gross.index, [0, q, 2 * q, 3 * q]);
        assert_eq!(floats(&gross), [-0.1, -0.1, -0.1, 0.2]);
        Ok(())
    }

    #[test]
    fn refuse_sparse_grid_and_excessive_forecast() {
        let series = Series::new(None, vec![0, 1, i64::MAX], Column::Float(vec![0.0; 3]));
        assert!(apply_fees(&series, None, &KEYS).is_err());
        assert!(predict(&[1.0], i64::MAX, 1).is_err());
    }

    #[test]
    fn refuse_sparse_fee_context_before_resampling() -> Result<()> {
        let mut fees = DataSequence::new(crate::elecpriceabc::record_class(), "Sparse");
        let hour = 3600 * US_PER_SECOND;
        fees.update_value(
            &datetime_utc(100_000 * hour)?,
            vec![(
                crate::elecpriceabc::KEYS.raw.into(),
                eos_pydantic::value::Value::Float(1.0),
            )],
        )?;
        let raw = Series::new(None, vec![0, hour], Column::Float(vec![0.1, 0.2]));
        assert!(
            matches!(apply_fees(&raw, Some(&mut fees), &KEYS), Err(e) if e.class == "NotSupported")
        );
        Ok(())
    }

    #[test]
    fn five_weeks_of_quarter_hours_and_interleaved_writes() -> Result<()> {
        let mut sequence = DataSequence::new(crate::elecpriceabc::record_class(), "Price");
        let keys = &crate::elecpriceabc::KEYS;
        let mut history = Series::new(
            None,
            (0..3360).map(|i| i * 900 * US_PER_SECOND).collect(),
            Column::Float(vec![0.0001; 3360]),
        );
        write_series(&mut sequence, keys.raw, &history)?;
        store_gross_series(&mut sequence, keys, None, None, None)?;
        assert_eq!(sequence.records()?.len(), 3360);

        for t in &mut history.index {
            *t += 450 * US_PER_SECOND;
        }
        assert!(
            matches!(write_series(&mut sequence, keys.raw, &history), Err(e) if e.class == "NotSupported")
        );
        assert_eq!(sequence.records()?.len(), 3360);
        Ok(())
    }
}
