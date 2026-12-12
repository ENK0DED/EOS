//! pendulum's `Duration` and `Interval`, and `precise_diff`.
//!
//! Python reference: `pendulum/duration.py` (`Duration.__new__`, the unit properties,
//! `in_words`), `pendulum/interval.py` (`Interval.__new__`/`__init__`, its properties and
//! `in_words`), `rust/src/python/helpers.rs:precise_diff` of the pendulum 3.3.0 sources
//! (the compiled extension the reference runs), `pendulum/datetime.py`
//! (`_add_timedelta_`, `_subtract_timedelta`, `__sub__`) and the English locale
//! `pendulum/locales/en/locale.py`.

use crate::datetime::{Date, DateTime, DtClass, Naive, Units};
use crate::error::{Kind, PyError, PyResult};
use crate::timedelta::{Num, TimeDelta, WideNum};
use crate::tz::{Tz, TzArg};

/// Python class of a duration value.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DurClass {
    /// `datetime.timedelta`.
    Timedelta,
    /// `pendulum.Duration`.
    Pendulum,
    /// `pydantic_extra_types.pendulum_dt.Duration`.
    Pydantic,
    /// `pendulum.Interval`.
    Interval,
}

/// Result of `precise_diff`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PreciseDiff {
    /// Years.
    pub years: i64,
    /// Months.
    pub months: i64,
    /// Days.
    pub days: i64,
    /// Hours.
    pub hours: i64,
    /// Minutes.
    pub minutes: i64,
    /// Seconds.
    pub seconds: i64,
    /// Microseconds.
    pub microseconds: i64,
    /// Total days.
    pub total_days: i64,
}

/// `.start` or `.end` of an `Interval`.
#[derive(Clone, Debug)]
pub enum IntervalEnd {
    /// A `pendulum.DateTime`.
    DateTime(DateTime),
    /// A `pendulum.Date`.
    Date(Date),
}

/// The parts of an `Interval` beyond a `Duration`.
#[derive(Clone, Debug)]
pub struct IntervalData {
    /// `.start` (a pendulum value).
    pub start: IntervalEnd,
    /// `.end`.
    pub end: IntervalEnd,
    /// `_invert`.
    pub invert: bool,
    /// `_delta`.
    pub delta: PreciseDiff,
}

/// A `timedelta`, pendulum `Duration` or `Interval`.
#[derive(Clone, Debug)]
pub struct Duration {
    /// The `timedelta` part.
    pub td: TimeDelta,
    /// Python class.
    pub class: DurClass,
    /// `_total`: seconds without the years and months.
    pub total: f64,
    /// `_years`.
    pub years: i64,
    /// `_months`.
    pub months: i64,
    /// `_weeks`.
    pub weeks: i64,
    /// `_days`.
    pub p_days: i64,
    /// `_remaining_days`.
    pub remaining_days: i64,
    /// `_seconds`.
    pub p_seconds: i64,
    /// `_microseconds`.
    pub p_microseconds: i64,
    /// `_signature`: the constructor arguments (for `DateTime + Duration`); `None` when one
    /// of them exceeds 64 bits.
    pub signature: Option<Units>,
    /// `_signature["microseconds"]` (`microseconds + milliseconds * 1000` of ints) when it
    /// exceeds 64 bits; `signature.microseconds` is then 0. Kept whole: `add_duration`
    /// carries it into seconds, minutes, hours and days only after it chose between
    /// elapsed time and the calendar by the days, weeks, months and years.
    pub signature_microseconds: Option<i128>,
    /// Interval parts.
    pub interval: Option<Box<IntervalData>>,
}

/// Python's `x % y` for floats.
pub fn py_fmod(x: f64, y: f64) -> f64 {
    let m = x % y;
    if m != 0.0 {
        if (y < 0.0) != (m < 0.0) { m + y } else { m }
    } else {
        0.0_f64.copysign(y)
    }
}

