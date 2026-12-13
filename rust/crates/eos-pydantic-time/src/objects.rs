//! The date, time, duration and zone objects of EOS as values of `eos-pydantic`
//! (`ExtObject`): the classes of the standard library, of pendulum, of
//! `pydantic_extra_types.pendulum_dt` and EOS's `Time`, with the `repr`, `str`, `==` and
//! JSON text pydantic-core 2.50.5 gives them.

use std::any::Any;
use std::sync::Arc;

use eos_pydantic::value::{ExtObject, ExtValue, PyErrorValue, Value};
use eos_time::datetime::{Date, DateClass, DateTime, DtClass, Naive, Time, TimeClass};
use eos_time::datetimeutil::{self, Input};
use eos_time::duration::{DurClass, Duration};
use eos_time::error::PyResult;
use eos_time::tz::{Tz, ZoneClass};

use crate::speedate::{self, DisplayPanic};
use crate::value::exception;

/// The offset of `tzinfo.utcoffset(dt)` in whole seconds, as pydantic-core reads it
/// (`tz_offset_from_tzinfo`: `round(total_seconds())`, halves away from zero).
#[must_use]
pub fn offset_seconds(offset: Option<eos_time::timedelta::TimeDelta>) -> Option<i32> {
    // pydantic-core is Rust: `offset_seconds.round() as i32`.
    #[allow(clippy::disallowed_methods, clippy::cast_possible_truncation)]
    offset.map(|delta| delta.total_seconds().round() as i32)
}

/// `tzinfo.utcoffset(dt)` as pydantic-core calls it (`tz_offset_from_tzinfo`): on the
/// tzinfo, so without the range check of `datetime.utcoffset()`. pendulum's
/// `FixedTimezone.utcoffset` returns `timedelta(seconds=offset)` as it is, so
/// `FixedTimezone(86400)` serializes as `+24:00`, and an offset beyond `i32` saturates
/// (`round() as i32`): `FixedTimezone(2**31)` has `i32::MAX` seconds.
///
/// # Errors
///
/// What `utcoffset()` raises (a `ZoneInfo` offset of 24 hours or more).
fn tzinfo_offset(tz: Option<&Tz>, dt: Option<(&Naive, u8)>) -> PyResult<Option<i32>> {
    match tz {
        None => Ok(None),
        Some(Tz::Fixed(fixed)) => eos_time::timedelta::TimeDelta::from_whole_seconds(fixed.offset)
            .map(|delta| offset_seconds(Some(delta))),
        Some(tz) => tz.utcoffset(dt).map(offset_seconds),
    }
}

/// `pydatetime_as_datetime`: the speedate value of a date-time, `None` where
/// `tzinfo.utcoffset()` raises.
#[must_use]
pub fn as_speedate(dt: &DateTime) -> Option<speedate::DateTime> {
    try_as_speedate(dt).ok()
}

/// `pydatetime_as_datetime`: the speedate value of a date-time.
///
/// # Errors
///
/// What `tzinfo.utcoffset()` raises.
fn try_as_speedate(dt: &DateTime) -> PyResult<speedate::DateTime> {
    let offset = tzinfo_offset(dt.tz.as_ref(), Some((&dt.n, dt.fold)))?;
    let n = dt.n;
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    Ok(speedate::DateTime {
        date: speedate::Date {
            year: n.year as u16,
            month: n.month as u8,
            day: n.day as u8,
        },
        time: speedate::Time {
            hour: n.hour as u8,
            minute: n.minute as u8,
            second: n.second as u8,
            microsecond: n.microsecond,
            tz_offset: offset,
        },
    })
}

/// A `datetime.datetime` or one of its subclasses.
#[derive(Debug, Clone)]
pub struct DateTimeObject(pub DateTime);

/// A `datetime.date` or one of its subclasses (not a date-time).
#[derive(Debug, Clone)]
pub struct DateObject(pub Date);

