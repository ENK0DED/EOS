//! `core/databaseabc.py`: `DatabaseTimestamp`, the unbound sentinels, the search window
//! and the timestamp generator; and the instants the port computes with.
//!
//! A `DatabaseTimestamp` is the text `YYYYMMDDTHHMMSSZ` of a date-time in UTC, the
//! microseconds dropped. For the years 1 to 9999 the text sorts as the instant, so the port
//! keeps the whole UTC seconds ([`DbTimestamp`]) and writes the text where Python shows it.
//! Instants of date-times are microseconds since the epoch ([`instant_us`]).

use std::fmt;

use eos_time::datetime::{DateTime, DtClass, Naive};
use eos_time::datetimeutil::{Formatted, Input, to_datetime};
use eos_time::duration::Duration;
use eos_time::timedelta::Num;
use eos_time::tz::{self, TzArg};

use crate::error::{DataError, Result};

/// Days from 0001-01-01 (ordinal 1) to 1970-01-01.
const EPOCH_ORDINAL: i64 = 719_163;
const US_PER_SECOND: i64 = 1_000_000;

/// Python's `//` of two ints, the divisor positive.
#[must_use]
pub fn floor_div(a: i64, b: i64) -> i64 {
    let q = a / b;
    if (a % b != 0) && ((a < 0) != (b < 0)) {
        q - 1
    } else {
        q
    }
}

/// The instant of an aware date-time in microseconds since 1970-01-01 UTC.
///
/// # Errors
///
/// `ValueError("Timezone-aware datetime required")` for a naive date-time, the errors of
/// the zone conversion.
pub fn instant_us(dt: &DateTime) -> Result<i64> {
    if dt.tz.is_none() {
        return Err(DataError::value("Timezone-aware datetime required"));
    }
    let offset = dt
        .utcoffset()?
        .ok_or_else(|| DataError::value("Timezone-aware datetime required"))?;
    let n = dt.n;
    let seconds = (n.ordinal() - EPOCH_ORDINAL) * 86_400
        + i64::from(n.hour) * 3600
        + i64::from(n.minute) * 60
        + i64::from(n.second);
    let offset_us = i64::try_from(offset.total_microseconds())
        .map_err(|_| DataError::value("utcoffset out of range"))?;
    Ok(seconds * US_PER_SECOND + i64::from(n.microsecond) - offset_us)
}

/// The fields of an instant in UTC.
///
/// # Errors
///
/// `OverflowError` outside the years `datetime` holds.
fn utc_naive(us: i64) -> Result<Naive> {
    let seconds = floor_div(us, US_PER_SECOND);
    let micro = eos_numeric::py::modulo_int(us, US_PER_SECOND)
        .map_err(|e| DataError::value(e.to_string()))?;
    let mut n = eos_time::datetime::utc_from_timestamp(Num::Int(seconds))?;
    n.microsecond = u32::try_from(micro).unwrap_or(0);
    Ok(n)
}

/// A pendulum `DateTime` in UTC at an instant (`DatabaseTimestamp.to_datetime`,
/// `pd.Timestamp` of the series).
///
/// # Errors
///
/// `OverflowError` outside the years `datetime` holds.
pub fn datetime_utc(us: i64) -> Result<DateTime> {
    let n = utc_naive(us)?;
    if !(1..=9999).contains(&n.year) {
        return Err(DataError::new("OverflowError", "date value out of range"));
    }
    Ok(DateTime::new(n, 0, Some(tz::utc()), DtClass::Pendulum))
}

/// The date-time of an instant in a zone (`dt.in_timezone(zone)`).
///
/// # Errors
///
/// An unknown zone, `OverflowError` outside the years `datetime` holds.
pub fn datetime_in(us: i64, zone: &str) -> Result<DateTime> {
    Ok(datetime_utc(us)?.in_timezone(&TzArg::Name(zone.to_owned()))?)
}