/// Python's `round(x)` for a float: halves to even.
pub fn py_round(x: f64) -> PyResult<i64> {
    if x.is_nan() {
        return Err(PyError::value("cannot convert float NaN to integer"));
    }
    if x.is_infinite() {
        return Err(PyError::overflow(
            "cannot convert float infinity to integer",
        ));
    }
    let floor = x.floor();
    let diff = x - floor;
    let r = if diff > 0.5 || (diff == 0.5 && floor % 2.0 != 0.0) {
        floor + 1.0
    } else {
        floor
    };
    Ok(r as i64)
}

fn sign(v: i64) -> i64 {
    if v < 0 { -1 } else { 1 }
}

/// `f(abs(v))` with the sign of `sign`: `abs` of `i64::MIN` exceeds 64 bits, so the value
/// is read with `unsigned_abs`. `f` divides, so its result fits in an `i64`.
fn abs_part(v: i64, f: impl Fn(u64) -> u64, sign_of: i64) -> i64 {
    i64::try_from(f(v.unsigned_abs())).unwrap_or(i64::MAX) * sign(sign_of)
}

impl Duration {
    /// A plain `datetime.timedelta`.
    pub fn timedelta(td: TimeDelta) -> Self {
        Self {
            td,
            class: DurClass::Timedelta,
            total: td.total_seconds(),
            years: 0,
            months: 0,
            weeks: 0,
            p_days: 0,
            remaining_days: 0,
            p_seconds: 0,
            p_microseconds: 0,
            signature: Some(Units::default()),
            signature_microseconds: None,
            interval: None,
        }
    }

    /// `pendulum.Duration(days=days, seconds=seconds, minutes=minutes, hours=hours)` with
    /// `int` arguments of any size: the `timedelta` part is exact, as in Python, so wide
    /// arguments that cancel give a duration EOS can go on with. A `_signature` with an
    /// argument beyond 64 bits is not kept: adding such a duration to a date-time raises
    /// `NotImplementedError`.
    ///
    /// # Errors
    ///
    /// As [`Duration::new`].
    pub fn new_wide(
        days: WideNum,
        seconds: WideNum,
        minutes: WideNum,
        hours: WideNum,
        class: DurClass,
    ) -> PyResult<Self> {
        let z = Num::ZERO;
        if let (Some(d), Some(s), Some(m), Some(h)) = (
            days.narrow(),
            seconds.narrow(),
            minutes.narrow(),
            hours.narrow(),
        ) {
            return Self::new(d, s, z, z, m, h, z, 0, 0, class);
        }
        let td = TimeDelta::from_wide(
            days,
            seconds,
            WideNum::Num(z),
            WideNum::Num(z),
            minutes,
            hours,
            WideNum::Num(z),
        )?;
        Self::from_timedelta(td, 0, 0, None, class)
    }

