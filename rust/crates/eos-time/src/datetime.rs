//! Date-times: Python's `datetime.datetime` / `date` / `time` and pendulum's
//! `DateTime`, `Date` and `Time` on top of them.
//!
//! Python reference: `Modules/_datetimemodule.c` of CPython 3.13.13 (constructor
//! checks, `add_datetime_timedelta`, `datetime_subtract`, `datetime_richcompare`
//! with `pep495_eq_exception`, `datetime_astimezone`, `datetime_timestamp`,
//! `datetime_from_timet_and_us`, `isoformat`) and `pendulum/datetime.py`,
//! `pendulum/tz/timezone.py:Timezone.convert`, `pendulum/helpers.py:add_duration`,
//! `pendulum/time.py` and `pendulum/date.py` of pendulum 3.3.0.

use std::cmp::Ordering;

use crate::calendar::{self, EPOCH_ORDINAL, days_in_month, ordinal_to_ymd, ymd_to_ordinal};
use crate::error::{Kind, PyError, PyResult};
use crate::pyint::{divmod, floor_div};
use crate::timedelta::{Num, TimeDelta};
use crate::tz::{self, Tz, TzArg, safe_timezone};

/// The fields of a date-time without zone and fold.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Naive {
    /// Year, 1..=9999.
    pub year: i64,
    /// Month, 1..=12.
    pub month: u32,
    /// Day of month.
    pub day: u32,
    /// Hour.
    pub hour: u32,
    /// Minute.
    pub minute: u32,
    /// Second.
    pub second: u32,
    /// Microsecond.
    pub microsecond: u32,
}

/// C `int` argument conversion of the `datetime` constructors.
fn c_int(value: i64) -> PyResult<i64> {
    if value > i64::from(i32::MAX) {
        return Err(PyError::overflow("signed integer is greater than maximum"));
    }
    if value < i64::from(i32::MIN) {
        return Err(PyError::overflow("signed integer is less than minimum"));
    }
    Ok(value)
}

impl Naive {
    /// `datetime.datetime(year, ...)` field checks.
    pub fn new(
        year: i64,
        month: i64,
        day: i64,
        hour: i64,
        minute: i64,
        second: i64,
        microsecond: i64,
    ) -> PyResult<Self> {
        for v in [year, month, day, hour, minute, second, microsecond] {
            c_int(v)?;
        }
        calendar::check_date(year, month, day).map_err(PyError::value)?;
        calendar::check_time(hour, minute, second, microsecond, 0).map_err(PyError::value)?;
        Ok(Self {
            year,
            month: month as u32,
            day: day as u32,
            hour: hour as u32,
            minute: minute as u32,
            second: second as u32,
            microsecond: microsecond as u32,
        })
    }

    /// Midnight of a date.
    pub fn date(year: i64, month: u32, day: u32) -> Self {
        Self {
            year,
            month,
            day,
            hour: 0,
            minute: 0,
            second: 0,
            microsecond: 0,
        }
    }

    /// Proleptic Gregorian ordinal of the date.
    pub fn ordinal(&self) -> i64 {
        ymd_to_ordinal(self.year, self.month, self.day)
    }

    /// Microseconds since 0001-01-01 00:00 (for arithmetic).
    fn total_us(&self) -> i128 {
        let secs = (self.ordinal() - 1) * 86400
            + i64::from(self.hour) * 3600
            + i64::from(self.minute) * 60
            + i64::from(self.second);
        i128::from(secs) * 1_000_000 + i128::from(self.microsecond)
    }

    /// Fields from microseconds since 0001-01-01; `OverflowError("date value out of range")`.
    fn from_total_us(us: i128) -> PyResult<Self> {
        let out_of_range = || PyError::overflow("date value out of range");
        let days = crate::pyint::floor_div_128(us, 86_400_000_000);
        let rest = crate::pyint::modulo_128(us, 86_400_000_000);
        let ordinal = i64::try_from(days + 1).map_err(|_| out_of_range())?;
        if !(1..=calendar::MAXORDINAL).contains(&ordinal) {
            return Err(out_of_range());
        }
        let (year, month, day) = ordinal_to_ymd(ordinal);
        let rest = rest as i64;
        let secs = rest / 1_000_000;
        Ok(Self {
            year,
            month,
            day,
            hour: (secs / 3600) as u32,
            minute: ((secs % 3600) / 60) as u32,
            second: (secs % 60) as u32,
            microsecond: (rest % 1_000_000) as u32,
        })
    }

    /// `self + delta` (`add_datetime_timedelta`).
    pub fn add(&self, delta: &TimeDelta) -> PyResult<Self> {
        Self::from_total_us(self.total_us() + delta.total_microseconds())
    }

    /// `self - other` as a timedelta.
    pub fn sub(&self, other: &Naive) -> PyResult<TimeDelta> {
        TimeDelta::from_microseconds(self.total_us() - other.total_us())
    }

    /// Weekday, Monday = 0.
    pub fn weekday(&self) -> u32 {
        calendar::weekday(self.year, self.month, self.day)
    }

    /// `YYYY-MM-DD`.
    pub fn date_iso(&self) -> String {
        format!("{:04}-{:02}-{:02}", self.year, self.month, self.day)
    }

    /// `HH:MM:SS[.ffffff]`.
    pub fn time_iso(&self) -> String {
        let mut s = format!("{:02}:{:02}:{:02}", self.hour, self.minute, self.second);
        if self.microsecond != 0 {
            s.push_str(&format!(".{:06}", self.microsecond));
        }
        s
    }
}

/// Python class of a date-time value.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum DtClass {
    /// `datetime.datetime`.
    Stdlib,
    /// `pendulum.DateTime`.
    Pendulum,
    /// `pydantic_extra_types.pendulum_dt.DateTime`.
    Pydantic,
}

/// A date-time with optional tzinfo.
#[derive(Clone, Debug)]
pub struct DateTime {
    /// Wall-clock fields.
    pub n: Naive,
    /// PEP 495 fold.
    pub fold: u8,
    /// tzinfo; `None` is naive.
    pub tz: Option<Tz>,
    /// Python class.
    pub class: DtClass,
}

/// `datetime.datetime(1970, 1, 1, tzinfo=timezone.utc)`.
pub(crate) fn epoch() -> Naive {
    Naive::date(1970, 1, 1)
}

/// The result of `int(x)` for a float as `i64`.
fn trunc_i64(x: f64) -> PyResult<i64> {
    if x.is_nan() {
        return Err(PyError::value("cannot convert float NaN to integer"));
    }
    if x.is_infinite() {
        return Err(PyError::overflow(
            "cannot convert float infinity to integer",
        ));
    }
    Ok(x.trunc() as i64)
}

/// Durations of `pendulum.DateTime.add` (`int` years and months, numbers for the rest).
#[derive(Clone, Copy, Debug)]
pub struct Units {
    /// Years.
    pub years: i64,
    /// Months.
    pub months: i64,
    /// Weeks.
    pub weeks: Num,
    /// Days.
    pub days: Num,
    /// Hours.
    pub hours: Num,
    /// Minutes.
    pub minutes: Num,
    /// Seconds.
    pub seconds: Num,
    /// Microseconds.
    pub microseconds: Num,
}

impl Default for Units {
    fn default() -> Self {
        Self {
            years: 0,
            months: 0,
            weeks: Num::ZERO,
            days: Num::ZERO,
            hours: Num::ZERO,
            minutes: Num::ZERO,
            seconds: Num::ZERO,
            microseconds: Num::ZERO,
        }
    }
}

/// A number of `add_duration`: an `int`, wide enough for every sum of 64-bit arguments
/// Python forms there, or a `float`.
#[derive(Clone, Copy, Debug)]
enum Wide {
    Int(i128),
    Float(f64),
}

impl Wide {
    fn of(x: Num) -> Self {
        match x {
            Num::Int(i) => Wide::Int(i128::from(i)),
            Num::Float(f) => Wide::Float(f),
        }
    }

    #[allow(clippy::cast_precision_loss)]
    fn as_f64(self) -> f64 {
        match self {
            // int.__float__ rounds half to even, as `as` does.
            Wide::Int(i) => i as f64,
            Wide::Float(f) => f,
        }
    }

    fn truthy(self) -> bool {
        match self {
            Wide::Int(i) => i != 0,
            Wide::Float(f) => f != 0.0,
        }
    }

    fn abs_gt(self, limit: i128) -> bool {
        match self {
            Wide::Int(i) => i.abs() > limit,
            #[allow(clippy::cast_precision_loss)]
            Wide::Float(f) => f.abs() > limit as f64,
        }
    }