/// A `datetime.time` or one of its subclasses.
#[derive(Debug, Clone)]
pub struct TimeObject(pub Time);

/// A `datetime.timedelta` or one of its subclasses.
#[derive(Debug, Clone)]
pub struct DurationObject {
    /// The duration.
    pub duration: Duration,
}

/// A `tzinfo`.
#[derive(Debug, Clone)]
pub struct ZoneObject(pub Tz);

fn ext(object: impl ExtObject + 'static) -> Value {
    Value::Ext(ExtValue(Arc::new(object)))
}

/// Returns a date-time as a value.
#[must_use]
pub fn from_datetime(dt: DateTime) -> Value {
    ext(DateTimeObject(dt))
}

/// Returns a date as a value.
#[must_use]
pub fn from_date(date: Date) -> Value {
    ext(DateObject(date))
}

/// Returns a time as a value.
#[must_use]
pub fn from_time(time: Time) -> Value {
    ext(TimeObject(time))
}

/// Returns a duration as a value.
#[must_use]
pub fn from_duration(duration: Duration) -> Value {
    ext(DurationObject { duration })
}

/// Returns a zone as a value.
#[must_use]
pub fn from_zone(tz: Tz) -> Value {
    ext(ZoneObject(tz))
}

/// The `pyo3_runtime.PanicException` pydantic-core raises for speedate's panic.
fn panic_exception(panic: DisplayPanic) -> PyErrorValue {
    PyErrorValue {
        class: "PanicException".into(),
        message: panic.message,
    }
}

/// `str(object)` of an object whose `__str__` raised: what `Value::str` writes then.
fn unprintable(object: &dyn ExtObject) -> String {
    format!("<unprintable {} object>", object.type_name())
}

/// The `tp_name` of the class of an object, as an `AttributeError` names it: the module
/// and name for the classes of the standard library and pydantic-core
/// (`datetime.datetime`, `zoneinfo.ZoneInfo`), the name for the others.
#[must_use]
pub fn tp_name(object: &dyn ExtObject) -> String {
    let any = object.as_any();
    let stdlib = if let Some(dt) = any.downcast_ref::<DateTimeObject>() {
        dt.0.class == DtClass::Stdlib
    } else if let Some(date) = any.downcast_ref::<DateObject>() {
        date.0.class == DateClass::Stdlib
    } else if let Some(t) = any.downcast_ref::<TimeObject>() {
        t.0.class == TimeClass::Stdlib
    } else if let Some(d) = any.downcast_ref::<DurationObject>() {
        d.duration.class == DurClass::Timedelta
    } else if let Some(zone) = any.downcast_ref::<ZoneObject>() {
        return match &zone.0 {
            Tz::Zone(z) if z.class == ZoneClass::Pendulum => "Timezone".into(),
            Tz::Zone(_) => "zoneinfo.ZoneInfo".into(),
            Tz::Fixed(_) => "FixedTimezone".into(),
            Tz::Std(_) => "datetime.timezone".into(),
            Tz::Core(_) => "pydantic_core._pydantic_core.TzInfo".into(),
        };
    } else {
        false
    };
    if stdlib {
        format!("datetime.{}", object.type_name())
    } else {
        object.type_name().to_owned()
    }
}

fn downcast<T: 'static>(value: &Value) -> Option<&T> {
    match value {
        Value::Ext(ext) => ext.0.as_any().downcast_ref::<T>(),
        _ => None,
    }
}

/// The date-time a value holds.
#[must_use]
pub fn as_datetime(value: &Value) -> Option<&DateTime> {
    downcast::<DateTimeObject>(value).map(|o| &o.0)
}

/// The date a value holds.
#[must_use]
pub fn as_date(value: &Value) -> Option<&Date> {
    downcast::<DateObject>(value).map(|o| &o.0)
}

