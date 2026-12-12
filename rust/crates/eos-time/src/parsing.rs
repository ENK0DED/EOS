//! `pendulum.parse(text, **options)`: `pendulum/parser.py:_parse` on top of
//! `pendulum/parsing/__init__.py` (`parse`, `_normalize`, `_parse`, `_parse_common`,
//! `_parse_iso8601_interval`), with `_pendulum.parse_iso8601` ([`crate::iso8601`]) and
//! the dateutil fallback ([`crate::dateutil`]).

use std::sync::LazyLock;

use regex::Regex;

use crate::datetime::{
    Date, DateClass, DateTime, DtClass, Naive, Time, TimeClass, Units, naive_now,
};
use crate::dateutil::{self, ParsedTz};
use crate::duration::Duration;
use crate::error::{Kind, PyError, PyResult};
use crate::iso8601::{IsoDuration, IsoFields, IsoValue, parse_iso8601};
use crate::pyint::BigInt;
use crate::pyre;
use crate::pystr;
use crate::timedelta::Num;
use crate::tz::{self, TzArg};

/// Options of `pendulum.parse`.
#[derive(Clone, Debug)]
pub struct Options {
    /// `strict` (default True): no dateutil fallback.
    pub strict: bool,
    /// `tz` (default `UTC`).
    pub tz: TzArg,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            strict: true,
            tz: TzArg::Tz(tz::utc()),
        }
    }
}

/// What `pendulum.parse` returns.
#[derive(Clone, Debug)]
pub enum Value {
    /// A `pendulum.DateTime`.
    DateTime(DateTime),
    /// A `pendulum.Duration` or `pendulum.Interval` (of date-times or of dates).
    Duration(Duration),
}

impl Value {
    /// `type(value).__name__`.
    pub fn type_name(&self) -> &'static str {
        match self {
            Value::DateTime(_) => "DateTime",
            Value::Duration(d) if d.interval.is_some() => "Interval",
            Value::Duration(_) => "Duration",
        }
    }

    /// `AttributeError` of a missing attribute of this value.
    pub fn no_attribute(&self, name: &str) -> PyError {
        PyError::new(
            Kind::AttributeError,
            format!("'{}' object has no attribute '{name}'", self.type_name()),
        )
    }
}

static COMMON: LazyLock<PyResult<Regex>> = LazyLock::new(|| {
    pyre::full(
        concat!(
            "(?x)^",
            "(?P<date>",
            "    (?P<classic>",
            r"        (?P<year>\d{4})",
            "        (?P<monthday>",
            r"            (?P<monthsep>[/:])?(?P<month>\d{2})",
            r"            ((?P<daysep>[/:])?(?P<day>\d{2}))",
            "        )?",
            "    )",
            ")?",
            "(?P<time>",
            r"    (?P<timesep>\ )?",
            r"    (?P<hour>\d{1,2}):(?P<minute>\d{1,2})?(?::(?P<second>\d{1,2}))?",
            "    (?P<subsecondsection>",
            "        (?:[.|,])",
            r"        (?P<subsecond>\d{1,9})",
            "    )?",
            ")?",
            "$"
        ),
        false,
        false,
    )
});

/// `pendulum.parsing._Interval`: the three shapes `_parse_iso8601_interval` builds.
enum Interval {
    /// `start/duration`.
    StartDuration(IsoValue, IsoValue),
    /// `duration/end`.
    DurationEnd(IsoValue, IsoValue),
    /// `start/end`.
    StartEnd(IsoValue, IsoValue),
}

/// A value of `pendulum.parsing._parse` before `_normalize`.
enum Base {
    Iso(IsoValue),
    Interval(Interval),
    Common(Common),
    Dateutil(dateutil::Parsed),
}

enum Common {
    Date(Date),
    DateTime(Naive),
    Time(Naive),
}

fn parser_error(message: impl Into<String>) -> PyError {
    PyError::parser(message)
}

