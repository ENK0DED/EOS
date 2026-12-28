//! `optimization/forecast.py`: forecast coverage and forecast interval averages on a slot
//! grid, without filling gaps or extrapolating the tail.

use crate::error::{Error, Result};
use eos_numeric::py::{max as py_max, min as py_min, modulo};

/// Inclusive control grid bound and exclusive live forecast array bound.
pub const MAX_FORECAST_SLOTS: usize = 400 * 96;

/// A stored value is valid for one hour at most (`MAX_VALIDITY_SECONDS`).
pub const MAX_VALIDITY_SECONDS: f64 = 3600.0;

/// Number of following distances that must be at least as long before a longer distance
/// counts as a new time grid instead of a gap (`GRID_CHANGE_DISTANCES`).
pub const GRID_CHANGE_DISTANCES: usize = 4;

/// `validity_seconds(stamps, record_stamps)`: how long each stored value is valid, at most
/// until the next one.
///
/// A longer distance to the next value counts if the following distances confirm it as the
/// new time grid. Any other longer distance is a gap, and the value keeps the validity
/// before. Both slices are ascending and unique, in seconds; `record_stamps` has all
/// records, also those without a value. Without a stamp the result is empty (the reference
/// raises `IndexError`; its callers never pass none).
#[must_use]
pub fn validity_seconds(stamps: &[f64], record_stamps: &[f64]) -> Vec<f64> {
    let Some(&first) = stamps.first() else {
        return Vec::new();
    };
    let distances: Vec<f64> = stamps.windows(2).map(|pair| pair[1] - pair[0]).collect();
    let shortest = |values: &[f64]| values.iter().copied().fold(f64::INFINITY, py_min);
    let head = &distances[..distances.len().min(GRID_CHANGE_DISTANCES)];
    let mut current = py_min(MAX_VALIDITY_SECONDS, shortest(head));
    if let Some(next) = record_stamps.get(record_stamps.partition_point(|&stamp| stamp <= first)) {
        current = py_min(current, next - first);
    }
    let mut validity = Vec::with_capacity(stamps.len());
    for (position, &distance) in distances.iter().enumerate() {
        let confirmed = distances
            .get(position..position + GRID_CHANGE_DISTANCES)
            .map_or(0.0, shortest);
        // The tolerance covers the float rounding of timestamps with a fraction of a second.
        if distance <= py_max(current, confirmed) + 1e-3 {
            current = distance;
        }
        validity.push(current);
    }
    validity.push(current);
    // `np.minimum(validity, MAX_VALIDITY_SECONDS)`
    for value in &mut validity {
        if *value > MAX_VALIDITY_SECONDS {
            *value = MAX_VALIDITY_SECONDS;
        }
    }
    validity
}

/// Requested slots and valid counts per series in one forecast window
/// (`ForecastCoverageWindow`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ForecastCoverageWindow {
    /// Slots of the window.
    pub requested_slots: i64,
    /// Valid slots of the PV forecast.
    pub pv: i64,
    /// Valid slots of the load forecast.
    pub load: i64,
    /// Valid slots of the import price.
    pub import_price: i64,
    /// Valid slots of the feed-in tariff.
    pub feed_in_tariff: i64,
}

/// Coverage of the control horizon and the requested forecast tail (`ForecastCoverage`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ForecastCoverage {
    /// The control horizon.
    pub control: ForecastCoverageWindow,
    /// The requested tail.
    pub tail: ForecastCoverageWindow,
}

/// The raw series of one prediction key as the store returns it
/// (`prediction.key_to_raw_series(key=..., dropna=False)`): the records in the order of
/// the store, each with its time as nanoseconds since the epoch (`pd.to_datetime(index,
/// utc=True).as_unit("ns").asi8`) and its value as a float (`pd.to_numeric(series,
/// errors="coerce")`: `None` and a text that is no number are NaN).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct RawSeries {
    /// `(time [ns since the epoch], value)` per record.
    pub records: Vec<(i64, f64)>,
}

/// The source of forecast series: the prediction container of the reference.
///
/// See [`raw_series`] for the live data container.
pub trait PredictionSource {
    /// `await prediction.update_data()`: update the providers (once per planning).
    ///
    /// # Errors
    ///
    /// The exception of an update.
    fn update_data(&mut self) -> Result<()>;

    /// `await prediction.key_to_raw_series(key=key, dropna=False)`; `None` where the
    /// reference raises `KeyError` (the key is unknown).
    ///
    /// # Errors
    ///
    /// Any other exception of the store.
    fn key_to_raw_series(&mut self, key: &str) -> Result<Option<RawSeries>>;
}

