//! The proleptic Gregorian calendar of Python's `datetime` (`_pydatetime.py`).

use crate::pyint::{divmod, floor_div, modulo};

/// Days before each month in a common year, index 1 to 12 (`_DAYS_BEFORE_MONTH`).
const DAYS_BEFORE_MONTH: [i64; 13] = [-1, 0, 31, 59, 90, 120, 151, 181, 212, 243, 273, 304, 334];
/// Days in each month of a common year, index 1 to 12.
const DAYS_IN_MONTH: [u32; 13] = [0, 31, 28, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31];

/// `datetime.MINYEAR`.
pub const MINYEAR: i64 = 1;
/// `datetime.MAXYEAR`.
pub const MAXYEAR: i64 = 9999;
/// `date.max.toordinal()`.
pub const MAXORDINAL: i64 = 3_652_059;
/// `date(1970, 1, 1).toordinal()`.
pub const EPOCH_ORDINAL: i64 = 719_163;

/// `calendar.isleap(year)`.
pub fn is_leap(year: i64) -> bool {
    year % 4 == 0 && (year % 100 != 0 || year % 400 == 0)
}

/// Number of days in the month (`calendar.monthrange(year, month)[1]`).
pub fn days_in_month(year: i64, month: u32) -> u32 {
    if month == 2 && is_leap(year) {
        29
    } else {
        DAYS_IN_MONTH[month as usize]
    }
}

/// Days before January 1 of `year` (`_days_before_year`).
pub fn days_before_year(year: i64) -> i64 {
    let y = year - 1;
    y * 365 + floor_div(y, 4) - floor_div(y, 100) + floor_div(y, 400)
}

/// Days in the year before the first day of `month` (`_days_before_month`).
pub fn days_before_month(year: i64, month: u32) -> i64 {
    DAYS_BEFORE_MONTH[month as usize] + i64::from(month > 2 && is_leap(year))
}

/// Proleptic Gregorian ordinal, January 1 of year 1 is 1 (`_ymd2ord`).
pub fn ymd_to_ordinal(year: i64, month: u32, day: u32) -> i64 {
    days_before_year(year) + days_before_month(year, month) + i64::from(day)
}

/// The date of an ordinal (`_ord2ymd`).
pub fn ordinal_to_ymd(ordinal: i64) -> (i64, u32, u32) {
    const DI400Y: i64 = 146_097;
    const DI100Y: i64 = 36_524;
    const DI4Y: i64 = 1_461;
    let mut n = ordinal - 1;
    let (n400, rest) = divmod(n, DI400Y);
    n = rest;
    let mut year = n400 * 400 + 1;
    let n100 = n / DI100Y;
    n %= DI100Y;
    let n4 = n / DI4Y;
    n %= DI4Y;
    let n1 = n / 365;
    n %= 365;
    year += n100 * 100 + n4 * 4 + n1;
    if n1 == 4 || n100 == 4 {
        return (year - 1, 12, 31);
    }
    let leap = n1 == 3 && (n4 != 24 || n100 == 3);
    let mut month = ((n + 50) >> 5) as u32;
    let mut preceding = DAYS_BEFORE_MONTH[month as usize] + i64::from(month > 2 && leap);
    if preceding > n {
        month -= 1;
        preceding -= i64::from(DAYS_IN_MONTH[month as usize]) + i64::from(month == 2 && leap);
    }
    n -= preceding;
    (year, month, (n + 1) as u32)
}

/// `date.weekday()`: Monday is 0.
pub fn weekday(year: i64, month: u32, day: u32) -> u32 {
    modulo(ymd_to_ordinal(year, month, day) + 6, 7) as u32
}

/// `date.timetuple().tm_yday`: January 1 is 1.
pub fn day_of_year(year: i64, month: u32, day: u32) -> u32 {
    (days_before_month(year, month) + i64::from(day)) as u32
}

/// Ordinal of the Monday of ISO week 1 of `year` (`_isoweek1monday`).
/// Ordinal of the Monday of ISO week 1 (`iso_week1_monday`).
pub fn iso_week1_monday(year: i64) -> i64 {
    const THURSDAY: i64 = 3;
    let first_day = ymd_to_ordinal(year, 1, 1);
    let first_weekday = modulo(first_day + 6, 7);
    let mut week1_monday = first_day - first_weekday;
    if first_weekday > THURSDAY {
        week1_monday += 7;
    }
    week1_monday
}

/// `date.isocalendar()`: ISO year, week and weekday (Monday is 1).
pub fn iso_calendar(year: i64, month: u32, day: u32) -> (i64, u32, u32) {
    let mut iso_year = year;
    let mut week1_monday = iso_week1_monday(iso_year);
    let today = ymd_to_ordinal(year, month, day);
    let (mut week, day_index) = divmod(today - week1_monday, 7);
    if week < 0 {
        iso_year -= 1;
        week1_monday = iso_week1_monday(iso_year);
        week = floor_div(today - week1_monday, 7);
    } else if week >= 52 && today >= iso_week1_monday(iso_year + 1) {
        iso_year += 1;
        week = 0;
    }
    (iso_year, (week + 1) as u32, (day_index + 1) as u32)
}

/// Check the date fields like `datetime.date(...)` does.
///
/// # Errors
///
/// The `ValueError` message of CPython.
pub fn check_date(year: i64, month: i64, day: i64) -> Result<(), String> {
    if !(MINYEAR..=MAXYEAR).contains(&year) {
        return Err(format!("year {year} is out of range"));
    }
    if !(1..=12).contains(&month) {
        return Err("month must be in 1..12".to_string());
    }
    if day < 1 || day > i64::from(days_in_month(year, month as u32)) {
        return Err("day is out of range for month".to_string());
    }
    Ok(())
}

/// Check the time fields like `datetime.time(...)` does.
///
/// # Errors
///
/// The `ValueError` message of CPython.
pub fn check_time(
    hour: i64,
    minute: i64,
    second: i64,
    microsecond: i64,
    fold: i64,
) -> Result<(), String> {
    if !(0..=23).contains(&hour) {
        return Err("hour must be in 0..23".to_string());
    }
    if !(0..=59).contains(&minute) {
        return Err("minute must be in 0..59".to_string());
    }
    if !(0..=59).contains(&second) {
        return Err("second must be in 0..59".to_string());
    }
    if !(0..=999_999).contains(&microsecond) {
        return Err("microsecond must be in 0..999999".to_string());
    }
    if fold != 0 && fold != 1 {
        return Err("fold must be either 0 or 1".to_string());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ordinals_round_trip() {
        for ordinal in (1..MAXORDINAL).step_by(997) {
            let (y, m, d) = ordinal_to_ymd(ordinal);
            assert_eq!(ymd_to_ordinal(y, m, d), ordinal);
        }
        assert_eq!(ymd_to_ordinal(1970, 1, 1), EPOCH_ORDINAL);
        assert_eq!(ordinal_to_ymd(MAXORDINAL), (9999, 12, 31));
        assert_eq!(iso_calendar(2021, 1, 3), (2020, 53, 7));
        assert_eq!(iso_calendar(2024, 12, 30), (2025, 1, 1));
    }
}