/// `_parse_common(text)` (day_first False).
fn parse_common(text: &str) -> PyResult<Common> {
    let Some(m) = pyre::constant(&COMMON)?.captures(text) else {
        return Err(parser_error("Invalid datetime string"));
    };
    let nonempty = |name: &str| m.name(name).map(|g| g.as_str()).filter(|s| !s.is_empty());
    if nonempty("date").is_none() && nonempty("time").is_none() {
        return Err(parser_error("Invalid datetime string"));
    }
    // All `int()` calls first, then `datetime.date/datetime/time(...)`, which converts
    // its arguments in order with `PyArg_ParseTuple` "i".
    let int = |s: &str| pystr::int(s);
    let c = |v: &BigInt| crate::pyint::arg_int(v).map(i64::from);
    let none_int = || {
        PyError::type_error(
            "int() argument must be a string, a bytes-like object or a real number, not 'NoneType'",
        )
    };
    let small = |v: i64| BigInt::from(v);
    let (mut has_date, mut year, mut month, mut day) = (false, small(0), small(1), small(1));
    if nonempty("date").is_some() {
        has_date = true;
        year = int(m.name("year").map_or("", |g| g.as_str()))?;
        if nonempty("monthday").is_some() {
            month = int(m.name("month").ok_or_else(none_int)?.as_str())?;
            day = int(m.name("day").ok_or_else(none_int)?.as_str())?;
        }
    }
    if nonempty("time").is_none() {
        return Ok(Common::Date(Date::new(
            c(&year)?,
            c(&month)?,
            c(&day)?,
            DateClass::Stdlib,
        )?));
    }
    let hour = int(m.name("hour").ok_or_else(none_int)?.as_str())?;
    let minute = int(m.name("minute").ok_or_else(none_int)?.as_str())?;
    let second = match nonempty("second") {
        Some(s) => int(s)?,
        None => small(0),
    };
    let mut microsecond = small(0);
    if nonempty("subsecondsection").is_some() {
        let sub = pystr::slice(
            m.name("subsecond").map_or("", |g| g.as_str()),
            None,
            Some(6),
        );
        microsecond = int(&pystr::ljust(&sub, 6, '0'))?;
    }
    if has_date {
        return Ok(Common::DateTime(Naive::new(
            c(&year)?,
            c(&month)?,
            c(&day)?,
            c(&hour)?,
            c(&minute)?,
            c(&second)?,
            c(&microsecond)?,
        )?));
    }
    let (hour, minute, second, microsecond) =
        (c(&hour)?, c(&minute)?, c(&second)?, c(&microsecond)?);
    let t = Time::new(hour, minute, second, microsecond, None, TimeClass::Stdlib)?;
    Ok(Common::Time(Naive {
        hour: t.hour,
        minute: t.minute,
        second: t.second,
        microsecond: t.microsecond,
        ..Naive::date(1900, 1, 1)
    }))
}

/// `_parse_iso8601_interval(text)`.
fn parse_interval(text: &str) -> PyResult<Base> {
    if !text.contains('/') {
        return Err(parser_error("Invalid interval"));
    }
    let parts: Vec<&str> = text.split('/').collect();
    let [first, last] = parts[..] else {
        let message = if parts.len() > 2 {
            format!(
                "too many values to unpack (expected 2, got {})",
                parts.len()
            )
        } else {
            "not enough values to unpack (expected 2, got 1)".to_owned()
        };
        return Err(PyError::value(message));
    };
    if first.is_empty() || last.is_empty() {
        return Err(parser_error("Invalid interval."));
    }
    if first.starts_with('P') {
        let duration = parse_iso8601(first)?;
        let end = parse_iso8601(last)?;
        Ok(Base::Interval(Interval::DurationEnd(duration, end)))
    } else if last.starts_with('P') {
        let start = parse_iso8601(first)?;
        let duration = parse_iso8601(last)?;
        Ok(Base::Interval(Interval::StartDuration(start, duration)))
    } else {
        let start = parse_iso8601(first)?;
        let end = parse_iso8601(last)?;
        Ok(Base::Interval(Interval::StartEnd(start, end)))
    }
}

/// `pendulum.parsing._parse(text)`.
fn base_parse(text: &str, strict: bool) -> PyResult<Base> {
    match parse_iso8601(text) {
        Ok(v) => return Ok(Base::Iso(v)),
        Err(e) if e.is_value_error() => {}
        Err(e) => return Err(e),
    }
    match parse_interval(text) {
        Ok(v) => return Ok(v),
        Err(e) if e.is_value_error() => {}
        Err(e) => return Err(e),
    }
    match parse_common(text) {
        Ok(v) => return Ok(Base::Common(v)),
        Err(e) if e.is_pendulum_parser_error() => {}
        Err(e) => return Err(e),
    }
    if strict {
        return Err(parser_error(format!("Unable to parse string [{text}]")));
    }
    match dateutil::parse(text, false, true) {
        Ok(p) => Ok(Base::Dateutil(p)),
        Err(e) if e.is_value_error() => Err(parser_error(format!("Invalid date string: {text}"))),
        Err(e) => Err(e),
    }
}

