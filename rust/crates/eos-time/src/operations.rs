//! Operations of EOS callers on the values of `datetimeutil` (`src/akkudoktoreos`):
//! `strftime` and the `to_*_string` methods, date arithmetic and differences, the hash of
//! a date-time, `Time` arithmetic and order, and `Duration` totals, products and
//! quotients. Each follows CPython 3.13 (`Modules/_datetimemodule.c`) or pendulum 3.3.0
//! (`date.py`, `datetime.py`, `time.py`, `duration.py`, `interval.py`).

use std::cmp::Ordering;

use crate::calendar;
use crate::datetime::{Date, DateClass, DateTime, DtClass, Naive, Time, TimeClass, Units, py_int};
use crate::duration::{DurClass, Duration, date_interval};
use crate::error::{Kind, PyError, PyResult};
use crate::formatter::{self, Target};
use crate::pyint::{self, BigInt};
use crate::strftime::{self, Source, Tm};
use crate::timedelta::{Num, TimeDelta};
use crate::tz;

fn zero_division() -> PyError {
    PyError::new(
        Kind::ZeroDivisionError,
        "integer division or modulo by zero",
    )
}

fn timedelta_name(d: &Duration) -> &'static str {
    match d.class {
        DurClass::Timedelta => "datetime.timedelta",
        DurClass::Pendulum => "Duration",
        DurClass::Pydantic => "Duration",
        DurClass::Interval => "Interval",
    }
}

fn no_attribute(d: &Duration, name: &str) -> PyError {
    PyError::new(
        Kind::AttributeError,
        format!("'{}' object has no attribute '{name}'", timedelta_name(d)),
    )
}

// ---------------------------------------------------------------- dates

impl Date {
    /// `date.timetuple()`.
    pub fn timetuple(&self) -> Tm {
        Tm {
            year: self.year,
            month: self.month,
            day: self.day,
            hour: 0,
            minute: 0,
            second: 0,
            weekday: self.weekday(),
            yday: (calendar::days_before_month(self.year, self.month) + i64::from(self.day)) as u32,
            isdst: -1,
        }
    }

    /// `date.strftime(format)`.
    ///
    /// # Errors
    ///
    /// `NotImplementedError` for the directives of [`crate::strftime`] that are not ported.
    pub fn strftime(&self, format: &str) -> PyResult<String> {
        strftime::wrap_strftime(
            format,
            &Source {
                tm: self.timetuple(),
                microsecond: 0,
                utcoffset: &|| Ok(None),
                tzname: &|| Ok(None),
            },
        )
    }

    /// pendulum's `to_date_string()`: `strftime("%Y-%m-%d")`.
    ///
    /// # Errors
    ///
    /// As `strftime`.
    pub fn to_date_string(&self) -> PyResult<String> {
        self.require_pendulum("to_date_string")?;
        self.strftime("%Y-%m-%d")
    }

    /// pendulum's `to_formatted_date_string()`: `strftime("%b %d, %Y")`.
    ///
    /// # Errors
    ///
    /// As `strftime`.
    pub fn to_formatted_date_string(&self) -> PyResult<String> {
        self.require_pendulum("to_formatted_date_string")?;
        self.strftime("%b %d, %Y")
    }

    fn plus_days(&self, days: i64) -> PyResult<Date> {
        let n = Naive::date(self.year, self.month, self.day).add(&TimeDelta::new(
            Num::Int(days),
            Num::ZERO,
            Num::ZERO,
            Num::ZERO,
            Num::ZERO,
            Num::ZERO,
            Num::ZERO,
        )?)?;
        Ok(Date {
            year: n.year,
            month: n.month,
            day: n.day,
            class: self.class,
        })
    }

    /// `date + delta`: the days of the timedelta for `datetime.date`, pendulum's
    /// `_add_timedelta` (years, months, weeks and remaining days of a `Duration`) for its
    /// dates.
    ///
    /// # Errors
    ///
    /// `OverflowError` "date value out of range", and the errors of `Date.add`.
    pub fn plus(&self, delta: &Duration) -> PyResult<Date> {
        self.shift(delta, 1)
    }

    /// `date - delta`, as `plus`.
    ///
    /// # Errors
    ///
    /// As `plus`.
    pub fn minus(&self, delta: &Duration) -> PyResult<Date> {
        self.shift(delta, -1)
    }

    fn shift(&self, delta: &Duration, sign: i64) -> PyResult<Date> {
        match (self.class, delta.class) {
            (DateClass::Stdlib, _) => {
                // add_date_timedelta: the C days of the timedelta, negated for `-`.
                self.plus_days(delta.td.days() * sign)
            }
            (_, DurClass::Timedelta) => {
                let days = Num::Int(delta.td.days());
                if sign > 0 {
                    self.add(0, 0, Num::ZERO, days)
                } else {
                    self.subtract(0, 0, Num::ZERO, days)
                }
            }
            _ => {
                let (y, m, w, d) = (
                    delta.years(),
                    delta.months(),
                    Num::Int(delta.weeks()),
                    Num::Int(delta.remaining_days()),
                );
                if sign > 0 {
                    self.add(y, m, w, d)
                } else {
                    self.subtract(y, m, w, d)
                }
            }
        }
    }

    /// `self - other` of dates: a `timedelta` of days for `datetime.date`, pendulum's
    /// `Interval(other, self)` for its dates.
    ///
    /// # Errors
    ///
    /// As the `Interval` constructor.
    pub fn minus_date(&self, other: &Date) -> PyResult<Duration> {
        match self.class {
            DateClass::Stdlib => Ok(Duration::timedelta(TimeDelta::new(
                Num::Int(self.toordinal() - other.toordinal()),
                Num::ZERO,
                Num::ZERO,
                Num::ZERO,
                Num::ZERO,
                Num::ZERO,
                Num::ZERO,
            )?)),
            _ => {
                let start = Date {
                    class: self.class,
                    ..*other
                };
                let end = Date {
                    class: DateClass::Pendulum,
                    ..*self
                };
                date_interval(&start, &end, false)
            }
        }
    }

