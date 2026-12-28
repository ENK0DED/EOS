//! What every provider of this crate reads besides its own settings, and the helpers of
//! the Python lines they share.
//!
//! - [`Horizon`]: `self.ems_start_datetime`, `config.prediction.hours` and
//!   `config.general.timezone`, with [`Horizon::end_datetime`], the computed field
//!   `end_datetime` of `PredictionStartEndKeepMixin` (`prediction/predictionabc.py`);
//! - [`PriceSeries`]: the `pd.Series(dtype=float)` the providers fill with
//!   `series.loc[(timestamp,)] = value`;
//! - [`get_with_retries`]: the three attempts of `_request_forecast` with
//!   `time.sleep(2 * attempt)` between them;
//! - conversions of the errors of the crates below into [`DataError`].

use std::collections::HashMap;

use eos_data::DataError;
use eos_data::foreign::unread;
use eos_data::series::{Column, Series};
use eos_data::timestamp::{datetime_in, datetime_utc, instant_us, to_local};
use eos_requests::{Arguments, Response, Transport};
use eos_time::datetime::DateTime;
use eos_time::datetimeutil::{Formatted, Input, to_datetime, to_duration};
use eos_time::duration::Duration;

/// The result of this crate: the exception of the reference as class and message.
pub type Result<T> = std::result::Result<T, DataError>;

/// Microseconds per second.
pub const US_PER_SECOND: i64 = 1_000_000;

/// The sleep of the retries (`time.sleep(seconds)`): the real one waits, a test notes it.
pub type Sleep<'a> = &'a dyn Fn(i64);

/// `std::thread::sleep` of whole seconds, the `time.sleep` of the reference.
pub fn real_sleep(seconds: i64) {
    if let Ok(seconds) = u64::try_from(seconds) {
        std::thread::sleep(std::time::Duration::from_secs(seconds));
    }
}

/// The start and the horizon of the energy management, as a provider reads them.
#[derive(Clone, Debug)]
pub struct Horizon {
    /// `self.ems_start_datetime` (`get_ems().start_datetime`).
    pub ems_start: Option<DateTime>,
    /// `config.prediction.hours` (`Optional[int]`, `ge=0`).
    pub hours: Option<i64>,
    /// `config.general.timezone`.
    pub timezone: Option<String>,
}

impl Horizon {
    /// `self.end_datetime` of `PredictionStartEndKeepMixin`: the start plus `hours`, by
    /// as many hours corrected as the UTC offset changed in between; `None` without a
    /// start or with `hours` 0 or `None`.
    ///
    /// # Errors
    ///
    /// The errors of the date arithmetic.
    // WAITING (eos-prediction): the computed field of `predictionabc.py`.
    pub fn end_datetime(&self) -> Result<Option<DateTime>> {
        let (Some(start), Some(hours)) = (&self.ems_start, self.hours) else {
            return Ok(None);
        };
        if hours == 0 {
            return Ok(None);
        }
        let end = start.plus_duration(&duration_text(&format!("{hours} hours"))?)?;
        let dst_change = offset_hours(&end)? - offset_hours(start)?;
        #[allow(clippy::cast_possible_truncation)]
        let correction = dst_change.abs().trunc() as i64;
        Ok(Some(if dst_change < 0.0 {
            end.plus_duration(&duration_text(&format!("{correction} hours"))?)?
        } else if dst_change > 0.0 {
            end.minus_duration(&duration_text(&format!("{correction} hours"))?)?
        } else {
            end
        }))
    }

    /// `config.general.timezone` as the `in_timezone` argument of `to_datetime`.
    #[must_use]
    pub fn zone_input(&self) -> Input {
        self.timezone.clone().map_or(Input::None, Input::Str)
    }
}

/// `dt.offset_hours` of pendulum: the UTC offset in hours.
fn offset_hours(dt: &DateTime) -> Result<f64> {
    #[allow(clippy::cast_precision_loss)]
    Ok(dt.offset()?.unwrap_or(0) as f64 / 3600.0)
}

/// `to_duration(text)`.
///
/// # Errors
///
/// What `to_duration` raises.
pub fn duration_text(text: &str) -> Result<Duration> {
    match to_duration(&Input::Str(text.to_owned()), &Input::None)? {
        Formatted::Value(d) => Ok(d),
        Formatted::Text(_) => Err(DataError::runtime("to_duration returned text")),
    }
}