    /// `int(copysign(1, x))`.
    fn sign(self) -> i128 {
        let negative = match self {
            Wide::Int(i) => i < 0,
            Wide::Float(f) => f.is_sign_negative(),
        };
        if negative { -1 } else { 1 }
    }

    #[allow(clippy::cast_precision_loss)]
    fn mul(self, k: i128) -> Self {
        match self {
            Wide::Int(i) => Wide::Int(i * k),
            Wide::Float(f) => Wide::Float(f * k as f64),
        }
    }

    fn add(self, other: Self) -> Self {
        match (self, other) {
            (Wide::Int(a), Wide::Int(b)) => Wide::Int(a + b),
            _ => Wide::Float(self.as_f64() + other.as_f64()),
        }
    }

    /// Python `divmod(x, n)` for a positive `n`.
    fn divmod(self, n: i64) -> (Self, Self) {
        match self {
            Wide::Int(i) => {
                let (d, m) = divmod_i128(i, i128::from(n));
                (Wide::Int(d), Wide::Int(m))
            }
            Wide::Float(f) => {
                let (d, m) = num_divmod(Num::Float(f), n);
                (Wide::of(d), Wide::of(m))
            }
        }
    }

    /// The value as an argument of `timedelta`, `None` for an `int` beyond 64 bits.
    fn num(self) -> Option<Num> {
        match self {
            Wide::Int(i) => i64::try_from(i).ok().map(Num::Int),
            Wide::Float(f) => Some(Num::Float(f)),
        }
    }
}

/// Python `divmod(a, n)` of ints for a positive `n`.
fn divmod_i128(a: i128, n: i128) -> (i128, i128) {
    let (mut d, mut m) = (a / n, a % n);
    if m != 0 && (m < 0) != (n < 0) {
        d -= 1;
        m += n;
    }
    (d, m)
}

/// The arguments of `add`, negated by `subtract` (`-years`, ... of Python ints).
#[derive(Clone, Copy, Debug)]
struct WideUnits {
    years: i128,
    months: i128,
    weeks: Wide,
    days: Wide,
    hours: Wide,
    minutes: Wide,
    seconds: Wide,
    microseconds: Wide,
}

impl WideUnits {
    fn of(u: &Units, sign: i128) -> Self {
        Self {
            years: i128::from(u.years) * sign,
            months: i128::from(u.months) * sign,
            weeks: Wide::of(u.weeks).mul_sign(sign),
            days: Wide::of(u.days).mul_sign(sign),
            hours: Wide::of(u.hours).mul_sign(sign),
            minutes: Wide::of(u.minutes).mul_sign(sign),
            seconds: Wide::of(u.seconds).mul_sign(sign),
            microseconds: Wide::of(u.microseconds).mul_sign(sign),
        }
    }
}

impl Wide {
    /// `x` or `-x`.
    fn mul_sign(self, sign: i128) -> Self {
        match self {
            Wide::Int(i) => Wide::Int(i * sign),
            Wide::Float(f) => Wide::Float(if sign < 0 { -f } else { f }),
        }
    }
}

/// Python `divmod(x, n)` for a positive `n`.
pub fn num_divmod(x: Num, n: i64) -> (Num, Num) {
    match x {
        Num::Int(i) => {
            let (d, m) = divmod(i, n);
            (Num::Int(d), Num::Int(m))
        }
        Num::Float(vx) => {
            #[allow(clippy::cast_precision_loss)]
            let wx = n as f64;
            let mut m = vx % wx;
            let mut div = (vx - m) / wx;
            if m != 0.0 {
                if (wx < 0.0) != (m < 0.0) {
                    m += wx;
                    div -= 1.0;
                }
            } else {
                m = 0.0_f64.copysign(wx);
            }
            let floordiv = if div != 0.0 {
                let mut f = div.floor();
                if div - f > 0.5 {
                    f += 1.0;
                }
                f
            } else {
                0.0_f64.copysign(vx / wx)
            };
            (Num::Float(floordiv), Num::Float(m))
        }
    }
}

/// `is_leap(year)` of pendulum's compiled extension, which takes a Rust `i32`.
fn extension_is_leap(year: i128) -> PyResult<bool> {
    if i64::try_from(year).is_err() {
        return Err(PyError::overflow(
            "Python int too large to convert to C long",
        ));
    }
    if year > i128::from(i32::MAX) {
        return Err(PyError::overflow("number too large to fit in target type"));
    }
    if year < i128::from(i32::MIN) {
        return Err(PyError::overflow("number too small to fit in target type"));
    }
    Ok(year % 4 == 0 && (year % 100 != 0 || year % 400 == 0))
}

/// `DAYS_PER_MONTHS` of `pendulum.constants`.
const DAYS_PER_MONTHS: [[i64; 13]; 2] = [
    [-1, 31, 28, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31],
    [-1, 31, 29, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31],
];

/// `pendulum.helpers.add_duration` for a naive date-time.
fn add_duration(dt: &Naive, u: &WideUnits) -> PyResult<Naive> {
    add_duration_to(dt, u, false)
}

/// `add_duration` of a `date` (`date_only`): `date + timedelta` reads only the days.
fn add_duration_to(dt: &Naive, u: &WideUnits, date_only: bool) -> PyResult<Naive> {
    let mut days = u.days.add(u.weeks.mul(7));
    let (mut years, mut months) = (u.years, u.months);
    let (mut hours, mut minutes, mut seconds, mut microseconds) =
        (u.hours, u.minutes, u.seconds, u.microseconds);
    if microseconds.abs_gt(999_999) {
        let s = microseconds.sign();
        let (div, m) = microseconds.mul(s).divmod(1_000_000);
        microseconds = m.mul(s);
        seconds = seconds.add(div.mul(s));
    }
    if seconds.abs_gt(59) {
        let s = seconds.sign();
        let (div, m) = seconds.mul(s).divmod(60);
        seconds = m.mul(s);
        minutes = minutes.add(div.mul(s));
    }
    if minutes.abs_gt(59) {
        let s = minutes.sign();
        let (div, m) = minutes.mul(s).divmod(60);
        minutes = m.mul(s);
        hours = hours.add(div.mul(s));
    }
    if hours.abs_gt(23) {
        let s = hours.sign();
        let (div, m) = hours.mul(s).divmod(24);
        hours = m.mul(s);
        days = days.add(div.mul(s));
    }
    if months.abs() > 11 {
        let s = if months < 0 { -1 } else { 1 };
        let (div, m) = divmod_i128(months * s, 12);
        months = m * s;
        years += div * s;
    }
    let mut year = i128::from(dt.year) + years;
    let mut month = i128::from(dt.month);
    if months != 0 {
        month += months;
        if month > 12 {
            year += 1;
            month -= 12;
        } else if month < 1 {
            year -= 1;
            month += 12;
        }
    }
    let leap = extension_is_leap(year)?;
    let month_index = usize::try_from(month).unwrap_or(0);
    let day = DAYS_PER_MONTHS[usize::from(leap)][month_index].min(i64::from(dt.day));
    // `dt.replace(year=...)`: the year fits a C int here, outside 1..9999 it raises.
    let replaced = Naive::new(
        i64::try_from(year).unwrap_or(i64::MAX),
        i64::try_from(month).unwrap_or(0),
        day,
        i64::from(dt.hour),
        i64::from(dt.minute),
        i64::from(dt.second),
        i64::from(dt.microsecond),
    )?;
    let num = |w: Wide| w.num().unwrap_or(Num::ZERO);
    let parts = [days, hours, minutes, seconds, microseconds];
    if parts.iter().any(|w| w.num().is_none()) {
        // An `int` beyond 64 bits (only days can be one): timedelta checks the
        // microseconds, seconds, minutes and hours first, then cannot hold the days.
        TimeDelta::new(
            Num::ZERO,
            num(seconds),
            num(microseconds),
            Num::ZERO,
            num(minutes),
            num(hours),
            Num::ZERO,
        )?;
        return Err(PyError::overflow(
            "Python int too large to convert to C int",
        ));
    }
    let delta = TimeDelta::new(
        num(days),
        num(seconds),
        num(microseconds),
        Num::ZERO,
        num(minutes),
        num(hours),
        Num::ZERO,
    )?;
    if date_only {
        let days = TimeDelta::new(
            Num::Int(delta.days()),
            Num::ZERO,
            Num::ZERO,
            Num::ZERO,
            Num::ZERO,
            Num::ZERO,
            Num::ZERO,
        )?;
        return replaced.add(&days);
    }
    replaced.add(&delta)
}