/// `to_datetime(text)`: a date-time of a text, in the local zone of the process.
///
/// # Errors
///
/// What `to_datetime` raises for the text.
pub fn parse_datetime(text: &str) -> Result<DateTime> {
    parse_datetime_in(text, None)
}

/// `to_datetime(text, in_timezone=zone)`: a text without an offset is a local time of
/// `zone`, of the process if it is `None`.
///
/// # Errors
///
/// What `to_datetime` raises for the text.
pub fn parse_datetime_in(text: &str, zone: Option<&str>) -> Result<DateTime> {
    match to_datetime(
        &Input::Str(text.to_owned()),
        &Input::None,
        &zone.map_or(Input::None, |zone| Input::Str(zone.to_owned())),
        false,
        false,
    )? {
        Formatted::Value(dt) => Ok(dt),
        Formatted::Text(_) => Err(DataError::runtime("to_datetime returned text")),
    }
}

/// `to_datetime(dt)` of a date-time: a pendulum date-time of the same instant in the local
/// zone of the process (a pydantic `DateTime` stays as it is).
///
/// # Errors
///
/// What `to_datetime` raises.
pub fn to_local(dt: &DateTime) -> Result<DateTime> {
    match to_datetime(
        &Input::DateTime(dt.clone()),
        &Input::None,
        &Input::None,
        false,
        false,
    )? {
        Formatted::Value(dt) => Ok(dt),
        Formatted::Text(_) => Err(DataError::runtime("to_datetime returned text")),
    }
}

/// `to_datetime()`: now, in the local zone of the process.
///
/// # Errors
///
/// What `to_datetime` raises.
pub fn now() -> Result<DateTime> {
    match to_datetime(&Input::None, &Input::None, &Input::None, false, false)? {
        Formatted::Value(dt) => Ok(dt),
        Formatted::Text(_) => Err(DataError::runtime("to_datetime returned text")),
    }
}

/// `to_datetime(dt, as_string=True)`: the ISO 8601 text of a date-time in the local zone.
///
/// # Errors
///
/// What `to_datetime` raises.
pub fn iso_string(dt: &DateTime) -> Result<String> {
    match to_datetime(
        &Input::DateTime(dt.clone()),
        &Input::Bool(true),
        &Input::None,
        false,
        false,
    )? {
        Formatted::Text(text) => Ok(text),
        Formatted::Value(_) => Err(DataError::runtime("to_datetime returned a value")),
    }
}

/// A `DatabaseTimestamp`: whole UTC seconds since the epoch.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct DbTimestamp(pub i64);

impl DbTimestamp {
    /// `DatabaseTimestamp.from_datetime(dt)`.
    ///
    /// # Errors
    ///
    /// `ValueError("Timezone-aware datetime required")` for a naive date-time.
    pub fn from_datetime(dt: &DateTime) -> Result<Self> {
        Ok(Self(floor_div(instant_us(dt)?, US_PER_SECOND)))
    }

    /// The timestamp of an instant in microseconds.
    #[must_use]
    pub fn from_instant(us: i64) -> Self {
        Self(floor_div(us, US_PER_SECOND))
    }

    /// The instant in microseconds.
    #[must_use]
    pub fn instant(self) -> i64 {
        self.0.saturating_mul(US_PER_SECOND)
    }

    /// `DatabaseTimestamp.to_datetime()`: a pendulum `DateTime` in UTC.
    ///
    /// # Errors
    ///
    /// `OverflowError` outside the years `datetime` holds.
    pub fn to_datetime(self) -> Result<DateTime> {
        datetime_utc(self.instant())
    }

    /// `_db_timestamp_after`: the timestamp one second later.
    #[must_use]
    pub fn after(self) -> Self {
        Self(self.0.saturating_add(1))
    }
}