    /// pendulum's `Date.diff(dt, abs)`: `Interval(self, Date(dt), absolute=abs)`.
    ///
    /// # Errors
    ///
    /// As the `Interval` constructor.
    pub fn diff(&self, other: &Date, absolute: bool) -> PyResult<Duration> {
        self.require_pendulum("diff")?;
        let end = Date {
            class: DateClass::Pendulum,
            ..*other
        };
        date_interval(self, &end, absolute)
    }
}

// ---------------------------------------------------------------- date-times

/// A key of a date-time that agrees with Python's `==` and `hash()`: the fields of a naive
/// value, the UTC instant (with the offset of fold 0) of an aware one (`datetime_hash`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum DateTimeKey {
    /// A naive date-time: year, month, day, hour, minute, second, microsecond.
    Naive(i64, u32, u32, u32, u32, u32, u32),
    /// An aware date-time: microseconds since 0001-01-01 UTC.
    Aware(i128),
}

impl DateTime {
    /// `datetime.timetuple()`: the local fields and the flag of `dst()`.
    ///
    /// # Errors
    ///
    /// The errors of `dst()`.
    pub fn timetuple(&self) -> PyResult<Tm> {
        let isdst = match self.dst()? {
            None => -1,
            Some(d) => i32::from(d.is_nonzero()),
        };
        let n = &self.n;
        Ok(Tm {
            year: n.year,
            month: n.month,
            day: n.day,
            hour: n.hour,
            minute: n.minute,
            second: n.second,
            weekday: n.weekday(),
            yday: (calendar::days_before_month(n.year, n.month) + i64::from(n.day)) as u32,
            isdst,
        })
    }

    /// `datetime.strftime(format)`.
    ///
    /// # Errors
    ///
    /// The errors of `dst()` and `utcoffset()`, and `NotImplementedError` for the
    /// directives of [`crate::strftime`] that are not ported.
    pub fn strftime(&self, format: &str) -> PyResult<String> {
        let tm = self.timetuple()?;
        strftime::wrap_strftime(
            format,
            &Source {
                tm,
                microsecond: self.n.microsecond,
                utcoffset: &|| self.utcoffset(),
                tzname: &|| Ok(self.tzname()),
            },
        )
    }

    fn require_pendulum_method(&self, name: &str) -> PyResult<()> {
        if self.class == DtClass::Stdlib {
            return Err(PyError::new(
                Kind::AttributeError,
                format!("'datetime.datetime' object has no attribute '{name}'"),
            ));
        }
        Ok(())
    }

    fn pendulum_format(&self, fmt: &str) -> PyResult<String> {
        formatter::format(Target::DateTime(self), fmt)
    }

    /// `to_time_string()`.
    ///
    /// # Errors
    ///
    /// As pendulum's `format`.
    pub fn to_time_string(&self) -> PyResult<String> {
        self.require_pendulum_method("to_time_string")?;
        self.pendulum_format("HH:mm:ss")
    }

    /// `to_datetime_string()`.
    ///
    /// # Errors
    ///
    /// As pendulum's `format`.
    pub fn to_datetime_string(&self) -> PyResult<String> {
        self.require_pendulum_method("to_datetime_string")?;
        self.pendulum_format("YYYY-MM-DD HH:mm:ss")
    }

    /// `to_day_datetime_string()`.
    ///
    /// # Errors
    ///
    /// As pendulum's `format`.
    pub fn to_day_datetime_string(&self) -> PyResult<String> {
        self.require_pendulum_method("to_day_datetime_string")?;
        self.pendulum_format("ddd, MMM D, YYYY h:mm A")
    }

    /// `to_atom_string()`, `to_w3c_string()` (`YYYY-MM-DDTHH:mm:ssZ`).
    ///
    /// # Errors
    ///
    /// As pendulum's `format`.
    pub fn to_atom_string(&self) -> PyResult<String> {
        self.require_pendulum_method("to_atom_string")?;
        self.pendulum_format("YYYY-MM-DDTHH:mm:ssZ")
    }

    /// `to_w3c_string()`.
    ///
    /// # Errors
    ///
    /// As pendulum's `format`.
    pub fn to_w3c_string(&self) -> PyResult<String> {
        self.require_pendulum_method("to_w3c_string")?;
        self.pendulum_format("YYYY-MM-DDTHH:mm:ssZ")
    }

    /// `to_cookie_string()`.
    ///
    /// # Errors
    ///
    /// As pendulum's `format`.
    pub fn to_cookie_string(&self) -> PyResult<String> {
        self.require_pendulum_method("to_cookie_string")?;
        self.pendulum_format("dddd, DD-MMM-YYYY HH:mm:ss zz")
    }

    /// `to_rfc822_string()`, also `to_rfc1036_string()`.
    ///
    /// # Errors
    ///
    /// As pendulum's `format`.
    pub fn to_rfc822_string(&self) -> PyResult<String> {
        self.require_pendulum_method("to_rfc822_string")?;
        self.pendulum_format("ddd, DD MMM YY HH:mm:ss ZZ")
    }

    /// `to_rfc850_string()`.
    ///
    /// # Errors
    ///
    /// As pendulum's `format`.
    pub fn to_rfc850_string(&self) -> PyResult<String> {
        self.require_pendulum_method("to_rfc850_string")?;
        self.pendulum_format("dddd, DD-MMM-YY HH:mm:ss zz")
    }

    /// `to_rfc1036_string()`.
    ///
    /// # Errors
    ///
    /// As pendulum's `format`.
    pub fn to_rfc1036_string(&self) -> PyResult<String> {
        self.require_pendulum_method("to_rfc1036_string")?;
        self.pendulum_format("ddd, DD MMM YY HH:mm:ss ZZ")
    }

