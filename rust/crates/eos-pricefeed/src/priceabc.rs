//! `prediction/priceabc.py`: `PricePredictionProviderBase`, the base that the electricity
//! price providers and the feed-in tariff providers share.
//!
//! Ported: `_pause_requests`, `_requests_paused`, `_holds_other_market`,
//! `_drop_other_market`, `_market_updated` ([`SourceState`]), `_resolution_seconds`,
//! `_predict_median`, `_predict`, `_apply_fees` and `_store_gross_series`. `_cap_outliers` and `_predict_ets` are those of
//! `eos-holtwinters` (`eos_holtwinters::priceabc`). The identity hooks of a subclass
//! (`_fills_gaps`, `_raw_key`, `_gross_key`, `_fee_keys`, `_compute_gross`) are a [`PriceKeys`].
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
use std::collections::BTreeSet;

/// Microseconds per second.
pub const US_PER_SECOND: i64 = 1_000_000;

/// The most forecast slots, and the most slots of a grid the port builds (a leap year of
/// quarter-hours plus over six weeks of forecast and adjacent records). Python allocates
/// whatever the configuration or a provider answer
/// asks for; beyond this bound the port refuses with `NotSupported` instead.
pub const MAX_SLOTS: usize = 40_000;

/// `REQUEST_PAUSE`: the wait before the next request after a source did not answer.
pub const REQUEST_PAUSE_US: i64 = 15 * 60 * US_PER_SECOND;

/// `FEE_INTERVAL`: the grid the fees are applied on when the raw prices are coarser.
pub const FEE_INTERVAL_US: i64 = 15 * 60 * US_PER_SECOND;

/// The private attributes of `PricePredictionProviderBase`: the market (e.g. the bidding
/// zone) of the stored prices and of the last ones the provider requested itself, and the
/// pause after a source did not answer. Kept in memory only, as in the reference.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SourceState {
    /// `_held_market`.
    pub held_market: Option<String>,
    /// `_requested_market`.
    pub requested_market: Option<String>,
    /// `_request_paused_until`, in microseconds since 1970-01-01 UTC.
    pub paused_until_us: Option<i64>,
    /// `_zone_warning_logged` of the feed-in providers.
    pub zone_warned: bool,
}

impl SourceState {
    /// `_pause_requests(exc)`: only a source that did not answer pauses the requests.
    pub fn pause(&mut self, error: &DataError) {
        if matches!(
            error.class.as_str(),
            "Timeout"
                | "ReadTimeout"
                | "ConnectTimeout"
                | "ConnectionError"
                | "ProxyError"
                | "SSLError"
        ) {
            self.paused_until_us =
                Some(eos_time::context::now_us().saturating_add(REQUEST_PAUSE_US));
        }
    }

    /// `_requests_paused()`: until when, in microseconds since 1970-01-01 UTC, or `None`
    /// without a pause. `compare_datetimes` compares whole seconds.
    #[must_use]
    pub fn paused(&self) -> Option<i64> {
        let second = |us: i64| py::floor_div_int(us, US_PER_SECOND).ok();
        self.paused_until_us
            .filter(|until| second(eos_time::context::now_us()) < second(*until))
    }

    /// `_holds_other_market(market)`.
    #[must_use]
    pub fn holds_other(&self, market: &str) -> bool {
        self.held_market.as_deref().is_some_and(|m| m != market)
    }

    /// `_drop_other_market(market)`: deletes the prices of the previous market after a
    /// change of the settings and forgets the last published one. True asks for an update
    /// with `force_update`.
    ///
    /// # Errors
    ///
    /// The errors of the sequence.
    pub fn drop_other(
        &self,
        market: &str,
        sequence: &mut DataSequence,
        keys: &PriceKeys,
        highest: &mut Option<DateTime>,
    ) -> Result<bool> {
        if !self.holds_other(market) {
            return Ok(self
                .requested_market
                .as_deref()
                .is_some_and(|m| m != market));
        }
        eos_log::info!(
            "prediction.priceabc",
            "{}: market changed from {} to {market}, dropping the retained prices",
            sequence.db_namespace(),
            self.held_market.as_deref().unwrap_or("None")
        );
        for key in [keys.raw, keys.gross] {
            sequence.key_delete_by_datetime(key, None, None)?;
        }
        *highest = None;
        Ok(true)
    }