/// The time a value holds.
#[must_use]
pub fn as_time(value: &Value) -> Option<&Time> {
    downcast::<TimeObject>(value).map(|o| &o.0)
}

/// The duration a value holds.
#[must_use]
pub fn as_duration(value: &Value) -> Option<&Duration> {
    downcast::<DurationObject>(value).map(|o| &o.duration)
}

/// The zone a value holds.
#[must_use]
pub fn as_zone(value: &Value) -> Option<&Tz> {
    downcast::<ZoneObject>(value).map(|o| &o.0)
}

impl ExtObject for DateTimeObject {
    fn type_name(&self) -> &str {
        match self.0.class {
            DtClass::Stdlib => "datetime",
            DtClass::Pendulum | DtClass::Pydantic => "DateTime",
        }
    }

    fn repr(&self) -> String {
        Input::DateTime(self.0.clone())
            .repr()
            .unwrap_or_else(|_| self.0.repr())
    }

    fn str(&self) -> String {
        self.try_str().unwrap_or_else(|_| unprintable(self))
    }

    /// `isoformat(" ")`, which raises where `utcoffset()` does (a zone of 24 hours or
    /// more).
    fn try_str(&self) -> Result<String, PyErrorValue> {
        self.0.str().map_err(|e| exception(&e))
    }

    fn json_str(&self) -> Option<String> {
        self.try_json_str().ok().flatten()
    }

    /// `TemporalMode::Iso8601`: speedate's text of `pydatetime_as_datetime`, the error of
    /// `tzinfo.utcoffset()` or speedate's panic.
    fn try_json_str(&self) -> Result<Option<String>, PyErrorValue> {
        let dt = try_as_speedate(&self.0).map_err(|e| exception(&e))?;
        dt.text().map(Some).map_err(panic_exception)
    }

    fn class_repr(&self) -> String {
        match self.0.class {
            DtClass::Stdlib => "<class 'datetime.datetime'>".into(),
            DtClass::Pendulum => "<class 'pendulum.datetime.DateTime'>".into(),
            DtClass::Pydantic => "<class 'pydantic_extra_types.pendulum_dt.DateTime'>".into(),
        }
    }

    /// `==`; a comparison that raises is `false` here, see [`ExtObject::try_equals`].
    fn equals(&self, other: &dyn ExtObject) -> bool {
        self.try_equals(other).unwrap_or(false)
    }

    /// `datetime.__eq__`, which calls `utcoffset()` (it raises for a zone of 24 hours or
    /// more) unless both share the zone object.
    fn try_equals(&self, other: &dyn ExtObject) -> Result<bool, PyErrorValue> {
        match other.as_any().downcast_ref::<Self>() {
            Some(other) => self.0.eq(&other.0).map_err(|e| exception(&e)),
            None => Ok(false),
        }
    }

    fn is_instance_of(&self, class: &str) -> bool {
        match class {
            "datetime" | "date" => true,
            "DateTime" => self.0.class != DtClass::Stdlib,
            _ => false,
        }
    }

    fn as_any(&self) -> &dyn Any {
        self
    }
}

impl ExtObject for DateObject {
    fn type_name(&self) -> &str {
        match self.0.class {
            DateClass::Stdlib => "date",
            DateClass::Pendulum | DateClass::Pydantic => "Date",
        }
    }

    fn repr(&self) -> String {
        Input::Date(self.0).repr().unwrap_or_default()
    }

    fn str(&self) -> String {
        self.0.isoformat()
    }

    /// `TemporalMode::Iso8601`: `YYYY-MM-DD`.
    fn json_str(&self) -> Option<String> {
        Some(self.0.isoformat())
    }

    fn class_repr(&self) -> String {
        match self.0.class {
            DateClass::Stdlib => "<class 'datetime.date'>".into(),
            DateClass::Pendulum => "<class 'pendulum.date.Date'>".into(),
            DateClass::Pydantic => "<class 'pydantic_extra_types.pendulum_dt.Date'>".into(),
        }
    }

