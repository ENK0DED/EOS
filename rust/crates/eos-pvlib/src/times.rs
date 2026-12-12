//! The time stamps of a pandas `DatetimeIndex` in UTC, and what pandas and pvlib compute
//! from them.
//!
//! pandas holds a time stamp as a whole number of ticks since 1970 UTC in the unit of the
//! dtype of the index: `datetime64[us, UTC]` for an index that pandas 3 builds from
//! strings or `datetime` objects (the weather frames of the reference), `datetime64[ns,
//! UTC]` for one built from nanoseconds. The reference takes calendar values (day of the
//! year, month, leap year) and shifted times from that whole number; only pvlib's solar
//! position turns it into float seconds, with an arithmetic that depends on the unit
//! ([`DatetimeIndex::unixtime`]).
//!
//! This crate takes a time stamp as whole nanoseconds since 1970 UTC together with the
//! unit of its index. An index of another unit than nanoseconds can hold times that
//! nanoseconds in 64 bits cannot (before 1677 or after 2262); those are not supported.

use eos_numeric::py;

/// Nanoseconds of a day.
const DAY: i64 = 86_400_000_000_000;

/// The unit of a pandas `DatetimeIndex` or `Timedelta`, the `<unit>` of its dtype.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Unit {
    /// `s`.
    Second,
    /// `ms`.
    Millisecond,
    /// `us`, the unit of an index pandas 3 builds from strings or `datetime` objects.
    Microsecond,
    /// `ns`.
    Nanosecond,
}

impl Unit {
    /// Returns the nanoseconds of one tick of the unit.
    #[must_use]
    pub fn nanoseconds(self) -> i64 {
        match self {
            Self::Second => 1_000_000_000,
            Self::Millisecond => 1_000_000,
            Self::Microsecond => 1_000,
            Self::Nanosecond => 1,
        }
    }

    /// Returns the name of the unit as pandas writes it in a dtype.
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Self::Second => "s",
            Self::Millisecond => "ms",
            Self::Microsecond => "us",
            Self::Nanosecond => "ns",
        }
    }

    /// Returns the finer of two units: the unit of the result of pandas arithmetic on
    /// time stamps and durations of the two units.
    #[must_use]
    pub fn finer(self, other: Self) -> Self {
        if other > self { other } else { self }
    }
}

/// A duration as pandas holds it, `pd.Timedelta`: whole nanoseconds in a unit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Timedelta {
    /// The duration in nanoseconds, a whole number of ticks of the unit.
    pub nanoseconds: i64,
    /// The unit pandas gives the duration.
    pub unit: Unit,
}

impl Timedelta {
    /// Returns `pd.Timedelta(minutes=minutes)` for whole minutes, which pandas 3 holds in
    /// microseconds.
    ///
    /// # Errors
    ///
    /// If the duration does not fit 64 bits of nanoseconds.
    pub fn minutes(minutes: i64) -> Result<Self, TimeError> {
        let nanoseconds = minutes
            .checked_mul(60_000_000_000)
            .ok_or(TimeError::OutOfRange)?;
        Ok(Self {
            nanoseconds,
            unit: Unit::Microsecond,
        })
    }

    /// Returns `pd.Timedelta(minutes=7.5)`: 450 seconds in microseconds.
    #[must_use]
    pub fn seven_and_a_half_minutes() -> Self {
        Self {
            nanoseconds: 450_000_000_000,
            unit: Unit::Microsecond,
        }
    }

    /// Returns `-self`.
    #[must_use]
    pub fn negated(self) -> Self {
        Self {
            nanoseconds: -self.nanoseconds,
            unit: self.unit,
        }
    }

    /// Returns `self / 2` of pandas: the ticks divided as floats and truncated, which for
    /// the even numbers of ticks of whole minutes is exact.
    #[must_use]
    pub fn halved(self) -> Self {
        let ticks = self.nanoseconds / self.unit.nanoseconds();
        Self {
            nanoseconds: ticks / 2 * self.unit.nanoseconds(),
            unit: self.unit,
        }
    }
}