    /// `to_rfc1123_string()`, also `to_rfc2822_string()` and `to_rss_string()`.
    ///
    /// # Errors
    ///
    /// As pendulum's `format`.
    pub fn to_rfc1123_string(&self) -> PyResult<String> {
        self.require_pendulum_method("to_rfc1123_string")?;
        self.pendulum_format("ddd, DD MMM YYYY HH:mm:ss ZZ")
    }

    /// `to_rfc2822_string()`.
    ///
    /// # Errors
    ///
    /// As pendulum's `format`.
    pub fn to_rfc2822_string(&self) -> PyResult<String> {
        self.require_pendulum_method("to_rfc2822_string")?;
        self.pendulum_format("ddd, DD MMM YYYY HH:mm:ss ZZ")
    }

    /// `to_rss_string()`.
    ///
    /// # Errors
    ///
    /// As pendulum's `format`.
    pub fn to_rss_string(&self) -> PyResult<String> {
        self.require_pendulum_method("to_rss_string")?;
        self.pendulum_format("ddd, DD MMM YYYY HH:mm:ss ZZ")
    }

    /// `to_rfc3339_string()`: `isoformat("T")`.
    ///
    /// # Errors
    ///
    /// As `isoformat`.
    pub fn to_rfc3339_string(&self) -> PyResult<String> {
        self.require_pendulum_method("to_rfc3339_string")?;
        self.isoformat('T')
    }

    /// `to_date_string()` (of `Date`): `strftime("%Y-%m-%d")`.
    ///
    /// # Errors
    ///
    /// As `strftime`.
    pub fn to_date_string(&self) -> PyResult<String> {
        self.require_pendulum_method("to_date_string")?;
        self.strftime("%Y-%m-%d")
    }

    /// `to_formatted_date_string()` (of `Date`): `strftime("%b %d, %Y")`.
    ///
    /// # Errors
    ///
    /// As `strftime`.
    pub fn to_formatted_date_string(&self) -> PyResult<String> {
        self.require_pendulum_method("to_formatted_date_string")?;
        self.strftime("%b %d, %Y")
    }

    /// The key of `hash(self)` (`datetime_hash`): two date-times that Python finds equal
    /// have the same key.
    ///
    /// # Errors
    ///
    /// The errors of `utcoffset()`.
    pub fn hash_key(&self) -> PyResult<DateTimeKey> {
        let fold0 = DateTime {
            fold: 0,
            ..self.clone()
        };
        let n = &self.n;
        match fold0.utcoffset()? {
            None => Ok(DateTimeKey::Naive(
                n.year,
                n.month,
                n.day,
                n.hour,
                n.minute,
                n.second,
                n.microsecond,
            )),
            Some(offset) => {
                let days = calendar::ymd_to_ordinal(n.year, n.month, n.day);
                let us = (i128::from(days) * 86_400
                    + i128::from(n.hour * 3600 + n.minute * 60 + n.second))
                    * 1_000_000
                    + i128::from(n.microsecond);
                Ok(DateTimeKey::Aware(us - offset.total_microseconds()))
            }
        }
    }
}

// ---------------------------------------------------------------- times

impl Time {
    /// `time.strftime(format)`: the `struct tm` of 1900-01-01 with these fields.
    ///
    /// # Errors
    ///
    /// The errors of `utcoffset()`, and `NotImplementedError` for the directives of
    /// [`crate::strftime`] that are not ported.
    pub fn strftime(&self, format: &str) -> PyResult<String> {
        strftime::wrap_strftime(
            format,
            &Source {
                tm: Tm {
                    year: 1900,
                    month: 1,
                    day: 1,
                    hour: self.hour,
                    minute: self.minute,
                    second: self.second,
                    weekday: 0,
                    yday: 1,
                    isdst: -1,
                },
                microsecond: self.microsecond,
                utcoffset: &|| self.utcoffset(),
                tzname: &|| Ok(self.tz.as_ref().and_then(|t| t.tzname(None))),
            },
        )
    }

    /// `<`, `<=`, `>`, `>=` of times (`time_richcompare`): the fields when both have the
    /// same tzinfo or equal offsets, else the times minus their offsets.
    ///
    /// # Errors
    ///
    /// `TypeError` "can't compare offset-naive and offset-aware times", and the errors of
    /// `utcoffset()`.
    pub fn py_cmp(&self, other: &Time) -> PyResult<Ordering> {
        let fields = |t: &Time| (t.hour, t.minute, t.second, t.microsecond);
        let same_tz = match (&self.tz, &other.tz) {
            (None, None) => true,
            (Some(a), Some(b)) => a.is(b),
            _ => false,
        };
        if same_tz {
            return Ok(fields(self).cmp(&fields(other)));
        }
        let (o1, o2) = (self.utcoffset()?, other.utcoffset()?);
        match (o1, o2) {
            (None, None) => Ok(fields(self).cmp(&fields(other))),
            (Some(a), Some(b)) if a == b => Ok(fields(self).cmp(&fields(other))),
            (Some(a), Some(b)) => {
                let secs = |t: &Time, o: &TimeDelta| {
                    i64::from(t.hour * 3600 + t.minute * 60 + t.second)
                        - o.days() * 86400
                        - o.seconds()
                };
                let diff = secs(self, &a) - secs(other, &b);
                let diff = if diff == 0 {
                    i64::from(self.microsecond) - i64::from(other.microsecond) - a.microseconds()
                        + b.microseconds()
                } else {
                    diff
                };
                Ok(diff.cmp(&0))
            }
            _ => Err(PyError::type_error(
                "can't compare offset-naive and offset-aware times",
            )),
        }
    }