/// `datetime.fromtimestamp(t, tz=utc)` fields (`datetime_from_timet_and_us` with gmtime).
pub fn utc_from_timestamp(t: Num) -> PyResult<Naive> {
    let (secs, us): (i64, i64) = match t {
        Num::Int(i) => (i, 0),
        Num::Float(d) => {
            if d.is_nan() {
                return Err(PyError::value("Invalid value NaN (not a number)"));
            }
            let int = d.trunc();
            let mut frac = round_half_even((d - int) * 1e6);
            let mut int = int;
            if frac >= 1e6 {
                frac -= 1e6;
                int += 1.0;
            } else if frac < 0.0 {
                frac += 1e6;
                int -= 1.0;
            }
            // pytime.c: `PY_TIME_T_MIN <= intpart && intpart < -(double)PY_TIME_T_MIN`.
            if !(-9.223_372_036_854_776e18..9.223_372_036_854_776e18).contains(&int) {
                return Err(PyError::overflow(
                    "timestamp out of range for platform time_t",
                ));
            }
            (int as i64, frac as i64)
        }
    };
    let days = floor_div(secs, 86400);
    let rest = (i128::from(secs) - i128::from(days) * 86400) as i64;
    // gmtime: the year must fit `int tm_year` (year - 1900).
    let ordinal = i128::from(days) + i128::from(EPOCH_ORDINAL);
    let (year, month, day) = big_ordinal_to_ymd(ordinal);
    if year - 1900 > i64::from(i32::MAX) || year - 1900 < i64::from(i32::MIN) {
        return Err(PyError::new(
            Kind::OsError,
            "[Errno 75] Value too large for defined data type",
        ));
    }
    if !(calendar::MINYEAR..=calendar::MAXYEAR).contains(&year) {
        // `tm.tm_year + 1900` in a C int: it wraps beyond INT_MAX.
        let shown = ((year - 1900) as i32).wrapping_add(1900);
        return Err(PyError::value(format!("year {shown} is out of range")));
    }
    Ok(Naive {
        year,
        month,
        day,
        hour: (rest / 3600) as u32,
        minute: ((rest % 3600) / 60) as u32,
        second: (rest % 60) as u32,
        microsecond: us as u32,
    })
}

/// C `round()`: halves away from zero.
fn c_round(x: f64) -> f64 {
    let t = x.trunc();
    if (x - t).abs() >= 0.5 {
        t + x.signum()
    } else {
        t
    }
}

/// `_PyTime_RoundHalfEven`.
fn round_half_even(x: f64) -> f64 {
    let rounded = c_round(x);
    if (x - rounded).abs() == 0.5 {
        2.0 * c_round(x / 2.0)
    } else {
        rounded
    }
}

/// Proleptic Gregorian date of any ordinal (also outside years 1..=9999).
fn big_ordinal_to_ymd(ordinal: i128) -> (i64, u32, u32) {
    // Shift by whole 400-year cycles (146097 days) into the supported range.
    let cycles = crate::pyint::floor_div_128(ordinal - 1, 146_097);
    let inner = ordinal - cycles * 146_097;
    let (y, m, d) = ordinal_to_ymd(inner as i64);
    (y + (cycles * 400) as i64, m, d)
}

impl DateTime {
    /// A naive or aware value of the given class.
    pub fn new(n: Naive, fold: u8, tz: Option<Tz>, class: DtClass) -> Self {
        Self { n, fold, tz, class }
    }

    fn with(&self, n: Naive, fold: u8) -> Self {
        Self {
            n,
            fold,
            tz: self.tz.clone(),
            class: self.class,
        }
    }

    /// `self.utcoffset()`.
    pub fn utcoffset(&self) -> PyResult<Option<TimeDelta>> {
        match &self.tz {
            None => Ok(None),
            Some(tz) => tz.utcoffset(Some((&self.n, self.fold))),
        }
    }

    /// `self.dst()`.
    pub fn dst(&self) -> PyResult<Option<TimeDelta>> {
        match &self.tz {
            None => Ok(None),
            Some(tz) => tz.dst(Some((&self.n, self.fold))),
        }
    }

    /// `self.tzname()`.
    pub fn tzname(&self) -> Option<String> {
        self.tz
            .as_ref()
            .and_then(|tz| tz.tzname(Some((&self.n, self.fold))))
    }

    /// `datetime + timedelta` of the standard library (fold reset to 0).
    pub fn add_td(&self, delta: &TimeDelta) -> PyResult<Self> {
        Ok(self.with(self.n.add(delta)?, 0))
    }

    /// `datetime - datetime` of the standard library.
    pub fn sub_dt(&self, other: &DateTime) -> PyResult<TimeDelta> {
        let same = match (&self.tz, &other.tz) {
            (None, None) => true,
            (Some(a), Some(b)) => a.is(b),
            _ => false,
        };
        let base = self.n.sub(&other.n)?;
        if same {
            return Ok(base);
        }
        let o1 = self.utcoffset()?;
        let o2 = other.utcoffset()?;
        match (o1, o2) {
            (None, None) => Ok(base),
            (Some(a), Some(b)) => {
                if a == b {
                    Ok(base)
                } else {
                    base.sub(&a.sub(&b)?)
                }
            }
            _ => Err(PyError::type_error(
                "can't subtract offset-naive and offset-aware datetimes",
            )),
        }
    }

    /// `utcoffset` with the fold flipped (`get_flip_fold_offset`).
    fn flip_offset(&self) -> PyResult<Option<TimeDelta>> {
        let flipped = Self {
            fold: 1 - self.fold.min(1),
            ..self.clone()
        };
        flipped.utcoffset()
    }

    /// `pep495_eq_exception`.
    fn pep495_exception(&self, other: &DateTime, o1: &TimeDelta, o2: &TimeDelta) -> PyResult<bool> {
        if self.flip_offset()?.as_ref() != Some(o1) {
            return Ok(true);
        }
        Ok(other.flip_offset()?.as_ref() != Some(o2))
    }

    /// `datetime_richcompare`: `Some(ordering)` or `None` where only `==`/`!=` are defined
    /// (naive versus aware); `eq_exception` reports the PEP 495 rule for `==`.
    fn compare(&self, other: &DateTime) -> PyResult<(Option<Ordering>, bool)> {
        if let (Some(a), Some(b)) = (&self.tz, &other.tz) {
            if a.is(b) {
                return Ok((Some(self.n.cmp(&other.n)), false));
            }
        } else if self.tz.is_none() && other.tz.is_none() {
            return Ok((Some(self.n.cmp(&other.n)), false));
        }
        let o1 = self.utcoffset()?;
        let o2 = other.utcoffset()?;
        match (&o1, &o2) {
            (None, None) => Ok((Some(self.n.cmp(&other.n)), false)),
            (Some(a), Some(b)) if a == b => {
                let ord = self.n.cmp(&other.n);
                let ex = ord == Ordering::Equal && self.pep495_exception(other, a, b)?;
                Ok((Some(ord), ex))
            }
            (Some(a), Some(b)) => {
                let delta = self.sub_dt(other)?;
                let ord = delta.total_microseconds().cmp(&0);
                let ex = ord == Ordering::Equal && self.pep495_exception(other, a, b)?;
                Ok((Some(ord), ex))
            }
            _ => Ok((None, false)),
        }
    }

    /// `self == other`.
    pub fn eq(&self, other: &DateTime) -> PyResult<bool> {
        let (ord, ex) = self.compare(other)?;
        Ok(ord == Some(Ordering::Equal) && !ex)
    }

    /// `<`, `<=`, `>`, `>=`: the ordering, `TypeError` for naive versus aware.
    pub fn py_cmp(&self, other: &DateTime) -> PyResult<Ordering> {
        match self.compare(other)?.0 {
            Some(o) => Ok(o),
            None => Err(PyError::type_error(
                "can't compare offset-naive and offset-aware datetimes",
            )),
        }
    }

    /// `self.timestamp()` for aware values.
    pub fn timestamp(&self) -> PyResult<f64> {
        if self.tz.is_none() {
            let seconds = local_to_seconds(&self.n, self.fold)?;
            #[allow(clippy::cast_precision_loss)]
            return Ok(seconds as f64 + f64::from(self.n.microsecond) / 1e6);
        }
        let utc = DateTime::new(epoch(), 0, Some(tz::std_utc()), DtClass::Stdlib);
        Ok(self.sub_dt(&utc)?.total_seconds())
    }

