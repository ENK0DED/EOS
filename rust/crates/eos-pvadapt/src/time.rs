//! The time stamps of the adaptive PV correction: instants, zones and the pandas
//! operations on tz-aware time stamps that the reference uses.
//!
//! An instant is an `i64` of microseconds since 1970 UTC ([`Us`]). The reference holds
//! tz-aware pandas time stamps; their precision here is the microsecond, the precision
//! of every time stamp that reaches the provider (`to_datetime`, `datetime`, the
//! milliseconds of its archive). A zone is a `zoneinfo.ZoneInfo` of the tz database
//! ([`Zone`]), which is what pandas 3 makes of a zone name.

use std::fmt;
use std::sync::Arc;

use eos_time::tzdb::{TzSource, lookup};
use eos_time::zoneinfo::ZoneData;

use crate::error::{Error, Result};

/// Microseconds since 1970-01-01 UTC.
pub type Us = i64;

/// Microseconds of a second.
pub const SECOND: Us = 1_000_000;
/// Microseconds of a minute.
pub const MINUTE: Us = 60 * SECOND;
/// Microseconds of an hour.
pub const HOUR: Us = 60 * MINUTE;
/// Microseconds of a day of 24 hours (`pd.Timedelta(days=1)`).
pub const DAY: Us = 24 * HOUR;
/// Microseconds of a quarter of an hour, the interval of the provider.
pub const QUARTER: Us = 15 * MINUTE;

/// The bounds of an instant the crate accepts: the years 1 to 9999, which `datetime`
/// holds. Arithmetic within these bounds cannot overflow an `i64`.
pub const MIN_US: Us = -62_135_596_800 * SECOND;
/// See [`MIN_US`].
pub const MAX_US: Us = 253_402_300_799 * SECOND;

/// A zone of the tz database, as pandas 3 holds a zone name (`zoneinfo.ZoneInfo`).
#[derive(Clone)]
pub struct Zone {
    key: String,
    data: Arc<ZoneData>,
}

impl fmt::Debug for Zone {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Zone({:?})", self.key)
    }
}

impl PartialEq for Zone {
    fn eq(&self, other: &Self) -> bool {
        self.key == other.key
    }
}

/// A local calendar date: year, month, day.
pub type Date = (i64, u32, u32);

impl Zone {
    /// `zoneinfo.ZoneInfo(key)`.
    ///
    /// # Errors
    ///
    /// The errors of `ZoneInfo` for a key that is no zone.
    pub fn new(key: &str) -> Result<Self> {
        let data = lookup(&TzSource::System, key)?;
        Ok(Self {
            key: key.to_owned(),
            data,
        })
    }

    /// `ZoneInfo("UTC")`.
    ///
    /// # Errors
    ///
    /// If the tz database has no `UTC` (never with the bundled data).
    pub fn utc() -> Result<Self> {
        Self::new("UTC")
    }

    /// The key of the zone.
    #[must_use]
    pub fn key(&self) -> &str {
        &self.key
    }

    /// The UTC offset in seconds at an instant.
    #[must_use]
    pub fn offset_seconds(&self, utc: Us) -> i64 {
        let seconds = floor_div(utc, SECOND);
        let (year, _, _) = civil_from_days(floor_div(seconds, 86_400));
        self.data.fromutc(seconds, year).0.utcoff
    }

    /// The local wall time of an instant, as microseconds of a naive time since 1970.
    #[must_use]
    pub fn wall(&self, utc: Us) -> Us {
        utc + self.offset_seconds(utc) * SECOND
    }