impl fmt::Display for DbTimestamp {
    /// The text of the reference, `YYYYMMDDTHHMMSSZ`.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match utc_naive(self.instant()) {
            Ok(n) => write!(
                f,
                "{:04}{:02}{:02}T{:02}{:02}{:02}Z",
                n.year, n.month, n.day, n.hour, n.minute, n.second
            ),
            Err(_) => write!(f, "{}s", self.0),
        }
    }
}

/// A boundary of a database range: a timestamp or one of the unbound sentinels
/// (`UNBOUND_START`, `UNBOUND_END`), which sort before and after every timestamp.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Bound {
    /// `UNBOUND_START`.
    Start,
    /// A timestamp.
    At(DbTimestamp),
    /// `UNBOUND_END`.
    End,
}

/// The time window of a nearest-record search (`DatabaseTimeWindowType`).
#[derive(Clone, Debug)]
pub enum TimeWindow {
    /// `None`: an exact match only.
    Exact,
    /// `UNBOUND_WINDOW`: the nearest record of all.
    Unbound,
    /// A `Duration`: the nearest record within the window of this total width.
    Width(Box<Duration>),
}

/// The total microseconds of a duration (`timedelta` part; pendulum's years and months
/// are counted in its days, as `timedelta` arithmetic does).
#[must_use]
pub fn duration_us(duration: &Duration) -> i64 {
    let us = duration.td.total_microseconds();
    i64::try_from(us).unwrap_or(if us < 0 { i64::MIN } else { i64::MAX })
}

/// `_search_window(center, width)` for a bounded window: `center -/+ width / 2`, as
/// timestamps.
///
/// # Errors
///
/// `ValueError("time_window must be non-negative")` for a negative width.
pub fn search_window(center: DbTimestamp, width: &Duration) -> Result<(DbTimestamp, DbTimestamp)> {
    if width.total_seconds() < 0.0 {
        return Err(DataError::value("time_window must be non-negative"));
    }
    // `duration / 2` of `timedelta`: microseconds rounded half to even.
    let half = half_even_div2(duration_us(width));
    let center_us = center.instant();
    Ok((
        DbTimestamp::from_instant(center_us.saturating_sub(half)),
        DbTimestamp::from_instant(center_us.saturating_add(half)),
    ))
}

/// `n / 2` of `timedelta` microseconds: the quotient rounded half to even.
#[must_use]
pub fn half_even_div2(n: i64) -> i64 {
    let q = floor_div(n, 2);
    let r = n - q * 2;
    if r == 1 && q % 2 != 0 { q + 1 } else { q }
}

/// `db_generate_timestamps(start, count, interval)`: `count` timestamps from `start`, each
/// `int(interval.total_seconds())` seconds after the one before.
///
/// # Errors
///
/// `ValueError("values_count must be non-negative")`.
pub fn generate_timestamps(
    start: DbTimestamp,
    count: i64,
    interval_seconds: f64,
) -> Result<impl Iterator<Item = DbTimestamp>> {
    if count < 0 {
        return Err(DataError::value("values_count must be non-negative"));
    }
    let step = int_of_seconds(interval_seconds)?;
    Ok((0..count).map(move |i| DbTimestamp(start.0.saturating_add(i.saturating_mul(step)))))
}

/// `int(x)` of a float number of seconds.
///
/// # Errors
///
/// `ValueError` for NaN, `OverflowError` for an infinity or a value beyond 64 bits.
pub fn int_of_seconds(x: f64) -> Result<i64> {
    if x.is_nan() {
        return Err(DataError::value("cannot convert float NaN to integer"));
    }
    if x.is_infinite() {
        return Err(DataError::new(
            "OverflowError",
            "cannot convert float infinity to integer",
        ));
    }
    let t = x.trunc();
    if !(-9.223_372_036_854_776e18..9.223_372_036_854_776e18).contains(&t) {
        return Err(DataError::not_supported(
            "an interval beyond 64 bits of seconds",
        ));
    }
    #[allow(clippy::cast_possible_truncation)]
    Ok(t as i64)
}