    /// `self.isoformat(sep)`.
    pub fn isoformat(&self, sep: char) -> PyResult<String> {
        let mut s = format!("{}{sep}{}", self.n.date_iso(), self.n.time_iso());
        if let Some(off) = self.utcoffset()? {
            s.push_str(&tz::format_offset(&off, ":"));
        }
        Ok(s)
    }

    /// `datetime.astimezone(tz)` of the standard library for an aware value.
    pub fn std_astimezone(&self, target: &Tz) -> PyResult<DateTime> {
        let own = match &self.tz {
            Some(own) => own.clone(),
            None => self.local_tzinfo()?,
        };
        if own.is(target) {
            return Ok(self.clone());
        }
        let offset = match own.utcoffset(Some((&self.n, self.fold)))? {
            Some(offset) => offset,
            None => {
                // `goto naive`: the C library's zone of the wall time.
                let local = self.local_tzinfo()?;
                match local.utcoffset(Some((&self.n, self.fold)))? {
                    Some(offset) => offset,
                    None => TimeDelta::ZERO,
                }
            }
        };
        let utc = self.n.add(&offset.neg()?)?;
        fromutc(target, &utc, self.class)
    }

    /// `local_timezone_from_local(self)`: the C library's zone at this wall time.
    ///
    /// In a gap the two folds give different seconds; CPython takes the other fold's
    /// seconds when they lie on the side `fold` names, so fold 0 gets the later instant.
    fn local_tzinfo(&self) -> PyResult<Tz> {
        let fold = self.fold;
        let mut seconds = local_to_seconds(&self.n, fold)?;
        let seconds2 = local_to_seconds(&self.n, 1 - fold)?;
        if seconds2 != seconds && (seconds2 > seconds) == (fold != 0) {
            seconds = seconds2;
        }
        local_timezone_from_timestamp(seconds)
    }

    // ---- pendulum.DateTime ----

    /// `pendulum.DateTime.create` (`pendulum.datetime`).
    #[allow(clippy::too_many_arguments)]
    pub fn create(
        year: i64,
        month: i64,
        day: i64,
        hour: i64,
        minute: i64,
        second: i64,
        microsecond: i64,
        tz: Option<&TzArg>,
        fold: i64,
        raise_on_unknown_times: bool,
        class: DtClass,
    ) -> PyResult<DateTime> {
        let tz = match tz {
            Some(t) => Some(safe_timezone(t, None)?),
            None => None,
        };
        let n = Naive::new(year, month, day, hour, minute, second, microsecond)?;
        if fold != 0 && fold != 1 {
            return Err(PyError::value("fold must be either 0 or 1"));
        }
        let dt = DateTime::new(n, fold as u8, None, DtClass::Stdlib);
        let dt = match tz {
            Some(tz) => convert(&tz, &dt, raise_on_unknown_times)?,
            None => dt,
        };
        Ok(DateTime { class, ..dt })
    }

    /// `pendulum.DateTime.instance(dt, tz)` (`pendulum.instance`); `tz` defaults to UTC.
    pub fn instance(dt: &DateTime, tz: Option<&TzArg>) -> PyResult<DateTime> {
        let tz_arg = match &dt.tz {
            Some(t) => Some(TzArg::Tz(t.clone())),
            None => tz.cloned(),
        };
        let resolved = match &tz_arg {
            Some(t) => Some(TzArg::Tz(safe_timezone(t, Some((&dt.n, dt.fold)))?)),
            None => None,
        };
        let n = dt.n;
        DateTime::create(
            n.year,
            i64::from(n.month),
            i64::from(n.day),
            i64::from(n.hour),
            i64::from(n.minute),
            i64::from(n.second),
            i64::from(n.microsecond),
            resolved.as_ref(),
            i64::from(dt.fold),
            false,
            DtClass::Pendulum,
        )
    }

    /// `pendulum.now(tz)` (`DateTime.now`).
    pub fn now(tz: &TzArg) -> PyResult<DateTime> {
        let us = crate::context::now_us();
        let utc_n = utc_from_timestamp(Num::Int(crate::pyint::floor_div(us, 1_000_000)))?;
        let utc_n = Naive {
            microsecond: crate::pyint::modulo(us, 1_000_000) as u32,
            ..utc_n
        };
        let is_local = matches!(tz, TzArg::Local) || matches!(tz, TzArg::Name(n) if n == "local");
        let target = if is_local {
            tz::local_timezone()?
        } else if matches!(tz, TzArg::Name(n) if n == "UTC") {
            tz::utc()
        } else {
            safe_timezone(tz, None)?
        };
        // datetime.now(tz) is tz.fromutc(utc); now(UTC) then astimezone(tz) gives the same.
        let dt = fromutc(&target, &utc_n, DtClass::Pendulum)?;
        Ok(dt)
    }

    /// `pendulum.DateTime.timezone` / `.tz`: the tzinfo if it is a pendulum class.
    pub fn timezone(&self) -> Option<&Tz> {
        self.tz.as_ref().filter(|t| t.is_pendulum())
    }

    /// `.timezone_name`.
    pub fn timezone_name(&self) -> Option<String> {
        self.timezone().and_then(Tz::pendulum_name)
    }

    /// `.offset` (`get_offset`): `int(utcoffset.total_seconds())`.
    pub fn offset(&self) -> PyResult<Option<i64>> {
        Ok(self.utcoffset()?.map(|o| o.total_seconds() as i64))
    }

    /// `.is_dst()`: `self.dst() != timedelta()` (`True` for naive values, whose `dst()` is `None`).
    pub fn is_dst(&self) -> PyResult<bool> {
        Ok(self.dst()? != Some(TimeDelta::ZERO))
    }

    /// `.int_timestamp`.
    pub fn int_timestamp(&self) -> PyResult<i64> {
        let plain = DateTime::new(self.n, self.fold, self.tz.clone(), DtClass::Stdlib);
        let epoch = DateTime::new(epoch(), 0, Some(tz::utc()), DtClass::Stdlib);
        let delta = plain.sub_dt(&epoch)?;
        Ok(delta.days() * 86400 + delta.seconds())
    }

    /// `.float_timestamp` (`timestamp()`).
    pub fn float_timestamp(&self) -> PyResult<f64> {
        self.timestamp()
    }

    /// `.naive()`.
    pub fn naive(&self) -> DateTime {
        DateTime::new(self.n, 0, None, self.class)
    }

    /// `pendulum.DateTime.astimezone(tz)`.
    pub fn astimezone(&self, target: &Tz) -> PyResult<DateTime> {
        let plain = DateTime::new(self.n, self.fold, self.tz.clone(), DtClass::Stdlib);
        let dt = plain.std_astimezone(target)?;
        Ok(DateTime {
            class: self.class,
            ..dt
        })
    }

    /// `.in_timezone(tz)` / `.in_tz(tz)`.
    pub fn in_timezone(&self, tz: &TzArg) -> PyResult<DateTime> {
        let tz = safe_timezone(tz, None)?;
        let mut dt = self.clone();
        if self.timezone().is_none() {
            dt = dt.p_replace(&Replace {
                fold: Some(1),
                ..Replace::default()
            })?;
        }
        convert(&tz, &dt, false)
    }

    /// `.set(...)` with `tz=None` (keep).
    pub fn set(&self, r: &Replace) -> PyResult<DateTime> {
        let tz = match &r.tzinfo {
            Some(Some(t)) => Some(TzArg::Tz(t.clone())),
            _ => self.timezone().map(|t| TzArg::Tz(t.clone())),
        };
        let n = self.n;
        DateTime::create(
            r.year.unwrap_or(n.year),
            r.month.unwrap_or(i64::from(n.month)),
            r.day.unwrap_or(i64::from(n.day)),
            r.hour.unwrap_or(i64::from(n.hour)),
            r.minute.unwrap_or(i64::from(n.minute)),
            r.second.unwrap_or(i64::from(n.second)),
            r.microsecond.unwrap_or(i64::from(n.microsecond)),
            tz.as_ref(),
            i64::from(self.fold),
            false,
            self.class,
        )
    }

    /// `.at(hour, minute, second, microsecond)`.
    pub fn at(&self, hour: i64, minute: i64, second: i64, microsecond: i64) -> PyResult<DateTime> {
        self.set(&Replace {
            hour: Some(hour),
            minute: Some(minute),
            second: Some(second),
            microsecond: Some(microsecond),
            ..Replace::default()
        })
    }