    /// `pendulum.Duration(days, seconds, microseconds, milliseconds, minutes, hours, weeks,
    /// years, months)` (`Duration.__new__`).
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        days: Num,
        seconds: Num,
        microseconds: Num,
        milliseconds: Num,
        minutes: Num,
        hours: Num,
        weeks: Num,
        years: i64,
        months: i64,
        class: DurClass,
    ) -> PyResult<Self> {
        // `days + years * 365 + months * 30`: exact for an int, two roundings for a float.
        let (year_days, month_days) = (i128::from(years) * 365, i128::from(months) * 30);
        let extra = year_days + month_days;
        let td = match days {
            Num::Int(d) => TimeDelta::with_wide_days(
                i128::from(d) + extra,
                seconds,
                microseconds,
                milliseconds,
                minutes,
                hours,
                weeks,
            )?,
            Num::Float(f) => TimeDelta::new(
                Num::Float(f + year_days as f64 + month_days as f64),
                seconds,
                microseconds,
                milliseconds,
                minutes,
                hours,
                weeks,
            )?,
        };
        // `microseconds + milliseconds * 1000`: a Python int of any size for ints.
        let (us_sig, wide_us) = match (microseconds, milliseconds) {
            (Num::Int(a), Num::Int(b)) => {
                let total = i128::from(a) + i128::from(b) * 1000;
                match i64::try_from(total) {
                    Ok(v) => (Num::Int(v), None),
                    Err(_) => (Num::ZERO, Some(total)),
                }
            }
            _ => (
                Num::Float(microseconds.as_f64() + milliseconds.as_f64() * 1000.0),
                None,
            ),
        };
        let signature = Units {
            years,
            months,
            weeks,
            days,
            hours,
            minutes,
            seconds,
            microseconds: us_sig,
        };
        let mut duration = Self::from_timedelta(td, years, months, Some(signature), class)?;
        duration.signature_microseconds = wide_us;
        Ok(duration)
    }

    /// The rest of `Duration.__new__` once its `timedelta` part is built: the pendulum
    /// fields of `td` and of `years` and `months`.
    ///
    /// # Errors
    ///
    /// `NotImplementedError` when `_days` exceeds 64 bits (years or months beyond
    /// 2.5 * 10**16).
    pub(crate) fn from_timedelta(
        td: TimeDelta,
        years: i64,
        months: i64,
        signature: Option<Units>,
        class: DurClass,
    ) -> PyResult<Self> {
        let extra = i128::from(years) * 365 + i128::from(months) * 30;
        let total = td.total_seconds() - (extra * 86400) as f64;
        let m: i64 = if total < 0.0 { -1 } else { 1 };
        let p_microseconds = py_round(py_fmod(total, m as f64) * 1e6)?;
        // `abs(int(total))`: `total` is finite and below 2**127 here.
        let whole = (total.trunc() as i128).abs();
        let p_seconds = (whole % 86400) as i64 * m;
        let p_days = i64::try_from(whole / 86400).map_err(|_| {
            PyError::new(
                Kind::NotImplementedError,
                "a pendulum.Duration whose _days exceed 64 bits is not ported",
            )
        })? * m;
        let remaining_days = p_days.abs() % 7 * m;
        let weeks_p = p_days.abs() / 7 * m;
        Ok(Self {
            td,
            class,
            total,
            years,
            months,
            weeks: weeks_p,
            p_days,
            remaining_days,
            p_seconds,
            p_microseconds,
            signature,
            signature_microseconds: None,
            interval: None,
        })
    }

    /// `pendulum.duration(seconds=x)`.
    pub fn from_seconds(seconds: Num) -> PyResult<Self> {
        let z = Num::ZERO;
        Self::new(z, seconds, z, z, z, z, z, 0, 0, DurClass::Pendulum)
    }

    /// `.total_seconds()` (of the timedelta).
    pub fn total_seconds(&self) -> f64 {
        self.td.total_seconds()
    }

    /// `.total_hours()`.
    pub fn total_hours(&self) -> f64 {
        self.total_seconds() / 3600.0
    }

    /// `.days`: the timedelta's days, `_days` for an `Interval`.
    pub fn days(&self) -> i64 {
        match self.class {
            DurClass::Interval => self.p_days,
            _ => self.td.days(),
        }
    }

    /// `.seconds`: the timedelta's seconds, pendulum's `_seconds` for its classes.
    pub fn seconds(&self) -> i64 {
        match self.class {
            DurClass::Timedelta => self.td.seconds(),
            _ => self.p_seconds,
        }
    }

    /// `.microseconds`.
    pub fn microseconds(&self) -> i64 {
        match self.class {
            DurClass::Timedelta => self.td.microseconds(),
            _ => self.p_microseconds,
        }
    }

    /// `.years`.
    pub fn years(&self) -> i64 {
        self.interval.as_ref().map_or(self.years, |i| i.delta.years)
    }

    /// `.months`.
    pub fn months(&self) -> i64 {
        self.interval
            .as_ref()
            .map_or(self.months, |i| i.delta.months)
    }

    /// `.weeks`.
    pub fn weeks(&self) -> i64 {
        self.interval.as_ref().map_or(self.weeks, |i| {
            abs_part(i.delta.days, |d| d / 7, i.delta.days)
        })
    }

    /// `.remaining_days`.
    pub fn remaining_days(&self) -> i64 {
        self.interval.as_ref().map_or(self.remaining_days, |i| {
            abs_part(i.delta.days, |d| d % 7, self.p_days)
        })
    }

    /// `.hours`.
    pub fn hours(&self) -> i64 {
        if let Some(i) = &self.interval {
            return i.delta.hours;
        }
        let s = self.p_seconds;
        if s.unsigned_abs() >= 3600 {
            abs_part(s, |s| s / 3600 % 24, s)
        } else {
            0
        }
    }

    /// `.minutes`.
    pub fn minutes(&self) -> i64 {
        if let Some(i) = &self.interval {
            return i.delta.minutes;
        }
        let s = self.p_seconds;
        if s.unsigned_abs() >= 60 {
            abs_part(s, |s| s / 60 % 60, s)
        } else {
            0
        }
    }

    /// `.remaining_seconds`.
    pub fn remaining_seconds(&self) -> i64 {
        abs_part(self.p_seconds, |s| s % 60, self.p_seconds)
    }

    /// `.in_words()` in the English locale.
    pub fn in_words(&self) -> String {
        let intervals = [
            ("year", self.years()),
            ("month", self.months()),
            ("week", self.weeks()),
            ("day", self.remaining_days()),
            ("hour", self.hours()),
            ("minute", self.minutes()),
            ("second", self.remaining_seconds()),
        ];
        let mut parts = Vec::new();
        for (unit, count) in intervals {
            if count != 0 {
                let plural = if count.unsigned_abs() == 1 { "" } else { "s" };
                parts.push(format!("{count} {unit}{plural}"));
            }
        }
        if parts.is_empty() {
            let us = self.p_microseconds;
            if us != 0 {
                let count = format!("{:.2}", (us.unsigned_abs() as f64) / 1e6);
                // Duration uses plural(0) ("other"), Interval plural(1) ("one").
                if self.interval.is_some() {
                    parts.push(format!("{count} second"));
                } else {
                    parts.push(format!("{count} seconds"));
                }
            } else {
                parts.push("0 microseconds".to_owned());
            }
        }
        parts.join(" ")
    }

    /// `str(duration)`.
    pub fn str(&self) -> String {
        match self.class {
            DurClass::Timedelta => self.td.str(),
            _ => self.in_words(),
        }
    }
}