/// Integrates stored interval averages only across completely covered target slots.
///
/// Port of `forecast.py:bounded_forecast_array` with the times as Unix seconds
/// (`start_datetime.timestamp()`, `end_datetime.timestamp()`) and the interval as
/// `int(interval.total_seconds())`. `series` is `None` where the key is unknown.
///
/// The stored values are sorted by time and a repeated time keeps its last record
/// (`sort_index`, `duplicated(keep="last")`): pandas does not reorder a series whose
/// times already rise, and the store holds them rising; for unsorted times the port sorts
/// stably, where pandas uses numpy's quicksort.
///
/// # Errors
///
/// `ValueError("Forecast bounds must contain a positive whole number of slots.")`; the
/// same class for a grid of [`MAX_FORECAST_SLOTS`] slots or more.
pub fn bounded_forecast_array(
    series: Option<&RawSeries>,
    start: f64,
    end: f64,
    seconds: i64,
) -> Result<Vec<f64>> {
    let seconds_f = seconds as f64;
    if seconds <= 0 || end <= start || modulo(end - start, seconds_f).is_ok_and(|rest| rest != 0.0)
    {
        return Err(Error::value(
            "Forecast bounds must contain a positive whole number of slots.",
        ));
    }
    let count = (end - start) / seconds_f;
    if !count.is_finite() || count >= MAX_FORECAST_SLOTS as f64 {
        return Err(Error::value(format!(
            "A live forecast of {count} slots must have fewer than {MAX_FORECAST_SLOTS} slots."
        )));
    }
    let count = count as usize;
    let mut result = vec![f64::NAN; count];
    let Some(series) = series else {
        return Ok(result);
    };
    let mut records = series.records.clone();
    records.sort_by_key(|&(time, _)| time);
    // `duplicated(keep="last")`: of equal times the last record stays.
    let mut kept: Vec<(i64, f64)> = Vec::with_capacity(records.len());
    for record in records {
        match kept.last_mut() {
            Some(last) if last.0 == record.0 => *last = record,
            _ => kept.push(record),
        }
    }
    if !kept.iter().any(|&(_, value)| value.is_finite()) {
        return Ok(result);
    }
    let record_stamps: Vec<f64> = kept.iter().map(|&(time, _)| time as f64 / 1e9).collect();
    let (stamps, values): (Vec<f64>, Vec<f64>) = kept
        .iter()
        .zip(&record_stamps)
        .filter(|((_, value), _)| value.is_finite())
        .map(|(&(_, value), &stamp)| (stamp, value))
        .unzip();
    let validity = validity_seconds(&stamps, &record_stamps);
    for (slot, cell) in result.iter_mut().enumerate() {
        let left = start + (slot as f64) * seconds_f;
        let right = left + seconds_f;
        // `max(0, searchsorted(stamps, left, side="right") - 1)`.
        let mut position = stamps
            .partition_point(|&stamp| stamp <= left)
            .saturating_sub(1);
        let mut covered = 0.0;
        let mut weighted = 0.0;
        while position < stamps.len() && stamps[position] < right {
            let mut source_end = stamps[position] + validity[position];
            if position + 1 < stamps.len() {
                source_end = py_min(source_end, stamps[position + 1]);
            }
            let overlap = py_max(
                0.0,
                py_min(right, source_end) - py_max(left, stamps[position]),
            );
            if overlap != 0.0 {
                covered += overlap;
                weighted += (overlap / seconds_f) * values[position];
            }
            position += 1;
        }
        if (covered - seconds_f).abs() < 1e-6 {
            *cell = weighted;
        }
    }
    Ok(result)
}

/// Read raw interval averages from the first enabled provider for this key.
///
/// # Errors
/// A data error other than a missing key or a timestamp outside the ns range.
pub fn raw_series<C: ?Sized>(
    container: &mut eos_data::container::DataContainer<C>,
    inputs: &C,
    key: &str,
) -> Result<Option<RawSeries>> {
    from_series(container.key_to_raw_series(inputs, key, None, None, false))
}

/// Convert a prediction provider response, treating a missing key as absent.
///
/// # Errors
/// Provider failure or timestamp outside the ns range.
pub fn from_series(
    response: eos_data::Result<eos_data::series::Series>,
) -> Result<Option<RawSeries>> {
    let series = match response {
        Ok(series) => series,
        Err(e) if e.is_key_error() => return Ok(None),
        Err(e) => return Err(e.into()),
    };
    let values = series.values.to_numeric().as_floats();
    let records = series
        .index
        .into_iter()
        .zip(values)
        .map(|(us, value)| {
            us.checked_mul(1000)
                .map(|ns| (ns, value))
                .ok_or_else(|| Error::value("Timestamp outside nanosecond range."))
        })
        .collect::<Result<_>>()?;
    Ok(Some(RawSeries { records }))
}