/// `_safe_timezone` of a `_pendulum.FixedTimezone`.
fn iso_tz(fields: &IsoFields) -> Option<TzArg> {
    let offset = fields.offset?;
    if fields.tzinfo_name().as_deref() == Some("UTC") {
        return Some(TzArg::Tz(tz::utc()));
    }
    // `timezone(int(offset.total_seconds()))`: the cached `fixed_timezone`; the offset
    // of the ISO parser is within a day.
    tz::fixed_timezone(&crate::pyint::BigInt::from(i64::from(offset)))
        .ok()
        .map(TzArg::Tz)
}

/// `_safe_timezone` of a dateutil zone.
fn dateutil_tz(t: &ParsedTz) -> PyResult<TzArg> {
    Ok(TzArg::Tz(match t {
        ParsedTz::Utc => tz::utc(),
        ParsedTz::Offset(Some(name), _) if name == "UTC" => tz::utc(),
        ParsedTz::Offset(_, off) => tz::fixed_timezone(&crate::pyint::BigInt::from(*off))?,
        ParsedTz::Local => dateutil::safe_tzlocal()?,
    }))
}

fn pendulum_datetime(n: &Naive, tz: &TzArg) -> PyResult<DateTime> {
    create(n, tz, 1)
}

fn create(n: &Naive, tz: &TzArg, fold: i64) -> PyResult<DateTime> {
    DateTime::create(
        n.year,
        i64::from(n.month),
        i64::from(n.day),
        i64::from(n.hour),
        i64::from(n.minute),
        i64::from(n.second),
        i64::from(n.microsecond),
        Some(tz),
        fold,
        false,
        DtClass::Pendulum,
    )
}

/// A value of `_Interval`: a date-time (as `pendulum.instance(value, tz)` makes it)
/// or a date.
enum End {
    DateTime(DateTime),
    Date(Date),
    Time,
}

fn instance(v: &IsoValue, tz: &TzArg) -> PyResult<End> {
    match v {
        IsoValue::DateTime(f) => {
            // `DateTime.instance`: the tzinfo of the value, else `tz`; its fold (0).
            let tz = iso_tz(f).unwrap_or_else(|| tz.clone());
            Ok(End::DateTime(create(&f.naive, &tz, 0)?))
        }
        IsoValue::Date(d) => Ok(End::Date(Date {
            class: DateClass::Pendulum,
            ..*d
        })),
        IsoValue::Time(_) => Ok(End::Time),
        IsoValue::Duration(_) => Err(PyError::new(
            Kind::AttributeError,
            "'builtins.Duration' object has no attribute 'year'",
        )),
    }
}

fn iso_duration(v: &IsoValue) -> PyResult<IsoDuration> {
    match v {
        IsoValue::Duration(d) => Ok(*d),
        _ => Err(PyError::new(
            Kind::AttributeError,
            "object has no attribute 'years'",
        )),
    }
}

fn duration_units(d: &IsoDuration) -> Units {
    Units {
        years: i64::from(d.years),
        months: i64::from(d.months),
        weeks: Num::Int(i64::from(d.weeks)),
        days: Num::Int(i64::from(d.days)),
        hours: Num::Int(i64::from(d.hours)),
        minutes: Num::Int(i64::from(d.minutes)),
        seconds: Num::Int(i64::from(d.seconds)),
        microseconds: Num::Int(i64::from(d.microseconds)),
    }
}

fn unexpected_keyword(class: &str, method: &str, keyword: &str) -> PyError {
    PyError::type_error(format!(
        "{class}.{method}() got an unexpected keyword argument '{keyword}'"
    ))
}

/// `pendulum.interval(start, end)` of two `pendulum.instance(...)` values.
fn interval_of(start: End, end: End, tz: &TzArg) -> PyResult<Value> {
    match (start, end) {
        (End::DateTime(a), End::DateTime(b)) => {
            Ok(Value::Duration(crate::duration::interval(&a, &b, false)?))
        }
        (End::Date(a), End::Date(b)) => Ok(Value::Duration(crate::duration::date_interval(
            &a, &b, false,
        )?)),
        // `Interval.__new__` computes `_end - _start`. `Time.instance` gives the times the
        // zone of the `tz` option, and `Time.__sub__` refuses aware times.
        (End::Time, End::Time) if matches!(tz, TzArg::Local) => Err(PyError::new(
            Kind::NotImplementedError,
            "pendulum.parse(tz=None) of an interval of times is not ported",
        )),
        (End::Time, End::Time) => Err(PyError::type_error(
            "Cannot subtract aware times to or from Time.",
        )),
        (End::Time, End::Date(_)) => Err(PyError::type_error(
            "unsupported operand type(s) for -: 'datetime.date' and 'Time'",
        )),
        (End::Date(_), End::Time) => Err(PyError::type_error(
            "unsupported operand type(s) for -: 'Time' and 'datetime.date'",
        )),
        _ => Err(PyError::value(
            "Both start and end of an Interval must have the same type",
        )),
    }
}

