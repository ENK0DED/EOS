//! Instants, market days and the zone `Europe/Berlin` of the residual-load model.
//!
//! The reference works on pandas `DatetimeIndex`es in UTC and on `datetime.date`s of the
//! market (`elecpriceresidualloadcore.py`, `TZ_LOCAL = Timezone("Europe/Berlin")`). The
//! port holds an instant as nanoseconds since 1970-01-01 UTC ([`Ns`], pandas' `asi8`) and a
//! day as a proleptic Gregorian ordinal ([`Day`]). The zone comes from the `tzdata` that
//! eos-time bundles, the package the reference's `zoneinfo` reads.

use eos_data::timestamp::floor_div;
use std::fmt;
use std::sync::{Arc, OnceLock};

use eos_time::calendar::{day_of_year, ordinal_to_ymd, weekday, ymd_to_ordinal};
use eos_time::tzdb::{TzSource, lookup};
use eos_time::zoneinfo::ZoneData;

use crate::error::{Error, Result};

/// An instant: nanoseconds since 1970-01-01 UTC.
pub type Ns = i64;

/// Nanoseconds of a second.
pub const SECOND: Ns = 1_000_000_000;
/// Nanoseconds of an hour.
pub const HOUR: Ns = 3600 * SECOND;
/// Nanoseconds of a day of 24 hours.
pub const DAY: Ns = 24 * HOUR;

/// The ordinal of 1970-01-01.
const EPOCH_ORDINAL: i64 = 719_163;

/// A calendar day (`datetime.date`): its proleptic Gregorian ordinal, 0001-01-01 is 1.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Day(pub i64);

impl Day {
    /// The day of a year, month and day of the month.
    ///
    /// # Errors
    ///
    /// `ValueError` for a date that does not exist or lies outside the years 1 to 9999.
    pub fn from_ymd(year: i64, month: u32, day: u32) -> Result<Self> {
        if !(1..=9999).contains(&year) || !(1..=12).contains(&month) || day == 0 {
            return Err(Error::value(format!("invalid date {year}-{month}-{day}")));
        }
        let ordinal = ymd_to_ordinal(year, month, day);
        if ordinal_to_ymd(ordinal) != (year, month, day) {
            return Err(Error::value(format!("invalid date {year}-{month}-{day}")));
        }
        Ok(Self(ordinal))
    }

    /// The day of an ISO text `YYYY-MM-DD`.
    ///
    /// # Errors
    ///
    /// `ValueError` for any other text.
    pub fn parse(text: &str) -> Result<Self> {
        let bad = || Error::value(format!("not an ISO date: {text:?}"));
        let bytes = text.as_bytes();
        if bytes.len() != 10
            || bytes.get(4) != Some(&b'-')
            || bytes.get(7) != Some(&b'-')
            || !bytes
                .iter()
                .enumerate()
                .all(|(i, b)| i == 4 || i == 7 || b.is_ascii_digit())
        {
            return Err(bad());
        }
        let number = |range: std::ops::Range<usize>| -> Result<i64> {
            text.get(range)
                .and_then(|part| part.parse::<i64>().ok())
                .ok_or_else(bad)
        };
        let month = u32::try_from(number(5..7)?).map_err(|_| bad())?;
        let day = u32::try_from(number(8..10)?).map_err(|_| bad())?;
        Self::from_ymd(number(0..4)?, month, day).map_err(|_| bad())
    }

    /// Year, month and day of the month.
    #[must_use]
    pub fn ymd(self) -> (i64, u32, u32) {
        ordinal_to_ymd(self.0)
    }

    /// `date.weekday()`: Monday is 0.
    #[must_use]
    pub fn weekday(self) -> i64 {
        let (y, m, d) = self.ymd();
        i64::from(weekday(y, m, d))
    }

    /// `day_of_year`: January 1 is 1.
    #[must_use]
    pub fn day_of_year(self) -> i64 {
        let (y, m, d) = self.ymd();
        i64::from(day_of_year(y, m, d))
    }

    /// The day `days` later (earlier for a negative count).
    #[must_use]
    pub fn plus_days(self, days: i64) -> Self {
        Self(self.0.saturating_add(days))
    }