    /// pendulum's `.replace(...)` (normalizes through `create`).
    pub fn p_replace(&self, r: &Replace) -> PyResult<DateTime> {
        let n = self.n;
        let tz = match &r.tzinfo {
            None => self.tz.clone(),
            Some(t) => t.clone(),
        };
        let tz = match tz {
            Some(t) => Some(TzArg::Tz(safe_timezone(&TzArg::Tz(t), None)?)),
            None => None,
        };
        DateTime::create(
            r.year.unwrap_or(n.year),
            r.month.unwrap_or(i64::from(n.month)),
            r.day.unwrap_or(i64::from(n.day)),
            r.hour.unwrap_or(i64::from(n.hour)),
            r.minute.unwrap_or(i64::from(n.minute)),
            r.second.unwrap_or(i64::from(n.second)),
            r.microsecond.unwrap_or(i64::from(n.microsecond)),
            tz.as_ref(),
            r.fold.unwrap_or(i64::from(self.fold)),
            false,
            self.class,
        )
    }

    /// `.add(years=..., ...)`.
    ///
    /// # Errors
    ///
    /// The `ValueError` and `OverflowError` of `pendulum.helpers.add_duration`.
    pub fn add(&self, u: &Units) -> PyResult<DateTime> {
        self.add_wide(&WideUnits::of(u, 1))
    }

    /// `.add(**_signature)` of `DateTime + Duration`: `add` with the microseconds of the
    /// signature replaced by `microseconds` where they exceed 64 bits
    /// ([`Duration::signature_microseconds`](crate::duration::Duration)).
    ///
    /// # Errors
    ///
    /// As `add`.
    pub(crate) fn add_signature(
        &self,
        u: &Units,
        microseconds: Option<i128>,
    ) -> PyResult<DateTime> {
        let mut wide = WideUnits::of(u, 1);
        if let Some(us) = microseconds {
            wide.microseconds = Wide::Int(us);
        }
        self.add_wide(&wide)
    }

    /// `.subtract(...)`: `add` of the negated arguments.
    ///
    /// # Errors
    ///
    /// As `add`.
    pub fn subtract(&self, u: &Units) -> PyResult<DateTime> {
        self.add_wide(&WideUnits::of(u, -1))
    }

    fn add_wide(&self, u: &WideUnits) -> PyResult<DateTime> {
        let variable = u.years != 0 || u.months != 0 || u.weeks.truthy() || u.days.truthy();
        let mut current = self.n;
        if !variable
            && let Some(offset) = self.utcoffset()?
            && offset.is_nonzero()
        {
            current = current.add(&offset.neg()?)?;
        }
        let dt = add_duration(&current, u)?;
        let own_tz = self.timezone().cloned();
        if variable || own_tz.is_none() {
            return DateTime::create(
                dt.year,
                i64::from(dt.month),
                i64::from(dt.day),
                i64::from(dt.hour),
                i64::from(dt.minute),
                i64::from(dt.second),
                i64::from(dt.microsecond),
                own_tz.map(TzArg::Tz).as_ref(),
                1,
                false,
                self.class,
            );
        }
        let tz = own_tz.unwrap_or_else(tz::utc);
        let as_utc = DateTime::new(dt, 0, Some(tz::utc()), DtClass::Stdlib);
        let converted = convert(&tz, &as_utc, false)?;
        Ok(DateTime {
            tz: Some(tz),
            class: self.class,
            ..converted
        })
    }

    /// `.day_of_week` (Monday = 0).
    pub fn day_of_week(&self) -> u32 {
        self.n.weekday()
    }

    /// `.start_of(unit)`.
    pub fn start_of(&self, unit: &str) -> PyResult<DateTime> {
        let n = self.n;
        let r = |year: i64, month: i64, day: i64| Replace {
            year: Some(year),
            month: Some(month),
            day: Some(day),
            hour: Some(0),
            minute: Some(0),
            second: Some(0),
            microsecond: Some(0),
            ..Replace::default()
        };
        match unit {
            "second" => self.set(&Replace {
                microsecond: Some(0),
                ..Replace::default()
            }),
            "minute" => self.set(&Replace {
                second: Some(0),
                microsecond: Some(0),
                ..Replace::default()
            }),
            "hour" => self.set(&Replace {
                minute: Some(0),
                second: Some(0),
                microsecond: Some(0),
                ..Replace::default()
            }),
            "day" => self.at(0, 0, 0, 0),
            "week" => {
                let mut dt = self.clone();
                if self.day_of_week() != 0 {
                    dt = self.previous(Some(0), false)?;
                }
                dt.start_of("day")
            }
            "month" => self.set(&r(n.year, i64::from(n.month), 1)),
            "year" => self.set(&r(n.year, 1, 1)),
            "decade" => self.set(&r(n.year - n.year % 10, 1, 1)),
            "century" => self.set(&r(n.year - 1 - (n.year - 1) % 100 + 1, 1, 1)),
            _ => Err(PyError::value(format!(
                "Invalid unit \"{unit}\" for start_of()"
            ))),
        }
    }

    /// `.end_of(unit)`.
    pub fn end_of(&self, unit: &str) -> PyResult<DateTime> {
        let n = self.n;
        let r = |year: i64, month: i64, day: i64| Replace {
            year: Some(year),
            month: Some(month),
            day: Some(day),
            hour: Some(23),
            minute: Some(59),
            second: Some(59),
            microsecond: Some(999_999),
            ..Replace::default()
        };
        match unit {
            "second" => self.set(&Replace {
                microsecond: Some(999_999),
                ..Replace::default()
            }),
            "minute" => self.set(&Replace {
                second: Some(59),
                microsecond: Some(999_999),
                ..Replace::default()
            }),
            "hour" => self.set(&Replace {
                minute: Some(59),
                second: Some(59),
                microsecond: Some(999_999),
                ..Replace::default()
            }),
            "day" => self.at(23, 59, 59, 999_999),
            "week" => {
                let mut dt = self.clone();
                if self.day_of_week() != 6 {
                    dt = self.next(Some(6), false)?;
                }
                dt.end_of("day")
            }
            "month" => self.set(&r(
                n.year,
                i64::from(n.month),
                i64::from(days_in_month(n.year, n.month)),
            )),
            "year" => self.set(&r(n.year, 12, 31)),
            "decade" => self.set(&r(n.year - n.year % 10 + 9, 12, 31)),
            "century" => self.set(&r(n.year - 1 - (n.year - 1) % 100 + 100, 12, 31)),
            _ => Err(PyError::value(format!(
                "Invalid unit \"{unit}\" for end_of()"
            ))),
        }
    }

    /// `.next(day_of_week, keep_time)`: `None` is the own day of the week.
    ///
    /// # Errors
    ///
    /// `ValueError: Invalid day of week` outside 0..=6, and the errors of `add`.
    /// `DoesNotReturn` where pendulum loops for ever: a step lands on the time it started from.
    pub fn next(&self, day_of_week: Option<i64>, keep_time: bool) -> PyResult<DateTime> {
        self.step_to(day_of_week, keep_time, 1)
    }

    /// `.previous(day_of_week, keep_time)`.
    ///
    /// # Errors
    ///
    /// As `next`.
    pub fn previous(&self, day_of_week: Option<i64>, keep_time: bool) -> PyResult<DateTime> {
        self.step_to(day_of_week, keep_time, -1)
    }

    fn step_to(&self, day_of_week: Option<i64>, keep_time: bool, step: i64) -> PyResult<DateTime> {
        let target = day_of_week.unwrap_or_else(|| i64::from(self.day_of_week()));
        if !(0..=6).contains(&target) {
            return Err(PyError::value("Invalid day of week"));
        }
        let one = Units {
            days: Num::Int(step),
            ..Units::default()
        };
        let start = if keep_time {
            self.clone()
        } else {
            self.start_of("day")?
        };
        let mut dt = start.add(&one)?;
        while i64::from(dt.day_of_week()) != target {
            let next = dt.add(&one)?;
            // A step that gives the same wall time, fold and zone gives it again on every
            // later step: pendulum loops for ever (Pacific/Apia skips 2011-12-30, so a day
            // before 2011-12-31 00:00 is 2011-12-31 00:00). The port stops at the first
            // repeat instead.
            if next.n == dt.n && next.fold == dt.fold {
                return Err(PyError::new(
                    Kind::DoesNotReturn,
                    format!(
                        "pendulum {} loops for ever: a step of {step} day from {} gives it again",
                        if step > 0 { "next" } else { "previous" },
                        dt.isoformat('T')?,
                    ),
                ));
            }
            dt = next;
        }
        Ok(dt)
    }

    /// `.date()` (pendulum `Date`).
    pub fn date(&self) -> Date {
        Date {
            year: self.n.year,
            month: self.n.month,
            day: self.n.day,
            class: DateClass::Pendulum,
        }
    }