    /// pendulum's `Time.add(hours, minutes, seconds, microseconds)`:
    /// `DateTime.EPOCH.at(...).add(...).time()`, a naive `pendulum.Time`.
    ///
    /// # Errors
    ///
    /// `AttributeError` for a `datetime.time`, and the errors of `DateTime.add`.
    pub fn add(&self, hours: Num, minutes: Num, seconds: Num, microseconds: Num) -> PyResult<Time> {
        self.shifted(hours, minutes, seconds, microseconds, false, "add")
    }

    /// pendulum's `Time.subtract(...)`.
    ///
    /// # Errors
    ///
    /// As `add`.
    pub fn subtract(
        &self,
        hours: Num,
        minutes: Num,
        seconds: Num,
        microseconds: Num,
    ) -> PyResult<Time> {
        self.shifted(hours, minutes, seconds, microseconds, true, "subtract")
    }

    fn shifted(
        &self,
        hours: Num,
        minutes: Num,
        seconds: Num,
        microseconds: Num,
        back: bool,
        name: &str,
    ) -> PyResult<Time> {
        if self.class == TimeClass::Stdlib {
            return Err(PyError::new(
                Kind::AttributeError,
                format!("'datetime.time' object has no attribute '{name}'"),
            ));
        }
        let epoch = DateTime::new(
            Naive::date(1970, 1, 1),
            0,
            Some(tz::utc()),
            DtClass::Pendulum,
        );
        let at = epoch.at(
            i64::from(self.hour),
            i64::from(self.minute),
            i64::from(self.second),
            i64::from(self.microsecond),
        )?;
        let units = Units {
            hours,
            minutes,
            seconds,
            microseconds,
            ..Units::default()
        };
        let dt = if back {
            at.subtract(&units)?
        } else {
            at.add(&units)?
        };
        Ok(dt.time())
    }

    fn unsupported(&self, op: char, other: &str) -> PyError {
        PyError::type_error(format!(
            "unsupported operand type(s) for {op}: 'datetime.time' and '{other}'"
        ))
    }

    /// `time + delta`: pendulum's `add_timedelta`; a `datetime.time` has no `+`.
    ///
    /// # Errors
    ///
    /// `TypeError` "Cannot add timedelta with days to Time.", `TypeError` "unsupported
    /// operand type(s)" for a `datetime.time`.
    pub fn plus(&self, delta: &Duration) -> PyResult<Time> {
        if self.class == TimeClass::Stdlib {
            return Err(self.unsupported('+', timedelta_name(delta)));
        }
        if delta.td.days() != 0 {
            return Err(PyError::type_error(
                "Cannot add timedelta with days to Time.",
            ));
        }
        self.add(
            Num::ZERO,
            Num::ZERO,
            Num::Int(delta.td.seconds()),
            Num::Int(delta.td.microseconds()),
        )
    }

    /// `time - delta` (pendulum's `subtract_timedelta`).
    ///
    /// # Errors
    ///
    /// `TypeError` "Cannot subtract timedelta with days to Time.", `TypeError`
    /// "unsupported operand type(s)" for a `datetime.time`.
    pub fn minus(&self, delta: &Duration) -> PyResult<Time> {
        if self.class == TimeClass::Stdlib {
            return Err(self.unsupported('-', timedelta_name(delta)));
        }
        if delta.td.days() != 0 {
            return Err(PyError::type_error(
                "Cannot subtract timedelta with days to Time.",
            ));
        }
        self.subtract(
            Num::ZERO,
            Num::ZERO,
            Num::Int(delta.td.seconds()),
            Num::Int(delta.td.microseconds()),
        )
    }

    /// `self - other` of times: pendulum's `other.diff(self, False)` (`__sub__`, or
    /// `__rsub__` of a pendulum `other` when `self` is a `datetime.time`), a `Duration` of
    /// the whole seconds.
    ///
    /// # Errors
    ///
    /// `TypeError` "Cannot subtract aware times to or from Time." for an aware operand,
    /// `TypeError` "unsupported operand type(s)" for two `datetime.time`.
    pub fn minus_time(&self, other: &Time) -> PyResult<Duration> {
        let aware = || PyError::type_error("Cannot subtract aware times to or from Time.");
        match (self.class, other.class) {
            (TimeClass::Stdlib, TimeClass::Stdlib) => {
                return Err(self.unsupported('-', "datetime.time"));
            }
            // `other.__rsub__(self)` checks `self`, then `__sub__` checks `other`.
            (TimeClass::Stdlib, _) if self.tz.is_some() => return Err(aware()),
            _ => {}
        }
        if other.tz.is_some() {
            return Err(aware());
        }
        let secs = |t: &Time| i64::from(t.hour * 3600 + t.minute * 60 + t.second);
        let z = Num::ZERO;
        Duration::new(
            z,
            z,
            Num::Int((secs(self) - secs(other)) * 1_000_000),
            z,
            z,
            z,
            z,
            0,
            0,
            DurClass::Pendulum,
        )
    }
}

// ---------------------------------------------------------------- durations

/// `2 ** k`.
fn two_pow(k: u32) -> BigInt {
    let mut v = BigInt::from(1);
    let mut k = k;
    while k > 0 {
        let step = k.min(62);
        v = v.mul_i64(1 << step);
        k -= step;
    }
    v
}

/// pendulum's `_divide_and_round(x, m * 2**e)` (`divmod_near` of `Objects/longobject.c`):
/// the quotient rounded half to even.
fn div_round(x: &BigInt, m: i64, e: u32) -> PyResult<BigInt> {
    if m == 0 {
        return Err(zero_division());
    }
    // divmod(x, d) for d < 0 has the quotient of divmod(-x, -d). Factors of two of |m| move
    // to `e`, so |m| fits `i64` (also for `i64::MIN`).
    let x = if m < 0 { x.neg() } else { x.clone() };
    let (mut magnitude, mut e) = (m.unsigned_abs(), e);
    while magnitude % 2 == 0 {
        magnitude /= 2;
        e += 1;
    }
    let m = magnitude as i64;
    let mut q = x.clone();
    let mut left = e;
    while left > 0 {
        let step = left.min(62);
        q = q.divmod_i64(1 << step).0;
        left -= step;
    }
    let q = q.divmod_i64(m).0;
    let d = two_pow(e).mul_i64(m);
    let r = x.sub(&q.mul(&d));
    let r2 = r.add(&r);
    if r2 > d || (r2 == d && q.divmod_i64(2).1 != 0) {
        Ok(q.add(&BigInt::from(1)))
    } else {
        Ok(q)
    }
}