/// `to_duration(seconds)` of an int.
///
/// # Errors
///
/// What `to_duration` raises.
pub fn duration_seconds(seconds: i64) -> Result<Duration> {
    match to_duration(&Input::Int(seconds), &Input::None)? {
        Formatted::Value(d) => Ok(d),
        Formatted::Text(_) => Err(DataError::runtime("to_duration returned text")),
    }
}

/// `to_datetime(input, in_timezone=zone)`.
///
/// # Errors
///
/// What `to_datetime` raises.
pub fn datetime_of(input: &Input, zone: &Input) -> Result<DateTime> {
    match to_datetime(input, &Input::None, zone, false, false)? {
        Formatted::Value(dt) => Ok(dt),
        Formatted::Text(_) => Err(DataError::runtime("to_datetime returned text")),
    }
}

/// `to_datetime(text, in_timezone=zone)` of the time stamp `key` in an answer.
///
/// # Errors
///
/// What `to_datetime` raises, without the text.
pub fn stamp(text: &str, key: &str, zone: &Input) -> Result<DateTime> {
    datetime_of(&Input::Str(text.to_owned()), zone)
        .map_err(|e| unread(format_args!("`{key}`"), &text.into(), e))
}

/// `to_datetime(dt, as_string="YYYY-MM-DD")`; `None` is now.
///
/// # Errors
///
/// What `to_datetime` raises.
pub fn date_text(dt: Option<&DateTime>) -> Result<String> {
    let input = dt.map_or(Input::None, |dt| Input::DateTime(dt.clone()));
    match to_datetime(
        &input,
        &Input::Str("YYYY-MM-DD".to_owned()),
        &Input::None,
        false,
        false,
    )? {
        Formatted::Text(text) => Ok(text),
        Formatted::Value(_) => Err(DataError::runtime("to_datetime returned a value")),
    }
}

/// `to_datetime(in_timezone=zone)`: now, the `update_datetime` of a request.
///
/// # Errors
///
/// What `to_datetime` raises.
pub fn now_in(zone: &Input) -> Result<DateTime> {
    datetime_of(&Input::None, zone)
}

/// A `pd.Series(dtype=float)` filled by `series.loc[(timestamp,)] = value`: a timestamp
/// already in the index (the same instant) keeps its place and takes the new value, a new
/// one is appended. The instants are microseconds since the epoch, UTC; `dates` keeps the
/// date-time of each entry as the provider made it (its zone).
#[derive(Clone, Debug, Default)]
pub struct PriceSeries {
    /// The date-time of each entry, in the order of the index.
    pub dates: Vec<DateTime>,
    /// The instant of each entry.
    pub index: Vec<i64>,
    /// The values.
    pub values: Vec<f64>,
    positions: HashMap<i64, usize>,
}

impl PriceSeries {
    /// `series.loc[(dt,)] = value`.
    ///
    /// # Errors
    ///
    /// `ValueError` for a naive date-time.
    pub fn set(&mut self, dt: DateTime, value: f64) -> Result<()> {
        let us = instant_us(&dt)?;
        if let Some(&position) = self.positions.get(&us) {
            if let Some(slot) = self.values.get_mut(position) {
                *slot = value;
            }
            return Ok(());
        }
        self.positions.insert(us, self.index.len());
        self.dates.push(dt);
        self.index.push(us);
        self.values.push(value);
        Ok(())
    }

    /// `series.empty`.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.index.is_empty()
    }

    /// `len(series)`.
    #[must_use]
    pub fn len(&self) -> usize {
        self.index.len()
    }

    /// `series.index.max()` as an instant.
    #[must_use]
    pub fn max_instant(&self) -> Option<i64> {
        self.index.iter().copied().max()
    }

    /// `series.index.min()` as an instant.
    #[must_use]
    pub fn min_instant(&self) -> Option<i64> {
        self.index.iter().copied().min()
    }

    /// The date-time of the entry with the latest instant (`series.index.max()`), the
    /// first such entry.
    #[must_use]
    pub fn max_date(&self) -> Option<&DateTime> {
        let max = self.max_instant()?;
        let position = self.index.iter().position(|&us| us == max)?;
        self.dates.get(position)
    }

    /// The date-time of the entry with the earliest instant (`series.index.min()`).
    #[must_use]
    pub fn min_date(&self) -> Option<&DateTime> {
        let min = self.min_instant()?;
        let position = self.index.iter().position(|&us| us == min)?;
        self.dates.get(position)
    }

    /// The series of `eos-data` for `key_from_series`.
    #[must_use]
    pub fn to_series(&self, name: Option<&str>) -> Series {
        Series::new(
            name.map(str::to_owned),
            self.index.clone(),
            Column::Float(self.values.clone()),
        )
    }
}