    fn equals(&self, other: &dyn ExtObject) -> bool {
        other
            .as_any()
            .downcast_ref::<Self>()
            .is_some_and(|other| self.0 == other.0)
    }

    fn is_instance_of(&self, class: &str) -> bool {
        match class {
            "date" => true,
            "Date" => self.0.class != DateClass::Stdlib,
            _ => false,
        }
    }

    fn as_any(&self) -> &dyn Any {
        self
    }
}

/// `datetime.time.__eq__` (`time_richcompare`): the fields if both zones are the same
/// object or neither has an offset; else the wall seconds less the days and seconds of
/// `utcoffset()` (its microseconds do not count), then the microseconds; naive against
/// aware is `False`.
///
/// # Errors
///
/// The error of `utcoffset()` (a zone of 24 hours or more).
fn time_eq_plain(a: &Time, b: &Time) -> PyResult<bool> {
    let fields = |t: &Time| (t.hour, t.minute, t.second, t.microsecond);
    if let (Some(x), Some(y)) = (&a.tz, &b.tz)
        && x.is(y)
    {
        return Ok(fields(a) == fields(b));
    }
    match (a.utcoffset()?, b.utcoffset()?) {
        (None, None) => Ok(fields(a) == fields(b)),
        (Some(x), Some(y)) => {
            let seconds = |t: &Time, offset: &eos_time::timedelta::TimeDelta| {
                i64::from(t.hour) * 3600 + i64::from(t.minute) * 60 + i64::from(t.second)
                    - offset.days() * 86_400
                    - offset.seconds()
            };
            Ok(seconds(a, &x) == seconds(b, &y) && a.microsecond == b.microsecond)
        }
        _ => Ok(false),
    }
}

/// `a == b` of two times: EOS's `Time.__eq__` where either is one (Python tries the
/// subclass's `__eq__` first), else `datetime.time.__eq__`.
///
/// # Errors
///
/// The errors of `Time.__eq__` (`eos_time::datetimeutil::eos_eq`) and of `utcoffset()`.
fn time_eq(a: &Time, b: &Time) -> PyResult<bool> {
    if a.class == TimeClass::Eos {
        return datetimeutil::eos_eq(a, &Input::Time(b.clone()));
    }
    if b.class == TimeClass::Eos {
        return datetimeutil::eos_eq(b, &Input::Time(a.clone()));
    }
    time_eq_plain(a, b)
}

/// `pytime_as_time`: the speedate value of a time.
///
/// # Errors
///
/// What `tzinfo.utcoffset(None)` raises.
fn time_as_speedate(t: &Time) -> PyResult<speedate::Time> {
    let offset = tzinfo_offset(t.tz.as_ref(), None)?;
    #[allow(clippy::cast_possible_truncation)]
    Ok(speedate::Time {
        hour: t.hour as u8,
        minute: t.minute as u8,
        second: t.second as u8,
        microsecond: t.microsecond,
        tz_offset: offset,
    })
}

impl ExtObject for TimeObject {
    fn type_name(&self) -> &str {
        match self.0.class {
            TimeClass::Stdlib => "time",
            TimeClass::Pendulum | TimeClass::Eos => "Time",
        }
    }

    fn repr(&self) -> String {
        Input::Time(self.0.clone()).repr().unwrap_or_default()
    }

    fn str(&self) -> String {
        self.try_str().unwrap_or_else(|_| unprintable(self))
    }

    /// `isoformat()`, `Time._serialize` for EOS's `Time`; both raise where `utcoffset()`
    /// does.
    fn try_str(&self) -> Result<String, PyErrorValue> {
        Input::Time(self.0.clone()).str().map_err(|e| exception(&e))
    }

    fn json_str(&self) -> Option<String> {
        self.try_json_str().ok().flatten()
    }

