//! `DateTime`, `Date` and `Duration` of `pydantic_extra_types.pendulum_dt` 2.11.2, the
//! classes `utils/datetimeutil.py` exports: wrap validators around pydantic-core's
//! schemas, on top of `pendulum.parse` ([`eos_time::parsing::parse`]).

use std::sync::Arc;

use eos_pydantic::validate::{CoreSchema, FnError, Handler, Info};
use eos_pydantic::value::Value;
use eos_time::datetime::{Date, DateClass, DateTime, DtClass};
use eos_time::duration::{DurClass, Duration, IntervalEnd};
use eos_time::error::{PyError, PyResult};
use eos_time::parsing::{self, Options};
use eos_time::timedelta::Num;
use eos_time::tz::{self, TzArg};

use crate::core::DateTimeValidator;
use crate::objects::{
    as_date, as_datetime, as_duration, from_date, from_datetime, from_field_duration,
};
use crate::value::fn_error;

fn custom(message: &str) -> FnError {
    FnError::Custom {
        type_name: "value_error".into(),
        message: message.into(),
    }
}

/// `pendulum_dt.DateTime.instance(dt)`: pendulum's `DateTime.instance(dt, tz=UTC)` of
/// the class of `pydantic_extra_types`.
fn instance(dt: &DateTime) -> PyResult<DateTime> {
    let mut out = DateTime::instance(dt, Some(&TzArg::Tz(tz::utc())))?;
    out.class = DtClass::Pydantic;
    Ok(out)
}

/// The class name `str(type(value))` shows for a value `pendulum.parse` returns.
fn parsed_type(value: &parsing::Value) -> &'static str {
    match value {
        parsing::Value::DateTime(_) => "<class 'pendulum.datetime.DateTime'>",
        parsing::Value::Duration(d) if d.interval.is_some() => {
            "<class 'pendulum.interval.Interval'>"
        }
        parsing::Value::Duration(_) => "<class 'pendulum.duration.Duration'>",
    }
}

/// `pendulum.parse(value, strict=True)` of `DateTime._validate` after the handler
/// refused the value: a `ValueError` propagates as it is, any other exception (that of a
/// value that is no str) becomes `value is not a valid datetime`.
fn parse_datetime(value: &Value) -> Result<Value, FnError> {
    const INVALID: &str = "value is not a valid datetime";
    let Some(text) = value.as_str_like() else {
        // `pendulum.parse` of an object that is no str raises a `TypeError`.
        return Err(custom(INVALID));
    };
    let outcome = parsing::parse(text, &Options::default()).and_then(|parsed| match parsed {
        parsing::Value::DateTime(dt) => instance(&dt).map(Ok),
        other => Ok(Err(other)),
    });
    match outcome {
        Ok(Ok(dt)) => Ok(from_datetime(dt)),
        Ok(Err(other)) => Err(FnError::Value(format!(
            "value is not a valid datetime it is a {}",
            parsed_type(&other)
        ))),
        Err(e) if e.is_value_error() => Err(fn_error(&written_as_python(e, value, text))),
        Err(_) => Err(custom(INVALID)),
    }
}

/// pendulum's last message, `f"Unable to parse string [{text}]"`, of the value itself:
/// an f-string writes a member of an enum with `str` mixed in as `Label.BAD` (its
/// `str()`), where the parser reads its content.
fn written_as_python(error: PyError, value: &Value, text: &str) -> PyError {
    let unparsed = |text: &str| format!("Unable to parse string [{text}]");
    match value {
        Value::Enum(_) if error.message == unparsed(text) => PyError {
            message: unparsed(&value.str()),
            ..error
        },
        _ => error,
    }
}

/// `pendulum_dt.DateTime._validate(value, handler)`.
fn validate_datetime(value: &Value, handler: &mut Handler<'_>) -> Result<Value, FnError> {
    if let Some(dt) = as_datetime(value) {
        return instance(dt).map(from_datetime).map_err(|e| fn_error(&e));
    }
    // `handler(value)`, then `DateTime.instance`; a `ValueError` of either (a
    // `ValidationError` is one) leads to `pendulum.parse(value)` of the value at hand.
    let current = match handler.call(value) {
        Ok(validated) => match as_datetime(&validated).map(instance) {
            Some(Ok(dt)) => return Ok(from_datetime(dt)),
            Some(Err(e)) if e.is_value_error() => validated,
            Some(Err(e)) => return Err(fn_error(&e)),
            None => return Ok(validated),
        },
        Err(FnError::Validation(_) | FnError::Value(_)) => value.clone(),
        Err(other) => return Err(other),
    };
    parse_datetime(&current)
}

/// `pendulum_dt.Date._validate(value, handler)`: the handler is never called.
fn validate_date(value: &Value) -> Result<Value, FnError> {
    let date = |year: i64, month: u32, day: u32| {
        Date::new(year, i64::from(month), i64::from(day), DateClass::Pydantic)
    };
    if let Some(dt) = as_datetime(value) {
        return date(dt.n.year, dt.n.month, dt.n.day)
            .map(from_date)
            .map_err(|e| fn_error(&e));
    }
    if let Some(d) = as_date(value) {
        return date(d.year, d.month, d.day)
            .map(from_date)
            .map_err(|e| fn_error(&e));
    }
    // `parse(value)`; every exception becomes `value is not a valid date`.
    let invalid = || custom("value is not a valid date");
    let text = value.as_str_like().ok_or_else(invalid)?;
    match parsing::parse(text, &Options::default()) {
        Ok(parsing::Value::DateTime(dt)) => date(dt.n.year, dt.n.month, dt.n.day)
            .map(from_date)
            .map_err(|_| invalid()),
        _ => Err(invalid()),
    }
}