/// Why a time stamp cannot be held. The reference has no such errors: they mark inputs
/// that pandas holds and this crate does not.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TimeError {
    /// A time stamp is not a whole number of ticks of the unit of its index.
    NotWhole {
        /// Position in the index.
        position: usize,
        /// The unit of the index.
        unit: Unit,
    },
    /// A time stamp is `NaT` (`i64::MIN`), which the computations of pvlib do not take.
    NotATime {
        /// Position in the index.
        position: usize,
    },
    /// A time stamp or a shifted one is outside the nanoseconds that 64 bits hold.
    OutOfRange,
}

impl std::fmt::Display for TimeError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NotWhole { position, unit } => write!(
                formatter,
                "time stamp {position} is not a whole number of ticks of the unit {}",
                unit.name()
            ),
            Self::NotATime { position } => {
                write!(
                    formatter,
                    "time stamp {position} is NaT, which is not supported"
                )
            }
            Self::OutOfRange => formatter.write_str(
                "a time stamp is outside the nanoseconds since 1970 that 64 bits hold, which \
                 is not supported",
            ),
        }
    }
}

impl std::error::Error for TimeError {}

/// A `pd.DatetimeIndex` in UTC: time stamps as whole nanoseconds since 1970 and the unit
/// of the index.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DatetimeIndex {
    nanoseconds: Vec<i64>,
    unit: Unit,
}

impl DatetimeIndex {
    /// Returns an index of time stamps in nanoseconds since 1970 UTC, with the unit of the
    /// dtype of the pandas index.
    ///
    /// # Errors
    ///
    /// If a time stamp is `NaT` or not a whole number of ticks of the unit.
    pub fn new(nanoseconds: Vec<i64>, unit: Unit) -> Result<Self, TimeError> {
        for (position, &time) in nanoseconds.iter().enumerate() {
            if time == i64::MIN {
                return Err(TimeError::NotATime { position });
            }
            if time % unit.nanoseconds() != 0 {
                return Err(TimeError::NotWhole { position, unit });
            }
        }
        Ok(Self { nanoseconds, unit })
    }

    /// Returns an index of the unit `s` from whole seconds since 1970 UTC.
    ///
    /// # Errors
    ///
    /// If a time does not fit 64 bits of nanoseconds.
    pub fn from_seconds(seconds: &[i64]) -> Result<Self, TimeError> {
        let nanoseconds = seconds
            .iter()
            .map(|&second| {
                second
                    .checked_mul(Unit::Second.nanoseconds())
                    .ok_or(TimeError::OutOfRange)
            })
            .collect::<Result<Vec<i64>, TimeError>>()?;
        Self::new(nanoseconds, Unit::Second)
    }

    /// Returns the time stamps in nanoseconds since 1970 UTC.
    #[must_use]
    pub fn nanoseconds(&self) -> &[i64] {
        &self.nanoseconds
    }

    /// Returns the unit of the index.
    #[must_use]
    pub fn unit(&self) -> Unit {
        self.unit
    }

    /// Returns the number of time stamps.
    #[must_use]
    pub fn len(&self) -> usize {
        self.nanoseconds.len()
    }

    /// Returns whether the index holds no time stamp.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.nanoseconds.is_empty()
    }

    /// Returns `index + delta`: every time stamp shifted by whole ticks, in the finer of
    /// the two units.
    ///
    /// # Errors
    ///
    /// If a shifted time does not fit 64 bits of nanoseconds.
    pub fn shifted(&self, delta: Timedelta) -> Result<Self, TimeError> {
        let nanoseconds = self
            .nanoseconds
            .iter()
            .map(|&time| {
                time.checked_add(delta.nanoseconds)
                    .filter(|&shifted| shifted != i64::MIN)
                    .ok_or(TimeError::OutOfRange)
            })
            .collect::<Result<Vec<i64>, TimeError>>()?;
        Ok(Self {
            nanoseconds,
            unit: self.unit.finer(delta.unit),
        })
    }

    /// Returns `pvlib/solarposition.py:_datetime_to_unixtime`: the time stamps as float
    /// seconds since 1970, `np.array((index - epoch) / pd.Timedelta("1s"))`.
    ///
    /// The epoch and the second are microseconds in pandas 3, so the difference has the
    /// finer of microseconds and the unit of the index, and numpy divides the two numbers
    /// of ticks as floats: `ns as f64 / 1e9` for an index of nanoseconds, `us as f64 /
    /// 1e6` for one of seconds, milliseconds or microseconds. The two differ in the last
    /// bit for about one time in four with a fraction of a second.
    #[must_use]
    pub fn unixtime(&self) -> Vec<f64> {
        self.nanoseconds
            .iter()
            .map(|&time| unixtime(time, self.unit))
            .collect()
    }
}