    /// `TemporalMode::Iso8601` of pydantic-core's inference, also for EOS's `Time` where
    /// it is written by inference (a field of type `Any`, the input of an error): the
    /// error of `tzinfo.utcoffset()` or speedate's panic. A field of type `Time` has its
    /// own serializer ([`crate::time`]).
    fn try_json_str(&self) -> Result<Option<String>, PyErrorValue> {
        let t = time_as_speedate(&self.0).map_err(|e| exception(&e))?;
        t.text().map(Some).map_err(panic_exception)
    }

    fn class_repr(&self) -> String {
        match self.0.class {
            TimeClass::Stdlib => "<class 'datetime.time'>".into(),
            TimeClass::Pendulum => "<class 'pendulum.time.Time'>".into(),
            TimeClass::Eos => "<class 'akkudoktoreos.utils.datetimeutil.Time'>".into(),
        }
    }

    fn equals(&self, other: &dyn ExtObject) -> bool {
        self.try_equals(other).unwrap_or(false)
    }

    /// [`time_eq`].
    fn try_equals(&self, other: &dyn ExtObject) -> Result<bool, PyErrorValue> {
        match other.as_any().downcast_ref::<Self>() {
            Some(other) => time_eq(&self.0, &other.0).map_err(|e| exception(&e)),
            None => Ok(false),
        }
    }

    fn is_instance_of(&self, class: &str) -> bool {
        match class {
            "time" => true,
            "Time" => self.0.class != TimeClass::Stdlib,
            _ => false,
        }
    }

    fn as_any(&self) -> &dyn Any {
        self
    }
}

/// pendulum's `Duration.__repr__`.
#[must_use]
pub fn pendulum_duration_repr(d: &Duration) -> String {
    let mut parts = Vec::new();
    if d.years != 0 {
        parts.push(format!("years={}", d.years));
    }
    if d.months != 0 {
        parts.push(format!("months={}", d.months));
    }
    if d.weeks != 0 {
        parts.push(format!("weeks={}", d.weeks));
    }
    if d.p_days != 0 {
        parts.push(format!("days={}", d.remaining_days));
    }
    if d.hours() != 0 {
        parts.push(format!("hours={}", d.hours()));
    }
    if d.minutes() != 0 {
        parts.push(format!("minutes={}", d.minutes()));
    }
    if d.remaining_seconds() != 0 {
        parts.push(format!("seconds={}", d.remaining_seconds()));
    }
    if d.microseconds() != 0 {
        parts.push(format!("microseconds={}", d.microseconds()));
    }
    format!("Duration({})", parts.join(", "))
}

/// `pydantic_extra_types.pendulum_dt.Duration.to_iso8601_string`.
#[must_use]
pub fn to_iso8601_string(d: &Duration) -> String {
    let negative = d.total_seconds() < 0.0;
    // Python's integers have no bounds: `abs(-(2**63))` is `2**63`, so the parts are
    // widened to `i128` before `abs`.
    let pick = |v: i64| {
        let v = i128::from(v);
        if negative { v.abs() } else { v }
    };
    let (years, months, days) = (pick(d.years), pick(d.months), pick(d.p_days));
    let (hours, minutes, seconds) = (
        pick(d.hours()),
        pick(d.minutes()),
        pick(d.remaining_seconds()),
    );
    // `abs(us) // 1000` and `% 1000` when negative, Python's floor division otherwise.
    let us = i128::from(d.microseconds());
    let (milliseconds, microseconds) = if negative {
        (us.abs() / 1000, us.abs() % 1000)
    } else {
        (us.div_euclid(1000), us.rem_euclid(1000))
    };
    let mut text = String::from("P");
    if years != 0 {
        text.push_str(&format!("{years}Y"));
    }
    if months != 0 {
        text.push_str(&format!("{months}M"));
    }
    if days != 0 {
        text.push_str(&format!("{days}D"));
    }
    if hours != 0 || minutes != 0 || seconds != 0 || milliseconds != 0 || microseconds != 0 {
        text.push('T');
        if hours != 0 {
            text.push_str(&format!("{hours}H"));
        }
        if minutes != 0 {
            text.push_str(&format!("{minutes}M"));
        }
        if seconds != 0 || milliseconds != 0 || microseconds != 0 {
            text.push_str(&seconds.to_string());
            if milliseconds != 0 || microseconds != 0 {
                text.push_str(&format!(".{milliseconds:03}"));
            }
            if microseconds != 0 {
                text.push_str(&format!("{microseconds:03}"));
            }
            text.push('S');
        }
    }
    if negative {
        text.insert(0, '-');
    }
    if text == "P" {
        text = "P0D".into();
    }
    text
}