    /// `.time()` (naive pendulum `Time`).
    pub fn time(&self) -> Time {
        Time {
            hour: self.n.hour,
            minute: self.n.minute,
            second: self.n.second,
            microsecond: self.n.microsecond,
            fold: 0,
            tz: None,
            class: TimeClass::Pendulum,
        }
    }

    /// `.to_iso8601_string()`.
    pub fn to_iso8601_string(&self) -> PyResult<String> {
        let s = self.isoformat('T')?;
        if self.timezone().and_then(Tz::pendulum_name).as_deref() == Some("UTC") {
            return Ok(s.replace("+00:00", "Z"));
        }
        Ok(s)
    }

    /// `str(dt)`: `isoformat(" ")`.
    pub fn str(&self) -> PyResult<String> {
        self.isoformat(' ')
    }

    /// pendulum's `repr(dt)`.
    pub fn repr(&self) -> String {
        let n = self.n;
        let us = if n.microsecond != 0 {
            format!(", {}", n.microsecond)
        } else {
            String::new()
        };
        let tz = self
            .tz
            .as_ref()
            .map_or(String::new(), |t| format!(", tzinfo={}", t.repr()));
        format!(
            "DateTime({}, {}, {}, {}, {}, {}{us}{tz})",
            n.year, n.month, n.day, n.hour, n.minute, n.second
        )
    }

    /// `.days_in_month`.
    pub fn days_in_month(&self) -> u32 {
        days_in_month(self.n.year, self.n.month)
    }
}

/// Fields for `replace`/`set`; `tzinfo: Some(None)` removes the zone.
#[derive(Clone, Debug, Default)]
pub struct Replace {
    /// Year.
    pub year: Option<i64>,
    /// Month.
    pub month: Option<i64>,
    /// Day.
    pub day: Option<i64>,
    /// Hour.
    pub hour: Option<i64>,
    /// Minute.
    pub minute: Option<i64>,
    /// Second.
    pub second: Option<i64>,
    /// Microsecond.
    pub microsecond: Option<i64>,
    /// tzinfo.
    pub tzinfo: Option<Option<Tz>>,
    /// Fold.
    pub fold: Option<i64>,
}

/// `tz.fromutc(dt)` for UTC wall time `utc`: the date-time in `tz`.
pub fn fromutc(target: &Tz, utc: &Naive, class: DtClass) -> PyResult<DateTime> {
    match target {
        Tz::Zone(z) => {
            let ts = crate::zoneinfo::local_timestamp(
                utc.year, utc.month, utc.day, utc.hour, utc.minute, utc.second,
            );
            let (tti, fold) = z.data.fromutc(ts, utc.year);
            let n = utc.add(&TimeDelta::from_whole_seconds(tti.utcoff)?)?;
            Ok(DateTime::new(n, fold, Some(target.clone()), class))
        }
        Tz::Fixed(f) => {
            let n = utc.add(&TimeDelta::from_whole_seconds(f.offset)?)?;
            Ok(DateTime::new(n, 0, Some(target.clone()), class))
        }
        Tz::Std(s) => {
            let n = utc.add(&s.offset)?;
            Ok(DateTime::new(n, 0, Some(target.clone()), class))
        }
        Tz::Core(c) => {
            // `TzInfo.fromutc(dt)` of pydantic-core 2.50.5 (`input/datetime.rs`):
            // `dt.__add__(self.utcoffset(None))`, the addition of the class of `dt`, which
            // carries this tzinfo. The standard library adds to the fields; pendulum's
            // `_add_timedelta_` is `add(seconds=delta.total_seconds())`, which takes the
            // offset off first and, the tzinfo being no pendulum zone, returns
            // `create(..., tz=None)`: a naive value with fold 1 of the same class.
            let offset = TimeDelta::from_whole_seconds(i64::from(c.seconds))?;
            let dt = DateTime::new(*utc, 0, Some(target.clone()), class);
            match class {
                DtClass::Stdlib => dt.add_td(&offset),
                DtClass::Pendulum | DtClass::Pydantic => dt.add(&Units {
                    seconds: Num::Float(offset.total_seconds()),
                    ..Units::default()
                }),
            }
        }
    }
}

/// `Timezone.convert` / `FixedTimezone.convert`.
pub fn convert(tz: &Tz, dt: &DateTime, raise_on_unknown_times: bool) -> PyResult<DateTime> {
    if dt.tz.is_none() {
        return match tz {
            Tz::Zone(_) => {
                let probe = |fold: u8| -> PyResult<TimeDelta> {
                    Ok(tz
                        .utcoffset(Some((&dt.n, fold)))?
                        .unwrap_or(TimeDelta::ZERO))
                };
                let (before, after) = (probe(0)?, probe(1)?);
                let mut out = dt.clone();
                // A pendulum value (from `in_timezone`) adds and replaces with pendulum's
                // `__add__` and `replace` (which go through `create` again, fold 1 by
                // default); a plain one (from `create`) with the standard library's.
                let pendulum_class = dt.class != DtClass::Stdlib;
                if after > before {
                    if raise_on_unknown_times {
                        return Err(PyError::new(
                            Kind::NonExistingTime,
                            format!("The datetime {} does not exist.", dt.str_plain()),
                        ));
                    }
                    let shift = if dt.fold == 1 {
                        after.sub(&before)?
                    } else {
                        before.sub(&after)?
                    };
                    out = if pendulum_class {
                        out.add(&Units {
                            seconds: Num::Float(shift.total_seconds()),
                            ..Units::default()
                        })?
                    } else {
                        out.add_td(&shift)?
                    };
                } else if before > after && raise_on_unknown_times {
                    return Err(PyError::new(
                        Kind::AmbiguousTime,
                        format!("The datetime {} is ambiguous.", dt.str_plain()),
                    ));
                }
                if pendulum_class {
                    return out.p_replace(&Replace {
                        tzinfo: Some(Some(tz.clone())),
                        ..Replace::default()
                    });
                }
                Ok(DateTime {
                    tz: Some(tz.clone()),
                    ..out
                })
            }
            Tz::Fixed(_) => Ok(DateTime::new(dt.n, 0, Some(tz.clone()), dt.class)),
            Tz::Std(_) | Tz::Core(_) => Ok(DateTime {
                tz: Some(tz.clone()),
                ..dt.clone()
            }),
        };
    }
    dt.astimezone(tz)
}

impl DateTime {
    /// `str()` of a plain naive datetime (for exception messages).
    fn str_plain(&self) -> String {
        format!("{} {}", self.n.date_iso(), self.n.time_iso())
    }
}

/// Python class of a date value.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum DateClass {
    /// `datetime.date`.
    Stdlib,
    /// `pendulum.Date`.
    Pendulum,
    /// `pydantic_extra_types.pendulum_dt.Date`.
    Pydantic,
}

/// A date. Equality, order and hash read the year, month and day only: a `pendulum.Date`
/// equals the `datetime.date` of the same day.
#[derive(Clone, Copy, Debug)]
pub struct Date {
    /// Year.
    pub year: i64,
    /// Month.
    pub month: u32,
    /// Day.
    pub day: u32,
    /// Python class.
    pub class: DateClass,
}

impl Date {
    /// `date(year, month, day)` with CPython's checks.
    pub fn new(year: i64, month: i64, day: i64, class: DateClass) -> PyResult<Self> {
        for v in [year, month, day] {
            c_int(v)?;
        }
        calendar::check_date(year, month, day).map_err(PyError::value)?;
        Ok(Self {
            year,
            month: month as u32,
            day: day as u32,
            class,
        })
    }

    /// `YYYY-MM-DD`.
    pub fn isoformat(&self) -> String {
        format!("{:04}-{:02}-{:02}", self.year, self.month, self.day)
    }

    fn fields(&self) -> (i64, u32, u32) {
        (self.year, self.month, self.day)
    }

    /// `AttributeError` for a method of pendulum's `Date` called on a `datetime.date`.
    pub(crate) fn require_pendulum(&self, name: &str) -> PyResult<()> {
        if self.class == DateClass::Stdlib {
            return Err(PyError::new(
                Kind::AttributeError,
                format!("'datetime.date' object has no attribute '{name}'"),
            ));
        }
        Ok(())
    }

    /// `date.weekday()`: Monday is 0.
    pub fn weekday(&self) -> u32 {
        calendar::weekday(self.year, self.month, self.day)
    }

    /// `date.isoweekday()`: Monday is 1.
    pub fn isoweekday(&self) -> u32 {
        self.weekday() + 1
    }