/// Fields of one side of `precise_diff` (`DateTimeInfo`).
#[derive(Clone, Copy, Debug)]
struct Info {
    year: i64,
    month: i64,
    day: i64,
    hour: i64,
    minute: i64,
    second: i64,
    microsecond: i64,
    offset: i64,
    is_datetime: bool,
}

impl Info {
    fn key(&self) -> (i64, i64, i64, i64, i64, i64, i64) {
        (
            self.year,
            self.month,
            self.day,
            self.hour,
            self.minute,
            self.second,
            self.microsecond,
        )
    }
}

/// `helpers::day_number`.
fn day_number(year: i64, month: i64, day: i64) -> i64 {
    let m = (month + 9) % 12;
    let y = year - m / 10;
    365 * y + y / 4 - y / 100 + y / 400 + (m * 306 + 5) / 10 + (day - 1)
}

const DAYS_PER_MONTHS: [[i64; 13]; 2] = [
    [-1, 31, 28, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31],
    [-1, 31, 29, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31],
];

fn is_leap(year: i64) -> bool {
    year % 4 == 0 && (year % 100 != 0 || year % 400 == 0)
}

/// Zone name `get_tz_name` reads: `key`, else `name` (pendulum's FixedTimezone), else "".
///
/// # Errors
///
/// `TypeError` of the extraction of a `str` from the key `None` of a zone without key.
fn tz_name(tz: Option<&Tz>) -> PyResult<String> {
    Ok(match tz {
        Some(Tz::Zone(z)) => match &z.key {
            Some(key) => key.to_string(),
            None => return Err(PyError::type_error("'None' is not an instance of 'str'")),
        },
        Some(Tz::Fixed(f)) => f.name.clone(),
        _ => String::new(),
    })
}

