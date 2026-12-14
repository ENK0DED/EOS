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

use crate::fees::{BATCH, Fees};

use eos_data::error::{DataError, Result};
use eos_data::sequence::{DataSequence, SeriesQuery};
use eos_data::series::{Column, Series};
use eos_data::timestamp::{Bound, DbTimestamp, duration_us, floor_div, instant_us};
use eos_numeric::py;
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
    crate::training::estimate(
        history,
        hours,
        slots_per_hour,
        crate::training::Market::Exchange,
        false,
    )
    .map(|fit| fit.values)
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

/// Write a bounded series. DataSequence orders interleaved records in its pending tree.
pub fn write_series(sequence: &mut DataSequence, key: &str, series: &Series) -> Result<()> {
    if series.len() > MAX_SLOTS {
        return Err(not_supported("too many price records"));
    }
    sequence.key_from_series(key, series)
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
    let mut gross = values;
    let mut reader = Fees::new(fees, keys, first, last.saturating_add(diff0_us), diff0_us)?;
    for (stamps, prices) in index
        .chunks(BATCH as usize)
        .zip(gross.chunks_mut(BATCH as usize))
    {
        reader.apply(stamps, prices)?;
    }
    Ok(Series::new(raw.name.clone(), index, Column::Float(gross)))
}