    /// `date.toordinal()`.
    pub fn toordinal(&self) -> i64 {
        calendar::ymd_to_ordinal(self.year, self.month, self.day)
    }

    /// `date.replace(year, month, day)`; the class stays.
    ///
    /// # Errors
    ///
    /// As `date(year, month, day)`.
    pub fn replace(
        &self,
        year: Option<i64>,
        month: Option<i64>,
        day: Option<i64>,
    ) -> PyResult<Date> {
        // `datetime.date.replace` converts its arguments with Argument Clinic's `int`
        // (`PyLong_AsInt`); pendulum's `replace` calls the constructor (`PyArg_Parse`).
        if self.class == DateClass::Stdlib
            && [year, month, day]
                .into_iter()
                .flatten()
                .any(|v| i32::try_from(v).is_err())
        {
            return Err(PyError::overflow(
                "Python int too large to convert to C int",
            ));
        }
        Date::new(
            year.unwrap_or(self.year),
            month.unwrap_or(i64::from(self.month)),
            day.unwrap_or(i64::from(self.day)),
            self.class,
        )
    }

    /// `pendulum.Date.add(years, months, weeks, days)` (`add_duration` of a date); the
    /// class stays.
    ///
    /// # Errors
    ///
    /// The errors of `add_duration`: `OverflowError` of the compiled `is_leap` and of the
    /// date range, `ValueError` for a year out of range.
    pub fn add(&self, years: i64, months: i64, weeks: Num, days: Num) -> PyResult<Date> {
        self.add_units(years, months, weeks, days, 1)
    }

    /// `pendulum.Date.subtract(...)`: `add` of the negated arguments.
    ///
    /// # Errors
    ///
    /// As `add`.
    pub fn subtract(&self, years: i64, months: i64, weeks: Num, days: Num) -> PyResult<Date> {
        self.add_units(years, months, weeks, days, -1)
    }

    fn add_units(
        &self,
        years: i64,
        months: i64,
        weeks: Num,
        days: Num,
        sign: i128,
    ) -> PyResult<Date> {
        self.require_pendulum(if sign > 0 { "add" } else { "subtract" })?;
        let units = Units {
            years,
            months,
            weeks,
            days,
            ..Units::default()
        };
        let n = add_duration_to(
            &Naive::date(self.year, self.month, self.day),
            &WideUnits::of(&units, sign),
            true,
        )?;
        Ok(Date {
            year: n.year,
            month: n.month,
            day: n.day,
            class: self.class,
        })
    }
}

impl PartialEq for Date {
    fn eq(&self, other: &Self) -> bool {
        self.fields() == other.fields()
    }
}

impl Eq for Date {}

impl PartialOrd for Date {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for Date {
    fn cmp(&self, other: &Self) -> Ordering {
        self.fields().cmp(&other.fields())
    }
}

impl std::hash::Hash for Date {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        self.fields().hash(state);
    }
}

/// Python class of a time value.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum TimeClass {
    /// `datetime.time`.
    Stdlib,
    /// `pendulum.Time`.
    Pendulum,
    /// `akkudoktoreos.utils.datetimeutil.Time`.
    Eos,
}

/// A time of day.
#[derive(Clone, Debug)]
pub struct Time {
    /// Hour.
    pub hour: u32,
    /// Minute.
    pub minute: u32,
    /// Second.
    pub second: u32,
    /// Microsecond.
    pub microsecond: u32,
    /// Fold.
    pub fold: u8,
    /// tzinfo.
    pub tz: Option<Tz>,
    /// Python class.
    pub class: TimeClass,
}

impl Time {
    /// `time(hour, minute, second, microsecond)` with CPython's checks.
    pub fn new(
        hour: i64,
        minute: i64,
        second: i64,
        microsecond: i64,
        tz: Option<Tz>,
        class: TimeClass,
    ) -> PyResult<Self> {
        for v in [hour, minute, second, microsecond] {
            c_int(v)?;
        }
        calendar::check_time(hour, minute, second, microsecond, 0).map_err(PyError::value)?;
        Ok(Self {
            hour: hour as u32,
            minute: minute as u32,
            second: second as u32,
            microsecond: microsecond as u32,
            fold: 0,
            tz,
            class,
        })
    }

    /// `time.utcoffset()` (`tzinfo.utcoffset(None)`).
    pub fn utcoffset(&self) -> PyResult<Option<TimeDelta>> {
        match &self.tz {
            None => Ok(None),
            Some(t) => t.utcoffset(None),
        }
    }

    /// `time.isoformat()`.
    pub fn isoformat(&self) -> PyResult<String> {
        let mut s = format!("{:02}:{:02}:{:02}", self.hour, self.minute, self.second);
        if self.microsecond != 0 {
            s.push_str(&format!(".{:06}", self.microsecond));
        }
        if let Some(off) = self.utcoffset()? {
            s.push_str(&tz::format_offset(&off, ":"));
        }
        Ok(s)
    }

    /// `bool(self.tzinfo)` (tzinfo objects are always truthy).
    pub fn is_aware(&self) -> bool {
        self.tz.is_some()
    }

    /// pendulum's `Time.replace(tzinfo=tz)` result class `class`.
    pub fn with_tz(&self, tz: Option<Tz>) -> Time {
        Time {
            tz,
            fold: 0,
            ..self.clone()
        }
    }

    /// pendulum's `repr(Time)`; `Time` of `datetimeutil` overrides it.
    pub fn repr(&self) -> String {
        let us = if self.microsecond != 0 {
            format!(", {}", self.microsecond)
        } else {
            String::new()
        };
        let tz = self
            .tz
            .as_ref()
            .map_or(String::new(), |t| format!(", tzinfo={}", t.repr()));
        format!(
            "Time({}, {}, {}{us}{tz})",
            self.hour, self.minute, self.second
        )
    }
}

/// Integral part of a float as `int()` does it.
pub fn py_int(x: f64) -> PyResult<i64> {
    trunc_i64(x)
}

/// Seconds from 0001-01-01 to 1970-01-01 (`_datetimemodule.c:epoch`).
const EPOCH_SECONDS: i64 = calendar::EPOCH_ORDINAL * 86_400;
/// `max_fold_seconds`.
const MAX_FOLD_SECONDS: i64 = 24 * 3600;

/// `_datetimemodule.c:utc_to_seconds`: seconds since 0001-01-01 of a wall time.
fn utc_to_seconds(
    year: i64,
    month: u32,
    day: u32,
    hour: u32,
    minute: u32,
    second: u32,
) -> PyResult<i64> {
    if !(calendar::MINYEAR..=calendar::MAXYEAR).contains(&year) {
        return Err(PyError::value(format!("year {year} is out of range")));
    }
    let ordinal = calendar::ymd_to_ordinal(year, month, day);
    Ok(((ordinal * 24 + i64::from(hour)) * 60 + i64::from(minute)) * 60 + i64::from(second))
}

/// `_datetimemodule.c:local`: the local wall time (as [`utc_to_seconds`]) of `u`
/// seconds since 0001-01-01, from the C library's `localtime`.
fn c_local(u: i64) -> PyResult<i64> {
    let tm = crate::context::current()
        .c_zone()?
        .localtime(u - EPOCH_SECONDS)?;
    utc_to_seconds(
        i64::from(tm.year),
        tm.month,
        tm.day,
        tm.hour,
        tm.minute,
        tm.second,
    )
}

/// `datetime.datetime.now()`: one read of the clock, the wall time of the C library's
/// local zone (`datetime_from_timet_and_us` with `_PyTime_localtime`, leap seconds
/// clamped to 59, and its probes for the fold, which can raise).
///
/// # Errors
///
/// `OSError` and `ValueError` of `localtime` and of the year range.
pub fn naive_now() -> PyResult<Naive> {
    Ok(naive_now_fold()?.0)
}

/// [`naive_now`] and the `fold` CPython gives the value.
///
/// # Errors
///
/// As [`naive_now`].
pub fn naive_now_fold() -> PyResult<(Naive, u8)> {
    let us = crate::context::now_us();
    let timet = crate::pyint::floor_div(us, 1_000_000);
    let micro = crate::pyint::modulo(us, 1_000_000) as u32;
    let tm = crate::context::current().c_zone()?.localtime(timet)?;
    let second = tm.second.min(59);
    let year = i64::from(tm.year);
    let result = utc_to_seconds(year, tm.month, tm.day, tm.hour, tm.minute, second)?;
    let probe = c_local(EPOCH_SECONDS + timet - MAX_FOLD_SECONDS)?;
    let transition = result - probe - MAX_FOLD_SECONDS;
    let mut fold = 0;
    if transition < 0 && c_local(EPOCH_SECONDS + timet + transition)? == result {
        fold = 1;
    }
    let n = Naive::new(
        year,
        i64::from(tm.month),
        i64::from(tm.day),
        i64::from(tm.hour),
        i64::from(tm.minute),
        i64::from(second),
        i64::from(micro),
    )?;
    Ok((n, fold))
}