/// `pendulum.parse(text, tz=..., strict=...)`.
///
/// # Errors
///
/// `ParserError` as pendulum raises it, and the errors that escape its parsers.
pub fn parse(text: &str, options: &Options) -> PyResult<Value> {
    let tz = &options.tz;
    if text == "now" {
        return Ok(Value::DateTime(DateTime::now(tz)?));
    }
    let base = base_parse(text, options.strict)?;
    // _normalize, then the conversion of pendulum.parser._parse.
    match base {
        Base::Iso(IsoValue::DateTime(f)) => {
            let t = iso_tz(&f).unwrap_or_else(|| tz.clone());
            Ok(Value::DateTime(pendulum_datetime(&f.naive, &t)?))
        }
        Base::Iso(IsoValue::Date(d)) | Base::Common(Common::Date(d)) => {
            let n = Naive::date(d.year, d.month, d.day);
            Ok(Value::DateTime(pendulum_datetime(&n, tz)?))
        }
        Base::Iso(IsoValue::Time(f)) => {
            let now = naive_now()?;
            let n = Naive {
                year: now.year,
                month: now.month,
                day: now.day,
                ..f.naive
            };
            // `datetime(...)` of `_normalize` drops the tzinfo of the time.
            Ok(Value::DateTime(pendulum_datetime(&n, tz)?))
        }
        Base::Common(Common::Time(t)) => {
            let now = naive_now()?;
            let n = Naive {
                year: now.year,
                month: now.month,
                day: now.day,
                ..t
            };
            Ok(Value::DateTime(pendulum_datetime(&n, tz)?))
        }
        Base::Common(Common::DateTime(n)) => Ok(Value::DateTime(pendulum_datetime(&n, tz)?)),
        Base::Dateutil(p) => {
            let t = match &p.tz {
                Some(t) => dateutil_tz(t)?,
                None => tz.clone(),
            };
            Ok(Value::DateTime(pendulum_datetime(&p.naive, &t)?))
        }
        Base::Iso(IsoValue::Duration(d)) => {
            let z = Num::ZERO;
            let int = |v: u32| Num::Int(i64::from(v));
            Ok(Value::Duration(Duration::new(
                int(d.days),
                int(d.seconds),
                int(d.microseconds),
                z,
                int(d.minutes),
                int(d.hours),
                int(d.weeks),
                i64::from(d.years),
                i64::from(d.months),
                crate::duration::DurClass::Pendulum,
            )?))
        }
        Base::Interval(interval) => match interval {
            Interval::StartDuration(start, duration) => {
                let dur = iso_duration(&duration)?;
                match instance(&start, tz)? {
                    End::DateTime(dt) => {
                        let later = dt.add(&duration_units(&dur))?;
                        interval_of(End::DateTime(dt), End::DateTime(later), tz)
                    }
                    End::Date(_) => Err(unexpected_keyword("Date", "add", "hours")),
                    End::Time => Err(unexpected_keyword("Time", "add", "years")),
                }
            }
            Interval::DurationEnd(duration, end) => {
                let dur = iso_duration(&duration)?;
                match instance(&end, tz)? {
                    End::DateTime(dt) => {
                        let earlier = dt.subtract(&duration_units(&dur))?;
                        interval_of(End::DateTime(earlier), End::DateTime(dt), tz)
                    }
                    End::Date(_) => Err(unexpected_keyword("Date", "subtract", "hours")),
                    End::Time => Err(unexpected_keyword("Time", "subtract", "years")),
                }
            }
            Interval::StartEnd(start, end) => {
                interval_of(instance(&start, tz)?, instance(&end, tz)?, tz)
            }
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_interval_needs_both_sides() {
        for text in ["2024-01-01/", "/2024-01-01", "/", "P1D/"] {
            let e = parse_interval(text).err().map(|e| (e.kind, e.message));
            assert_eq!(
                e,
                Some((Kind::ParserError, "Invalid interval.".to_owned())),
                "{text}"
            );
        }
    }
}