    /// `tz_localize(zone)` of a naive wall time with pandas' defaults
    /// (`ambiguous="raise"`, `nonexistent="raise"`).
    ///
    /// # Errors
    ///
    /// `AmbiguousTimeError` for a wall time that occurs twice, `NonExistentTimeError` for
    /// one that a change of the clock skips.
    pub fn localize(&self, wall: Us) -> Result<Us> {
        let seconds = floor_div(wall, SECOND);
        let (year, _, _) = civil_from_days(floor_div(seconds, 86_400));
        let mut found: Vec<Us> = Vec::with_capacity(2);
        for fold in [0_u8, 1] {
            let offset = self.data.find_ttinfo(seconds, fold, year).utcoff;
            let utc = wall - offset * SECOND;
            if self.wall(utc) == wall && !found.contains(&utc) {
                found.push(utc);
            }
        }
        match found.as_slice() {
            [utc] => Ok(*utc),
            [] => Err(Error {
                class: "NonExistentTimeError",
                message: naive_text(wall),
            }),
            _ => Err(Error {
                class: "AmbiguousTimeError",
                message: format!(
                    "Cannot infer dst time from {}, try using the 'ambiguous' argument",
                    naive_text(wall)
                ),
            }),
        }
    }

    /// `ts.tz_convert(zone).normalize()`: local midnight of the day of an instant.
    ///
    /// # Errors
    ///
    /// The errors of [`Zone::localize`] where local midnight is skipped or repeated.
    pub fn normalize(&self, utc: Us) -> Result<Us> {
        let wall = self.wall(utc);
        self.localize(floor_div(wall, DAY) * DAY)
    }

    /// `ts.tz_convert(zone) + pd.DateOffset(days=days)`: the same wall time `days` calendar
    /// days later (earlier for a negative count).
    ///
    /// # Errors
    ///
    /// The errors of [`Zone::localize`], and a typed error beyond the years 1 to 9999.
    pub fn add_days(&self, utc: Us, days: i64) -> Result<Us> {
        let shift = days
            .checked_mul(DAY)
            .ok_or_else(|| Error::port("date offset out of range"))?;
        let wall = self
            .wall(utc)
            .checked_add(shift)
            .filter(|wall| (MIN_US..=MAX_US).contains(wall))
            .ok_or_else(|| Error::port("date offset out of range"))?;
        self.localize(wall)
    }

    /// The local calendar date of an instant.
    #[must_use]
    pub fn date(&self, utc: Us) -> Date {
        civil_from_days(floor_div(self.wall(utc), DAY))
    }

    /// `str(ts.tz_convert(zone).date())`.
    #[must_use]
    pub fn date_text(&self, utc: Us) -> String {
        let (year, month, day) = self.date(utc);
        format!("{year:04}-{month:02}-{day:02}")
    }

    /// The local hour and minute of an instant.
    #[must_use]
    pub fn hour_minute(&self, utc: Us) -> (i64, i64) {
        let of_day = modulo(self.wall(utc), DAY);
        (of_day / HOUR, of_day % HOUR / MINUTE)
    }

    /// `ts.tz_convert(zone).isoformat()`.
    #[must_use]
    pub fn isoformat(&self, utc: Us) -> String {
        isoformat(utc, self.offset_seconds(utc))
    }
}

/// A tz-aware time stamp: an instant and the zone it is shown in (`pd.Timestamp` with a
/// `tz`), where the reference reads the zone of the time stamp (`cutoff.tz`,
/// `cutoff.date()`).
#[derive(Debug, Clone, PartialEq)]
pub struct Stamp {
    /// The instant.
    pub us: Us,
    /// The zone of the time stamp.
    pub zone: Zone,
}

impl Stamp {
    /// A time stamp.
    #[must_use]
    pub fn new(us: Us, zone: Zone) -> Self {
        Self { us, zone }
    }

    /// `ts.date()`: the calendar date in the zone of the time stamp.
    #[must_use]
    pub fn date(&self) -> Date {
        self.zone.date(self.us)
    }

    /// `ts.isoformat()`.
    #[must_use]
    pub fn isoformat(&self) -> String {
        self.zone.isoformat(self.us)
    }
}

/// `int(ts.timestamp() * 1000)`: the milliseconds the archive stores for a time stamp.
///
/// `Timestamp.timestamp()` is the float of the seconds (rounded to the microsecond,
/// which the quotient already is); the product is truncated toward zero.
#[must_use]
pub fn milliseconds(us: Us) -> i64 {
    #[allow(clippy::cast_precision_loss, clippy::cast_possible_truncation)]
    let ms = ((us as f64 / 1e6) * 1000.0).trunc() as i64;
    ms
}