/// `_datetimemodule.c:local_to_seconds` minus the epoch: the POSIX timestamp of a
/// naive wall time in the C library's local zone, with CPython's search for the
/// offset (fold picks the earlier or later solution, a gap the later or earlier
/// instant).
fn local_to_seconds(n: &Naive, fold: u8) -> PyResult<i64> {
    let t = utc_to_seconds(n.year, n.month, n.day, n.hour, n.minute, n.second)?;
    let a = c_local(t)? - t;
    let u1 = t - a;
    let t1 = c_local(u1)?;
    let b;
    if t1 == t {
        let u2 = if fold != 0 {
            u1 + MAX_FOLD_SECONDS
        } else {
            u1 - MAX_FOLD_SECONDS
        };
        b = c_local(u2)? - u2;
        if a == b {
            return Ok(u1 - EPOCH_SECONDS);
        }
    } else {
        b = t1 - u1;
    }
    let u2 = t - b;
    let t2 = c_local(u2)?;
    let u = if t2 == t {
        u2
    } else if t1 == t {
        u1
    } else if fold != 0 {
        u1.min(u2)
    } else {
        u1.max(u2)
    };
    Ok(u - EPOCH_SECONDS)
}

/// `_datetimemodule.c:local_timezone_from_timestamp`: `timezone(timedelta(seconds=
/// tm_gmtoff), tm_zone)` of `localtime(t)`.
fn local_timezone_from_timestamp(t: i64) -> PyResult<Tz> {
    let tm = crate::context::current().c_zone()?.localtime(t)?;
    let name = String::from_utf8(tm.zone).map_err(|_| {
        PyError::new(
            Kind::NotImplementedError,
            "a C library zone abbreviation that is not UTF-8",
        )
    })?;
    let offset = TimeDelta::from_whole_seconds(tm.gmtoff)?;
    if tm.gmtoff <= -86_400 || tm.gmtoff >= 86_400 {
        return Err(PyError::value(format!(
            "offset must be a timedelta strictly between -timedelta(hours=24) and timedelta(hours=24), not {}.",
            offset.repr()
        )));
    }
    Ok(tz::std_timezone(offset, Some(name)))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `pydantic_core.TzInfo(3600).fromutc(cls(2024, 2, 29, tzinfo=z))` in pydantic-core
    /// 2.50.5: `datetime(2024, 2, 29, 1, 0, tzinfo=TzInfo(3600))` with fold 0 for the
    /// standard library, a naive `DateTime(2024, 2, 29, 0, 0, 0)` with fold 1 of the same
    /// class for pendulum's and pydantic_extra_types' `DateTime`.
    #[test]
    fn core_tz_fromutc_adds_with_the_class_of_the_value() {
        let z = tz::core_tz(3600).expect("a zone within one day");
        let midnight = Naive::date(2024, 2, 29);
        let stdlib = fromutc(&z, &midnight, DtClass::Stdlib).expect("in range");
        assert_eq!((stdlib.n.day, stdlib.n.hour, stdlib.fold), (29, 1, 0));
        assert!(stdlib.tz.as_ref().is_some_and(|t| t.is(&z)));
        assert_eq!(stdlib.class, DtClass::Stdlib);
        for class in [DtClass::Pendulum, DtClass::Pydantic] {
            let dt = fromutc(&z, &midnight, class).expect("in range");
            assert_eq!((dt.n.day, dt.n.hour, dt.n.minute, dt.fold), (29, 0, 0, 1));
            assert!(dt.tz.is_none());
            assert_eq!(dt.class, class);
        }
    }

    fn in_c_zone<T>(tz: &str, f: impl FnOnce() -> T) -> T {
        use crate::context::{Clock, Context, Environ, with_context};
        let ctx = Context::new(
            crate::tzdb::TzSource::Bundled,
            Environ::tz(tz),
            Clock::Frozen(1_718_446_830_123_456),
        );
        with_context(ctx, f)
    }

    #[test]
    fn previous_day_that_never_comes() {
        // pendulum 3.3.0 loops for ever here: 2011-12-30 does not exist in Pacific/Apia, so
        // subtracting a day from 2011-12-31 00:00 gives 2011-12-31 00:00 again. Measured
        // with a time limit of 10 s for each of these calls.
        let apia = TzArg::Name("Pacific/Apia".to_string());
        // pendulum.datetime(2011, 12, day, 12, tz="Pacific/Apia", fold=fold).start_of("week")
        for (day, fold) in [(30, 1), (31, 0), (31, 1)] {
            let dt = DateTime::create(
                2011,
                12,
                day,
                12,
                0,
                0,
                0,
                Some(&apia),
                fold,
                false,
                DtClass::Pendulum,
            )
            .unwrap();
            let e = dt.start_of("week").unwrap_err();
            assert_eq!(e.kind, Kind::DoesNotReturn, "{day} fold {fold}: {e}");
        }
        // pendulum.DateTime(2011, 12, 30, 12, tzinfo=timezone("Pacific/Apia"), fold=fold):
        // fold 0 returns 2011-12-26 00:00 -10:00, fold 1 loops.
        let zone = tz::timezone("Pacific/Apia").unwrap();
        let n = Naive::new(2011, 12, 30, 12, 0, 0, 0).unwrap();
        let week = DateTime::new(n, 0, Some(zone.clone()), DtClass::Pendulum)
            .start_of("week")
            .unwrap();
        assert_eq!((week.n.day, week.n.hour), (26, 0));
        let e = DateTime::new(n, 1, Some(zone), DtClass::Pendulum)
            .start_of("week")
            .unwrap_err();
        assert_eq!(e.kind, Kind::DoesNotReturn, "{e}");
    }

    #[test]
    fn naive_astimezone_in_gap_and_fold() {
        // datetime.datetime(*fields, fold=fold).astimezone(datetime.UTC) with TZ set and
        // TZDIR the tzdata package (CPython 3.13, glibc 2.43).
        let cases = [
            ("America/New_York", (2024, 3, 10, 2, 30), 0, (10, 7, 30)),
            ("America/New_York", (2024, 3, 10, 2, 30), 1, (10, 6, 30)),
            ("America/New_York", (2024, 11, 3, 1, 30), 0, (3, 5, 30)),
            ("America/New_York", (2024, 11, 3, 1, 30), 1, (3, 6, 30)),
            ("Australia/Lord_Howe", (2024, 10, 6, 2, 15), 0, (5, 15, 45)),
            ("Australia/Lord_Howe", (2024, 10, 6, 2, 15), 1, (5, 15, 15)),
            ("Australia/Lord_Howe", (2024, 4, 7, 1, 45), 0, (6, 14, 45)),
            ("Australia/Lord_Howe", (2024, 4, 7, 1, 45), 1, (6, 15, 15)),
        ];
        for (tz, (y, mo, d, h, mi), fold, want) in cases {
            let utc = in_c_zone(tz, || {
                let n = Naive::new(y, mo, d, h, mi, 0, 0).unwrap();
                let dt = DateTime::new(n, fold, None, DtClass::Stdlib);
                dt.std_astimezone(&tz::std_utc()).unwrap()
            });
            assert_eq!(
                (utc.n.day, utc.n.hour, utc.n.minute),
                want,
                "{tz} {d} fold {fold}"
            );
        }
    }

    #[test]
    fn the_year_takes_the_c_int_check_first() {
        let message = |year| Naive::new(year, 1, 1, 0, 0, 0, 0).map_err(|e| (e.kind, e.message));
        assert_eq!(
            message(2_147_483_647),
            Err((
                Kind::ValueError,
                "year 2147483647 is out of range".to_owned()
            ))
        );
        assert_eq!(
            message(2_147_483_648),
            Err((
                Kind::OverflowError,
                "signed integer is greater than maximum".to_owned()
            ))
        );
        assert_eq!(
            message(-2_147_483_649),
            Err((
                Kind::OverflowError,
                "signed integer is less than minimum".to_owned()
            ))
        );
        assert_eq!(
            message(-2_147_483_648),
            Err((
                Kind::ValueError,
                "year -2147483648 is out of range".to_owned()
            ))
        );
    }
}