impl ExtObject for DurationObject {
    fn type_name(&self) -> &str {
        match self.duration.class {
            DurClass::Timedelta => "timedelta",
            DurClass::Interval => "Interval",
            DurClass::Pendulum | DurClass::Pydantic => "Duration",
        }
    }

    fn repr(&self) -> String {
        match self.duration.class {
            DurClass::Timedelta => self.duration.td.repr(),
            _ => pendulum_duration_repr(&self.duration),
        }
    }

    fn str(&self) -> String {
        match self.duration.class {
            DurClass::Timedelta => self.duration.td.str(),
            _ => self.duration.str(),
        }
    }

    fn json_str(&self) -> Option<String> {
        self.try_json_str().ok().flatten()
    }

    /// The `TimedeltaMode::Iso8601` of pydantic-core's inference: speedate's text of
    /// `pytimedelta_exact_as_duration` for a `timedelta`, of
    /// `pytimedelta_subclass_as_duration` for its subclasses, which raises `ValueError`
    /// where `total_seconds()` is NaN or reaches 10**9 days. A field of
    /// `pendulum_dt.Duration` has its own serializer ([`crate::pendulum_duration`]).
    fn try_json_str(&self) -> Result<Option<String>, PyErrorValue> {
        let duration = match self.duration.class {
            DurClass::Timedelta => exact_as_duration(&self.duration.td),
            _ => subclass_as_duration(self.duration.total_seconds()).map_err(|message| {
                PyErrorValue {
                    class: "ValueError".into(),
                    message: message.into(),
                }
            })?,
        };
        Ok(Some(duration.to_string()))
    }

    fn class_repr(&self) -> String {
        match self.duration.class {
            DurClass::Timedelta => "<class 'datetime.timedelta'>".into(),
            DurClass::Pendulum => "<class 'pendulum.duration.Duration'>".into(),
            DurClass::Pydantic => "<class 'pydantic_extra_types.pendulum_dt.Duration'>".into(),
            DurClass::Interval => "<class 'pendulum.interval.Interval'>".into(),
        }
    }

    fn equals(&self, other: &dyn ExtObject) -> bool {
        other.as_any().downcast_ref::<Self>().is_some_and(|other| {
            self.duration.td.total_microseconds() == other.duration.td.total_microseconds()
        })
    }

    fn is_instance_of(&self, class: &str) -> bool {
        match class {
            "timedelta" => true,
            "Duration" => self.duration.class != DurClass::Timedelta,
            _ => false,
        }
    }

    fn as_any(&self) -> &dyn Any {
        self
    }
}

impl ExtObject for ZoneObject {
    fn type_name(&self) -> &str {
        match &self.0 {
            Tz::Zone(z) if z.class == ZoneClass::Pendulum => "Timezone",
            Tz::Zone(_) => "ZoneInfo",
            Tz::Fixed(_) => "FixedTimezone",
            Tz::Std(_) => "timezone",
            Tz::Core(_) => "TzInfo",
        }
    }

    fn repr(&self) -> String {
        self.0.repr()
    }

    fn str(&self) -> String {
        self.0.str_for_matching()
    }

    fn json_str(&self) -> Option<String> {
        None
    }

