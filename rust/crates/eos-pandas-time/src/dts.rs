//! `npy_datetimestruct`: the broken-down fields of a datetime64 value and the conversions
//! to and from it (`np_datetime.c`, `np_datetime.pyx`).

use std::cmp::Ordering;

use crate::error::{PdError, PdResult};
use crate::unit::{NAT, Reso, floor_divmod};

/// `npy_datetimestruct`.
/// Ordered field by field, as `cmp_npy_datetimestruct` compares.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Dts {
    /// Year (proleptic Gregorian, any `int64`).
    pub year: i64,
    /// Month 1-12.
    pub month: i32,
    /// Day 1-31.
    pub day: i32,
    /// Hour 0-23.
    pub hour: i32,
    /// Minute 0-59.
    pub min: i32,
    /// Second 0-59.
    pub sec: i32,
    /// Microsecond 0-999999.
    pub us: i32,
    /// Picoseconds within the microsecond, 0-999999.
    pub ps: i32,
    /// Attoseconds within the picosecond, 0-999999.
    pub atto: i32,
}

/// `is_leapyear`.
pub fn is_leapyear(year: i64) -> bool {
    (year & 0x3) == 0 && ((year % 100) != 0 || (year % 400) == 0)
}

/// Days of a month of a year (`days_per_month_table`).
pub fn days_in_month(year: i64, month: i32) -> i32 {
    const DAYS: [i32; 12] = [31, 28, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31];
    let index = usize::try_from(month.clamp(1, 12) - 1).unwrap_or(0);
    if month == 2 && is_leapyear(year) {
        29
    } else {
        DAYS[index]
    }
}

/// The civil date of a day count since 1970-01-01 (`set_datetimestruct_days`).
pub fn days_to_ymd(days: i64) -> (i64, i32, i32) {
    // Howard Hinnant's civil_from_days, in i128 so that every i64 day count is exact.
    let z = i128::from(days) + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = y + i128::from(m <= 2);
    // Every day count of an int64 gives a year well inside i64 and month and day in range.
    (
        i64::try_from(year).unwrap_or(i64::MAX),
        i32::try_from(m).unwrap_or(1),
        i32::try_from(d).unwrap_or(1),
    )
}

/// Days since 1970-01-01 of a date (`get_datetimestruct_days`), `None` on overflow.
pub fn ymd_to_days(year: i64, month: i32, day: i32) -> Option<i64> {
    let y = year.checked_sub(i64::from(month <= 2))?;
    let era = if y >= 0 { y } else { y.checked_sub(399)? } / 400;
    let yoe = y - era * 400;
    let mp = i64::from(if month > 2 { month - 3 } else { month + 9 });
    let doy = (153 * mp + 2) / 5 + i64::from(day) - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era.checked_mul(146_097)?
        .checked_add(doe)?
        .checked_sub(719_468)
}

/// `get_datetimestruct_days`: the days since 1970-01-01, or the line of
/// `np_datetime.c` whose checked operation overflowed. The unchecked steps of the C code
/// wrap.
fn datetimestruct_days(year: i64, month: i32, day: i32) -> Result<i64, u32> {
    let y = year.wrapping_sub(i64::from(month <= 2));
    let era = if y >= 0 { y } else { y.wrapping_sub(399) } / 400;
    let yoe = y.wrapping_sub(era.wrapping_mul(400));
    let mp = i64::from(if month > 2 { month - 3 } else { month + 9 });
    let doy = (153 * mp + 2) / 5 + i64::from(day) - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era.checked_mul(146_097).ok_or(132_u32)?;
    let days = days.checked_add(doe).ok_or(133_u32)?;
    days.checked_sub(719_468).ok_or(134)
}

impl Dts {
    /// A struct of a date and time.
    pub fn new(year: i64, month: i32, day: i32, hour: i32, min: i32, sec: i32, us: i32) -> Dts {
        Dts {
            year,
            month,
            day,
            hour,
            min,
            sec,
            us,
            ps: 0,
            atto: 0,
        }
    }

    /// `pandas_datetime_to_datetimestruct(value, reso)`.
    pub fn from_value(value: i64, reso: Reso) -> Dts {
        let (days, mut rest) = floor_divmod(value, reso.per_day());
        let (year, month, day) = days_to_ymd(days);
        let pps = reso.per_second();
        let take = |rest: &mut i64, unit: i64| {
            let q = *rest / unit;
            *rest %= unit;
            // `rest` is non-negative and below a day, so every field fits.
            i32::try_from(q).unwrap_or(0)
        };
        let hour = take(&mut rest, 3600 * pps);
        let min = take(&mut rest, 60 * pps);
        let sec = take(&mut rest, pps);
        let (us, ps) = match reso {
            Reso::S => (0, 0),
            Reso::Ms => (i32::try_from(rest * 1000).unwrap_or(0), 0),
            Reso::Us => (i32::try_from(rest).unwrap_or(0), 0),
            Reso::Ns => (
                i32::try_from(rest / 1000).unwrap_or(0),
                i32::try_from(rest % 1000 * 1000).unwrap_or(0),
            ),
        };
        Dts {
            year,
            month,
            day,
            hour,
            min,
            sec,
            us,
            ps,
            atto: 0,
        }
    }