    /// `day.replace(day=1)`.
    #[must_use]
    pub fn first_of_month(self) -> Self {
        let (y, m, _) = self.ymd();
        Self(ymd_to_ordinal(y, m, 1))
    }

    /// `date.isoformat()`.
    #[must_use]
    pub fn iso(self) -> String {
        let (y, m, d) = self.ymd();
        format!("{y:04}-{m:02}-{d:02}")
    }

    /// `f"{day:%Y-%m}"`.
    #[must_use]
    pub fn year_month(self) -> String {
        let (y, m, _) = self.ymd();
        format!("{y:04}-{m:02}")
    }

    /// The days since 1970-01-01.
    #[must_use]
    pub fn epoch_days(self) -> i64 {
        self.0 - EPOCH_ORDINAL
    }

    /// The day of a count of days since 1970-01-01.
    #[must_use]
    pub fn from_epoch_days(days: i64) -> Self {
        Self(days.saturating_add(EPOCH_ORDINAL))
    }
}

impl fmt::Display for Day {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.iso())
    }
}

/// The zone `Europe/Berlin` of the bundled `tzdata`.
fn berlin() -> &'static Arc<ZoneData> {
    static ZONE: OnceLock<Arc<ZoneData>> = OnceLock::new();
    ZONE.get_or_init(|| {
        // The key is valid and bundled: a failure here is a broken build of eos-time.
        lookup(&TzSource::Bundled, "Europe/Berlin").unwrap_or_else(|error| {
            panic!("the bundled zone Europe/Berlin cannot be read: {error:?}")
        })
    })
}

/// The year of the UTC wall time of whole seconds since 1970.
fn utc_year(seconds: i64) -> i64 {
    ordinal_to_ymd(floor_div(seconds, 86_400) + EPOCH_ORDINAL).0
}

/// The offset of `Europe/Berlin` from UTC at an instant, in nanoseconds.
#[must_use]
pub fn berlin_offset(t: Ns) -> Ns {
    let seconds = floor_div(t, SECOND);
    let (info, _) = berlin().fromutc(seconds, utc_year(seconds));
    info.utcoff.saturating_mul(SECOND)
}

/// The wall time of `Europe/Berlin` at an instant, as nanoseconds since 1970-01-01 local.
#[must_use]
pub fn to_local(t: Ns) -> Ns {
    t.saturating_add(berlin_offset(t))
}

/// The local day of an instant (`tz_convert(TZ_LOCAL).date`).
#[must_use]
pub fn local_day(t: Ns) -> Day {
    Day::from_epoch_days(floor_div(to_local(t), DAY))
}

/// The local hour of an instant (`tz_convert(TZ_LOCAL).hour`).
#[must_use]
pub fn local_hour(t: Ns) -> i64 {
    floor_div(to_local(t), HOUR)
        .checked_rem_euclid(24)
        .unwrap_or_default()
}

/// The instant of a local wall time of `Europe/Berlin` that exists once (the first one
/// of a repeated wall time, `fold=0`).
#[must_use]
pub fn from_local(day: Day, hour: i64) -> Ns {
    let wall_seconds = day.epoch_days() * 86_400 + hour * 3600;
    let year = day.ymd().0;
    let info = berlin().find_ttinfo(wall_seconds, 0, year);
    (wall_seconds - info.utcoff).saturating_mul(SECOND)
}

/// The instant of whole seconds since 1970 as an ISO text in UTC with the offset
/// `+00:00` (`pd.Timestamp.isoformat()` of a UTC stamp of whole seconds).
#[must_use]
pub fn iso_utc(t: Ns) -> String {
    let days = floor_div(t, DAY);
    let rest = t.checked_rem_euclid(DAY).unwrap_or_default();
    let (y, m, d) = Day::from_epoch_days(days).ymd();
    let seconds = rest / SECOND;
    let nanos = rest % SECOND;
    let (hh, mm, ss) = (seconds / 3600, seconds % 3600 / 60, seconds % 60);
    let fraction = if nanos == 0 {
        String::new()
    } else if nanos % 1000 == 0 {
        format!(".{:06}", nanos / 1000)
    } else {
        format!(".{nanos:09}")
    };
    format!("{y:04}-{m:02}-{d:02}T{hh:02}:{mm:02}:{ss:02}{fraction}+00:00")
}