    fn class_repr(&self) -> String {
        match &self.0 {
            Tz::Zone(z) if z.class == ZoneClass::Pendulum => {
                "<class 'pendulum.tz.timezone.Timezone'>".into()
            }
            Tz::Zone(_) => "<class 'zoneinfo.ZoneInfo'>".into(),
            Tz::Fixed(_) => "<class 'pendulum.tz.timezone.FixedTimezone'>".into(),
            Tz::Std(_) => "<class 'datetime.timezone'>".into(),
            Tz::Core(_) => "<class 'pydantic_core._pydantic_core.TzInfo'>".into(),
        }
    }

    fn equals(&self, other: &dyn ExtObject) -> bool {
        other
            .as_any()
            .downcast_ref::<Self>()
            .is_some_and(|other| self.0.py_eq(&other.0))
    }

    fn is_instance_of(&self, class: &str) -> bool {
        class == "tzinfo"
    }

    fn as_any(&self) -> &dyn Any {
        self
    }
}

/// `pytimedelta_exact_as_duration`: the sign and the absolute days, seconds and
/// microseconds of a `timedelta`.
fn exact_as_duration(td: &eos_time::timedelta::TimeDelta) -> speedate::Duration {
    let (mut days, mut seconds, mut microseconds) = (td.days(), td.seconds(), td.microseconds());
    let positive = days >= 0;
    if !positive {
        if microseconds != 0 {
            seconds += 1;
            microseconds = (microseconds - 1_000_000).abs();
        }
        if seconds != 0 {
            days += 1;
            seconds = (seconds - 86_400).abs();
        }
        days = days.abs();
    }
    // `timedelta` keeps days within 999999999, seconds below 86400 and microseconds
    // below 1000000, so the values fit.
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    speedate::Duration {
        positive,
        day: days as u32,
        second: seconds as u32,
        microsecond: microseconds as u32,
    }
}

/// `pytimedelta_subclass_as_duration`: the duration of `total_seconds()`.
///
/// # Errors
///
/// The message of the `ValueError` pydantic-core raises: `NaN values not permitted`, or
/// that of `Duration::new` (`duration_days_too_large` for
/// `pendulum.Duration(days=999999999, seconds=86399, microseconds=999999)`, whose
/// `total_seconds()` rounds up to 10**9 days).
fn subclass_as_duration(total_seconds: f64) -> Result<speedate::Duration, &'static str> {
    if total_seconds.is_nan() {
        return Err("NaN values not permitted");
    }
    let positive = total_seconds >= 0.0;
    let total_seconds = total_seconds.abs();
    let microsecond = total_seconds.fract() * 1_000_000.0;
    // pydantic-core is Rust: saturating `as` casts and `f64::round`.
    #[allow(
        clippy::disallowed_methods,
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss
    )]
    let (day, second, microsecond) = (
        (total_seconds / 86_400.0) as u32,
        ((total_seconds as u64) % 86_400) as u32,
        microsecond.round() as u32,
    );
    speedate::Duration::new(positive, day, second, microsecond).map_err(|e| e.message())
}