/// `float.as_integer_ratio()` as `m * 2**e` with `m` odd (or zero).
fn integer_ratio(x: f64) -> PyResult<(i64, i32)> {
    if x.is_nan() {
        return Err(PyError::value("cannot convert NaN to integer ratio"));
    }
    if x.is_infinite() {
        return Err(PyError::overflow(
            "cannot convert Infinity to integer ratio",
        ));
    }
    if x == 0.0 {
        return Ok((0, 0));
    }
    let bits = x.to_bits();
    let exponent = ((bits >> 52) & 0x7ff) as i32;
    let fraction = (bits & ((1 << 52) - 1)) as i64;
    let (mut m, mut e) = if exponent == 0 {
        (fraction, -1074)
    } else {
        (fraction | (1 << 52), exponent - 1075)
    };
    while m % 2 == 0 {
        m /= 2;
        e += 1;
    }
    Ok((if x < 0.0 { -m } else { m }, e))
}

/// `_divide_and_round(x * a, b)` for the ratio `a / b` of `m * 2**e`.
fn times_ratio(x: &BigInt, (m, e): (i64, i32)) -> PyResult<BigInt> {
    let xm = x.mul_i64(m);
    if e >= 0 {
        return Ok(xm.mul(&two_pow(e as u32)));
    }
    div_round(&xm, 1, e.unsigned_abs())
}

/// `_divide_and_round(x * b, a)` for the ratio `a / b` of `m * 2**e`.
fn over_ratio(x: &BigInt, (m, e): (i64, i32)) -> PyResult<BigInt> {
    if e >= 0 {
        return div_round(x, m, e as u32);
    }
    div_round(&x.mul(&two_pow(e.unsigned_abs())), m, 0)
}

/// Python's `divmod` of ints (floor) for an `i64` divisor.
fn floor_div_big(a: &BigInt, d: i64) -> BigInt {
    a.divmod_i64(d).0
}

/// Python's `divmod` of floats (`float_divmod`).
fn float_divmod(vx: f64, wx: f64) -> PyResult<(f64, f64)> {
    if wx == 0.0 {
        return Err(PyError::new(Kind::ZeroDivisionError, "float divmod()"));
    }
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
        let f = div.floor();
        if div - f > 0.5 { f + 1.0 } else { f }
    } else {
        0.0_f64.copysign(vx / wx)
    };
    Ok((floordiv, m))
}

/// `_divide_and_round(int, float)` of pendulum (the months of `Duration / float`).
fn divide_and_round_float(a: i64, b: f64) -> PyResult<BigInt> {
    let (q, r) = float_divmod(a as f64, b)?;
    let q = BigInt::from_f64(q)?;
    let r = r * 2.0;
    let greater = if b > 0.0 { r > b } else { r < b };
    if greater || (r == b && q.divmod_i64(2).1 == 1) {
        Ok(q.add(&BigInt::from(1)))
    } else {
        Ok(q)
    }
}

/// Python's `int / int` (correctly rounded).
fn int_true_divide(a: i128, b: i128) -> PyResult<f64> {
    if b == 0 {
        return Err(PyError::new(Kind::ZeroDivisionError, "division by zero"));
    }
    const EXACT: u128 = 1 << 53;
    let (n, d) = (a.unsigned_abs(), b.unsigned_abs());
    let negative = (a < 0) != (b < 0);
    if n <= EXACT && d <= EXACT {
        return Ok(a as f64 / b as f64);
    }
    if n == 0 {
        return Ok(if negative { -0.0 } else { 0.0 });
    }
    let bits = |x: u128| i64::from(128 - x.leading_zeros());
    // q = floor(n * 2**s / d) with 55 or 56 bits; `sticky` when a remainder is left.
    let s = 55 - (bits(n) - bits(d));
    let (mut q, sticky) = if s >= 0 {
        let (mut q, mut r) = (n / d, n % d);
        for _ in 0..s {
            q *= 2;
            r *= 2;
            if r >= d {
                r -= d;
                q += 1;
            }
        }
        (q, r != 0)
    } else {
        let t = (-s) as u32;
        let whole = n / d;
        (whole >> t, n % d != 0 || whole & ((1 << t) - 1) != 0)
    };
    let extra = bits(q) - 53;
    let mut scale = -s;
    if extra > 0 {
        let low = q & ((1 << extra) - 1);
        let half = 1 << (extra - 1);
        q >>= extra;
        if low > half || (low == half && (sticky || q % 2 == 1)) {
            q += 1;
        }
        scale += extra;
    }
    // `2**scale` is normal: `n / d` lies within `[2**-127, 2**128)`.
    let value = q as f64 * f64::from_bits(((1023 + scale) as u64) << 52);
    Ok(if negative { -value } else { value })
}

impl Duration {
    /// pendulum's `_to_microseconds()`: `(_days * 86400 + _seconds) * 10**6 + _microseconds`.
    fn pendulum_microseconds(&self) -> i128 {
        (i128::from(self.days_attr()) * 86_400 + i128::from(self.seconds_attr())) * 1_000_000
            + i128::from(self.microseconds_attr())
    }

    fn days_attr(&self) -> i64 {
        self.p_days
    }

    fn seconds_attr(&self) -> i64 {
        self.p_seconds
    }