/// One side of `precise_diff`: the value and whether it counts as a datetime there.
pub struct DiffSide<'a> {
    /// The value.
    pub dt: &'a DateTime,
    /// `PyDateTime::is_type_of` (first) / `is_exact_type_of` (second argument).
    pub is_datetime: bool,
}

fn shift(info: &mut Info, total_days: i64, in_same_tz: bool) {
    if (!in_same_tz && info.offset != 0) || total_days == 0 {
        info.hour -= info.offset / 3600;
        info.offset %= 3600;
        info.minute -= info.offset / 60;
        info.offset %= 60;
        info.second -= info.offset;
        if info.second < 0 {
            info.second += 60;
            info.minute -= 1;
        } else if info.second > 60 {
            info.second -= 60;
            info.minute += 1;
        }
        if info.minute < 0 {
            info.minute += 60;
            info.hour -= 1;
        } else if info.minute > 60 {
            info.minute -= 60;
            info.hour += 1;
        }
        if info.hour < 0 {
            info.hour += 24;
            info.day -= 1;
        } else if info.hour > 24 {
            info.hour -= 24;
            info.day += 1;
        }
    }
}

/// `precise_diff(dt1, dt2)` of pendulum's Rust extension.
pub fn precise_diff(a: &DiffSide<'_>, b: &DiffSide<'_>) -> PyResult<PreciseDiff> {
    let offset = |dt: &DateTime| -> PyResult<i64> {
        Ok(dt
            .utcoffset()?
            .map_or(0, |o| o.days() * 86400 + o.seconds()))
    };
    let tz1 = tz_name(a.dt.tz.as_ref())?;
    let tz2 = tz_name(b.dt.tz.as_ref())?;
    let mk = |s: &DiffSide<'_>| -> PyResult<Info> {
        Ok(Info {
            year: s.dt.n.year,
            month: i64::from(s.dt.n.month),
            day: i64::from(s.dt.n.day),
            hour: 0,
            minute: 0,
            second: 0,
            microsecond: 0,
            offset: offset(s.dt)?,
            is_datetime: s.is_datetime,
        })
    };
    let mut d1 = mk(a)?;
    let mut d2 = mk(b)?;
    let in_same_tz = tz1 == tz2 && !tz1.is_empty();
    let mut total_days =
        day_number(d2.year, d2.month, d2.day) - day_number(d1.year, d1.month, d1.day);
    for (info, side) in [(&mut d1, a), (&mut d2, b)] {
        if info.is_datetime {
            info.hour = i64::from(side.dt.n.hour);
            info.minute = i64::from(side.dt.n.minute);
            info.second = i64::from(side.dt.n.second);
            info.microsecond = i64::from(side.dt.n.microsecond);
            shift(info, total_days, in_same_tz);
        }
    }
    let mut sgn = 1;
    if d1.key() > d2.key() {
        sgn = -1;
        std::mem::swap(&mut d1, &mut d2);
        total_days = -total_days;
    }
    let mut year_diff = d2.year - d1.year;
    let mut month_diff = d2.month - d1.month;
    let mut day_diff = d2.day - d1.day;
    let mut hour_diff = d2.hour - d1.hour;
    let mut minute_diff = d2.minute - d1.minute;
    let mut second_diff = d2.second - d1.second;
    let mut microsecond_diff = d2.microsecond - d1.microsecond;
    if microsecond_diff < 0 {
        microsecond_diff += 1_000_000;
        second_diff -= 1;
    }
    if second_diff < 0 {
        second_diff += 60;
        minute_diff -= 1;
    }
    if minute_diff < 0 {
        minute_diff += 60;
        hour_diff -= 1;
    }
    if hour_diff < 0 {
        hour_diff += 24;
        day_diff -= 1;
    }
    if day_diff < 0 {
        let (mut year, mut month) = (d2.year, d2.month);
        if month == 1 {
            month = 12;
            year -= 1;
        } else {
            month -= 1;
        }
        let days_in_last_month = DAYS_PER_MONTHS[usize::from(is_leap(year))][month as usize];
        let days_in_month = DAYS_PER_MONTHS[usize::from(is_leap(d2.year))][d2.month as usize];
        match day_diff.cmp(&(days_in_month - days_in_last_month)) {
            std::cmp::Ordering::Less => {
                if days_in_last_month < d1.day {
                    day_diff += d1.day;
                } else {
                    day_diff += days_in_last_month;
                }
            }
            std::cmp::Ordering::Equal => {
                day_diff = 0;
                month_diff += 1;
            }
            std::cmp::Ordering::Greater => {
                day_diff += days_in_last_month;
            }
        }
        month_diff -= 1;
    }
    if month_diff < 0 {
        month_diff += 12;
        year_diff -= 1;
    }
    Ok(PreciseDiff {
        years: year_diff * sgn,
        months: month_diff * sgn,
        days: day_diff * sgn,
        hours: hour_diff * sgn,
        minutes: minute_diff * sgn,
        seconds: second_diff * sgn,
        microseconds: microsecond_diff * sgn,
        total_days: total_days * sgn,
    })
}

