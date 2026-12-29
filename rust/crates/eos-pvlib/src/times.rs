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

/// A duration as pandas holds it, `pd.Timedelta`: whole nanoseconds in a unit, not NaT.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Timedelta {
    /// The duration in nanoseconds, a whole number of ticks of the unit, not `i64::MIN`.
    nanoseconds: i64,
    /// The unit pandas gives the duration.
    unit: Unit,
}

impl Timedelta {
    /// Returns a duration of whole nanoseconds in a unit.
    ///
    /// # Errors
    ///
    /// [`TimeError::InvalidDuration`] for `NaT` (`i64::MIN`), which pandas holds and this
    /// crate does not, and for nanoseconds that are not whole ticks of the unit.
    pub fn new(nanoseconds: i64, unit: Unit) -> Result<Self, TimeError> {
        if nanoseconds == i64::MIN || nanoseconds % unit.nanoseconds() != 0 {
            return Err(TimeError::InvalidDuration { nanoseconds, unit });
        }
        Ok(Self { nanoseconds, unit })
    }

    /// Returns the duration in nanoseconds.
    #[must_use]
    pub fn nanoseconds(self) -> i64 {
        self.nanoseconds
    }

    /// Returns the unit of the duration.
    #[must_use]
    pub fn unit(self) -> Unit {
        self.unit
    }

    /// Returns `pd.Timedelta(minutes=minutes)` for whole minutes, which pandas 3 holds in
    /// microseconds.
    ///
    /// # Errors
    ///
    /// [`TimeError::OutOfRange`] if the duration does not fit 64 bits of nanoseconds
    /// (more than 153722867 minutes either way), which pandas holds in microseconds.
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

    /// Returns `-self`, which cannot overflow: a duration is not `i64::MIN`.
    #[must_use]
    pub fn negated(self) -> Self {
        Self {
            nanoseconds: -self.nanoseconds,
            unit: self.unit,
        }
    }

    /// Returns `self / 2` of pandas: the ticks divided as integers, truncated toward zero
    /// (measured with pandas 3.1.2: 9007199254740995 ns / 2 is 4503599627370497 ns, and
    /// -9007199254740995 ns / 2 is -4503599627370497 ns, where floats would give
    /// 4503599627370498).
    #[must_use]
    pub fn halved(self) -> Self {
        let ticks = self.nanoseconds / self.unit.nanoseconds();
        Self {
            nanoseconds: ticks / 2 * self.unit.nanoseconds(),
            unit: self.unit,
        }
    }
}

/// Why a time stamp or a duration cannot be held or shifted. [`TimeError::Overflow`] is
/// the `OverflowError` of pandas; the other variants are refusals of the port that the
/// reference does not raise, for inputs that pandas holds and this crate does not.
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
    /// A time stamp of an index of another unit than nanoseconds, a shifted one, or a
    /// duration of [`Timedelta::minutes`] is outside the nanoseconds that 64 bits hold:
    /// `-(2**63 - 1)` to `2**63 - 1` ns since 1970 UTC, that is
    /// 1677-09-21T00:12:43.145224193Z to 2262-04-11T23:47:16.854775807Z, or for a duration
    /// -153722867 to 153722867 whole minutes. pandas holds these in its own ticks.
    OutOfRange,
    /// `pd.Timedelta` would be `NaT` or not whole ticks of its unit.
    InvalidDuration {
        /// The nanoseconds.
        nanoseconds: i64,
        /// The unit.
        unit: Unit,
    },
    /// The `OverflowError` of pandas for a shifted index of nanoseconds: the sum does not
    /// fit int64 or is `NaT` (`add_overflowsafe`).
    Overflow,
}

impl TimeError {
    /// Returns the name of the Python exception class, `None` where pandas raises none.
    #[must_use]
    pub fn kind(&self) -> Option<&'static str> {
        match self {
            Self::Overflow => Some("OverflowError"),
            Self::NotWhole { .. }
            | Self::NotATime { .. }
            | Self::OutOfRange
            | Self::InvalidDuration { .. } => None,
        }
    }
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
            Self::InvalidDuration { nanoseconds, unit } => write!(
                formatter,
                "a duration of {nanoseconds} ns in the unit {} is NaT or not whole ticks, \
                 which is not supported",
                unit.name()
            ),
            Self::Overflow => formatter.write_str("Overflow in int64 addition"),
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
    /// [`TimeError::OutOfRange`] if a time does not fit 64 bits of nanoseconds (more than
    /// 9223372036 seconds either way).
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
    /// [`TimeError::Overflow`], the `OverflowError` of pandas, where the result is in
    /// nanoseconds and a sum does not fit int64 or is `NaT`; [`TimeError::OutOfRange`]
    /// where a result of a coarser unit does not fit 64 bits of nanoseconds, which pandas
    /// holds in its own ticks.
    pub fn shifted(&self, delta: Timedelta) -> Result<Self, TimeError> {
        let unit = self.unit.finer(delta.unit);
        let error = if unit == Unit::Nanosecond {
            TimeError::Overflow
        } else {
            TimeError::OutOfRange
        };
        let nanoseconds = self
            .nanoseconds
            .iter()
            .map(|&time| {
                time.checked_add(delta.nanoseconds)
                    .filter(|&shifted| shifted != i64::MIN)
                    .ok_or_else(|| error.clone())
            })
            .collect::<Result<Vec<i64>, TimeError>>()?;
        Ok(Self { nanoseconds, unit })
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn durations_are_whole_ticks_and_not_nat() {
        assert!(Timedelta::new(i64::MIN, Unit::Nanosecond).is_err());
        assert!(Timedelta::new(1_500, Unit::Microsecond).is_err());
        assert_eq!(
            Timedelta::new(-i64::MAX, Unit::Nanosecond).map(Timedelta::negated),
            Timedelta::new(i64::MAX, Unit::Nanosecond)
        );
        // pandas 3.1.2 divides the ticks as integers, truncated toward zero.
        let halved = |nanoseconds, unit| {
            Timedelta::new(nanoseconds, unit).map(|delta| delta.halved().nanoseconds())
        };
        assert_eq!(
            halved(9_007_199_254_740_995, Unit::Nanosecond),
            Ok(4_503_599_627_370_497)
        );
        assert_eq!(
            halved(-9_007_199_254_740_995, Unit::Nanosecond),
            Ok(-4_503_599_627_370_497)
        );
        assert_eq!(halved(3_000, Unit::Microsecond), Ok(1_000));
        assert_eq!(halved(-3_000, Unit::Microsecond), Ok(-1_000));
    }

    #[test]
    fn shifts_raise_the_overflow_of_pandas_in_nanoseconds() {
        let shift = Timedelta::seven_and_a_half_minutes();
        let index = |time| DatetimeIndex::new(vec![time], Unit::Nanosecond).expect("a time");
        let last = i64::MAX - shift.nanoseconds();
        assert!(index(last).shifted(shift).is_ok());
        assert_eq!(index(last + 1).shifted(shift), Err(TimeError::Overflow));
        // A sum that is NaT overflows too.
        let first = i64::MIN + shift.nanoseconds();
        assert_eq!(
            index(first).shifted(shift.negated()),
            Err(TimeError::Overflow)
        );
        assert!(index(first + 1).shifted(shift.negated()).is_ok());
        // An index of microseconds that leaves the nanoseconds of 64 bits.
        let micro = DatetimeIndex::new(vec![last / 1_000 * 1_000 + 1_000], Unit::Microsecond)
            .expect("a time");
        assert_eq!(micro.shifted(shift), Err(TimeError::OutOfRange));
    }
}