    fn microseconds_attr(&self) -> i64 {
        self.p_microseconds
    }

    fn is_pendulum(&self) -> bool {
        self.class != DurClass::Timedelta
    }

    /// `Interval.as_duration()`: `Duration(seconds=self.total_seconds())`; other values
    /// stay.
    fn operand(&self) -> PyResult<Duration> {
        if self.class == DurClass::Interval {
            Duration::from_seconds(Num::Float(self.total_seconds()))
        } else {
            Ok(self.clone())
        }
    }

    /// `self.__class__(0, 0, us, years=years, months=months)`, or a `timedelta` of `us`.
    ///
    /// The `timedelta` part holds `years * 365 + months * 30` days plus `us`, as
    /// `Duration.__new__` builds it. `_signature` keeps `microseconds=us`, which only
    /// `DateTime + Duration` reads (`add(**_signature)`); `add_duration` first moves
    /// microseconds into seconds, minutes, hours and days. Beyond 64 bits the signature
    /// holds that split instead: whole seconds and microseconds without years and months
    /// (the `timedelta` bounds them), else days, seconds and microseconds (years and months
    /// already make `add` take its calendar path, so days change nothing).
    ///
    /// # Errors
    ///
    /// The `OverflowError` of the `timedelta`; `NotImplementedError` when years, months or
    /// the days of the signature exceed 64 bits (a `Duration` whose years cancel its days).
    fn of_microseconds(&self, us: &BigInt, years: &BigInt, months: &BigInt) -> PyResult<Duration> {
        if self.class == DurClass::Timedelta {
            return Ok(Duration::timedelta(TimeDelta::from_big_microseconds(us)?));
        }
        let extra = years.mul_i64(365).add(&months.mul_i64(30));
        let td = TimeDelta::from_big_microseconds(&extra.mul_i64(86_400_000_000).add(us))?;
        // `self.total_seconds() - (years * 365 + months * 30) * SECONDS_PER_DAY`.
        extra.mul_i64(86_400).to_f64()?;
        let (years, months) = (wide_years(years)?, wide_years(months)?);
        let z = Num::ZERO;
        let (days, seconds, microseconds) = match us.to_i64() {
            Some(v) => (z, z, Num::Int(v)),
            None => {
                let sign = if us.is_negative() { -1 } else { 1 };
                let (whole, micro) = us.abs().divmod_i64(1_000_000);
                let (days, rest) = if years == 0 && months == 0 {
                    (BigInt::zero(), small(&whole)?)
                } else {
                    let (days, rest) = whole.divmod_i64(86_400);
                    (days, rest)
                };
                let days = days.to_i64().ok_or_else(|| {
                    PyError::new(
                        Kind::NotImplementedError,
                        "a pendulum.Duration whose _signature days exceed 64 bits is not ported",
                    )
                })?;
                (
                    Num::Int(days * sign),
                    Num::Int(rest * sign),
                    Num::Int(micro * sign),
                )
            }
        };
        let signature = Units {
            years,
            months,
            days,
            seconds,
            microseconds,
            ..Units::default()
        };
        Duration::from_timedelta(td, years, months, Some(signature), self.class)
    }

    /// `self + other` of two durations: `timedelta.__add__` of two `timedelta`s, else
    /// pendulum's `Duration.__add__`, `self.__class__(seconds=self.total_seconds() +
    /// other.total_seconds())`, whose `total_seconds()` round-trips through a float. The
    /// class is that of the left side; for a `timedelta` on the left Python calls the
    /// right side's `__radd__` (`= __add__`) first, so it is that of the right side. An
    /// `Interval` that adds is first `as_duration()`, a pendulum `Duration`; an `Interval`
    /// that is added keeps its own `total_seconds()`.
    ///
    /// # Errors
    ///
    /// The `OverflowError` of the result range (`days=1000000000; must have magnitude <=
    /// 999999999`).
    pub fn plus(&self, other: &Duration) -> PyResult<Duration> {
        let (left, right) = match (self.class, other.class) {
            (DurClass::Timedelta, DurClass::Timedelta) => {
                return Ok(Duration::timedelta(self.td.add(&other.td)?));
            }
            // `other.__radd__(self)`.
            (DurClass::Timedelta, _) => (other.operand()?, self),
            _ => (self.operand()?, other),
        };
        let z = Num::ZERO;
        let seconds = Num::Float(left.total_seconds() + right.total_seconds());
        Duration::new(z, seconds, z, z, z, z, z, 0, 0, left.class)
    }

    /// `self * other` (`timedelta.__mul__`, pendulum's `Duration.__mul__`; an `Interval`
    /// first becomes a `Duration`).
    ///
    /// # Errors
    ///
    /// `OverflowError` and `ValueError` of the float ratio and of the result range.
    pub fn mul(&self, other: Num) -> PyResult<Duration> {
        let d = self.operand()?;
        let zero = BigInt::from(0);
        match (d.is_pendulum(), other) {
            (true, Num::Int(k)) => {
                // Duration(years=_years * k, months=_months * k, seconds=_total * k)
                let (years, months) = (
                    i128::from(d.years) * i128::from(k),
                    i128::from(d.months) * i128::from(k),
                );
                let seconds = Num::Float(d.total * k as f64);
                let z = Num::ZERO;
                // Up to 2**128 days, which the seconds of `_total * k` can cancel.
                let extra = BigInt::from_i128(years)
                    .mul_i64(365)
                    .add(&BigInt::from_i128(months).mul_i64(30));
                let td = TimeDelta::with_big_days(&extra, seconds, z, z, z, z, z)?;
                let (years, months) = (
                    wide_years(&BigInt::from_i128(years))?,
                    wide_years(&BigInt::from_i128(months))?,
                );
                let signature = Units {
                    years,
                    months,
                    seconds,
                    ..Units::default()
                };
                Duration::from_timedelta(td, years, months, Some(signature), d.class)
            }
            (true, Num::Float(x)) => {
                let ratio = integer_ratio(x)?;
                let us = times_ratio(&BigInt::from_i128(d.pendulum_microseconds()), ratio)?;
                d.of_microseconds(&us, &zero, &zero)
            }
            (false, Num::Int(k)) => {
                let us = BigInt::from_i128(d.td.total_microseconds()).mul_i64(k);
                d.of_microseconds(&us, &zero, &zero)
            }
            (false, Num::Float(x)) => {
                let ratio = integer_ratio(x)?;
                let us = times_ratio(&BigInt::from_i128(d.td.total_microseconds()), ratio)?;
                d.of_microseconds(&us, &zero, &zero)
            }
        }
    }