/// `pendulum.Interval(start, end, absolute)` for date-times.
pub fn interval(start: &DateTime, end: &DateTime, absolute: bool) -> PyResult<Duration> {
    if start.tz.is_none() != end.tz.is_none() {
        return Err(PyError::type_error(
            "can't compare offset-naive and offset-aware datetimes",
        ));
    }
    // __new__ swaps its own copies; __init__ gets the arguments as they were.
    let (mut new_start, mut new_end) = (start.clone(), end.clone());
    if absolute && new_start.py_cmp(&new_end)? == std::cmp::Ordering::Greater {
        std::mem::swap(&mut new_start, &mut new_end);
    }
    // __new__: the plain datetimes, in UTC when both share one tzinfo object.
    let plain = |d: &DateTime| DateTime::new(d.n, d.fold, d.tz.clone(), DtClass::Stdlib);
    let mut s = plain(&new_start);
    let mut e = plain(&new_end);
    if let (Some(a), Some(b)) = (&s.tz, &e.tz)
        && a.is(b)
    {
        let so = new_start.utcoffset()?.unwrap_or(TimeDelta::ZERO);
        s = DateTime::new(s.n.add(&so.neg()?)?, 0, None, DtClass::Stdlib);
        let eo = new_end.utcoffset()?.unwrap_or(TimeDelta::ZERO);
        e = DateTime::new(e.n.add(&eo.neg()?)?, 0, None, DtClass::Stdlib);
    }
    let delta = e.sub_dt(&s)?;
    let mut d = Duration::from_seconds(Num::Float(delta.total_seconds()))?;
    d.class = DurClass::Interval;
    // __init__: pendulum values for .start/.end, plain ones (fold 0) for precise_diff.
    let to_pendulum = |v: &DateTime| -> PyResult<(DateTime, DateTime)> {
        if v.class == DtClass::Stdlib {
            let p = DateTime::instance(v, Some(&TzArg::Tz(crate::tz::utc())))?;
            Ok((p.clone(), p))
        } else {
            Ok((
                v.clone(),
                DateTime::new(v.n, 0, v.tz.clone(), DtClass::Stdlib),
            ))
        }
    };
    let (mut ps, mut ds) = to_pendulum(start)?;
    let (mut pe, mut de) = to_pendulum(end)?;
    let mut invert = false;
    if ps.py_cmp(&pe)? == std::cmp::Ordering::Greater {
        invert = true;
        if absolute {
            std::mem::swap(&mut ps, &mut pe);
            std::mem::swap(&mut ds, &mut de);
        }
    }
    // precise_diff checks its second argument with `is_exact_type_of`: only a plain
    // datetime counts, a pendulum one (made from a stdlib input) is read as a date.
    let end_exact = de.class == DtClass::Stdlib;
    let diff = precise_diff(
        &DiffSide {
            dt: &ds,
            is_datetime: true,
        },
        &DiffSide {
            dt: &de,
            is_datetime: end_exact,
        },
    )?;
    d.interval = Some(Box::new(IntervalData {
        start: IntervalEnd::DateTime(ps),
        end: IntervalEnd::DateTime(pe),
        invert,
        delta: diff,
    }));
    Ok(d)
}