    /// `_market_updated(market, requested)`.
    pub fn updated(&mut self, market: &str, requested: bool) {
        self.held_market = Some(market.to_owned());
        if requested {
            self.requested_market = Some(market.to_owned());
        }
    }
}

/// The identity hooks of a subclass of `PricePredictionProviderBase`.
#[derive(Clone, Copy)]
pub struct PriceKeys {
    /// `_fills_gaps`: whether the gross series carries the last raw price across missing
    /// slots. If not, a slot without a published price has no gross price either.
    pub fills_gaps: bool,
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

/// `str()` of a date-time that may be `None`.
///
/// # Errors
///
/// What `str` raises for the date-time.
pub fn optional_str(dt: Option<&DateTime>) -> Result<String> {
    Ok(dt.map(DateTime::str).transpose()?.unwrap_or("None".into()))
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
/// the series is sorted already: then the later value wins). A series whose differences
/// are not all equal or longer than 15 minutes is expanded to a 15-minute grid from its
/// first instant through its last slot, each slot taking the value of the last instant at
/// or before it, or NaN if [`PriceKeys::fills_gaps`] is false and that instant is 15
/// minutes or more before the slot. The fees are read at the interval of the grid, each
/// valid until the next one, and combined with [`PriceKeys::compute_gross`].
///
/// # Errors
///
/// `ValueError` for fewer than two values if [`PriceKeys::fills_gaps`], the errors of the fee query, `NotSupported`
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
    if keys.fills_gaps && raw.len() < 2 {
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
    let mut cadence = Cadence::default();
    for &us in &index {
        cadence.push(us);
    }
    cadence.log(keys);
    let grid = cadence.grid(keys)?;
    let slots = (i128::from(grid.end) - i128::from(grid.first)) / i128::from(grid.step);
    if usize::try_from(slots).map_or(true, |s| s > MAX_SLOTS) {
        return Err(not_supported(format!(
            "a 15-minute grid of {slots} slots (the port builds at most {MAX_SLOTS})"
        )));
    }
    let mut held = Held::new(keys);
    let mut prices = index.iter().zip(&sorted_values).peekable();
    let mut stamps = Vec::new();
    let mut gross = Vec::new();
    let mut stamp = grid.first;
    while stamp < grid.end {
        while let Some((us, value)) = prices.next_if(|(us, _)| **us <= stamp) {
            held.set(*us, *value);
        }
        stamps.push(stamp);
        gross.push(held.at(stamp));
        let Some(next) = stamp.checked_add(grid.step) else {
            break;
        };
        stamp = next;
    }
    let mut reader = Fees::new(fees, keys, grid.first, grid.step)?;
    for (stamps, prices) in stamps
        .chunks(BATCH as usize)
        .zip(gross.chunks_mut(BATCH as usize))
    {
        reader.apply(stamps, prices)?;
    }
    Ok(Series::new(raw.name.clone(), stamps, Column::Float(gross)))
}

/// The price valid at the start of a slot, `reindex(method="ffill", tolerance=...)`.
struct Held {
    price: Option<(i64, f64)>,
    fills_gaps: bool,
}

impl Held {
    fn new(keys: &PriceKeys) -> Self {
        Self {
            price: None,
            fills_gaps: keys.fills_gaps,
        }
    }

    fn set(&mut self, us: i64, price: f64) {
        self.price = Some((us, price));
    }

    fn at(&self, stamp: i64) -> f64 {
        match self.price {
            Some((us, price))
                if self.fills_gaps
                    || stamp.saturating_sub(us) <= FEE_INTERVAL_US - US_PER_SECOND =>
            {
                price
            }
            _ => f64::NAN,
        }
    }
}

/// The spacings of a sorted series without repeated instants.
#[derive(Default)]
struct Cadence {
    first: Option<i64>,
    last: i64,
    shortest: Option<i64>,
    longest: i64,
    /// The last two spacings, the newest one first.
    recent: [Option<i64>; 2],
    /// The different spacings in the order they appear.
    spacings: Vec<i64>,
    seen: BTreeSet<i64>,
}

/// The slots `first, first + step, ...` before `end` that get a gross price.
struct Grid {
    first: i64,
    end: i64,
    step: i64,
}

impl Cadence {
    fn push(&mut self, us: i64) {
        if self.first.is_none() {
            self.first = Some(us);
        } else {
            let gap = us.saturating_sub(self.last);
            self.shortest = Some(self.shortest.map_or(gap, |s| s.min(gap)));
            self.longest = self.longest.max(gap);
            if self.recent[0] != Some(gap) && self.seen.insert(gap) {
                self.spacings.push(gap);
            }
            self.recent = [Some(gap), self.recent[0]];
        }
        self.last = us;
    }

    /// Warns that the prices have several spacings (or none, for a single price).
    fn log(&self, keys: &PriceKeys) {
        if self.first.is_some() && self.spacings.len() != 1 {
            eos_log::warning!(
                "prediction.priceabc",
                "raw_price_amt_wh has non uniform spacing {}; resampled to fixed 15-minutes grid {}",
                timedelta_array(&self.spacings),
                if keys.fills_gaps {
                    "with forward filling gaps"
                } else {
                    "keeping gaps"
                }
            );
        }
    }

    fn grid(&self, keys: &PriceKeys) -> Result<Grid> {
        let first = self
            .first
            .ok_or_else(|| DataError::value("raw_price_amt_wh must not be empty."))?;
        if let Some(step) = self.shortest
            && step == self.longest
            && step <= FEE_INTERVAL_US
        {
            return Ok(Grid {
                first,
                end: self.last.saturating_add(step),
                step,
            });
        }
        let last_slot = if keys.fills_gaps {
            // One of the last two spacings may span a missing slot.
            self.recent
                .iter()
                .flatten()
                .min()
                .map(|gap| (*gap).min(3600 * US_PER_SECOND))
                .ok_or_else(|| DataError::value("Neither `start` nor `end` can be NaT"))?
        } else {
            // The observed spacings may all span missing slots.
            FEE_INTERVAL_US
        };
        // The last slot of the grid starts before the end of the last price.
        let span = self.last.saturating_add(last_slot).saturating_sub(first);
        Ok(Grid {
            first,
            end: first.saturating_add(
                floor_div(span.saturating_sub(1), FEE_INTERVAL_US)
                    .saturating_add(1)
                    .saturating_mul(FEE_INTERVAL_US),
            ),
            step: FEE_INTERVAL_US,
        })
    }
}

/// `str()` of a pandas `TimedeltaArray` of whole seconds in `us` resolution, as
/// `format_object_summary` prints it in 80 columns: at most 100 values, else the first and
/// the last ten.
fn timedelta_array(spacings: &[i64]) -> String {
    const WIDTH: usize = 80;
    const DAY: i64 = 86_400;
    let seconds = |us: &i64| us / US_PER_SECOND;
    let days_only = spacings.iter().all(|us| seconds(us) % DAY == 0);
    let format = |us: &i64| {
        let (days, rest) = (seconds(us) / DAY, seconds(us) % DAY);
        if days_only {
            format!("'{days} days'")
        } else {
            let (h, m, s) = (rest / 3600, rest / 60 % 60, rest % 60);
            format!("'{days} days {h:02}:{m:02}:{s:02}'")
        }
    };
    let (head, tail) = if spacings.len() > 100 {
        spacings.split_at(spacings.len() - 10)
    } else {
        (&[][..], spacings)
    };
    let mut head: Vec<String> = head.iter().take(10).map(format).collect();
    let mut tail: Vec<String> = tail.iter().map(format).collect();
    let truncated = !head.is_empty();
    let one_line = |values: &[String]| values.join(", ").len() < WIDTH;
    if tail.len() > 1 && (truncated || !(one_line(&head) && one_line(&tail))) {
        let width = head.iter().chain(&tail).map(String::len).max().unwrap_or(0);
        for value in head.iter_mut().chain(&mut tail) {
            *value = format!("{value:>width$}");
        }
    }
    // Every line starts with a line feed and a space, which count for its width.
    let mut lines = vec![String::from("\n ")];
    let mut add = |value: &str, new_line: bool, width: usize| {
        if let Some(line) = lines.last_mut()
            && !new_line
            && line.trim_end().len() + value.trim_end().len() < width
        {
            line.push_str(value);
        } else {
            lines.push(format!("\n {value}"));
        }
    };
    for value in &head {
        add(&format!("{value}, "), false, WIDTH);
    }
    if truncated {
        add("...", true, WIDTH);
    }
    let count = tail.len();
    for (i, value) in tail.iter().enumerate() {
        let after_dots = truncated && i == 0;
        if i + 1 < count {
            add(&format!("{value}, "), after_dots, WIDTH);
        } else {
            add(value, after_dots, WIDTH - 2);
        }
    }
    let text: String = lines.iter().map(|line| line.trim_end()).collect();
    format!(
        "<TimedeltaArray>\n[{}]\nLength: {}, dtype: timedelta64[us]",
        text.get(2..).unwrap_or_default(),
        spacings.len()
    )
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
    let mut cadence = Cadence::default();
    let mut count = 0_usize;
    visit_prices(sequence, keys.raw, lower, upper, |t, _| {
        cadence.push(t);
        count += 1;
    })?;
    if keys.fills_gaps && count == 1 {
        return Err(DataError::value(
            "raw_price_amt_wh must have at least two entries to derive the interval.",
        ));
    }
    cadence.log(keys);
    let Grid { first, end, step } = cadence.grid(keys)?;
    // A sparse provider response must not synthesize decades of rows.
    // This restricts an individual gap, never the number of retained slots.
    if cadence.longest / step > MAX_SLOTS as i64 {
        return Err(not_supported("sparse published price series"));
    }
    let mut reader = Fees::new(fees, keys, first, step)?;
    let bound = |us| Bound::At(DbTimestamp(floor_div(us, US_PER_SECOND)));
    let mut cursor = first;
    let mut held = Held::new(keys);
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
                    values.push(held.at(stamp));
                    stamp += step;
                }
                held.set(t, price);
            },
        )?;
        while stamp < until {
            index.push(stamp);
            values.push(held.at(stamp));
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
        fills_gaps: true,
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
        // A price without a value is a published gap, not a missing record.
        let gross = floats(&gross);
        assert_eq!((gross[0], gross[3]), (-0.1, 0.2));
        assert!(gross[1].is_nan() && gross[2].is_nan());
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
            // Four hours of quarters, the last price included for its whole hour.
            assert_eq!(actual.len(), 16);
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
    fn a_distant_fee_is_valid_without_expanding_the_span_to_it() -> Result<()> {
        let mut fees = DataSequence::new(crate::elecpriceabc::record_class(), "Sparse");
        let hour = 3600 * US_PER_SECOND;
        let keys = PriceKeys {
            fees: &[crate::elecpriceabc::KEYS.raw],
            compute_gross: |price, fee| price + fee[0],
            ..KEYS
        };
        let raw = Series::new(None, vec![0, hour], Column::Float(vec![0.5, 0.25]));
        // The first fee also counts before its start, the one before the prices replaces it.
        for (at, fee, expected) in [(100_000, 1.0, [1.5, 1.25]), (-100_000, -1.0, [-0.5, -0.75])] {
            let fee = eos_pydantic::value::Value::Float(fee);
            fees.update_value(&datetime_utc(at * hour)?, vec![(keys.fees[0].into(), fee)])?;
            let gross = apply_fees(&raw, Some(&mut fees), &keys)?;
            let quarters: Vec<f64> = expected.iter().flat_map(|v| [*v; 4]).collect();
            assert_eq!(floats(&gross), quarters);
        }
        Ok(())
    }

    #[test]
    fn mixed_cadence_and_the_valid_fee_cross_batch_boundaries() -> Result<()> {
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
            vec![0, (BATCH + 10) * q],
            Column::Float(vec![0.0, 5.0]),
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
        // The last price is valid for one hour.
        assert_eq!(gross.len() as i64, last + 4);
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
            assert_eq!(v, base + if i < BATCH + 10 { 0.0 } else { 5.0 });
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