// A first pass determines the cadence of the whole range. Choosing it per
// page changes hourly slots before a transition to quarter-hour prices.
fn visit_prices(
    sequence: &mut DataSequence,
    key: &str,
    start: Bound,
    end: Bound,
    mut visit: impl FnMut(i64, f64),
) -> Result<()> {
    sequence.validate_key(key)?;
    let class = sequence.record_class().clone();
    sequence.visit_records(start, end, |row| {
        if let Some(dt) = row.date_time()
            && let eos_pydantic::value::Value::Float(price) = class.get(row, key)?
            && !price.is_nan()
        {
            visit(instant_us(dt)?, price);
        }
        Ok(())
    })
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
    let lower = start
        .map(DbTimestamp::from_datetime)
        .transpose()?
        .map_or(Bound::Start, Bound::At);
    let upper = end
        .map(DbTimestamp::from_datetime)
        .transpose()?
        .map_or(Bound::End, Bound::At);
    let mut first = None;
    let mut last = None;
    let mut shortest = i64::MAX;
    let mut longest = 0;
    visit_prices(sequence, keys.raw, lower, upper, |t, _| {
        first.get_or_insert(t);
        if let Some(previous) = last.replace(t) {
            shortest = shortest.min(t - previous);
            longest = longest.max(t - previous);
        }
    })?;
    let Some((first, last)) = first.zip(last) else {
        return Err(DataError::value("raw_price_amt_wh must not be empty."));
    };
    if first == last {
        return Err(DataError::value(
            "raw_price_amt_wh must have at least two entries to derive the interval.",
        ));
    }
    let step = if shortest == longest {
        shortest
    } else {
        // A sparse provider response must not synthesize decades of rows.
        // This restricts an individual gap, never the number of retained slots.
        let quarter = 900 * US_PER_SECOND;
        if longest / quarter > MAX_SLOTS as i64 {
            return Err(not_supported("sparse published price series"));
        }
        quarter
    };
    let end = first + ((last - first) / step + 1) * step;
    let mut reader = Fees::new(fees, keys, first, end, step)?;
    let bound = |us| Bound::At(DbTimestamp(floor_div(us, US_PER_SECOND)));
    let mut cursor = first;
    let mut current = f64::NAN;
    while cursor < end {
        let until = cursor.saturating_add(step.saturating_mul(BATCH)).min(end);
        let mut stamp = cursor;
        let mut values = Vec::new();
        let mut index = Vec::new();
        visit_prices(
            sequence,
            keys.raw,
            bound(cursor),
            bound(until).min(upper),
            |t, price| {
                while stamp < t {
                    index.push(stamp);
                    values.push(current);
                    stamp += step;
                }
                current = price;
            },
        )?;
        while stamp < until {
            index.push(stamp);
            values.push(current);
            stamp += step;
        }
        reader.apply(&index, &mut values)?;
        write_series(
            sequence,
            keys.gross,
            &Series::new(None, index, Column::Float(values)),
        )?;
        cursor = until;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use eos_data::timestamp::datetime_utc;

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
    fn gross_rebuild_matches_python_for_a_missing_or_nan_hour() -> Result<()> {
        let hour = 3600 * US_PER_SECOND;
        let keys = PriceKeys {
            compute_gross: |price, _| price,
            ..crate::elecpriceabc::KEYS
        };
        for missing in [true, false] {
            let mut sequence = DataSequence::new(crate::elecpriceabc::record_class(), "Price");
            let (times, prices) = if missing {
                (vec![0, hour, 3 * hour], vec![1., 2., 4.])
            } else {
                (
                    vec![0, hour, 2 * hour, 3 * hour],
                    vec![1., 2., f64::NAN, 4.],
                )
            };
            write_series(
                &mut sequence,
                keys.raw,
                &Series::new(None, times, Column::Float(prices)),
            )?;
            // key_to_raw_series drops NaNs before _apply_fees fills an irregular grid.
            let raw = sequence.key_to_raw_series(keys.raw, None, None, true)?;
            let expected = apply_fees(&raw, None, &keys)?;
            store_gross_series(&mut sequence, &keys, None, None, None)?;
            let actual = sequence.key_to_raw_series(keys.gross, None, None, true)?;
            assert_eq!(actual.index, expected.index);
            assert_eq!(actual.len(), 13);
            assert_eq!(floats(&actual), floats(&expected));
            assert_eq!(floats(&actual)[8], 2.);
        }
        Ok(())
    }

    #[test]
    fn refuse_sparse_grid_and_excessive_forecast() {
        let series = Series::new(None, vec![0, 1, i64::MAX], Column::Float(vec![0.0; 3]));
        assert!(apply_fees(&series, None, &KEYS).is_err());
        assert!(predict(&[1.0], i64::MAX, 1).is_err());
    }

    #[test]
    fn interpolate_distant_fee_anchors_without_expanding_their_span() -> Result<()> {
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
        let keys = PriceKeys {
            fees: &[crate::elecpriceabc::KEYS.raw],
            compute_gross: |price, fee| price + fee[0],
            ..KEYS
        };
        assert_eq!(
            floats(&apply_fees(&raw, Some(&mut fees), &keys)?),
            [1.1, 1.2]
        );
        fees.update_value(
            &datetime_utc(-100_000 * hour)?,
            vec![(keys.fees[0].into(), eos_pydantic::value::Value::Float(-1.0))],
        )?;
        let gross = apply_fees(&raw, Some(&mut fees), &keys)?;
        assert_eq!(gross.index, raw.index);
        assert!((floats(&gross)[0] - 0.1).abs() < 1e-14);
        assert!((floats(&gross)[1] - 0.20001).abs() < 1e-14);
        Ok(())
    }

    #[test]
    fn fee_anchor_at_end_includes_the_adjacent_quarter_in_its_hourly_mean() -> Result<()> {
        let keys = PriceKeys {
            fees: &[crate::elecpriceabc::KEYS.raw],
            compute_gross: |price, fee| price + fee[0],
            ..KEYS
        };
        let mut fees = DataSequence::new(crate::elecpriceabc::record_class(), "Fee");
        let hour = 3600 * US_PER_SECOND;
        let anchors = Series::new(
            None,
            vec![0, 2 * hour, 2 * hour + hour / 4],
            Column::Float(vec![0.0, 3.0, 6.0]),
        );
        write_series(&mut fees, keys.fees[0], &anchors)?;
        let raw = Series::new(None, vec![0, hour], Column::Float(vec![0.0; 2]));
        let expected = fees.key_to_series(
            keys.fees[0],
            &SeriesQuery {
                start: Some(datetime_utc(0)?),
                end: Some(datetime_utc(2 * hour)?),
                fill_method: Some("linear".into()),
                align_to_interval: true,
                dropna: false,
                ..SeriesQuery::default()
            },
        )?;
        let gross = apply_fees(&raw, Some(&mut fees), &keys)?;
        assert_eq!(floats(&gross), floats(&expected));
        Ok(())
    }

    #[test]
    fn mixed_cadence_and_sparse_fee_interpolation_cross_batch_boundaries() -> Result<()> {
        let q = 900 * US_PER_SECOND;
        let mut sequence = DataSequence::new(crate::elecpriceabc::record_class(), "Price");
        let mut fees = DataSequence::new(crate::elecpriceabc::record_class(), "Fee");
        let keys = PriceKeys {
            fees: &[crate::elecpriceabc::KEYS.raw],
            compute_gross: |price, fee| price + fee[0],
            ..crate::elecpriceabc::KEYS
        };
        let last = 2 * BATCH + 3;
        let raw = Series::new(
            None,
            vec![0, q, (BATCH - 1) * q, last * q],
            Column::Float(vec![1.0, 2.0, 3.0, 4.0]),
        );
        write_series(&mut sequence, keys.raw, &raw)?;
        let anchors = Series::new(
            None,
            vec![0, last * q],
            Column::Float(vec![0.0, last as f64]),
        );
        write_series(&mut fees, keys.fees[0], &anchors)?;
        store_gross_series(&mut sequence, &keys, Some(&mut fees), None, None)?;
        assert_eq!(
            sequence
                .key_to_raw_series(keys.raw, None, None, true)?
                .index,
            raw.index
        );
        let gross = sequence.key_to_raw_series(keys.gross, None, None, true)?;
        assert_eq!(gross.len() as i64, last + 1);
        for (slot, &v) in floats(&gross).iter().enumerate() {
            let i = slot as i64;
            let base = if i == 0 {
                1.0
            } else if i < BATCH - 1 {
                2.0
            } else if i < last {
                3.0
            } else {
                4.0
            };
            assert!((v - (base + i as f64)).abs() < 1e-10);
        }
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
        write_series(&mut sequence, keys.raw, &history)?;
        let records = sequence.records()?;
        assert_eq!(records.len(), 6720);
        for (i, row) in records.iter().enumerate() {
            assert_eq!(
                instant_us(row.date_time().unwrap())?,
                i as i64 * 450 * US_PER_SECOND
            );
        }
        Ok(())
    }
}