    /// `self / other` for a number (`timedelta.__truediv__`, pendulum's
    /// `Duration.__truediv__`).
    ///
    /// # Errors
    ///
    /// `ZeroDivisionError`, the errors of the float ratio and of the result range.
    pub fn truediv(&self, other: Num) -> PyResult<Duration> {
        let d = self.operand()?;
        let zero = BigInt::from(0);
        let big = BigInt::from_i128;
        match (d.is_pendulum(), other) {
            (true, Num::Int(k)) => {
                let us = div_round(&big(d.pendulum_microseconds()), k, 0)?;
                let years = div_round(&BigInt::from(d.years), k, 0)?;
                let months = div_round(&BigInt::from(d.months), k, 0)?;
                d.of_microseconds(&us, &years, &months)
            }
            (true, Num::Float(x)) => {
                let ratio = integer_ratio(x)?;
                let us = over_ratio(&big(d.pendulum_microseconds()), ratio)?;
                let years = over_ratio(&BigInt::from(d.years), ratio)?;
                let months = divide_and_round_float(d.months, x)?;
                d.of_microseconds(&us, &years, &months)
            }
            (false, Num::Int(k)) => {
                let us = div_round(&big(d.td.total_microseconds()), k, 0)?;
                d.of_microseconds(&us, &zero, &zero)
            }
            (false, Num::Float(x)) => {
                let ratio = integer_ratio(x)?;
                let us = over_ratio(&big(d.td.total_microseconds()), ratio)?;
                d.of_microseconds(&us, &zero, &zero)
            }
        }
    }

    /// `self // other` for an int.
    ///
    /// # Errors
    ///
    /// `ZeroDivisionError` and the errors of the result range.
    pub fn floordiv(&self, other: i64) -> PyResult<Duration> {
        let d = self.operand()?;
        let zero = BigInt::from(0);
        if other == 0 {
            return Err(zero_division());
        }
        if d.is_pendulum() {
            let us = floor_div_big(&BigInt::from_i128(d.pendulum_microseconds()), other);
            // `-2**63 // -1` leaves 64 bits.
            let years = floor_div_big(&BigInt::from(d.years), other);
            let months = floor_div_big(&BigInt::from(d.months), other);
            d.of_microseconds(&us, &years, &months)
        } else {
            let us = floor_div_big(&BigInt::from_i128(d.td.total_microseconds()), other);
            d.of_microseconds(&us, &zero, &zero)
        }
    }

    /// The microseconds both operands of `self / other` and `self // other` read: pendulum's
    /// `other._to_microseconds()`, the timedelta's for `datetime.timedelta`.
    fn quotient_operands(&self, other: &Duration) -> PyResult<(i128, i128)> {
        let d = self.operand()?;
        if !d.is_pendulum() {
            return Ok((d.td.total_microseconds(), other.td.total_microseconds()));
        }
        if !other.is_pendulum() {
            return Err(no_attribute(other, "_to_microseconds"));
        }
        let o = other.operand_attrs();
        Ok((d.pendulum_microseconds(), o))
    }

    fn operand_attrs(&self) -> i128 {
        self.pendulum_microseconds()
    }

    /// `self / other` for durations: a float.
    ///
    /// # Errors
    ///
    /// `ZeroDivisionError` "division by zero"; `AttributeError` when a pendulum value
    /// divides a plain timedelta.
    pub fn truediv_duration(&self, other: &Duration) -> PyResult<f64> {
        let (a, b) = self.quotient_operands(other)?;
        int_true_divide(a, b)
    }

    /// `self // other` for durations: an int.
    ///
    /// # Errors
    ///
    /// As `truediv_duration`, with "integer division or modulo by zero".
    pub fn floordiv_duration(&self, other: &Duration) -> PyResult<i128> {
        let (a, b) = self.quotient_operands(other)?;
        if b == 0 {
            return Err(zero_division());
        }
        Ok(pyint::floor_div_128(a, b))
    }

    fn require_pendulum(&self, name: &str) -> PyResult<()> {
        if self.is_pendulum() {
            Ok(())
        } else {
            Err(no_attribute(self, name))
        }
    }

    /// `Interval.in_years()`.
    ///
    /// # Errors
    ///
    /// `AttributeError` for other values.
    pub fn in_years(&self) -> PyResult<i64> {
        match &self.interval {
            Some(_) => Ok(self.years()),
            None => Err(no_attribute(self, "in_years")),
        }
    }

    /// `Interval.in_months()`.
    ///
    /// # Errors
    ///
    /// `AttributeError` for other values.
    pub fn in_months(&self) -> PyResult<i64> {
        match &self.interval {
            Some(_) => Ok(self.years() * 12 + self.months()),
            None => Err(no_attribute(self, "in_months")),
        }
    }

    /// `in_weeks()`: `int(total_weeks())`, for an `Interval` its whole weeks of `in_days()`.
    ///
    /// # Errors
    ///
    /// `AttributeError` for a plain timedelta.
    pub fn in_weeks(&self) -> PyResult<i64> {
        self.require_pendulum("in_weeks")?;
        if self.interval.is_some() {
            let days = self.in_days()?;
            let sign = if days < 0 { -1 } else { 1 };
            return Ok(sign * (days.abs() / 7));
        }
        py_int(self.total_seconds() / 86400.0 / 7.0)
    }