/// `pd.Timestamp(ms, unit="ms", tz="UTC")`.
///
/// # Errors
///
/// A typed error for milliseconds beyond the years 1 to 9999.
pub fn from_milliseconds(ms: i64) -> Result<Us> {
    ms.checked_mul(1000)
        .filter(|us| (MIN_US..=MAX_US).contains(us))
        .ok_or_else(|| Error::port(format!("milliseconds out of range: {ms}")))
}

/// `Timedelta.total_seconds()` of a difference of instants.
#[must_use]
pub fn seconds(delta: Us) -> f64 {
    #[allow(clippy::cast_precision_loss)]
    let value = delta as f64 / 1e6;
    value
}

/// `ts.floor(step)` in UTC.
#[must_use]
pub fn floor(us: Us, step: Us) -> Us {
    floor_div(us, step) * step
}

/// The text of a naive wall time, as pandas writes it in its errors.
fn naive_text(wall: Us) -> String {
    let (year, month, day) = civil_from_days(floor_div(wall, DAY));
    let of_day = modulo(wall, DAY);
    format!(
        "{year:04}-{month:02}-{day:02} {:02}:{:02}:{:02}",
        of_day / HOUR,
        of_day % HOUR / MINUTE,
        of_day % MINUTE / SECOND
    )
}

/// `pd.Timestamp.isoformat()` of an instant with a UTC offset in seconds.
#[must_use]
pub fn isoformat(utc: Us, offset_seconds: i64) -> String {
    let wall = utc + offset_seconds * SECOND;
    let (year, month, day) = civil_from_days(floor_div(wall, DAY));
    let of_day = modulo(wall, DAY);
    let micros = of_day % SECOND;
    let mut text = format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}",
        of_day / HOUR,
        of_day % HOUR / MINUTE,
        of_day % MINUTE / SECOND
    );
    if micros != 0 {
        text.push_str(&format!(".{micros:06}"));
    }
    let sign = if offset_seconds < 0 { '-' } else { '+' };
    let magnitude = offset_seconds.abs();
    text.push_str(&format!(
        "{sign}{:02}:{:02}",
        magnitude / 3600,
        magnitude % 3600 / 60
    ));
    if magnitude % 60 != 0 {
        text.push_str(&format!(":{:02}", magnitude % 60));
    }
    text
}

/// `a // b` for a positive divisor.
#[must_use]
pub fn floor_div(a: i64, b: i64) -> i64 {
    let quotient = a / b;
    if a % b != 0 && a < 0 {
        quotient - 1
    } else {
        quotient
    }
}

/// `a % b` for a positive divisor.
#[must_use]
pub fn modulo(a: i64, b: i64) -> i64 {
    a - floor_div(a, b) * b
}

/// The calendar date of a count of days since 1970-01-01 (proleptic Gregorian).
#[must_use]
pub fn civil_from_days(days: i64) -> Date {
    // Howard Hinnant's `civil_from_days`.
    let z = days + 719_468;
    let era = floor_div(z, 146_097);
    let doe = modulo(z, 146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = if m <= 2 { y + 1 } else { y };
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let date = (year, m as u32, d as u32);
    date
}

/// Checks that an instant lies within the years 1 to 9999.
///
/// # Errors
///
/// A typed error otherwise.
pub fn check_range(us: Us) -> Result<Us> {
    if (MIN_US..=MAX_US).contains(&us) {
        Ok(us)
    } else {
        Err(Error::port(format!("time stamp out of range: {us}")))
    }
}

/// Open-Meteo's UTC interval ends and ISO receipts from the archive.
pub fn parse_instant(text: &str) -> Result<Us> {
    if !text.is_ascii() || text.len() > 40 {
        return Err(Error::value("Invalid PV timestamp"));
    }
    let stamp = match text.len() {
        16 => format!("{text}:00Z"),
        19 => format!("{text}Z"),
        _ => text.to_owned(),
    };
    let dt = eos_time::datetimeutil::parse_iso_instant(&stamp)?
        .ok_or_else(|| Error::value("Invalid PV timestamp"))?;
    check_range(eos_data::timestamp::instant_us(&dt)?)
}