/// A naive date-time of the standard library at midnight (`date_as_datetime`).
#[must_use]
pub fn midnight(date: &Date) -> DateTime {
    DateTime::new(
        Naive::date(date.year, date.month, date.day),
        0,
        None,
        DtClass::Stdlib,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use eos_pydantic::value::try_py_eq;
    use eos_time::timedelta::TimeDelta;
    use eos_time::tz;

    /// A date-time of the standard library on 2024-01-01 in a fresh `FixedTimezone`.
    fn fixed_datetime(offset: i64) -> Value {
        let n = Naive::date(2024, 1, 1);
        from_datetime(DateTime::new(
            n,
            0,
            Some(tz::fixed(offset, None)),
            DtClass::Stdlib,
        ))
    }

    /// `time_richcompare` drops the microseconds of the offsets: `time(12,
    /// tzinfo=timezone(timedelta(microseconds=500000))) == time(12, tzinfo=UTC)` is `True`.
    #[test]
    fn plain_times_compare_without_the_microseconds_of_their_offsets() {
        let half = TimeDelta::from_microseconds(500_000).expect("half a second");
        let zone = |offset| Some(tz::std_timezone(offset, None));
        let time = |offset| Time::new(12, 0, 0, 0, zone(offset), TimeClass::Stdlib);
        let (a, b) = (
            time(half).expect("a time"),
            time(TimeDelta::ZERO).expect("a time"),
        );
        assert_eq!(time_eq(&a, &b).ok(), Some(true));
        assert_eq!(try_py_eq(&from_time(a), &from_time(b)).ok(), Some(true));
    }

    /// `[a] == [b]` of date-times in two zones of 24 hours: `utcoffset()` raises, in a list
    /// and in a tuple as on its own.
    #[test]
    fn the_items_of_lists_and_tuples_compare_fallibly() {
        let message = "offset must be a timedelta strictly between -timedelta(hours=24) and \
                       timedelta(hours=24).";
        for wrap in [Value::List, Value::Tuple] {
            let outcome = try_py_eq(
                &wrap(vec![fixed_datetime(86_400)]),
                &wrap(vec![fixed_datetime(86_400)]),
            );
            let error = outcome.expect_err("utcoffset() raises");
            assert_eq!(
                (error.class.as_str(), error.message.as_str()),
                ("ValueError", message)
            );
        }
    }

    /// speedate's panic for an offset of 833 hours: its first byte wraps past ASCII.
    #[test]
    fn the_json_text_raises_the_panic_of_speedate() {
        let Value::Ext(object) = fixed_datetime(3_000_000) else {
            panic!("a date-time is an object of this crate");
        };
        assert_eq!(
            object.0.try_json_str(),
            Err(PyErrorValue {
                class: "PanicException".into(),
                message: "called `Result::unwrap()` on an `Err` value: Utf8Error { valid_up_to: \
                          1, error_len: Some(1) }"
                    .into()
            })
        );
    }

    /// `str()` of a date-time is `isoformat(" ")`, which calls `datetime.utcoffset()`: it
    /// raises for a zone of 48 hours, where the JSON text takes the offset from the tzinfo
    /// without the range check.
    #[test]
    fn the_str_of_a_date_time_raises_where_its_offset_is_out_of_range() {
        let Value::Ext(object) = fixed_datetime(172_800) else {
            panic!("a date-time is an object of this crate");
        };
        let error = object.0.try_str().expect_err("utcoffset() raises");
        assert_eq!(
            (error.class.as_str(), error.message.as_str()),
            (
                "ValueError",
                "offset must be a timedelta strictly between -timedelta(hours=24) and \
                 timedelta(hours=24)."
            )
        );
        assert_eq!(
            object.0.try_json_str(),
            Ok(Some("2024-01-01T00:00:00+48:00".into()))
        );
    }

    /// The fields of a `Duration` are public, so one may hold `i64::MIN`. Python's
    /// integers have no bounds: `-(2**63) // 1000` is `-9223372036854776` and `% 1000` is
    /// `192`, and the hours, minutes and seconds are `-15`, `-30` and `-8`.
    #[test]
    fn the_lowest_parts_of_a_duration_are_written() {
        let mut d = Duration::timedelta(TimeDelta::ZERO);
        d.class = DurClass::Pydantic;
        d.p_seconds = i64::MIN;
        d.p_microseconds = i64::MIN;
        assert_eq!(to_iso8601_string(&d), "PT-15H-30M-8.-9223372036854776192S");
        assert_eq!(
            pendulum_duration_repr(&d),
            "Duration(hours=-15, minutes=-30, seconds=-8, microseconds=-9223372036854775808)"
        );
    }
}