/// The date-time of an instant in `zone` (`to_datetime(stamp, in_timezone=zone)` of a
/// pandas time stamp), in the local zone without one.
///
/// # Errors
///
/// An unknown zone, a date outside the range of `datetime`.
pub fn datetime_at(us: i64, zone: Option<&str>) -> Result<DateTime> {
    match zone {
        Some(zone) => datetime_in(us, zone),
        None => to_local(&datetime_utc(us)?),
    }
}

/// The class of an exception of `requests` and what may be told of it.
#[must_use]
pub fn request_error(error: &eos_requests::Error) -> DataError {
    DataError::new(error.class().name(), error.told())
}

/// The three attempts of `_request_forecast`:
///
/// ```python
/// for attempt in range(1, max_attempts + 1):
///     try:
///         response = requests.get(url, ...)
///         response.raise_for_status()
///         return read(response)
///     except (requests.exceptions.Timeout, requests.exceptions.ConnectionError) as exc:
///         last_exc = exc
///         if attempt < max_attempts:
///             time.sleep(2 * attempt)
/// raise last_exc
/// ```
///
/// `failed` logs an attempt with its number and error. `read` gets the response after `raise_for_status`; its errors pass at once, as every
/// error of the request that is neither a `Timeout` nor a `ConnectionError`.
///
/// # Errors
///
/// The last `Timeout` or `ConnectionError`, or the first other error.
pub fn get_with_retries<T>(
    transport: &dyn Transport,
    url: &str,
    arguments: &Arguments,
    sleep: Sleep<'_>,
    failed: impl Fn(i64, &str),
    mut read: impl FnMut(&Response) -> Result<T>,
) -> Result<T> {
    const MAX_ATTEMPTS: i64 = 3;
    let mut last = DataError::runtime("no attempt");
    for attempt in 1..=MAX_ATTEMPTS {
        match eos_requests::get(transport, url, arguments) {
            Ok(response) => {
                response.raise_for_status().map_err(|e| request_error(&e))?;
                return read(&response);
            }
            Err(error) if error.is_instance("Timeout") || error.is_instance("ConnectionError") => {
                last = request_error(&error);
                failed(attempt, &last.message);
                if attempt < MAX_ATTEMPTS {
                    sleep(2 * attempt);
                }
            }
            Err(error) => return Err(request_error(&error)),
        }
    }
    Err(last)
}

/// Bound the JSON before either decoder builds a tree. Limit object widths separately
/// since dictionaries keep keys in insertion order. Syntax belongs to the decoder.
pub(crate) fn check_body(body: &[u8]) -> Result<()> {
    let excessive = || DataError::not_supported("oversized or deeply nested price response");
    if body.len() > 2 * 1024 * 1024 {
        return Err(excessive());
    }
    let mut nesting = Vec::new();
    let mut quoted = false;
    let mut escape = false;
    let mut length = 0;
    let mut commas = 0;
    let mut digits = 0;
    for &byte in body {
        if quoted {
            if byte != b'"' || escape {
                length += 1;
            }
            if length > 8192 {
                return Err(excessive());
            }
            if escape {
                escape = false;
            } else if byte == b'\\' {
                escape = true;
            } else if byte == b'"' {
                quoted = false;
            }
            continue;
        }
        if byte.is_ascii_digit() {
            digits += 1;
            if digits > 4300 {
                return Err(excessive());
            }
        } else {
            digits = 0;
        }
        match byte {
            b'"' => {
                quoted = true;
                length = 0;
            }
            b'[' | b'{' => {
                if nesting.len() >= 24 {
                    return Err(excessive());
                }
                nesting.push((byte, 1));
            }
            b']' | b'}' => {
                nesting.pop();
            }
            b',' => {
                commas += 1;
                if commas > 80_000 {
                    return Err(excessive());
                }
                if let Some((kind, size)) = nesting.last_mut() {
                    *size += 1;
                    let limit = if *kind == b'{' { 128 } else { 8192 };
                    if *size > limit {
                        return Err(excessive());
                    }
                }
            }
            _ => {}
        }
    }
    Ok(())
}