fn int(v: i64) -> Num {
    Num::Int(v)
}

/// `Duration(years=..., months=..., weeks=..., days=..., hours=..., minutes=...,
/// seconds=..., microseconds=...)` of the parts of a pendulum duration (also an
/// interval), as `pendulum_dt.Duration`.
fn rebuild(d: &Duration) -> PyResult<Duration> {
    Duration::new(
        int(d.remaining_days()),
        int(d.remaining_seconds()),
        int(d.microseconds()),
        Num::ZERO,
        int(d.minutes()),
        int(d.hours()),
        int(d.weeks()),
        d.years(),
        d.months(),
        DurClass::Pydantic,
    )
}

/// pendulum's `Duration.__neg__`, and `Interval.__neg__`:
/// `self.__class__(self.end, self.start, self._absolute)`. The intervals here come from
/// `parse`, which builds them with `absolute=False`.
fn negate(d: &Duration) -> PyResult<Duration> {
    if let Some(interval) = &d.interval {
        return match (&interval.end, &interval.start) {
            (IntervalEnd::DateTime(end), IntervalEnd::DateTime(start)) => {
                eos_time::duration::interval(end, start, false)
            }
            (IntervalEnd::Date(end), IntervalEnd::Date(start)) => {
                eos_time::duration::date_interval(end, start, false)
            }
            // `Interval.__new__`: "Both start and end of an Interval must have the same type".
            _ => Err(eos_time::error::PyError::value(
                "Both start and end of an Interval must have the same type",
            )),
        };
    }
    Duration::new(
        int(-d.remaining_days),
        int(-d.p_seconds),
        int(-d.p_microseconds),
        Num::ZERO,
        Num::ZERO,
        Num::ZERO,
        int(-d.weeks),
        -d.years,
        -d.months,
        DurClass::Pendulum,
    )
}

/// `pendulum_dt.Duration._validate(value, handler)`: the handler is never called.
fn validate_duration(value: &Value) -> Result<Value, FnError> {
    if let Some(d) = as_duration(value) {
        let rebuilt = if d.class == DurClass::Timedelta {
            Duration::new(
                int(d.td.days()),
                int(d.td.seconds()),
                int(d.td.microseconds()),
                Num::ZERO,
                Num::ZERO,
                Num::ZERO,
                Num::ZERO,
                0,
                0,
                DurClass::Pydantic,
            )
        } else {
            rebuild(d)
        };
        return rebuilt.map(from_field_duration).map_err(|e| fn_error(&e));
    }
    // `assert isinstance(value, str)`.
    let Some(text) = value.as_str_like() else {
        return Err(FnError::Assertion(String::new()));
    };
    let invalid = || custom("value is not a valid duration");
    if text == "P" || text == "-P" {
        return Err(invalid());
    }
    let negative = text.starts_with('-');
    let stripped = text.trim_start_matches('-');
    // `parse(..., exact=True)` gives a date, time or date-time where `exact=False` gives a
    // date-time: neither is a duration, so the outcome is the same.
    let parsed = match parsing::parse(stripped, &Options::default()) {
        Ok(parsing::Value::Duration(d)) => d,
        _ => return Err(invalid()),
    };
    let parsed = if negative {
        negate(&parsed).map_err(|_| invalid())?
    } else {
        parsed
    };
    rebuild(&parsed)
        .map(from_field_duration)
        .map_err(|_| invalid())
}

/// The core schema of `pendulum_dt.DateTime`.
#[must_use]
pub fn datetime_schema() -> CoreSchema {
    CoreSchema::Wrap {
        func: Arc::new(|value: &Value, handler: &mut Handler<'_>, _: &Info| {
            validate_datetime(value, handler)
        }),
        name: "_validate".into(),
        inner: Box::new(CoreSchema::Custom(Arc::new(DateTimeValidator {
            aware: false,
        }))),
    }
}

/// The core schema of `pendulum_dt.Date` (`date_schema()` inside, never called).
#[must_use]
pub fn date_schema() -> CoreSchema {
    CoreSchema::Wrap {
        func: Arc::new(|value: &Value, _: &mut Handler<'_>, _: &Info| validate_date(value)),
        name: "_validate".into(),
        inner: Box::new(CoreSchema::Any),
    }
}

/// The core schema of `pendulum_dt.Duration` (`timedelta_schema()` inside, never
/// called).
#[must_use]
pub fn duration_schema() -> CoreSchema {
    CoreSchema::Wrap {
        func: Arc::new(|value: &Value, _: &mut Handler<'_>, _: &Info| validate_duration(value)),
        name: "_validate".into(),
        inner: Box::new(CoreSchema::Any),
    }
}