/// Returns the float seconds since 1970 of [`DatetimeIndex::unixtime`] for one time stamp
/// in nanoseconds of an index of the unit `unit`.
#[must_use]
pub fn unixtime(nanoseconds: i64, unit: Unit) -> f64 {
    #[expect(
        clippy::cast_precision_loss,
        reason = "numpy converts the ticks to float the same way"
    )]
    match unit {
        Unit::Nanosecond => nanoseconds as f64 / 1e9,
        Unit::Second | Unit::Millisecond | Unit::Microsecond => (nanoseconds / 1_000) as f64 / 1e6,
    }
}

/// The calendar date of a time stamp in UTC, in the proleptic Gregorian calendar, as the
/// attributes `year`, `month`, `day` and `dayofyear` of a pandas index read it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Civil {
    /// The year.
    pub year: i64,
    /// The month, 1 to 12.
    pub month: i64,
    /// The day of the month, from 1.
    pub day: i64,
    /// The day of the year, 1 to 366.
    pub day_of_year: i64,
}

/// Returns whether a year of the Gregorian calendar is a leap year.
#[must_use]
pub fn is_leap(year: i64) -> bool {
    (year % 4 == 0 && year % 100 != 0) || year % 400 == 0
}

/// Returns the calendar date in UTC of a time stamp in nanoseconds since 1970 UTC.
#[must_use]
pub fn civil(nanoseconds: i64) -> Civil {
    // The day of the time stamp: whole days since 1970, rounded down.
    let days = py::floor_div_int(nanoseconds, DAY).expect("a day is not zero nanoseconds");
    // Days from civil, after Howard Hinnant: eras of 400 years that start on March 1st.
    let shifted = days + 719_468;
    let era = py::floor_div_int(shifted, 146_097).expect("an era is not zero days");
    let day_of_era = shifted - era * 146_097;
    let year_of_era =
        (day_of_era - day_of_era / 1460 + day_of_era / 36524 - day_of_era / 146_096) / 365;
    let day_of_march_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let shifted_month = (5 * day_of_march_year + 2) / 153;
    let day = day_of_march_year - (153 * shifted_month + 2) / 5 + 1;
    let month = if shifted_month < 10 {
        shifted_month + 3
    } else {
        shifted_month - 9
    };
    let year = year_of_era + era * 400 + i64::from(month <= 2);
    let before = [0, 31, 59, 90, 120, 151, 181, 212, 243, 273, 304, 334];
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "a month is 1 to 12"
    )]
    let day_of_year = before[(month - 1) as usize] + day + i64::from(month > 2 && is_leap(year));
    Civil {
        year,
        month,
        day,
        day_of_year,
    }
}

/// Returns the day of the year (1 to 366) in UTC of a time stamp in nanoseconds since
/// 1970 UTC: `pvlib/tools.py:_pandas_to_doy`, the `dayofyear` of the index in UTC.
#[must_use]
pub fn day_of_year(nanoseconds: i64) -> i64 {
    civil(nanoseconds).day_of_year
}

/// Returns whether the year in UTC of a time stamp in nanoseconds since 1970 UTC is a leap
/// year: the `is_leap_year` of the index in UTC.
#[must_use]
pub fn is_leap_year(nanoseconds: i64) -> bool {
    is_leap(civil(nanoseconds).year)
}