    /// `in_days()`: `int(total_days())`, for an `Interval` the total days of the precise
    /// difference.
    ///
    /// # Errors
    ///
    /// `AttributeError` for a plain timedelta.
    pub fn in_days(&self) -> PyResult<i64> {
        self.require_pendulum("in_days")?;
        if let Some(i) = &self.interval {
            return Ok(i.delta.total_days);
        }
        py_int(self.total_seconds() / 86400.0)
    }

    /// `in_hours()`: `int(total_hours())`.
    ///
    /// # Errors
    ///
    /// `AttributeError` for a plain timedelta.
    pub fn in_hours(&self) -> PyResult<i64> {
        self.require_pendulum("in_hours")?;
        py_int(self.total_seconds() / 3600.0)
    }

    /// `in_minutes()`: `int(total_minutes())`.
    ///
    /// # Errors
    ///
    /// `AttributeError` for a plain timedelta.
    pub fn in_minutes(&self) -> PyResult<i64> {
        self.require_pendulum("in_minutes")?;
        py_int(self.total_seconds() / 60.0)
    }

    /// `in_seconds()`: `int(total_seconds())`.
    ///
    /// # Errors
    ///
    /// `AttributeError` for a plain timedelta.
    pub fn in_seconds(&self) -> PyResult<i64> {
        self.require_pendulum("in_seconds")?;
        py_int(self.total_seconds())
    }
}

/// Years or months of a `Duration` result: beyond 64 bits only when its `timedelta`
/// part is in range all the same, which needs a `Duration` built to cancel them.
fn wide_years(v: &BigInt) -> PyResult<i64> {
    v.to_i64().ok_or_else(|| {
        PyError::new(
            Kind::NotImplementedError,
            "a pendulum.Duration whose years or months exceed 64 bits is not ported",
        )
    })
}

fn small(v: &BigInt) -> PyResult<i64> {
    v.to_i64()
        .ok_or_else(|| PyError::overflow("Python int too large to convert to C long"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn true_division_rounds_like_python() {
        // Values checked with CPython 3.13.
        assert_eq!(int_true_divide(1, 3).ok(), Some(1.0 / 3.0));
        assert_eq!(
            int_true_divide(10_i128.pow(22) + 1, 3).ok(),
            Some(3.3333333333333335e21)
        );
        assert_eq!(
            int_true_divide(-(1 << 60) - 1, 1 << 7).ok(),
            Some(-9007199254740992.0)
        );
        assert!(int_true_divide(1, 0).is_err());
    }

    #[test]
    fn ratios() {
        // (1.5).as_integer_ratio() == (3, 2); (-0.1) == (-3602879701896397, 2**55).
        assert_eq!(integer_ratio(1.5).ok(), Some((3, -1)));
        assert_eq!(integer_ratio(-0.1).ok(), Some((-3602879701896397, -55)));
        // _divide_and_round(7, 2) == 4, (5, 2) == 2, (-7, 2) == -4, (7, -2) == -4.
        let r = |x: i64, m: i64| {
            div_round(&BigInt::from(x), m, 0)
                .ok()
                .and_then(|v| v.to_i64())
        };
        assert_eq!(
            (r(7, 2), r(5, 2), r(-7, 2), r(7, -2)),
            (Some(4), Some(2), Some(-4), Some(-4))
        );
    }

    #[test]
    fn dates_equal_across_classes() {
        let a = Date::new(2024, 1, 1, DateClass::Pendulum).ok();
        let b = Date::new(2024, 1, 1, DateClass::Stdlib).ok();
        assert_eq!(a, b);
    }

    fn pendulum(days: i64, years: i64) -> PyResult<Duration> {
        let z = Num::ZERO;
        Duration::new(
            Num::Int(days),
            z,
            z,
            z,
            z,
            z,
            z,
            years,
            0,
            DurClass::Pendulum,
        )
    }

    #[test]
    fn years_beyond_64_bits() {
        // pendulum.Duration(years=2**62) raises OverflowError "Python int too large to
        // convert to C int" (CPython 3.13, pendulum 3.3.0).
        let e = pendulum(0, 1 << 62).err().map(|e| (e.kind, e.message));
        let message = "Python int too large to convert to C int".to_owned();
        assert_eq!(e, Some((Kind::OverflowError, message)));
        // pendulum.Duration(years=2, days=-730) * 2**62 has years=2**63 and an empty
        // timedelta part: not ported.
        let product = pendulum(-730, 2).and_then(|d| d.mul(Num::Int(1 << 62)));
        assert_eq!(
            product.err().map(|e| e.kind),
            Some(Kind::NotImplementedError)
        );
    }

    #[test]
    fn months_of_minus_2_pow_63() {
        // d = pendulum.duration(years=758085372892173354, months=-2**63, days=30): the
        // timedelta part is 0 days. d // -1 has months 2**63; d * -2**63 a zero timedelta,
        // years -758085372892173354 * 2**63 and months 2**126 (CPython 3.13, pendulum
        // 3.3.0). Months beyond 64 bits are not ported.
        let z = Num::ZERO;
        let d = Duration::new(
            Num::Int(30),
            z,
            z,
            z,
            z,
            z,
            z,
            758_085_372_892_173_354,
            i64::MIN,
            DurClass::Pendulum,
        )
        .unwrap();
        assert_eq!(d.td, TimeDelta::ZERO);
        assert_eq!(
            d.in_words(),
            "758085372892173354 years -9223372036854775808 months 4 weeks 2 days"
        );
        for result in [d.floordiv(-1), d.mul(Num::Int(i64::MIN))] {
            assert_eq!(
                result.err().map(|e| e.kind),
                Some(Kind::NotImplementedError)
            );
        }
    }
}