/// `pendulum.Interval(start, end, absolute)` for two `pendulum.Date`s.
///
/// # Errors
///
/// `OverflowError` where the `timedelta` of the days is out of range (it never is for
/// two valid dates).
pub fn date_interval(start: &Date, end: &Date, absolute: bool) -> PyResult<Duration> {
    let key = |d: &Date| (d.year, d.month, d.day);
    let number = |d: &Date| day_number(d.year, i64::from(d.month), i64::from(d.day));
    // __new__: `_end - _start` of the plain dates, swapped first when absolute.
    let (mut a, mut b) = (start, end);
    if absolute && key(a) > key(b) {
        std::mem::swap(&mut a, &mut b);
    }
    let days = TimeDelta::new(
        Num::Int(number(b) - number(a)),
        Num::ZERO,
        Num::ZERO,
        Num::ZERO,
        Num::ZERO,
        Num::ZERO,
        Num::ZERO,
    )?;
    let mut d = Duration::from_seconds(Num::Float(days.total_seconds()))?;
    d.class = DurClass::Interval;
    // __init__: precise_diff of two dates (no time of day, no offsets).
    let (mut s, mut e) = (*start, *end);
    let invert = key(&s) > key(&e);
    if invert && absolute {
        std::mem::swap(&mut s, &mut e);
    }
    let midnight = |d: &Date| -> PyResult<DateTime> {
        let n = Naive::new(d.year, i64::from(d.month), i64::from(d.day), 0, 0, 0, 0)?;
        Ok(DateTime::new(n, 0, None, DtClass::Stdlib))
    };
    let (ds, de) = (midnight(&s)?, midnight(&e)?);
    let diff = precise_diff(
        &DiffSide {
            dt: &ds,
            is_datetime: false,
        },
        &DiffSide {
            dt: &de,
            is_datetime: false,
        },
    )?;
    d.interval = Some(Box::new(IntervalData {
        start: IntervalEnd::Date(s),
        end: IntervalEnd::Date(e),
        invert,
        delta: diff,
    }));
    Ok(d)
}

impl DateTime {
    /// `.diff(dt, abs)`.
    pub fn diff(&self, other: &DateTime, absolute: bool) -> PyResult<Duration> {
        interval(self, other, absolute)
    }

    /// `self - other` for date-times, dispatched as Python does.
    ///
    /// Two `datetime.datetime` give a `timedelta`. Otherwise the pendulum operand decides
    /// (`DateTime.__sub__` of a pendulum `self`, `other.__rsub__(self)` of a standard-library
    /// `self`): it converts the other operand unless that is an instance of its own class
    /// (a pydantic-extra-types value is one of pendulum's, not the reverse), and the result
    /// is `Interval(right, left)` with the converted operand in its place. See
    /// [`DateTime::pendulum_operand`].
    pub fn minus_datetime(&self, other: &DateTime) -> PyResult<Duration> {
        match (self.class, other.class) {
            (DtClass::Stdlib, DtClass::Stdlib) => Ok(Duration::timedelta(self.sub_dt(other)?)),
            (DtClass::Stdlib, _) => {
                let left = other.pendulum_operand(self)?;
                interval(other, &left, false)
            }
            _ => {
                let right = self.pendulum_operand(other)?;
                interval(&right, self, false)
            }
        }
    }