    /// `npy_datetimestruct_to_datetime(reso, dts)`.
    ///
    /// # Errors
    ///
    /// `OverflowError` when the value does not fit an `int64`.
    pub fn to_value(&self, reso: Reso) -> PdResult<i64> {
        let at = |line: u32| {
            move || {
                PdError::overflow(format!(
                    "Overflow occurred at ../pandas/_libs/src/vendored/numpy/datetime/np_datetime.c:{line}"
                ))
            }
        };
        let days =
            datetimestruct_days(self.year, self.month, self.day).map_err(|line| at(line)())?;
        let hours = days.checked_mul(24).ok_or_else(at(468))?;
        let hours = hours
            .checked_add(i64::from(self.hour))
            .ok_or_else(at(469))?;
        let minutes = hours.checked_mul(60).ok_or_else(at(476))?;
        let minutes = minutes
            .checked_add(i64::from(self.min))
            .ok_or_else(at(477))?;
        let seconds = minutes.checked_mul(60).ok_or_else(at(484))?;
        let seconds = seconds
            .checked_add(i64::from(self.sec))
            .ok_or_else(at(485))?;
        match reso {
            Reso::S => Ok(seconds),
            Reso::Ms => scale_with_underflow_check(seconds, 1000, i64::from(self.us / 1000))
                .ok_or_else(at(494)),
            Reso::Us => scale_with_underflow_check(seconds, 1_000_000, i64::from(self.us))
                .ok_or_else(at(501)),
            Reso::Ns => {
                let us = scale_with_underflow_check(seconds, 1_000_000, i64::from(self.us))
                    .ok_or_else(at(501))?;
                scale_with_underflow_check(us, 1000, i64::from(self.ps / 1000)).ok_or_else(at(511))
            }
        }
    }

    /// `dts_to_iso_string`: `{year}-{MM}-{DD} {hh}:{mm}:{ss}` (the year unpadded).
    pub fn iso_string(&self) -> String {
        format!(
            "{}-{:02}-{:02} {:02}:{:02}:{:02}",
            self.year, self.month, self.day, self.hour, self.min, self.sec
        )
    }

    /// `dts_to_iso_string_ns`: [`iso_string`](Self::iso_string) with the nanoseconds,
    /// trailing zeros removed.
    pub fn iso_string_ns(&self) -> String {
        let nanos = i64::from(self.us) * 1000 + i64::from(self.ps / 1000);
        if nanos == 0 {
            return self.iso_string();
        }
        let digits = format!("{nanos:09}");
        format!("{}.{}", self.iso_string(), digits.trim_end_matches('0'))
    }

    /// `check_dts_bounds(dts, reso)`.
    ///
    /// # Errors
    ///
    /// `OutOfBoundsDatetime("Out of bounds {attrname} timestamp: {iso}")`.
    pub fn check_bounds(&self, reso: Reso) -> PdResult<()> {
        let lower = Dts::from_value(NAT + 1, reso);
        let upper = Dts::from_value(i64::MAX, reso);
        if self.cmp(&lower) == Ordering::Less || self.cmp(&upper) == Ordering::Greater {
            return Err(PdError::oob_datetime(format!(
                "Out of bounds {} timestamp: {}",
                reso.attrname(),
                self.iso_string()
            )));
        }
        Ok(())
    }
}

/// `scale_time_with_underflow_check`: `time * scale + fraction` without overflowing below
/// the smallest value whose scaled form plus a fraction still fits.
fn scale_with_underflow_check(time: i64, scale: i64, fraction: i64) -> Option<i64> {
    let min_scalable = i64::MIN / scale;
    if time < min_scalable {
        let below = time - min_scalable;
        let scaled = scale * (time - below);
        let rest = scale.checked_mul(below)?.checked_add(fraction)?;
        return scaled.checked_add(rest);
    }
    time.checked_mul(scale)?.checked_add(fraction)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn days_round_trip_at_the_ends_of_int64() {
        for days in [
            i64::MIN / 86_400 - 1,
            -719_468,
            -1,
            0,
            59,
            10_957,
            i64::MAX / 86_400 + 1,
        ] {
            let (y, m, d) = days_to_ymd(days);
            assert_eq!(ymd_to_days(y, m, d), Some(days));
        }
    }

    #[test]
    fn bounds_of_the_resolutions() {
        assert_eq!(
            Dts::from_value(NAT + 1, Reso::Ns).iso_string_ns(),
            "1677-09-21 00:12:43.145224193"
        );
        assert_eq!(
            Dts::from_value(i64::MAX, Reso::Us).iso_string(),
            "294247-01-10 04:00:54"
        );
        assert_eq!(
            Dts::from_value(NAT + 1, Reso::S).iso_string(),
            "-292277022657-01-27 08:29:53"
        );
    }
}