    /// The conversion of `operand` in pendulum's `__sub__` and `__rsub__` of `self`: none
    /// if `isinstance(operand, self.__class__)`; else a naive operand becomes
    /// `pendulum.naive(...)` (class pendulum, fold 1, its fields as they are) and an aware
    /// one `self.instance(operand)` (the class of `self` and the fold of `operand`: a
    /// nonexistent time moves backward at fold 0 and forward at fold 1, as `create` does).
    pub fn pendulum_operand(&self, operand: &DateTime) -> PyResult<DateTime> {
        let is_instance = operand.class == self.class
            || (self.class == DtClass::Pendulum && operand.class == DtClass::Pydantic);
        if is_instance {
            return Ok(operand.clone());
        }
        if operand.tz.is_none() {
            return Ok(DateTime::new(operand.n, 1, None, DtClass::Pendulum));
        }
        Ok(DateTime {
            class: self.class,
            ..DateTime::instance(operand, None)?
        })
    }

    /// `self + delta` (`_add_timedelta_`).
    pub fn plus_duration(&self, delta: &Duration) -> PyResult<DateTime> {
        if let Some(i) = &delta.interval {
            return self.add(&Units {
                years: i.delta.years,
                months: i.delta.months,
                weeks: Num::Int(delta.weeks()),
                days: Num::Int(delta.remaining_days()),
                hours: Num::Int(delta.hours()),
                minutes: Num::Int(delta.minutes()),
                seconds: Num::Int(delta.remaining_seconds()),
                microseconds: Num::Int(delta.p_microseconds),
            });
        }
        match delta.class {
            DurClass::Pendulum | DurClass::Pydantic => match &delta.signature {
                Some(signature) => self.add_signature(signature, delta.signature_microseconds),
                None => Err(PyError::new(
                    Kind::NotImplementedError,
                    "adding a pendulum.Duration whose _signature exceeds 64 bits is not ported",
                )),
            },
            _ => self.add(&Units {
                seconds: Num::Float(delta.total_seconds()),
                ..Units::default()
            }),
        }
    }

    /// `self - delta` (`_subtract_timedelta`).
    pub fn minus_duration(&self, delta: &Duration) -> PyResult<DateTime> {
        match delta.class {
            DurClass::Timedelta => self.subtract(&Units {
                seconds: Num::Float(delta.total_seconds()),
                ..Units::default()
            }),
            _ => self.subtract(&Units {
                years: delta.years(),
                months: delta.months(),
                seconds: Num::Float(delta.total),
                ..Units::default()
            }),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_takes_halves_to_even() {
        let rounded: Vec<_> = [2.5, 3.5, -2.5, 0.5, 1.5, 2.4999999999999996, -0.5]
            .into_iter()
            .map(|x| py_round(x).ok())
            .collect();
        assert_eq!(rounded, [2, 4, -2, 0, 2, 2, 0].map(Some));
    }

    /// The fields are public, so a `Duration` may hold `i64::MIN`: the parts are read with
    /// `unsigned_abs`, as Python's integers have no bounds.
    #[test]
    fn parts_of_the_lowest_values_do_not_overflow() {
        let mut d = Duration::timedelta(TimeDelta::ZERO);
        d.class = DurClass::Pendulum;
        d.p_seconds = i64::MIN;
        d.p_microseconds = i64::MIN;
        // -2**63 s: 2**63 // 3600 % 24 = 15, 2**63 // 60 % 60 = 30, 2**63 % 60 = 8.
        assert_eq!(
            (d.hours(), d.minutes(), d.remaining_seconds()),
            (-15, -30, -8)
        );
        assert_eq!(d.in_words(), "-15 hours -30 minutes -8 seconds");
        d.p_seconds = 0;
        assert_eq!(d.in_words(), "9223372036854.78 seconds");
        let day = |n| Date::new(2024, 1, n, crate::datetime::DateClass::Pendulum);
        let mut i = date_interval(&day(1).expect("a date"), &day(2).expect("a date"), false)
            .expect("an interval");
        if let Some(data) = i.interval.as_mut() {
            data.delta.days = i64::MIN;
        }
        // 2**63 // 7 = 1317624576693539401 and 2**63 % 7 = 1, the days with the sign of
        // `_days` (1).
        assert_eq!(
            (i.weeks(), i.remaining_days()),
            (-1_317_624_576_693_539_401, 1)
        );
    }
}
