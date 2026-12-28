//! `akkudoktoreos.utils.datetimeutil`: the conversions EOS uses for dates, times,
//! durations and time zones.
//!
//! Python reference: `src/akkudoktoreos/utils/datetimeutil.py` (commit d7ec2cbe):
//! `Time` (`__new__`, `_validate`, `_create_from_pendulum_time`, `_serialize`,
//! `__repr__`, `__str__`, `__eq__`, `to_local`, `to_utc`, `in_timezone`, `is_naive`,
//! `is_aware`, `replace_timezone`, `format_user_friendly`, `now`, `parse`),
//! `_parse_time_string`, `to_time`, `_parse_iso_instant`, `to_datetime`, `to_iso_date`,
//! `to_aware_iso_datetime`, `duration_to_iso8601`, `to_duration`,
//! `_canonicalize_tz_name`, `_is_timezone_name`, `to_timezone`, `hours_in_day`,
//! `DatetimesComparisonResult`, `start_of_day` and `compare_datetimes`.
//!
//! The Python functions take any object. [`Input`] stands for the values they
//! distinguish; the functions follow the `isinstance` checks of the reference in its
//! order, so a value takes the branch it takes in Python (a plain pendulum `DateTime` is
//! not the pydantic `DateTime` the module imports, a `bool` is an `int`, ...).

use std::sync::LazyLock;

use regex::Regex;

use crate::datetime::{
    Date, DateClass, DateTime, DtClass, Naive, Replace, Time, TimeClass, Units, py_int,
};
use crate::duration::{DurClass, Duration};
use crate::error::{Kind, PyError, PyResult};
use crate::formatter::{self, Target};
use crate::parsing::{self, Options};
use crate::pyformat::{self, Arg};
use crate::pyint::floor_div;
use crate::pyint::{self, BigInt};
use crate::pyre;
use crate::pystr;
use crate::timedelta::{Num, TimeDelta, WideNum};
use crate::tz::{self, Tz, TzArg, ZoneClass};
use crate::{isoformat, location};

/// An `int` beyond 64 bits as the nearest `i64`, for the calls where Python gives the
/// same answer for both (each such call names the measurement).
fn saturate(value: &BigInt) -> i64 {
    value.to_i64().unwrap_or(if value.is_negative() {
        i64::MIN
    } else {
        i64::MAX
    })
}

/// `MAX_DURATION_STRING_LENGTH`.
pub const MAX_DURATION_STRING_LENGTH: usize = 350;

/// A Python value as the functions of this module tell them apart.
#[derive(Clone, Debug)]
pub enum Input {
    /// `None`.
    None,
    /// A `bool`.
    Bool(bool),
    /// An `int` of 64 bits.
    Int(i64),
    /// An `int` beyond 64 bits; [`Input::int`] picks [`Input::Int`] for the others.
    BigInt(BigInt),
    /// A `float`.
    Float(f64),
    /// A `str`.
    Str(String),
    /// A `datetime.datetime` or a subclass.
    DateTime(DateTime),
    /// A `datetime.date` or a subclass (not a date-time).
    Date(Date),
    /// A `datetime.time` or a subclass.
    Time(Time),
    /// A `datetime.timedelta` or a subclass.
    Duration(Duration),
    /// A `tzinfo`.
    Zone(Tz),
    /// A `tuple`.
    Tuple(Vec<Input>),
    /// A `list`.
    List(Vec<Input>),
    /// A `dict` (keys in insertion order).
    Dict(Vec<(String, Input)>),
}

/// A result of the functions with an `as_string` option: the value or its text.
#[derive(Clone, Debug)]
pub enum Formatted<T> {
    /// The value.
    Value(T),
    /// The formatted text.
    Text(String),
}

fn repr_items(items: &[Input]) -> PyResult<Vec<String>> {
    items.iter().map(Input::repr).collect()
}

fn datetime_repr(dt: &DateTime) -> String {
    if dt.class != DtClass::Stdlib {
        return dt.repr();
    }
    let n = dt.n;
    let mut s = format!(
        "datetime.datetime({}, {}, {}, {}, {}",
        n.year, n.month, n.day, n.hour, n.minute
    );
    if n.microsecond != 0 {
        s.push_str(&format!(", {}, {}", n.second, n.microsecond));
    } else if n.second != 0 {
        s.push_str(&format!(", {}", n.second));
    }
    if dt.fold != 0 {
        s.push_str(", fold=1");
    }
    if let Some(t) = &dt.tz {
        s.push_str(&format!(", tzinfo={}", t.repr()));
    }
    s.push(')');
    s
}

fn time_repr(t: &Time) -> PyResult<String> {
    Ok(match t.class {
        TimeClass::Eos => eos_repr(t)?,
        TimeClass::Pendulum => t.repr(),
        TimeClass::Stdlib => {
            let mut s = format!("datetime.time({}, {}", t.hour, t.minute);
            if t.microsecond != 0 {
                s.push_str(&format!(", {}, {}", t.second, t.microsecond));
            } else if t.second != 0 {
                s.push_str(&format!(", {}", t.second));
            }
            if let Some(z) = &t.tz {
                s.push_str(&format!(", tzinfo={}", z.repr()));
            }
            if t.fold != 0 {
                s.push_str(", fold=1");
            }
            s.push(')');
            s
        }
    })
}

/// `str(t)`: `isoformat()`, `Time._serialize` for the class of this module.
fn time_str(t: &Time) -> PyResult<String> {
    match t.class {
        TimeClass::Eos => time_serialize(Some(t)),
        _ => t.isoformat(),
    }
}

impl Input {
    /// A Python `int` of any size.
    pub fn int(value: BigInt) -> Input {
        match value.to_i64() {
            Some(i) => Input::Int(i),
            None => Input::BigInt(value),
        }
    }

    /// `type(value).__name__` as error messages print it (`tp_name` for C types).
    pub fn short_type(&self) -> &'static str {
        match self {
            Input::None => "NoneType",
            Input::Bool(_) => "bool",
            Input::Int(_) | Input::BigInt(_) => "int",
            Input::Float(_) => "float",
            Input::Str(_) => "str",
            Input::DateTime(d) => match d.class {
                DtClass::Stdlib => "datetime.datetime",
                _ => "DateTime",
            },
            Input::Date(d) => match d.class {
                DateClass::Stdlib => "datetime.date",
                _ => "Date",
            },
            Input::Time(t) => match t.class {
                TimeClass::Stdlib => "datetime.time",
                _ => "Time",
            },
            Input::Duration(d) => match d.class {
                DurClass::Timedelta => "datetime.timedelta",
                DurClass::Interval => "Interval",
                _ => "Duration",
            },
            Input::Zone(z) => match z {
                Tz::Zone(zone) if zone.class == ZoneClass::Pendulum => "Timezone",
                Tz::Zone(_) => "zoneinfo.ZoneInfo",
                Tz::Fixed(_) => "FixedTimezone",
                Tz::Std(_) => "datetime.timezone",
                Tz::Core(_) => "TzInfo",
            },
            Input::Tuple(_) => "tuple",
            Input::List(_) => "list",
            Input::Dict(_) => "dict",
        }
    }

    /// `str(type(value))`, e.g. `<class 'pendulum.date.Date'>`.
    pub fn py_type(&self) -> String {
        let name = match self {
            Input::None => "NoneType",
            Input::Bool(_) => "bool",
            Input::Int(_) | Input::BigInt(_) => "int",
            Input::Float(_) => "float",
            Input::Str(_) => "str",
            Input::DateTime(d) => match d.class {
                DtClass::Stdlib => "datetime.datetime",
                DtClass::Pendulum => "pendulum.datetime.DateTime",
                DtClass::Pydantic => "pydantic_extra_types.pendulum_dt.DateTime",
            },
            Input::Date(d) => match d.class {
                DateClass::Stdlib => "datetime.date",
                DateClass::Pendulum => "pendulum.date.Date",
                DateClass::Pydantic => "pydantic_extra_types.pendulum_dt.Date",
            },
            Input::Time(t) => match t.class {
                TimeClass::Stdlib => "datetime.time",
                TimeClass::Pendulum => "pendulum.time.Time",
                TimeClass::Eos => "akkudoktoreos.utils.datetimeutil.Time",
            },
            Input::Duration(d) => match d.class {
                DurClass::Timedelta => "datetime.timedelta",
                DurClass::Pendulum => "pendulum.duration.Duration",
                DurClass::Pydantic => "pydantic_extra_types.pendulum_dt.Duration",
                DurClass::Interval => "pendulum.interval.Interval",
            },
            Input::Zone(z) => match z {
                Tz::Zone(zone) if zone.class == ZoneClass::Pendulum => {
                    "pendulum.tz.timezone.Timezone"
                }
                Tz::Zone(_) => "zoneinfo.ZoneInfo",
                Tz::Fixed(_) => "pendulum.tz.timezone.FixedTimezone",
                Tz::Std(_) => "datetime.timezone",
                Tz::Core(_) => "pydantic_core._pydantic_core.TzInfo",
            },
            Input::Tuple(_) => "tuple",
            Input::List(_) => "list",
            Input::Dict(_) => "dict",
        };
        format!("<class '{name}'>")
    }

    /// `bool(value)`.
    pub fn truthy(&self) -> bool {
        match self {
            Input::None => false,
            Input::Bool(b) => *b,
            Input::Int(i) => *i != 0,
            Input::BigInt(i) => !i.is_zero(),
            Input::Float(f) => *f != 0.0,
            Input::Str(s) => !s.is_empty(),
            Input::Duration(d) => d.td.is_nonzero(),
            Input::Tuple(v) | Input::List(v) => !v.is_empty(),
            Input::Dict(v) => !v.is_empty(),
            Input::DateTime(_) | Input::Date(_) | Input::Time(_) | Input::Zone(_) => true,
        }
    }

    /// `str(value)`.
    ///
    /// # Errors
    ///
    /// Errors of the zone of a date-time or time.
    pub fn str(&self) -> PyResult<String> {
        Ok(match self {
            Input::Str(s) => s.clone(),
            Input::DateTime(d) => d.str()?,
            Input::Date(d) => d.isoformat(),
            Input::Time(t) => time_str(t)?,
            Input::Duration(d) => d.str(),
            Input::Zone(z) => z.str()?,
            _ => self.repr()?,
        })
    }

    /// `repr(value)`.
    ///
    /// # Errors
    ///
    /// Errors of the zone of a date-time or time.
    pub fn repr(&self) -> PyResult<String> {
        Ok(match self {
            Input::None => "None".to_owned(),
            Input::Bool(b) => if *b { "True" } else { "False" }.to_owned(),
            Input::Int(i) => i.to_string(),
            Input::BigInt(i) => i.to_str_checked()?,
            Input::Float(f) => pystr::float_repr(*f),
            Input::Str(s) => pystr::repr(s),
            Input::DateTime(d) => datetime_repr(d),
            Input::Date(d) => match d.class {
                DateClass::Stdlib => format!("datetime.date({}, {}, {})", d.year, d.month, d.day),
                _ => format!("Date({}, {}, {})", d.year, d.month, d.day),
            },
            Input::Time(t) => time_repr(t)?,
            Input::Duration(d) => match d.class {
                DurClass::Timedelta => d.td.repr(),
                _ => d.str(),
            },
            Input::Zone(z) => z.repr(),
            Input::Tuple(v) => {
                let items = repr_items(v)?;
                if items.len() == 1 {
                    format!("({},)", items[0])
                } else {
                    format!("({})", items.join(", "))
                }
            }
            Input::List(v) => format!("[{}]", repr_items(v)?.join(", ")),
            Input::Dict(v) => {
                let mut items = Vec::new();
                for (k, value) in v {
                    items.push(format!("{}: {}", pystr::repr(k), value.repr()?));
                }
                format!("{{{}}}", items.join(", "))
            }
        })
    }

    /// The value as the argument of `pendulum._safe_timezone`.
    fn tz_arg(&self) -> PyResult<TzArg> {
        match self {
            Input::None => Ok(TzArg::Local),
            Input::Str(s) => Ok(TzArg::Name(s.clone())),
            Input::Zone(z) => Ok(TzArg::Tz(z.clone())),
            Input::Int(i) => Ok(TzArg::Hours(Num::Int(*i))),
            Input::BigInt(i) => Ok(TzArg::BigHours(i.clone())),
            Input::Float(f) => Ok(TzArg::Hours(Num::Float(*f))),
            _ => Err(PyError::type_error(format!(
                "Invalid timezone type: {}",
                self.py_type()
            ))),
        }
    }
}

// ---------------------------------------------------------------- Time

/// The `tzinfo` argument of `Time(...)`: a name or a `tzinfo` object.
#[derive(Clone, Debug)]
pub enum TimeTz {
    /// A zone name (`pendulum.timezone(name)`).
    Name(String),
    /// A `tzinfo` object.
    Tz(Tz),
}

/// `Time.__new__`'s conversion of `tzinfo`: names and `tzinfo` objects other than
/// pendulum's `Timezone` and `FixedTimezone` become `pendulum.timezone(str(tz))`.
///
/// A `datetime.timezone` therefore raises `InvalidTimezone` unless it is UTC (reference
/// bug, ported).
fn convert_tzinfo(tzinfo: TimeTz) -> PyResult<Tz> {
    match tzinfo {
        TimeTz::Name(name) => tz::timezone(&name),
        TimeTz::Tz(t) if t.is_pendulum() => Ok(t),
        TimeTz::Tz(t) => tz::timezone(&t.str()?),
    }
}

/// `Time(hour, minute, second, microsecond, tzinfo=tzinfo)` of this module.
///
/// # Errors
///
/// `ValueError` for fields out of range, errors of the zone lookup.
pub fn eos_time(
    hour: i64,
    minute: i64,
    second: i64,
    microsecond: i64,
    tzinfo: Option<TimeTz>,
) -> PyResult<Time> {
    let base = Time::new(hour, minute, second, microsecond, None, TimeClass::Eos)?;
    match tzinfo {
        None => Ok(base),
        Some(t) => {
            let tz = convert_tzinfo(t)?;
            Ok(Time {
                tz: Some(tz),
                ..base
            })
        }
    }
}

/// `int` conversion of a positional argument of `datetime.time(...)`: `PyArg_Parse` "i"
/// converts each argument in full, C `long` and then the C `int` range, before it reads
/// the next one; the field ranges are checked after all of them.
fn c_int_arg(value: &Input) -> PyResult<i64> {
    match value {
        Input::Int(i) => pyint::arg_int(&BigInt::from(*i)).map(i64::from),
        Input::BigInt(b) => pyint::arg_int(b).map(i64::from),
        Input::Bool(b) => Ok(i64::from(*b)),
        other => Err(PyError::type_error(format!(
            "'{}' object cannot be interpreted as an integer",
            other.short_type()
        ))),
    }
}

fn time_tz_input(value: &Input) -> PyResult<Option<TimeTz>> {
    match value {
        Input::None => Ok(None),
        Input::Str(s) => Ok(Some(TimeTz::Name(s.clone()))),
        Input::Zone(z) => Ok(Some(TimeTz::Tz(z.clone()))),
        other => Err(PyError::type_error(format!(
            "tzinfo argument must be None or of a tzinfo subclass, not type '{}'",
            other.short_type()
        ))),
    }
}

/// `Time(*args, tzinfo=tzinfo)` with the positional arguments of the reference call.
///
/// A `Time` among the arguments lends its zone when `tzinfo` is `None`, then fails as a
/// field (`TypeError`), as in Python.
///
/// # Errors
///
/// `TypeError` for arguments that are not integers, `ValueError` for fields out of
/// range, errors of the zone lookup.
pub fn time_new(args: &[Input], tzinfo: &Input) -> PyResult<Time> {
    let mut tzinfo = time_tz_input(tzinfo)?;
    for arg in args {
        if let Input::Time(t) = arg
            && let (Some(z), true) = (&t.tz, t.class != TimeClass::Stdlib)
            && tzinfo.is_none()
        {
            tzinfo = Some(TimeTz::Tz(z.clone()));
        }
    }
    let mut fields = [0_i64; 4];
    for (slot, arg) in fields.iter_mut().zip(args) {
        *slot = c_int_arg(arg)?;
    }
    eos_time(fields[0], fields[1], fields[2], fields[3], tzinfo)
}

/// `t.replace(tzinfo=tz)`: a `Time` of this module goes through `Time.__new__` again
/// (with its `tzinfo` conversion), pendulum's `Time` keeps the zone as it is.
fn time_replace_tz(t: &Time, tz: Option<Tz>) -> PyResult<Time> {
    match t.class {
        TimeClass::Eos => eos_time(
            i64::from(t.hour),
            i64::from(t.minute),
            i64::from(t.second),
            i64::from(t.microsecond),
            tz.map(TimeTz::Tz),
        ),
        _ => Ok(Time {
            tz,
            fold: 0,
            ..t.clone()
        }),
    }
}

/// `Time._create_from_pendulum_time`: the fields and zone, class of this module, fold 0.
pub fn create_from_pendulum_time(t: &Time) -> Time {
    Time {
        fold: 0,
        class: TimeClass::Eos,
        ..t.clone()
    }
}

/// `Time.__repr__`: `Time(h, m, s, us, tzinfo=<str(tz)>)`.
///
/// # Errors
///
/// That of `str(tz)` for a zone without key.
pub fn eos_repr(t: &Time) -> PyResult<String> {
    let tz = match &t.tz {
        Some(z) => format!(", tzinfo={}", z.str()?),
        None => String::new(),
    };
    Ok(format!(
        "Time({}, {}, {}, {}{tz})",
        t.hour, t.minute, t.second, t.microsecond
    ))
}

fn format_time(t: &Time, fmt: &str) -> PyResult<String> {
    formatter::format(Target::Time(t), fmt)
}

static OFFSET_PREFIX: LazyLock<PyResult<Regex>> =
    LazyLock::new(|| pyre::match_start(r"[+-]\d{2}:?\d{2}", false, false));

/// `Time._serialize` (the pydantic serializer; also `Time.__str__`).
///
/// # Errors
///
/// Errors of the formatter.
pub fn time_serialize(value: Option<&Time>) -> PyResult<String> {
    let Some(t) = value else {
        return Ok(String::new());
    };
    if t.class == TimeClass::Stdlib {
        // Every branch calls `value.format(...)`, which `datetime.time` lacks.
        return Err(PyError::new(
            Kind::AttributeError,
            "'datetime.time' object has no attribute 'format'",
        ));
    }
    let Some(tz) = &t.tz else {
        return format_time(t, "HH:mm:ss.SSSSSS");
    };
    let tz_str = tz.str()?;
    if tz_str == "UTC" || tz_str == "Etc/UTC" {
        return Ok(format!("{} UTC", format_time(t, "HH:mm:ss.SSSSSS")?));
    }
    if pyre::constant(&OFFSET_PREFIX)?.is_match(&tz_str) {
        return format_time(t, "HH:mm:ss.SSSSSSZZ");
    }
    Ok(format!("{} {tz_str}", format_time(t, "HH:mm:ss.SSSSSS")?))
}

/// `Time._validate` (the pydantic validator).
///
/// # Errors
///
/// `ValueError("Time value cannot be None")`, `ValueError("Invalid time value: ...")`.
pub fn time_validate(value: &Input) -> PyResult<Time> {
    if let Input::Time(t) = value
        && t.class == TimeClass::Eos
    {
        return Ok(t.clone());
    }
    if matches!(value, Input::None) {
        return Err(PyError::value("Time value cannot be None"));
    }
    let cause = match to_time(value, &Input::None, false, &Input::None) {
        Ok(Formatted::Value(t)) => return Ok(t),
        Ok(Formatted::Text(text)) => {
            PyError::value(format!("Unexpected string result from to_time: {text}"))
        }
        Err(e) => e,
    };
    Err(PyError::value(format!("Invalid time value: {}", value.str()?)).from_cause(cause))
}

/// `pendulum.today(tz).at(t)`: today's date in the zone of `t` with its clock time.
fn today_at(t: &Time, zone: &Tz) -> PyResult<DateTime> {
    let today = DateTime::now(&TzArg::Tz(zone.clone()))?.start_of("day")?;
    today.at(
        i64::from(t.hour),
        i64::from(t.minute),
        i64::from(t.second),
        i64::from(t.microsecond),
    )
}

/// `Time.in_timezone(timezone)`: a name first becomes `pendulum.timezone(name)`; an aware
/// time converts on today's date with `DateTime.in_timezone(timezone)` (pendulum's
/// `_safe_timezone`), then takes `replace(tzinfo=timezone)`; a naive one gets the local
/// zone whatever the argument.
///
/// # Errors
///
/// Errors of the zone lookup and conversion; `AttributeError` "'list' object has no
/// attribute 'lower'" and the like for arguments `_safe_timezone` passes to
/// `pendulum.timezone`; `TypeError` of `replace` for a number (`True` keeps the naive
/// time of `dt.time()`).
pub fn eos_in_timezone(t: &Time, timezone: &Input) -> PyResult<Time> {
    let timezone = match timezone {
        Input::Str(name) => Input::Zone(tz::timezone(name)?),
        other => other.clone(),
    };
    let Some(own) = &t.tz else {
        return time_replace_tz(t, Some(tz::local_timezone()?));
    };
    let today = today_at(t, own)?;
    let arg = match &timezone {
        Input::None => TzArg::Local,
        Input::Zone(z) => TzArg::Tz(z.clone()),
        Input::Bool(b) => TzArg::Hours(Num::Int(i64::from(*b))),
        Input::Int(i) => TzArg::Hours(Num::Int(*i)),
        Input::BigInt(i) => TzArg::BigHours(i.clone()),
        Input::Float(f) => TzArg::Hours(Num::Float(*f)),
        // `pendulum.timezone(obj)` calls `obj.lower()`.
        other => {
            return Err(PyError::new(
                Kind::AttributeError,
                format!("'{}' object has no attribute 'lower'", other.short_type()),
            ));
        }
    };
    let local = today.in_timezone(&arg)?.time();
    let tz = match &timezone {
        Input::None => None,
        // `replace(tzinfo=True)` keeps the zone of `dt.time()`.
        Input::Bool(true) => local.tz.clone(),
        Input::Zone(z) => Some(z.clone()),
        other => {
            return Err(PyError::type_error(format!(
                "tzinfo argument must be None or of a tzinfo subclass, not type '{}'",
                other.short_type()
            )));
        }
    };
    Ok(create_from_pendulum_time(&Time { tz, ..local }))
}

/// `Time.to_local()`.
///
/// # Errors
///
/// Errors of the zone conversion.
pub fn eos_to_local(t: &Time) -> PyResult<Time> {
    if t.tz.is_none() {
        return Ok(t.clone());
    }
    eos_in_timezone(t, &Input::Zone(tz::local_timezone()?))
}

/// What `Time.__hash__` hashes: `(hour, minute, second, microsecond, "UTC")` of the time in
/// UTC for an aware time, `(hour, minute, second, microsecond, None)` for a naive one. Equal
/// keys give equal hashes; Python's hash value itself depends on `PYTHONHASHSEED`.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct TimeHashKey {
    /// The fields, in UTC for an aware time.
    pub fields: (u32, u32, u32, u32),
    /// `"UTC"` (`true`) or `None` (`false`).
    pub utc: bool,
}

/// `Time.__hash__` as the tuple it hashes.
///
/// # Errors
///
/// Errors of `in_timezone("UTC")`.
pub fn eos_hash_key(t: &Time) -> PyResult<TimeHashKey> {
    let (t, utc) = match &t.tz {
        Some(_) => (eos_to_utc(t)?, true),
        None => (t.clone(), false),
    };
    Ok(TimeHashKey {
        fields: (t.hour, t.minute, t.second, t.microsecond),
        utc,
    })
}

/// `Time.to_utc()`.
///
/// # Errors
///
/// Errors of the zone conversion.
pub fn eos_to_utc(t: &Time) -> PyResult<Time> {
    eos_in_timezone(t, &Input::Str("UTC".to_owned()))
}

/// `Time.replace_timezone(tz)`.
///
/// # Errors
///
/// Errors of the zone lookup.
pub fn eos_replace_timezone(t: &Time, tz: &Input) -> PyResult<Time> {
    let zone = match tz {
        Input::None => None,
        Input::Str(s) => Some(tz::timezone(s)?),
        Input::Zone(z) => Some(z.clone()),
        other => {
            return Err(time_tz_input(other)
                .err()
                .unwrap_or_else(|| PyError::type_error("tzinfo")));
        }
    };
    time_replace_tz(t, zone)
}

/// `Time.format_user_friendly(include_seconds, include_timezone)`.
///
/// # Errors
///
/// Errors of the formatter.
pub fn eos_format_user_friendly(
    t: &Time,
    include_seconds: bool,
    include_timezone: Option<bool>,
) -> PyResult<String> {
    let include_timezone = include_timezone.unwrap_or(t.tz.is_some());
    let mut fmt = if include_seconds { "HH:mm:ss" } else { "HH:mm" }.to_owned();
    if include_timezone && t.tz.is_some() {
        fmt.push_str(" ZZ");
    }
    format_time(t, &fmt)
}

/// `datetime.time.__eq__`: fields if both zones are the same object or have the same
/// `utcoffset(None)`, `False` for naive against aware.
fn time_eq_plain(a: &Time, b: &Time) -> PyResult<bool> {
    let fields = |t: &Time| (t.hour, t.minute, t.second, t.microsecond);
    let same_tz = match (&a.tz, &b.tz) {
        (None, None) => true,
        (Some(x), Some(y)) => x.is(y),
        _ => false,
    };
    if same_tz {
        return Ok(fields(a) == fields(b));
    }
    let (o1, o2) = (a.utcoffset()?, b.utcoffset()?);
    match (o1, o2) {
        (None, None) => Ok(fields(a) == fields(b)),
        (Some(x), Some(y)) if x == y => Ok(fields(a) == fields(b)),
        (Some(x), Some(y)) => {
            let secs = |t: &Time, o: &TimeDelta| {
                i64::from(t.hour) * 3600 + i64::from(t.minute) * 60 + i64::from(t.second)
                    - o.days() * 86400
                    - o.seconds()
            };
            Ok(secs(a, &x) == secs(b, &y) && a.microsecond == b.microsecond)
        }
        _ => Ok(false),
    }
}

/// `Time.__eq__`: both aware compare in UTC (on today's date), otherwise as
/// `datetime.time`.
///
/// # Errors
///
/// Errors of the zone conversion; `AttributeError` for an aware pendulum `Time` on the
/// right (it has no `in_timezone`).
pub fn eos_eq(t: &Time, other: &Input) -> PyResult<bool> {
    let Input::Time(o) = other else {
        return Ok(false);
    };
    if o.class == TimeClass::Stdlib {
        return Ok(false);
    }
    if t.tz.is_some() && o.tz.is_some() {
        let utc = Input::Str("UTC".to_owned());
        let a = eos_in_timezone(t, &utc)?;
        if o.class != TimeClass::Eos {
            return Err(PyError::new(
                Kind::AttributeError,
                "'Time' object has no attribute 'in_timezone'",
            ));
        }
        let b = eos_in_timezone(o, &utc)?;
        return Ok((a.hour, a.minute, a.second, a.microsecond)
            == (b.hour, b.minute, b.second, b.microsecond));
    }
    time_eq_plain(t, o)
}

/// `Time.now(tz)`.
///
/// # Errors
///
/// Errors of the zone lookup.
pub fn eos_now(tz: &Input) -> PyResult<Time> {
    let now = if tz.truthy() {
        let zone = match tz {
            Input::Str(s) => tz::timezone(s)?,
            other => match other.tz_arg()? {
                TzArg::Tz(z) => z,
                arg => tz::safe_timezone(&arg, None)?,
            },
        };
        DateTime::now(&TzArg::Tz(zone))?
    } else {
        DateTime::now(&TzArg::Local)?
    };
    let n = now.n;
    eos_time(
        i64::from(n.hour),
        i64::from(n.minute),
        i64::from(n.second),
        i64::from(n.microsecond),
        now.tz.map(TimeTz::Tz),
    )
}

/// `Time.parse(time_string)`.
///
/// # Errors
///
/// Errors of [`parse_time_string`] and of the zone conversion of `Time.__new__`.
pub fn eos_parse(time_string: &str) -> PyResult<Time> {
    let parsed = parse_time_string(time_string)?;
    eos_time(
        i64::from(parsed.hour),
        i64::from(parsed.minute),
        i64::from(parsed.second),
        i64::from(parsed.microsecond),
        parsed.tz.map(TimeTz::Tz),
    )
}

// ---------------------------------------------------------------- _parse_time_string

static TZ_PATTERN: LazyLock<PyResult<Regex>> = LazyLock::new(|| {
    pyre::match_start(
        r"(.+?)\s*([+-]\d{2}:?\d{2}|UTC[+-]?\d{0,2}:?\d{0,2}|GMT[+-]?\d{0,2}:?\d{0,2}|[A-Z]{3,4}|[A-Za-z_]+/[A-Za-z_]+)$",
        false,
        true,
    )
});
static TZ_NAME: LazyLock<PyResult<Regex>> =
    LazyLock::new(|| pyre::match_start(r"[A-Za-z_]+/[A-Za-z_]+", false, false));
static PATTERN1: LazyLock<PyResult<Regex>> = LazyLock::new(|| {
    pyre::match_start(r"^(\d{1,2}):(\d{2}):(\d{2})(?:\.(\d{1,6}))?$", false, false)
});
static PATTERN2: LazyLock<PyResult<Regex>> =
    LazyLock::new(|| pyre::match_start(r"^(\d{1,2}):(\d{2})$", false, false));
static PATTERN3: LazyLock<PyResult<Regex>> = LazyLock::new(|| {
    pyre::match_start(r"^(\d{1,2}):(\d{2})(?::(\d{2}))?\s*(AM|PM)$", false, false)
});
static PATTERN4: LazyLock<PyResult<Regex>> =
    LazyLock::new(|| pyre::match_start(r"^(\d{1,2})\s*(AM|PM)$", false, false));
static PATTERN5: LazyLock<PyResult<Regex>> =
    LazyLock::new(|| pyre::match_start(r"^(\d{1,2})H(\d{2})$", false, false));

/// `int(text)` for a regex group of at most a few digits (always within `i64`; a larger
/// value would only come from a longer group and fails with the C `long` message).
fn int_of(text: &str) -> PyResult<i64> {
    crate::pyint::c_long(&pystr::int(text)?)
}

fn group<'a>(caps: &regex::Captures<'a>, i: usize) -> Option<&'a str> {
    caps.get(i).map(|m| m.as_str())
}

fn pendulum_time(
    hour: i64,
    minute: i64,
    second: i64,
    microsecond: i64,
    tz: Option<&Tz>,
) -> PyResult<Time> {
    let t = Time::new(hour, minute, second, microsecond, None, TimeClass::Pendulum)?;
    Ok(Time {
        tz: tz.cloned(),
        ..t
    })
}

fn to_24_hour(hour: i64, am_pm: &str) -> i64 {
    if am_pm == "AM" {
        if hour == 12 { 0 } else { hour }
    } else if hour != 12 {
        hour + 12
    } else {
        hour
    }
}

/// The zone at the end of a time string (`tz_pattern` of `_parse_time_string`).
fn time_string_zone(timezone_str: &str) -> PyResult<Option<Tz>> {
    let upper = pystr::upper(timezone_str);
    let named = |key: &str| tz::timezone(key).map(Some);
    match upper.as_str() {
        "UTC" | "GMT" => return named("UTC"),
        "EST" | "EDT" => return named("America/New_York"),
        "CST" | "CDT" => return named("America/Chicago"),
        "MST" | "MDT" => return named("America/Denver"),
        "PST" | "PDT" => return named("America/Los_Angeles"),
        _ => {}
    }
    if pyre::constant(&TZ_NAME)?.is_match(timezone_str) {
        return match tz::timezone(timezone_str) {
            Ok(z) => Ok(Some(z)),
            Err(e) => Err(PyError::value(format!(
                "Unknown timezone: {timezone_str}: {}",
                e.message
            ))),
        };
    }
    if pyre::constant(&OFFSET_PREFIX)?.is_match(timezone_str) {
        let clean: Vec<char> = timezone_str.chars().filter(|&c| c != ':').collect();
        if clean.len() == 5 {
            let hours = int_of(&clean[1..3].iter().collect::<String>())?;
            let minutes = int_of(&clean[3..5].iter().collect::<String>())?;
            let mut offset_minutes = hours * 60 + minutes;
            if clean[0] == '-' {
                offset_minutes = -offset_minutes;
            }
            return Ok(Some(tz::fixed(offset_minutes * 60, None)));
        }
        return Ok(None);
    }
    Err(PyError::value(format!("Unknown timezone: {timezone_str}")))
}

/// `_parse_time_string(time_str)`: the time formats of EOS, with an optional zone at the
/// end. Returns a pendulum `Time`.
///
/// # Errors
///
/// `ValueError` with the messages of the reference.
pub fn parse_time_string(time_str: &str) -> PyResult<Time> {
    let time_str = pystr::strip(time_str);
    let original = time_str;
    if time_str.is_empty() {
        return Err(PyError::value("Empty time string"));
    }
    let mut zone: Option<Tz> = None;
    let mut time_part = time_str.to_owned();
    if let Some(caps) = pyre::constant(&TZ_PATTERN)?.captures(time_str) {
        time_part = pystr::strip(group(&caps, 1).unwrap_or("")).to_owned();
        let timezone_str = pystr::strip(group(&caps, 2).unwrap_or("")).to_owned();
        zone = time_string_zone(&timezone_str)?;
    }
    let tz = zone.as_ref();
    let upper = pystr::upper(&time_part);

    if let Some(c) = pyre::constant(&PATTERN1)?.captures(&upper) {
        let (hour, minute, second) = (
            int_of(group(&c, 1).unwrap_or(""))?,
            int_of(group(&c, 2).unwrap_or(""))?,
            int_of(group(&c, 3).unwrap_or(""))?,
        );
        let fraction = pystr::ljust(group(&c, 4).unwrap_or("0"), 6, '0');
        let microsecond = int_of(&pystr::slice(&fraction, None, Some(6)))?;
        if hour > 23 || minute > 59 || second > 59 {
            return Err(PyError::value(format!(
                "Invalid time components: {hour}:{minute}:{second}"
            )));
        }
        return pendulum_time(hour, minute, second, microsecond, tz);
    }
    if let Some(c) = pyre::constant(&PATTERN2)?.captures(&upper) {
        let (hour, minute) = (
            int_of(group(&c, 1).unwrap_or(""))?,
            int_of(group(&c, 2).unwrap_or(""))?,
        );
        if hour > 23 || minute > 59 {
            return Err(PyError::value(format!(
                "Invalid time components: {hour}:{minute}"
            )));
        }
        return pendulum_time(hour, minute, 0, 0, tz);
    }
    if let Some(c) = pyre::constant(&PATTERN3)?.captures(&upper) {
        let (hour, minute) = (
            int_of(group(&c, 1).unwrap_or(""))?,
            int_of(group(&c, 2).unwrap_or(""))?,
        );
        let second = match group(&c, 3) {
            Some(s) if !s.is_empty() => int_of(s)?,
            _ => 0,
        };
        if !(1..=12).contains(&hour) || minute > 59 || second > 59 {
            return Err(PyError::value(format!("Invalid 12-hour time: {original}")));
        }
        let hour = to_24_hour(hour, group(&c, 4).unwrap_or(""));
        return pendulum_time(hour, minute, second, 0, tz);
    }
    if let Some(c) = pyre::constant(&PATTERN4)?.captures(&upper) {
        let hour = int_of(group(&c, 1).unwrap_or(""))?;
        if !(1..=12).contains(&hour) {
            return Err(PyError::value(format!("Invalid 12-hour time: {original}")));
        }
        let hour = to_24_hour(hour, group(&c, 2).unwrap_or(""));
        return pendulum_time(hour, 0, 0, 0, tz);
    }
    if let Some(c) = pyre::constant(&PATTERN5)?.captures(&upper) {
        let (hour, minute) = (
            int_of(group(&c, 1).unwrap_or(""))?,
            int_of(group(&c, 2).unwrap_or(""))?,
        );
        if hour > 23 || minute > 59 {
            return Err(PyError::value(format!(
                "Invalid time components: {hour}:{minute}"
            )));
        }
        return pendulum_time(hour, minute, 0, 0, tz);
    }
    if pystr::str_is_digit(&upper) {
        let chars: Vec<char> = upper.chars().collect();
        let part = |a: usize, b: usize| int_of(&chars[a..b].iter().collect::<String>());
        match chars.len() {
            4 => {
                let (hour, minute) = (part(0, 2)?, part(2, 4)?);
                if hour > 23 || minute > 59 {
                    return Err(PyError::value(format!(
                        "Invalid time components: {hour}:{minute}"
                    )));
                }
                return pendulum_time(hour, minute, 0, 0, tz);
            }
            6 => {
                let (hour, minute, second) = (part(0, 2)?, part(2, 4)?, part(4, 6)?);
                if hour > 23 || minute > 59 || second > 59 {
                    return Err(PyError::value(format!(
                        "Invalid time components: {hour}:{minute}:{second}"
                    )));
                }
                return pendulum_time(hour, minute, second, 0, tz);
            }
            3 => {
                let (hour, minute) = (part(0, 1)?, part(1, 3)?);
                if hour > 23 || minute > 59 {
                    return Err(PyError::value(format!(
                        "Invalid time components: {hour}:{minute}"
                    )));
                }
                return pendulum_time(hour, minute, 0, 0, tz);
            }
            1 | 2 => {
                let hour = int_of(&upper)?;
                if hour > 23 {
                    return Err(PyError::value(format!("Invalid hour: {hour}")));
                }
                return pendulum_time(hour, 0, 0, 0, tz);
            }
            _ => {}
        }
    }
    // Pattern 7: decimal hours; every ValueError falls through.
    if time_part.contains('.')
        && pystr::str_is_digit(&time_part.replace('.', ""))
        && let Ok(value) = pystr::float(&time_part)
        && (0.0..24.0).contains(&value)
    {
        let hour = py_int(value)?;
        let minutes = py_int((value - hour as f64) * 60.0)?;
        let seconds = py_int(((value - hour as f64) * 60.0 - minutes as f64) * 60.0)?;
        match pendulum_time(hour, minutes, seconds, 0, tz) {
            Ok(t) => return Ok(t),
            Err(e) if e.is_value_error() => {}
            Err(e) => return Err(e),
        }
    }
    for sep in ['-', ' '] {
        if time_part.contains(sep) {
            let parts: Vec<&str> = time_part.split(sep).collect();
            if parts.len() >= 2 && parts.iter().take(3).all(|p| pystr::str_is_digit(p)) {
                // Digit strings of any length: Python ints.
                let hour = pystr::int(parts[0])?;
                let minute = pystr::int(parts[1])?;
                let second = if parts.len() > 2 {
                    pystr::int(parts[2])?
                } else {
                    BigInt::zero()
                };
                let over = |v: &BigInt, n: i64| *v > BigInt::from(n);
                if over(&hour, 23) || over(&minute, 59) || over(&second, 59) {
                    return Err(PyError::value(format!(
                        "Invalid time components: {}:{}:{}",
                        hour.to_str_checked()?,
                        minute.to_str_checked()?,
                        second.to_str_checked()?
                    )));
                }
                let small = |v: &BigInt| v.to_i64().unwrap_or(0);
                return pendulum_time(small(&hour), small(&minute), small(&second), 0, tz);
            }
        }
    }
    Err(PyError::value(format!(
        "Unable to parse time string: '{original}'"
    )))
}

// ---------------------------------------------------------------- to_time

/// `finalize` of `to_time`: zone, `to_naive`, `as_string`, then `Time(...)`.
fn finalize(
    t: &Time,
    timezone: &Tz,
    in_timezone_given: bool,
    to_naive: bool,
    as_string: &Input,
) -> PyResult<Formatted<Time>> {
    let mut current = t.clone();
    let result = (|| -> PyResult<Formatted<Time>> {
        if to_naive {
            current = time_replace_tz(&current, None)?;
        } else if let Some(own) = current.tz.clone() {
            if in_timezone_given && !own.py_eq(timezone) {
                let dt = today_at(&current, &own)?.in_timezone(&TzArg::Tz(timezone.clone()))?;
                current = Time {
                    tz: Some(timezone.clone()),
                    ..dt.time()
                };
            }
        } else {
            current = time_replace_tz(&current, Some(timezone.clone()))?;
        }
        if as_string.truthy() {
            return Ok(Formatted::Text(match as_string {
                Input::Str(fmt) => format_time(&current, fmt)?,
                _ if current.tz.is_some() => format_time(&current, "HH:mm:ss ZZ")?,
                _ => format_time(&current, "HH:mm:ss")?,
            }));
        }
        let c = &current;
        Ok(Formatted::Value(eos_time(
            i64::from(c.hour),
            i64::from(c.minute),
            i64::from(c.second),
            i64::from(c.microsecond),
            c.tz.clone().map(TimeTz::Tz),
        )?))
    })();
    result.map_err(|cause| match time_str(&current) {
        Ok(s) => PyError::value(format!("Failed to finalize time object: {s}")).from_cause(cause),
        Err(e) => e,
    })
}

/// The zone of `to_time`: `in_timezone` or the local zone; only names and pendulum
/// `Timezone` objects.
fn to_time_zone(in_timezone: &Input) -> PyResult<Tz> {
    let zone = match in_timezone {
        Input::None => tz::local_timezone(),
        Input::Str(s) => tz::timezone(s),
        Input::Zone(z @ Tz::Zone(_)) if z.is_pendulum() => Ok(z.clone()),
        other => Err(PyError::type_error(format!(
            "Invalid timezone type: {}",
            other.py_type()
        ))),
    };
    zone.map_err(|cause| match in_timezone.str() {
        Ok(s) => PyError::value(format!("Invalid timezone: {s}")).from_cause(cause),
        Err(e) => e,
    })
}

fn to_time_inner(
    value: &Input,
    timezone: &Tz,
    in_timezone_given: bool,
    to_naive: bool,
    as_string: &Input,
) -> PyResult<Formatted<Time>> {
    let fin = |t: &Time, zone: &Tz| finalize(t, zone, in_timezone_given, to_naive, as_string);
    match value {
        Input::Time(t) if t.class != TimeClass::Stdlib => fin(t, timezone),
        Input::DateTime(d) if d.class != DtClass::Stdlib => fin(
            &d.in_timezone(&TzArg::Tz(timezone.clone()))?.time(),
            timezone,
        ),
        Input::Time(t) => fin(
            &pendulum_time(
                i64::from(t.hour),
                i64::from(t.minute),
                i64::from(t.second),
                i64::from(t.microsecond),
                None,
            )?,
            timezone,
        ),
        Input::DateTime(d) => {
            let mut zone = timezone.clone();
            if let Some(own) = &d.tz {
                let name = own.tzname(Some((&d.n, d.fold)));
                let named = match &name {
                    Some(n) => tz::timezone(n).ok(),
                    None => None,
                };
                zone = match named {
                    Some(z) => z,
                    None => {
                        // `pendulum.FixedTimezone(int(total_seconds))`.
                        let total = d.utcoffset()?.map_or(0.0, |o| o.total_seconds());
                        tz::fixed(py_int(total)?, None)
                    }
                };
            }
            let pdt = DateTime::instance(d, Some(&TzArg::Tz(tz::utc())))?
                .in_timezone(&TzArg::Tz(zone.clone()))?;
            fin(&pdt.time(), &zone)
        }
        Input::Tuple(items) => {
            if items.is_empty() {
                return Err(PyError::value("Empty tuple provided"));
            }
            let mut fields = [0_i64; 4];
            for (slot, item) in fields.iter_mut().zip(items) {
                *slot = c_int_arg(item)?;
            }
            fin(
                &pendulum_time(fields[0], fields[1], fields[2], fields[3], None)?,
                timezone,
            )
        }
        // Every int beyond 64 bits is out of 0..=23.
        Input::BigInt(_) => Err(PyError::value(format!(
            "Hour must be between 0 and 23, got {}",
            value.str()?
        ))),
        Input::Int(_) | Input::Bool(_) => {
            let hour = c_int_arg(value)?;
            if !(0..=23).contains(&hour) {
                return Err(PyError::value(format!(
                    "Hour must be between 0 and 23, got {}",
                    value.str()?
                )));
            }
            fin(&pendulum_time(hour, 0, 0, 0, None)?, timezone)
        }
        Input::Float(v) => {
            let v = *v;
            if v < 0.0 || v >= 24.0 {
                return Err(PyError::value(format!(
                    "Hour must be between 0 and 23.999..., got {}",
                    pystr::float_repr(v)
                )));
            }
            let hour = py_int(v)?;
            let minutes = py_int((v - hour as f64) * 60.0)?;
            let seconds = py_int(((v - hour as f64) * 60.0 - minutes as f64) * 60.0)?;
            let microseconds = py_int(
                (((v - hour as f64) * 60.0 - minutes as f64) * 60.0 - seconds as f64) * 1_000_000.0,
            )?;
            fin(
                &pendulum_time(hour, minutes, seconds, microseconds, None)?,
                timezone,
            )
        }
        Input::Str(s) => {
            match parse_time_string(s).and_then(|t| fin(&t, timezone)) {
                Ok(r) => return Ok(r),
                Err(e) if e.is_value_error() => {}
                Err(e) => return Err(e),
            }
            let options = Options {
                strict: false,
                tz: TzArg::Tz(timezone.clone()),
            };
            for text in [s.clone(), format!("T{s}"), format!("2000-01-01 {s}")] {
                let attempt = parsing::parse(&text, &options).and_then(|parsed| match parsed {
                    parsing::Value::DateTime(dt) => {
                        let dt = dt.in_timezone(&TzArg::Tz(timezone.clone()))?;
                        fin(&dt.time(), timezone)
                    }
                    other => Err(other.no_attribute("in_tz")),
                });
                if let Ok(r) = attempt {
                    return Ok(r);
                }
            }
            Err(PyError::value(format!(
                "Unable to parse time string: '{s}'"
            )))
        }
        other => Err(PyError::value(format!(
            "Unsupported type: {}",
            other.py_type()
        ))),
    }
}

/// `to_time(value, in_timezone, to_naive, as_string)`.
///
/// # Errors
///
/// `ValueError` as the reference raises it (other exceptions become
/// `ValueError("Invalid time value: ...")`).
pub fn to_time(
    value: &Input,
    in_timezone: &Input,
    to_naive: bool,
    as_string: &Input,
) -> PyResult<Formatted<Time>> {
    let timezone = to_time_zone(in_timezone)?;
    let given = !matches!(in_timezone, Input::None);
    match to_time_inner(value, &timezone, given, to_naive, as_string) {
        Ok(r) => Ok(r),
        Err(e) if e.is_value_error() => Err(e),
        Err(cause) => Err(PyError::value(format!(
            "Invalid time value: {} of type: {}",
            value.repr()?,
            value.py_type()
        ))
        .from_cause(cause)),
    }
}

// ---------------------------------------------------------------- to_datetime

static ISO_INSTANT_EXTENDED: LazyLock<PyResult<Regex>> = LazyLock::new(|| {
    pyre::full(
        r"(\d{4})-(\d{2})-(\d{2})T(\d{2}):(\d{2}):(\d{2})(?:\.(\d{1,6}))?(Z|[+-]\d{2}:\d{2}(?::[0-5]\d)?)",
        true,
        false,
    )
});
static ISO_INSTANT_BASIC: LazyLock<PyResult<Regex>> = LazyLock::new(|| {
    pyre::full(
        r"(\d{4})(\d{2})(\d{2})T(\d{2})(\d{2})(\d{2})(Z)",
        true,
        false,
    )
});

/// `_parse_iso_instant(value)`: ISO 8601 date-times with `Z` or an offset, `None` for
/// other forms and fields out of range.
///
/// # Errors
///
/// None in practice (only `ValueError` can occur and it gives `None`); errors of the
/// zone data propagate.
pub fn parse_iso_instant(value: &str) -> PyResult<Option<DateTime>> {
    let (caps, extended) = match pyre::constant(&ISO_INSTANT_EXTENDED)?.captures(value) {
        Some(c) => (c, true),
        None => match pyre::constant(&ISO_INSTANT_BASIC)?.captures(value) {
            Some(c) => (c, false),
            None => return Ok(None),
        },
    };
    let mut f = [0_i64; 6];
    for (i, slot) in f.iter_mut().enumerate() {
        *slot = int_of(group(&caps, i + 1).unwrap_or(""))?;
    }
    let fraction = if extended { group(&caps, 7) } else { None };
    let offset = group(&caps, if extended { 8 } else { 7 }).unwrap_or("");
    let zone = if offset == "Z" {
        tz::utc()
    } else {
        // Offsets before standard time have seconds, e.g. `+00:53:28` in Berlin.
        let seconds = match offset.get(7..9) {
            Some(text) => int_of(text)?,
            None => 0,
        };
        let seconds = int_of(&offset[1..3])? * 3600 + int_of(&offset[4..6])? * 60 + seconds;
        if seconds >= 24 * 3600 {
            return Ok(None);
        }
        let sign = if offset.starts_with('-') { -1 } else { 1 };
        tz::fixed(sign * seconds, None)
    };
    let microsecond = match fraction {
        Some(fr) if !fr.is_empty() => int_of(&pystr::ljust(fr, 6, '0'))?,
        _ => 0,
    };
    match DateTime::create(
        f[0],
        f[1],
        f[2],
        f[3],
        f[4],
        f[5],
        microsecond,
        Some(&TzArg::Tz(zone)),
        1,
        false,
        DtClass::Pendulum,
    ) {
        Ok(dt) => Ok(Some(dt)),
        Err(e) if e.is_value_error() => Ok(None),
        Err(e) => Err(e),
    }
}

/// `pendulum.from_timestamp(timestamp, tz)`.
///
/// # Errors
///
/// `ValueError`, `OverflowError` and `OSError` of `datetime.fromtimestamp`.
pub fn from_timestamp(timestamp: Num, tz: &TzArg) -> PyResult<DateTime> {
    let n = crate::datetime::utc_from_timestamp(timestamp)?;
    let utc = TzArg::Tz(tz::utc());
    let dt = DateTime::create(
        n.year,
        i64::from(n.month),
        i64::from(n.day),
        i64::from(n.hour),
        i64::from(n.minute),
        i64::from(n.second),
        i64::from(n.microsecond),
        Some(&utc),
        1,
        false,
        DtClass::Pendulum,
    )?;
    dt.in_timezone(tz)
}

/// The formats `to_datetime` tries (each with `" z"` and the zone name appended).
const FORMATS: [&str; 10] = [
    "YYYY-MM-DD",
    "DD/MM/YY",
    "DD/MM/YYYY",
    "MM-DD-YYYY",
    "D.M.YYYY",
    "YYYY.MM.DD",
    "D MMM YYYY",
    "D MMMM YYYY",
    "YYYY-MM-DD HH:mm:ss",
    "YYYY-MM-DDTHH:mm:ss",
];

fn datetime_of_string(date_input: &str, timezone: &Tz) -> PyResult<DateTime> {
    if let Some(dt) = parse_iso_instant(date_input)? {
        return Ok(dt);
    }
    let mut found: Option<DateTime> = None;
    for fmt in FORMATS {
        match formatter::from_format(
            &format!("{date_input} {}", timezone.str_for_matching()),
            &format!("{fmt} z"),
        ) {
            // The trace message formats `{dt}` inside the `try`. An int zone of a day or
            // more, where `str(dt)` raises, never gets here: its text
            // `FixedTimezone(86400, name="+24:00")` matches no format.
            Ok(dt) => {
                found = Some(dt);
                break;
            }
            Err(e) if e.is_value_error() => {}
            Err(e) => return Err(e),
        }
    }
    if found.is_none() {
        match parsing::parse(
            date_input,
            &Options {
                strict: true,
                tz: TzArg::Tz(timezone.clone()),
            },
        ) {
            // The trace message formats `{dt}` outside the `except`: `str()` raises for an
            // offset of a day or more (`in_timezone=86400`).
            Ok(parsing::Value::DateTime(dt)) => {
                dt.str()?;
                found = Some(dt);
            }
            // The trace message reads `dt.tz`.
            Ok(other) => return Err(other.no_attribute("tz")),
            Err(e) if e.is_pendulum_parser_error() => {}
            Err(e) => return Err(e),
        }
    }
    if found.is_none() && pystr::lower(date_input) == "infinity" {
        found = Some(datetime_max().subtract(&Units {
            years: 1,
            ..Units::default()
        })?);
    }
    if found.is_none()
        && let Ok(ts) = pystr::float(date_input)
    {
        match from_timestamp(Num::Float(ts), &TzArg::Name("UTC".to_owned())) {
            Ok(dt) => found = Some(dt),
            Err(e) if e.is_value_error() || e.kind == Kind::TypeError => {}
            Err(e) => return Err(e),
        }
    }
    found.ok_or_else(|| {
        PyError::value(format!(
            "Date string {date_input} does not match any known formats."
        ))
    })
}

/// `DateTime.max`: 9999-12-31 23:59:59.999999 UTC.
pub fn datetime_max() -> DateTime {
    let n = Naive {
        year: 9999,
        month: 12,
        day: 31,
        hour: 23,
        minute: 59,
        second: 59,
        microsecond: 999_999,
    };
    DateTime::new(n, 0, Some(tz::utc()), DtClass::Pendulum)
}

/// The zone of `to_datetime`: local, a pendulum `Timezone` as it is, else
/// `pendulum.timezone(in_timezone)`.
fn to_datetime_zone(in_timezone: &Input) -> PyResult<Tz> {
    match in_timezone {
        Input::None => tz::local_timezone(),
        Input::Zone(z @ Tz::Zone(_)) if z.is_pendulum() => Ok(z.clone()),
        Input::Str(s) => tz::timezone(s),
        // `pendulum.timezone(int)` is `fixed_timezone(int)`.
        Input::Int(i) => tz::fixed_timezone(&BigInt::from(*i)),
        Input::BigInt(i) => tz::fixed_timezone(i),
        other => Err(PyError::new(
            Kind::AttributeError,
            format!("'{}' object has no attribute 'lower'", other.short_type()),
        )),
    }
}

/// `to_datetime(date_input, as_string, in_timezone, to_naiv, to_maxtime)`.
///
/// # Errors
///
/// As the reference raises them, see the golden cases `datetimeutil/to_datetime`.
pub fn to_datetime(
    date_input: &Input,
    as_string: &Input,
    in_timezone: &Input,
    to_naiv: bool,
    to_maxtime: bool,
) -> PyResult<Formatted<DateTime>> {
    let timezone = to_datetime_zone(in_timezone)?;
    let utc = TzArg::Tz(tz::utc());
    let dt = match date_input {
        Input::DateTime(d) if d.class == DtClass::Pydantic => d.clone(),
        // A calendar day, also as `Date` of pendulum: the day in the target zone.
        Input::Date(d) => {
            let dt = DateTime::create(
                d.year,
                i64::from(d.month),
                i64::from(d.day),
                0,
                0,
                0,
                0,
                Some(&TzArg::Tz(timezone.clone())),
                1,
                false,
                DtClass::Pendulum,
            )?;
            if to_maxtime {
                dt.end_of("day")?
            } else {
                dt.start_of("day")?
            }
        }
        Input::Str(s) => datetime_of_string(s, &timezone)?,
        Input::None => DateTime::now(&TzArg::Tz(timezone.clone()))?,
        Input::DateTime(d) if d.class == DtClass::Pendulum => d.clone(),
        Input::DateTime(d) => DateTime::instance(d, Some(&utc))?,
        Input::Int(i) => from_timestamp(Num::Int(*i), &TzArg::Name("UTC".to_owned()))?,
        // `_PyTime_ObjectToTimeval` of `datetime.fromtimestamp`.
        Input::BigInt(_) => {
            return Err(PyError::overflow(
                "timestamp out of range for platform time_t",
            ));
        }
        Input::Bool(b) => from_timestamp(Num::Int(i64::from(*b)), &TzArg::Name("UTC".to_owned()))?,
        Input::Float(f) => from_timestamp(Num::Float(*f), &TzArg::Name("UTC".to_owned()))?,
        other => {
            return Err(PyError::value(format!(
                "Unsupported date input type: {}",
                other.py_type()
            )));
        }
    };
    let mut dt = dt.in_timezone(&TzArg::Tz(timezone))?;
    if to_naiv {
        dt = dt.naive();
    }
    match as_string {
        Input::Str(s) if pystr::lower(s) == "utc" => Ok(Formatted::Text(
            dt.in_timezone(&TzArg::Name("UTC".to_owned()))?
                .to_iso8601_string()?,
        )),
        Input::Str(s) => Ok(Formatted::Text(formatter::format(
            Target::DateTime(&dt),
            s,
        )?)),
        Input::Bool(true) => Ok(Formatted::Text(dt.to_iso8601_string()?)),
        _ => Ok(Formatted::Value(dt)),
    }
}

/// `to_wall_datetime(value, in_timezone)`: [`to_datetime`], with a datetime object without
/// zone read as wall-clock time in `in_timezone`, like a string without zone, and not as
/// UTC.
///
/// # Errors
///
/// As [`to_datetime`].
pub fn to_wall_datetime(value: &Input, in_timezone: &Input) -> PyResult<DateTime> {
    let written = match value {
        Input::DateTime(d) if d.tz.is_none() => Some(Input::Str(d.isoformat('T')?)),
        _ => None,
    };
    let value = written.as_ref().unwrap_or(value);
    match to_datetime(value, &Input::None, in_timezone, false, false)? {
        Formatted::Value(dt) => Ok(dt),
        // Not without `as_string`.
        Formatted::Text(text) => Err(PyError::value(text)),
    }
}

/// `to_iso_date(value)`: a written ISO calendar date, as a pendulum `Date`.
///
/// # Errors
///
/// `ValueError` for date-times and bad strings, `TypeError` for other types.
pub fn to_iso_date(value: &Input) -> PyResult<Date> {
    let parsed = match value {
        Input::DateTime(_) => {
            return Err(PyError::value(
                "An ISO calendar date must not include a time",
            ));
        }
        Input::Date(d) => *d,
        Input::Str(s) => isoformat::date_fromisoformat(s)?,
        _ => return Err(PyError::type_error("fromisoformat: argument must be str")),
    };
    Ok(Date {
        class: DateClass::Pendulum,
        ..parsed
    })
}

/// `to_aware_iso_datetime(value, in_timezone=...)`.
///
/// # Errors
///
/// `ValueError` for strings that are not ISO date-times and for naive values, errors of
/// `to_datetime`.
pub fn to_aware_iso_datetime(value: &Input, in_timezone: &str) -> PyResult<DateTime> {
    let parsed = match value {
        Input::DateTime(d) => d.clone(),
        Input::Str(s) => isoformat::datetime_fromisoformat(&s.replace('Z', "+00:00"))?,
        other => {
            return Err(PyError::new(
                Kind::AttributeError,
                format!("'{}' object has no attribute 'replace'", other.short_type()),
            ));
        }
    };
    if parsed.tz.is_none() {
        return Err(PyError::value("An ISO date-time requires a timezone"));
    }
    let utc = if parsed.class == DtClass::Stdlib {
        parsed.std_astimezone(&tz::std_utc())?
    } else {
        parsed.astimezone(&tz::std_utc())?
    };
    match to_datetime(
        &Input::DateTime(utc),
        &Input::None,
        &Input::Str(in_timezone.to_owned()),
        false,
        false,
    )? {
        Formatted::Value(dt) => Ok(dt),
        Formatted::Text(_) => unreachable!("as_string is None"),
    }
}

// ---------------------------------------------------------------- durations

/// `duration_to_iso8601(duration)`.
///
/// # Errors
///
/// Errors of `int()` of the total seconds.
pub fn duration_to_iso8601(duration: &Duration) -> PyResult<String> {
    let total = py_int(duration.total_seconds())?;
    let (days, rem) = (floor_div(total, 86400), crate::pyint::modulo(total, 86400));
    let (hours, rem) = (rem / 3600, rem % 3600);
    let (minutes, seconds) = (rem / 60, rem % 60);
    let mut parts = String::from("P");
    if days != 0 {
        parts.push_str(&format!("{days}D"));
    }
    let mut time_parts = String::new();
    if hours != 0 {
        time_parts.push_str(&format!("{hours}H"));
    }
    if minutes != 0 {
        time_parts.push_str(&format!("{minutes}M"));
    }
    if seconds != 0 {
        time_parts.push_str(&format!("{seconds}S"));
    }
    if !time_parts.is_empty() {
        parts.push('T');
        parts.push_str(&time_parts);
    } else if parts.len() == 1 {
        parts.push_str("T0S");
    }
    Ok(parts)
}

/// `value + 0` with an `int` 0.
fn plus_zero(value: &Input) -> PyResult<WideNum> {
    match value {
        Input::Int(i) => Ok(WideNum::Num(Num::Int(*i))),
        Input::BigInt(i) => Ok(WideNum::Int(i.clone())),
        Input::Bool(b) => Ok(WideNum::Num(Num::Int(i64::from(*b)))),
        Input::Float(f) => Ok(WideNum::Num(Num::Float(*f))),
        Input::Str(_) | Input::List(_) | Input::Tuple(_) => {
            let ty = value.short_type();
            Err(PyError::type_error(format!(
                "can only concatenate {ty} (not \"int\") to {ty}"
            )))
        }
        other => Err(PyError::type_error(format!(
            "unsupported operand type(s) for +: '{}' and 'int'",
            other.short_type()
        ))),
    }
}

/// `accum` in `timedelta.__new__` for the component `name`: its type check, and the
/// `PyLong_FromDouble` of a float that is not finite, which raises before the next
/// component is checked.
fn component(value: &Input, name: &str) -> PyResult<WideNum> {
    match value {
        Input::Int(i) => Ok(WideNum::Num(Num::Int(*i))),
        Input::BigInt(i) => Ok(WideNum::Int(i.clone())),
        Input::Bool(b) => Ok(WideNum::Num(Num::Int(i64::from(*b)))),
        Input::Float(f) => {
            if !f.is_finite() {
                BigInt::from_f64(*f)?;
            }
            Ok(WideNum::Num(Num::Float(*f)))
        }
        other => Err(PyError::type_error(format!(
            "unsupported type for timedelta {name} component: {}",
            other.short_type()
        ))),
    }
}

fn num_of(value: &Input) -> PyResult<Num> {
    match value {
        Input::Int(i) => Ok(Num::Int(*i)),
        Input::Bool(b) => Ok(Num::Int(i64::from(*b))),
        Input::Float(f) => Ok(Num::Float(*f)),
        other => Err(PyError::type_error(format!(
            "unsupported type for timedelta component: {}",
            other.short_type()
        ))),
    }
}

static DURATION_NUMBER: LazyLock<PyResult<Regex>> =
    LazyLock::new(|| pyre::full(r"[+-]?\d+(\.\d+)?", false, false));
static DURATION_CLOCK: LazyLock<PyResult<Regex>> = LazyLock::new(|| {
    pyre::full(
        r"T?(\d{1,2}):([0-5]\d)(?::([0-5]\d(?:[.,]\d+)?))?",
        false,
        false,
    )
});

/// `_DURATION_UNITS[unit]`: the seconds of a unit.
fn duration_unit(unit: &str) -> Option<f64> {
    Some(match unit {
        "week" | "weeks" => 604_800.0,
        "day" | "days" => 86400.0,
        "hour" | "hours" | "hr" | "hrs" | "h" => 3600.0,
        "minute" | "minutes" | "min" | "mins" | "m" => 60.0,
        "second" | "seconds" | "sec" | "secs" | "s" => 1.0,
        _ => return None,
    })
}

/// `re.findall(r"[\d.]+|[^\W\d]+|[^\s,]", text)`: runs of digits and dots, runs of other
/// word characters, and any other character than white space and commas by itself.
fn duration_words(text: &str) -> Vec<&str> {
    #[derive(PartialEq)]
    enum Kind {
        Number,
        Word,
        Other,
    }
    let kind = |c: char| {
        if c == '.' || pystr::decimal_value(c).is_some() {
            Kind::Number
        } else if c == '_' || pystr::is_alpha(c) || pystr::is_digit(c) || c.is_numeric() {
            Kind::Word
        } else {
            Kind::Other
        }
    };
    let mut words = Vec::new();
    let mut chars = text.char_indices().peekable();
    while let Some((start, c)) = chars.next() {
        let first = kind(c);
        if first == Kind::Other {
            if !pystr::is_space(c) && c != ',' {
                words.push(&text[start..start + c.len_utf8()]);
            }
            continue;
        }
        let mut end = start + c.len_utf8();
        while let Some((at, next)) = chars.next_if(|&(_, next)| kind(next) == first) {
            end = at + next.len_utf8();
        }
        words.push(&text[start..end]);
    }
    words
}

/// The body of the `try` of `_parse_duration(text)`.
fn duration_forms(text: &str) -> PyResult<Duration> {
    let none = || PyError::value("No duration");
    if text.starts_with('P') {
        return match parsing::parse(text, &Options::default())? {
            parsing::Value::Duration(d) => Ok(d),
            _ => Err(none()),
        };
    }
    if pyre::constant(&DURATION_NUMBER)?.is_match(text) {
        return Duration::from_seconds(Num::Float(pystr::float(text)?));
    }
    if let Some(clock) = pyre::constant(&DURATION_CLOCK)?.captures(text) {
        let part = |i| group(&clock, i).unwrap_or("0");
        return Duration::new_wide(
            WideNum::Num(Num::ZERO),
            WideNum::Num(Num::Float(pystr::float(&part(3).replace(',', "."))?)),
            WideNum::Num(Num::Int(int_of(part(2))?)),
            WideNum::Num(Num::Int(int_of(part(1))?)),
            DurClass::Pendulum,
        );
    }
    let text = pystr::lower(text);
    let mut words = duration_words(&text);
    words.retain(|word| *word != "and");
    if words.is_empty() || words.iter().any(|w| w.starts_with('.') || w.ends_with('.')) {
        return Err(none());
    }
    let mut parts = Vec::with_capacity(words.len() / 2);
    for pair in words.chunks(2) {
        let [value, unit] = pair else {
            return Err(PyError::value(
                "zip() argument 2 is shorter than argument 1",
            ));
        };
        let value = pystr::float(value)?;
        let factor =
            duration_unit(unit).ok_or_else(|| PyError::new(Kind::KeyError, pystr::repr(unit)))?;
        parts.push(value * factor);
    }
    Duration::from_seconds(Num::Float(eos_numeric::py::sum(&parts)))
}

/// `_parse_duration(text)`: only forms that name a duration. A date or a part that is not
/// understood is an error.
fn parse_duration(text: &str) -> PyResult<Duration> {
    duration_forms(text).map_err(|error| {
        if error.is_value_error() || matches!(error.kind, Kind::KeyError | Kind::OverflowError) {
            PyError::value(format!("Invalid time string format '{text}'")).from_cause(error)
        } else {
            error
        }
    })
}

fn duration_of_string(input: &str) -> PyResult<Duration> {
    if pystr::len(input) > MAX_DURATION_STRING_LENGTH {
        return Err(PyError::value(format!(
            "Input string exceeds maximum allowed length ({MAX_DURATION_STRING_LENGTH})."
        )));
    }
    parse_duration(pystr::strip(input))
}

/// `to_duration(input_value, as_string)`.
///
/// # Errors
///
/// As the reference raises them, see the golden cases `datetimeutil/to_duration`.
pub fn to_duration(input_value: &Input, as_string: &Input) -> PyResult<Formatted<Duration>> {
    let duration = match input_value {
        Input::Duration(d) if d.class == DurClass::Pydantic => d.clone(),
        Input::Duration(d) => Duration::from_seconds(Num::Float(d.total_seconds()))?,
        Input::Int(_) | Input::Bool(_) | Input::Float(_) => {
            Duration::from_seconds(num_of(input_value)?)?
        }
        // `timedelta(seconds=value)` overflows its days at any int beyond 64 bits.
        Input::BigInt(i) => Duration::new_wide(
            WideNum::Num(Num::ZERO),
            WideNum::Int(i.clone()),
            WideNum::Num(Num::ZERO),
            WideNum::Num(Num::ZERO),
            DurClass::Pendulum,
        )?,
        Input::Tuple(items) | Input::List(items) => {
            if items.len() != 4 {
                return Err(PyError::value(format!(
                    "Expected tuple/list length 4, got {}",
                    items.len()
                )));
            }
            // Duration.__new__: `days + years * 365 + months * 30` first, then
            // timedelta.__new__ checks seconds, minutes, hours and days in this order.
            let days = plus_zero(&items[0])?;
            let seconds = component(&items[3], "seconds")?;
            let minutes = component(&items[2], "minutes")?;
            let hours = component(&items[1], "hours")?;
            Duration::new_wide(days, seconds, minutes, hours, DurClass::Pendulum)?
        }
        Input::Str(s) => duration_of_string(s)?,
        other => {
            return Err(PyError::value(format!(
                "Unsupported input type: {}",
                other.py_type()
            )));
        }
    };
    if !as_string.truthy() {
        return Ok(Formatted::Value(duration));
    }
    let total = py_int(duration.total_seconds())?;
    let text = match as_string {
        Input::Bool(true) => duration_to_iso8601(&duration)?,
        Input::Str(s) if s == "human" => duration.in_words(),
        Input::Str(s) if s == "pandas" => {
            if total <= 0 {
                return Err(PyError::value(format!(
                    "Cannot express a non-positive duration ({total} seconds) as a pandas frequency string."
                )));
            }
            if total % 3600 == 0 {
                format!("{}h", total / 3600)
            } else if total % 60 == 0 {
                format!("{}min", total / 60)
            } else {
                format!("{total}s")
            }
        }
        Input::Str(s) => pyformat::format(
            s,
            &[
                ("S", Arg::Int(i128::from(total))),
                ("M", Arg::Int(i128::from(floor_div(total, 60)))),
                ("H", Arg::Int(i128::from(floor_div(total, 3600)))),
                ("f", Arg::Str(duration.in_words())),
            ],
        )?,
        other => {
            return Err(PyError::value(format!(
                "Unsupported as_string value: {}",
                other.str()?
            )));
        }
    };
    Ok(Formatted::Text(text))
}

// ---------------------------------------------------------------- zones

/// `_canonicalize_tz_name(name)`: `"UTC"` for the aliases of UTC, else the name.
pub fn canonicalize_tz_name(name: &str) -> String {
    match pystr::lower(name).as_str() {
        "utc" | "gmt" | "z" | "etc/utc" | "etc/gmt" | "etc/gmt+0" | "etc/gmt-0" | "etc/gmt0"
        | "etc/greenwich" | "etc/universal" | "etc/zulu" => "UTC".to_owned(),
        _ => name.to_owned(),
    }
}

/// `_is_timezone_name(name)`: a non-empty string `pendulum.timezone` accepts.
///
/// # Errors
///
/// Errors of the zone lookup other than `ValueError` and `KeyError` (e.g. `OSError`).
pub fn is_timezone_name(name: Option<&str>) -> PyResult<bool> {
    let Some(name) = name.filter(|n| !n.is_empty()) else {
        return Ok(false);
    };
    match tz::timezone(name) {
        Ok(_) => Ok(true),
        Err(e) if e.is_value_error() || e.is_key_error() => Ok(false),
        Err(e) => Err(e),
    }
}

fn number_le(a: &Input, b: &Input) -> PyResult<bool> {
    let f = |v: &Input| match v {
        Input::Int(i) => Some(*i as f64),
        // Compared with -180..=180 only, where the float of the int orders the same.
        Input::BigInt(i) => Some(i.to_f64().unwrap_or(if i.is_negative() {
            f64::NEG_INFINITY
        } else {
            f64::INFINITY
        })),
        Input::Bool(b) => Some(f64::from(u8::from(*b))),
        Input::Float(x) => Some(*x),
        _ => None,
    };
    match (f(a), f(b)) {
        (Some(x), Some(y)) => Ok(x <= y),
        _ => Err(PyError::type_error(format!(
            "'<=' not supported between instances of '{}' and '{}'",
            a.short_type(),
            b.short_type()
        ))),
    }
}

fn zone_result(name: String, as_string: bool) -> PyResult<Formatted<Tz>> {
    if as_string {
        Ok(Formatted::Text(name))
    } else {
        Ok(Formatted::Value(tz::timezone(&name)?))
    }
}

fn zone_of_offset(utc_offset: &Input, as_string: bool) -> PyResult<Formatted<Tz>> {
    let x = match utc_offset {
        Input::Int(i) => *i as f64,
        // Out of -24..=24 at any size: the float only decides that.
        Input::BigInt(i) => saturate(i) as f64,
        Input::Bool(b) => f64::from(u8::from(*b)),
        Input::Float(f) => *f,
        _ => {
            return Err(PyError::value(
                "UTC offset must be an integer or float representing hours.",
            ));
        }
    };
    if !(-24.0..=24.0).contains(&x) {
        return Err(PyError::value(
            "UTC offset must be within the range -24 to +24 hours.",
        ));
    }
    if x == 0.0 {
        return zone_result("UTC".to_owned(), as_string);
    }
    let hours = py_int(x)?;
    let sign = if x >= 0.0 { "-" } else { "+" };
    let offset_str = format!("Etc/GMT{sign}{}", hours.abs());
    if hours as f64 != x || !is_timezone_name(Some(&offset_str))? {
        return Err(PyError::value(format!(
            "No timezone for UTC offset {} hours: Etc/GMT zones exist for whole hours from -12 to +14 only.",
            utc_offset.str()?
        )));
    }
    zone_result(offset_str, as_string)
}

fn zone_of_location(location: &Input) -> PyResult<String> {
    let items = match location {
        Input::Tuple(v) | Input::List(v) => v,
        other => {
            return Err(PyError::type_error(format!(
                "cannot unpack non-iterable {} object",
                other.short_type()
            )));
        }
    };
    if items.len() > 2 {
        return Err(PyError::value("too many values to unpack (expected 2)"));
    }
    if items.len() < 2 {
        return Err(PyError::value(format!(
            "not enough values to unpack (expected 2, got {})",
            items.len()
        )));
    }
    let (lat, lon) = (&items[0], &items[1]);
    let inside = number_le(&Input::Int(-90), lat)?
        && number_le(lat, &Input::Int(90))?
        && number_le(&Input::Int(-180), lon)?
        && number_le(lon, &Input::Int(180))?;
    if !inside {
        return Err(PyError::value(format!(
            "Invalid latitude/longitude: {}, {}",
            lat.str()?,
            lon.str()?
        )));
    }
    let as_f64 = |v: &Input| match v {
        Input::Int(i) => *i as f64,
        Input::Bool(b) => f64::from(u8::from(*b)),
        Input::Float(x) => *x,
        _ => f64::NAN,
    };
    let name = location::get_tz(as_f64(lon), as_f64(lat));
    if name.is_empty() {
        return Err(PyError::value(format!(
            "No timezone found for coordinates: latitude {}, longitude {}",
            lat.str()?,
            lon.str()?
        )));
    }
    Ok(name)
}

/// `to_timezone(utc_offset, location, as_string, date_time)`.
///
/// The location lookup is tzfpy 2.2.0: the crates `tzf-rs` 2.3.1 and `tzf-dist`
/// 0.0.2026-f-fix1 with the default (lite) data, as the wheel is built.
///
/// # Errors
///
/// `ValueError` as the reference raises it.
pub fn to_timezone(
    utc_offset: &Input,
    location: &Input,
    as_string: bool,
    date_time: &Input,
) -> PyResult<Formatted<Tz>> {
    if !matches!(utc_offset, Input::None) {
        return zone_of_offset(utc_offset, as_string);
    }
    if !matches!(location, Input::None) {
        let name = match zone_of_location(location) {
            Ok(n) => n,
            Err(e) => {
                return Err(PyError::value(format!(
                    "Error determining timezone for location {}: {}",
                    location.str()?,
                    e.message
                ))
                .from_cause(e));
            }
        };
        return zone_result(canonicalize_tz_name(&name), as_string);
    }
    if !matches!(date_time, Input::None) {
        let tzinfo = match date_time {
            Input::DateTime(d) => d.tz.clone(),
            Input::Time(t) => t.tz.clone(),
            _ => None,
        };
        let Some(tzinfo) = tzinfo else {
            return Err(PyError::value(format!(
                "Date-time without timezone: {}",
                date_time.str()?
            )));
        };
        let key = match &tzinfo {
            Tz::Zone(z) => z.key.as_deref().map(str::to_owned),
            _ => None,
        };
        let name = tzinfo.pendulum_name();
        for candidate in [key, None, name, Some(tzinfo.str_for_matching())] {
            if is_timezone_name(candidate.as_deref())? {
                let zone_name = canonicalize_tz_name(candidate.as_deref().unwrap_or(""));
                return zone_result(zone_name, as_string);
            }
        }
        let offset = match date_time {
            Input::DateTime(d) => d.utcoffset()?,
            Input::Time(t) => t.utcoffset()?,
            _ => None,
        };
        let hours = offset.map_or(0.0, |o| o.total_seconds() / 3600.0);
        return zone_of_offset(&Input::Float(hours), as_string);
    }
    let local = tz::local_timezone()?;
    if local.is_keyless() {
        // `_canonicalize_tz_name(local_tz.name)` with the name None.
        return Err(PyError::new(
            Kind::AttributeError,
            "'NoneType' object has no attribute 'lower'",
        ));
    }
    let name = canonicalize_tz_name(&local.pendulum_name().unwrap_or_default());
    let local = tz::timezone(&name)?;
    if as_string {
        return Ok(Formatted::Text(local.pendulum_name().unwrap_or_default()));
    }
    Ok(Formatted::Value(local))
}

// ---------------------------------------------------------------- days and comparisons

fn no_attribute(dt: &DateTime, name: &str) -> PyError {
    PyError::new(
        Kind::AttributeError,
        format!(
            "'{}' object has no attribute '{name}'",
            Input::DateTime(dt.clone()).short_type()
        ),
    )
}

/// `hours_in_day(dt)`: hours from midnight to the next midnight (pendulum arithmetic).
///
/// # Errors
///
/// Errors of the zone conversion.
pub fn hours_in_day(dt: Option<&DateTime>) -> PyResult<i64> {
    let dt = match dt {
        Some(d) => d.clone(),
        None => match to_datetime(&Input::None, &Input::None, &Input::None, false, false)? {
            Formatted::Value(d) => d,
            Formatted::Text(_) => unreachable!("as_string is None"),
        },
    };
    if dt.class == DtClass::Stdlib {
        return Err(no_attribute(&dt, "timezone"));
    }
    let zone = dt.timezone().map(|z| TzArg::Tz(z.clone()));
    let start = DateTime::create(
        dt.n.year,
        i64::from(dt.n.month),
        i64::from(dt.n.day),
        0,
        0,
        0,
        0,
        zone.as_ref(),
        1,
        false,
        DtClass::Pendulum,
    )?;
    let end = start.add(&Units {
        days: Num::Int(1),
        ..Units::default()
    })?;
    py_int(end.minus_datetime(&start)?.total_hours())
}

/// `DatetimesComparisonResult`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DatetimesComparisonResult {
    /// Equal in UTC (`in_tz("UTC") ==`).
    pub equal: bool,
    /// Same `int_timestamp`.
    pub same_instant: bool,
    /// `dt1.int_timestamp - dt2.int_timestamp`.
    pub time_diff: i64,
    /// Different `timezone_name`.
    pub timezone_diff: bool,
    /// Different `is_dst()`.
    pub dst_diff: bool,
    /// `abs(time_diff) <= tolerance`.
    pub approximately_equal: bool,
}

impl DatetimesComparisonResult {
    /// `ge`.
    pub fn ge(&self) -> bool {
        self.equal || self.time_diff >= 0
    }
    /// `gt`.
    pub fn gt(&self) -> bool {
        !self.equal && self.time_diff > 0
    }
    /// `le`.
    pub fn le(&self) -> bool {
        self.equal || self.time_diff <= 0
    }
    /// `lt`.
    pub fn lt(&self) -> bool {
        !self.equal && self.time_diff < 0
    }

    /// `repr(result)`: `ComparisonResult(equal=..., ..., lt=...)`.
    pub fn repr(&self) -> String {
        let b = |v: bool| if v { "True" } else { "False" };
        format!(
            "ComparisonResult(equal={}, same_instant={}, time_diff={}, timezone_diff={}, dst_diff={}, \
             approximately_equal={}, ge={}, gt={}, le={}, lt={})",
            b(self.equal),
            b(self.same_instant),
            self.time_diff,
            b(self.timezone_diff),
            b(self.dst_diff),
            b(self.approximately_equal),
            b(self.ge()),
            b(self.gt()),
            b(self.le()),
            b(self.lt())
        )
    }
}

/// `start_of_day(moment)`: midnight with fold 0, or with fold 1 when that is another day.
///
/// # Errors
///
/// Errors of the zone conversion.
pub fn start_of_day(moment: &DateTime) -> PyResult<DateTime> {
    let midnight = |fold: i64| Replace {
        hour: Some(0),
        minute: Some(0),
        second: Some(0),
        microsecond: Some(0),
        fold: Some(fold),
        ..Replace::default()
    };
    let first = moment.p_replace(&midnight(0))?;
    let (a, b) = (first.date(), moment.date());
    if (a.year, a.month, a.day) == (b.year, b.month, b.day) {
        return Ok(first);
    }
    moment.p_replace(&midnight(1))
}

/// The tolerance of `compare_datetimes` in seconds.
#[derive(Clone, Debug)]
enum Tolerance {
    Int(BigInt),
    Float(f64),
}

fn tolerance_of(tolerance: &Input) -> PyResult<Tolerance> {
    match tolerance {
        Input::None => Ok(Tolerance::Int(BigInt::zero())),
        Input::Duration(d) if d.class != DurClass::Timedelta => {
            Ok(Tolerance::Float(d.total_seconds()))
        }
        Input::Int(i) => Ok(Tolerance::Int(BigInt::from(*i))),
        Input::BigInt(i) => Ok(Tolerance::Int(i.clone())),
        Input::Bool(b) => Ok(Tolerance::Int(BigInt::from(i64::from(*b)))),
        Input::Float(f) => Ok(Tolerance::Int(BigInt::from_f64(*f)?)),
        Input::Str(s) => Ok(Tolerance::Int(pystr::int(s)?)),
        other => Err(PyError::type_error(format!(
            "int() argument must be a string, a bytes-like object or a real number, not '{}'",
            other.short_type()
        ))),
    }
}

/// `compare_datetimes(dt1, dt2, tolerance)`.
///
/// # Errors
///
/// `AttributeError` for standard-library date-times (no `in_tz`), `TypeError` for
/// naive against aware.
pub fn compare_datetimes(
    dt1: &DateTime,
    dt2: &DateTime,
    tolerance: &Input,
) -> PyResult<DatetimesComparisonResult> {
    let tolerance = tolerance_of(tolerance)?;
    let utc = TzArg::Name("UTC".to_owned());
    for dt in [dt1, dt2] {
        if dt.class == DtClass::Stdlib {
            return Err(no_attribute(dt, "in_tz"));
        }
    }
    let equal = dt1.in_timezone(&utc)?.eq(&dt2.in_timezone(&utc)?)?;
    let (t1, t2) = (dt1.int_timestamp()?, dt2.int_timestamp()?);
    let time_diff = t1 - t2;
    let timezone_diff = dt1.timezone_name() != dt2.timezone_name();
    let dst_diff = dt1.is_dst()? != dt2.is_dst()?;
    let approximately_equal = match tolerance {
        Tolerance::Int(t) => BigInt::from(time_diff.abs()) <= t,
        Tolerance::Float(t) => crate::pyint::cmp_i64_f64(time_diff.abs(), t)
            .is_some_and(|o| o != std::cmp::Ordering::Greater),
    };
    Ok(DatetimesComparisonResult {
        equal,
        same_instant: t1 == t2,
        time_diff,
        timezone_diff,
        dst_diff,
        approximately_equal,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::context::{Clock, Context, Environ, with_context};
    use crate::tzdb::TzSource;

    fn big(digits: &str) -> BigInt {
        let (negative, digits) = match digits.strip_prefix('-') {
            Some(rest) => (true, rest),
            None => (false, digits),
        };
        BigInt::from_ascii_digits(digits.as_bytes(), negative)
    }

    fn outcome<T>(result: PyResult<T>, show: impl Fn(T) -> String) -> String {
        match result {
            Ok(v) => show(v),
            Err(e) => match e.cause {
                Some(c) => format!(
                    "{}: {} | {}: {}",
                    e.kind.name(),
                    e.message,
                    c.kind.name(),
                    c.message
                ),
                None => format!("{}: {}", e.kind.name(), e.message),
            },
        }
    }

    fn text<T>(f: Formatted<T>) -> String {
        match f {
            Formatted::Value(_) => "value".to_owned(),
            Formatted::Text(t) => t,
        }
    }

    /// Python ints beyond 64 bits at the int entry points. The expected texts were measured
    /// with CPython 3.13, pendulum 3.3.0 and TZ=UTC for 2**63, -2**63-1, 2**100, -2**100
    /// (`/var/tmp/eos-recheck/time-fix/wide.py`). The golden codec carries 64 bits only, so
    /// these calls live here and not in the golden files.
    /// `FixedTimezone.__init__` names the zone first: `divmod(abs(offset) / 60, 60)`, a true
    /// division of ints that raises "integer division result too large for a float" from
    /// 60 * (2**1024 - 2**970) seconds on, before the `timedelta` raises "Python int too large
    /// to convert to C int". Int hours are `offset = hours * 3600` (`_safe_timezone`).
    /// Measured with Python 3.13.13 and pendulum 3.3.0.
    #[test]
    fn huge_int_zones_divide_before_the_timedelta() {
        const HOURS_AT: &str = "2996155224770526346562149523421723584665568878500630448936229649674082804879412515777483632959786784938838106944881465182442592464199006710510958144525097011365148366678473061271230914096961858862741262171167830926189449327047381913664347248941254878651236140739425178405711859328325134884048002965069574964";
        const HOURS_BELOW: &str = "2996155224770526346562149523421723584665568878500630448936229649674082804879412515777483632959786784938838106944881465182442592464199006710510958144525097011365148366678473061271230914096961858862741262171167830926189449327047381913664347248941254878651236140739425178405711859328325134884048002965069574963";
        const SECONDS_AT: &str = "10786158809173894847623738284318204904796047962602269616170426738826698097565885056798941078655232425779817185001573274656793332871116424157839449320290349240914534120042503020576431290749062691905868543816204191334282017577370574889191650096188517563144450106661930642260562693581970485582572810674250469867520";
        const SECONDS_BELOW: &str = "10786158809173894847623738284318204904796047962602269616170426738826698097565885056798941078655232425779817185001573274656793332871116424157839449320290349240914534120042503020576431290749062691905868543816204191334282017577370574889191650096188517563144450106661930642260562693581970485582572810674250469867519";
        let ctx = Context::new(
            TzSource::Bundled,
            Environ::tz("UTC"),
            Clock::Frozen(1_718_446_830_123_456),
        );
        let text = |e: PyError| format!("{}: {}", e.kind.name(), e.message);
        let division = "OverflowError: integer division result too large for a float";
        let c_int = "OverflowError: Python int too large to convert to C int";
        let ten = |n: usize| format!("1{}", "0".repeat(n));
        let minus = |s: String| format!("-{s}");
        for (hours, expected) in [
            (ten(309), division),
            (minus(ten(309)), division),
            ("1267650600228229401496703205376".to_owned(), c_int),
            (HOURS_AT.to_owned(), division),
            (HOURS_BELOW.to_owned(), c_int),
        ] {
            let zone = Input::int(big(&hours));
            let (moved, now) = with_context(ctx.clone(), || {
                let noon = eos_time(12, 0, 0, 0, Some(TimeTz::Tz(tz::utc()))).unwrap();
                (
                    eos_in_timezone(&noon, &zone).map(|_| ()),
                    eos_now(&zone).map(|_| ()),
                )
            });
            assert_eq!(text(moved.unwrap_err()), expected, "in_timezone({hours})");
            assert_eq!(text(now.unwrap_err()), expected, "now({hours})");
        }
        for (seconds, expected) in [
            (ten(312), division),
            (SECONDS_AT.to_owned(), division),
            (minus(SECONDS_AT.to_owned()), division),
            (SECONDS_BELOW.to_owned(), c_int),
            ("1267650600228229401496703205376".to_owned(), c_int),
        ] {
            let zone = Input::int(big(&seconds));
            let result = with_context(ctx.clone(), || {
                to_datetime(
                    &Input::Str("2024-01-01".to_owned()),
                    &Input::None,
                    &zone,
                    false,
                    false,
                )
                .map(|_| ())
            });
            assert_eq!(
                text(result.unwrap_err()),
                expected,
                "to_datetime({seconds})"
            );
        }
    }

    /// `PyArg_ParseTuple` "i" converts each field in full (C `long`, then the C `int`
    /// range) before it reads the next one, so the first failing field names the error.
    /// Measured with Python 3.13.13 (`Time(*fields)` and `to_time(fields)`).
    #[test]
    fn time_fields_convert_in_order() {
        let ctx = Context::new(
            TzSource::Bundled,
            Environ::tz("UTC"),
            Clock::Frozen(1_718_446_830_123_456),
        );
        let chain = |e: PyError| {
            let mut text = format!("{}: {}", e.kind.name(), e.message);
            let mut cause = e.cause.as_deref();
            while let Some(c) = cause {
                text.push_str(&format!(" <- {}: {}", c.kind.name(), c.message));
                cause = c.cause.as_deref();
            }
            text
        };
        let field = |w: &str| Input::int(big(w));
        let wide = "1267650600228229401496703205376";
        let greater = "OverflowError: signed integer is greater than maximum";
        let less = "OverflowError: signed integer is less than minimum";
        let long = "OverflowError: Python int too large to convert to C long";
        for (fields, expected) in [
            (vec!["9223372036854775807", wide], greater),
            (vec!["-9223372036854775808", wide], less),
            (vec!["2147483648", wide], greater),
            (vec!["12", "2147483648", wide], greater),
            (vec!["12", "30", wide], long),
        ] {
            let args: Vec<Input> = fields.iter().map(|w| field(w)).collect();
            let (time, to) = with_context(ctx.clone(), || {
                (
                    time_new(&args, &Input::None).map(|_| ()),
                    to_time(
                        &Input::Tuple(args.clone()),
                        &Input::None,
                        false,
                        &Input::None,
                    )
                    .map(|_| ()),
                )
            });
            assert_eq!(chain(time.unwrap_err()), expected, "Time{fields:?}");
            let shown = fields.join(", ");
            assert_eq!(
                chain(to.unwrap_err()),
                format!(
                    "ValueError: Invalid time value: ({shown}) of type: <class 'tuple'> <- \
                     {expected}"
                ),
                "to_time({fields:?})"
            );
        }
    }

    #[test]
    fn ints_beyond_64_bits() {
        let ctx = || {
            Context::new(
                TzSource::Bundled,
                Environ::tz("UTC"),
                Clock::Frozen(1_718_446_830_123_456),
            )
        };
        for w in [
            "9223372036854775808",
            "-9223372036854775809",
            "1267650600228229401496703205376",
            "-1267650600228229401496703205376",
        ] {
            let i = || Input::int(big(w));
            assert!(matches!(i(), Input::BigInt(_)));
            let positive = !w.starts_with('-');
            let s = |x: &str| Input::Str(x.to_owned());
            let c_int = "OverflowError: Python int too large to convert to C int";
            let c_long = "OverflowError: Python int too large to convert to C long";
            let time_t = "OverflowError: timestamp out of range for platform time_t";
            let offset = "ValueError: UTC offset must be within the range -24 to +24 hours.";
            let a = with_context(ctx(), || {
                match to_datetime(
                    &s("2024-01-01T00:00:00+00:00"),
                    &Input::None,
                    &Input::None,
                    false,
                    false,
                ) {
                    Ok(Formatted::Value(a)) => a,
                    _ => unreachable!(),
                }
            });
            let cases: Vec<(String, String)> = with_context(ctx(), || {
                vec![
                    (
                        outcome(
                            to_datetime(&i(), &Input::None, &Input::None, false, false),
                            text,
                        ),
                        time_t.to_owned(),
                    ),
                    (
                        outcome(
                            to_datetime(&i(), &Input::None, &s("UTC"), false, false),
                            text,
                        ),
                        time_t.to_owned(),
                    ),
                    (
                        outcome(
                            to_datetime(&s("2024-01-01"), &Input::None, &i(), false, false),
                            text,
                        ),
                        c_int.to_owned(),
                    ),
                    (
                        outcome(
                            to_datetime(
                                &Input::DateTime(a.clone()),
                                &i(),
                                &Input::None,
                                false,
                                false,
                            ),
                            text,
                        ),
                        "value".to_owned(),
                    ),
                    (
                        outcome(to_time(&i(), &Input::None, false, &Input::None), text),
                        format!("ValueError: Hour must be between 0 and 23, got {w}"),
                    ),
                    (
                        outcome(to_time(&s("10:00"), &i(), false, &Input::None), text),
                        format!(
                            "ValueError: Invalid timezone: {w} | TypeError: Invalid timezone type: <class 'int'>"
                        ),
                    ),
                    (
                        outcome(
                            to_time(
                                &Input::Tuple(vec![i(), Input::Int(0)]),
                                &Input::None,
                                false,
                                &Input::None,
                            ),
                            text,
                        ),
                        format!(
                            "ValueError: Invalid time value: ({w}, 0) of type: <class 'tuple'> | {c_long}"
                        ),
                    ),
                    (
                        outcome(
                            to_time(
                                &Input::Tuple(vec![Input::Int(1), i()]),
                                &Input::None,
                                false,
                                &Input::None,
                            ),
                            text,
                        ),
                        format!(
                            "ValueError: Invalid time value: (1, {w}) of type: <class 'tuple'> | {c_long}"
                        ),
                    ),
                    (
                        outcome(to_time(&s("10:00"), &Input::None, false, &i()), text),
                        "10:00:00 +0000".to_owned(),
                    ),
                    (
                        outcome(time_new(&[i()], &Input::None), |_| "value".to_owned()),
                        c_long.to_owned(),
                    ),
                    (
                        outcome(time_new(&[Input::Int(1), i()], &Input::None), |_| {
                            "value".to_owned()
                        }),
                        c_long.to_owned(),
                    ),
                    (
                        outcome(
                            time_new(
                                &[Input::Int(10), Input::Int(0)],
                                &Input::Zone(tz::timezone("UTC").unwrap()),
                            )
                            .and_then(|t| eos_in_timezone(&t, &i())),
                            |_| "value".to_owned(),
                        ),
                        c_int.to_owned(),
                    ),
                    (
                        outcome(eos_now(&i()), |_| "value".to_owned()),
                        c_int.to_owned(),
                    ),
                    (
                        outcome(to_duration(&i(), &Input::None), text),
                        c_int.to_owned(),
                    ),
                    (
                        outcome(
                            to_duration(
                                &Input::Tuple(vec![
                                    i(),
                                    Input::Int(0),
                                    Input::Int(0),
                                    Input::Int(0),
                                ]),
                                &Input::None,
                            ),
                            text,
                        ),
                        c_int.to_owned(),
                    ),
                    (
                        outcome(
                            to_duration(
                                &Input::Tuple(vec![
                                    Input::Int(0),
                                    Input::Int(0),
                                    Input::Int(0),
                                    i(),
                                ]),
                                &Input::None,
                            ),
                            text,
                        ),
                        c_int.to_owned(),
                    ),
                    (
                        outcome(to_duration(&Input::Int(1), &i()), text),
                        format!("ValueError: Unsupported as_string value: {w}"),
                    ),
                    (
                        outcome(to_timezone(&i(), &Input::None, false, &Input::None), text),
                        offset.to_owned(),
                    ),
                    (
                        outcome(to_timezone(&i(), &Input::None, true, &Input::None), text),
                        offset.to_owned(),
                    ),
                    (
                        outcome(
                            to_timezone(
                                &Input::None,
                                &Input::Tuple(vec![i(), Input::Int(0)]),
                                false,
                                &Input::None,
                            ),
                            text,
                        ),
                        format!(
                            "ValueError: Error determining timezone for location ({w}, 0): Invalid latitude/longitude: {w}, 0 | ValueError: Invalid latitude/longitude: {w}, 0"
                        ),
                    ),
                    (
                        outcome(
                            to_timezone(
                                &Input::None,
                                &Input::Tuple(vec![Input::Int(0), i()]),
                                false,
                                &Input::None,
                            ),
                            text,
                        ),
                        format!(
                            "ValueError: Error determining timezone for location (0, {w}): Invalid latitude/longitude: 0, {w} | ValueError: Invalid latitude/longitude: 0, {w}"
                        ),
                    ),
                    (
                        outcome(compare_datetimes(&a, &a, &i()), |r| {
                            r.approximately_equal.to_string()
                        }),
                        positive.to_string(),
                    ),
                ]
            });
            for (n, (got, want)) in cases.into_iter().enumerate() {
                assert_eq!(got, want, "{w} case {n}");
            }
        }
    }

    /// `to_datetime("2024-01-01", in_timezone=offset)` with TZ=UTC (CPython 3.13,
    /// pendulum 3.3.0): `pendulum.timezone(int)` builds `timedelta(seconds=offset)`.
    #[test]
    fn int_zone_of_to_datetime() {
        let range = "ValueError: offset must be a timedelta strictly between \
                     -timedelta(hours=24) and timedelta(hours=24).";
        let ctx = Context::new(
            TzSource::Bundled,
            Environ::tz("UTC"),
            Clock::Frozen(1_718_446_830_123_456),
        );
        let got: Vec<String> = with_context(ctx, || {
            [
                2_147_483_647,
                2_147_483_648,
                432_000,
                86_399,
                4_611_686_018_427_387_904,
            ]
            .into_iter()
            .map(|v| {
                let r = to_datetime(
                    &Input::Str("2024-01-01".to_owned()),
                    &Input::None,
                    &Input::Int(v),
                    false,
                    false,
                );
                outcome(r, |f| match f {
                    Formatted::Value(dt) => dt.isoformat('T').unwrap(),
                    Formatted::Text(t) => t,
                })
            })
            .collect()
        });
        assert_eq!(
            got,
            [
                range,
                range,
                range,
                "2024-01-01T00:00:00+23:59:59",
                "OverflowError: Python int too large to convert to C int",
            ]
        );
    }

    /// `to_duration((days, hours, minutes, seconds))` with ints beyond 64 bits: the
    /// `timedelta` sum is exact (measured as for `ints_beyond_64_bits`).
    #[test]
    fn wide_duration_components() {
        let b = || big("1267650600228229401496703205376");
        let neg = |x: BigInt, k: i64| Input::int(x.mul_i64(-k));
        let i = |v: i64| Input::Int(v);
        let cases: Vec<(Vec<Input>, Result<f64, &str>)> = vec![
            (vec![Input::int(b()), neg(b(), 24), i(0), i(0)], Ok(0.0)),
            (vec![Input::int(b()), i(0), i(0), neg(b(), 86_400)], Ok(0.0)),
            (vec![i(0), Input::int(b()), neg(b(), 60), i(0)], Ok(0.0)),
            (vec![i(0), i(0), Input::int(b()), neg(b(), 60)], Ok(0.0)),
            (
                vec![Input::int(b()), neg(b(), 24), i(0), Input::Float(1.5)],
                Ok(1.5),
            ),
            (
                vec![i(1), Input::int(b()), neg(b(), 60), i(2)],
                Ok(86_402.0),
            ),
            (
                vec![
                    Input::int(b()),
                    Input::int(b().mul_i64(-24).add(&BigInt::from(1))),
                    i(0),
                    i(0),
                ],
                Ok(3600.0),
            ),
            (
                vec![
                    Input::int(big("9223372036854775808")),
                    neg(big("9223372036854775808"), 24),
                    i(0),
                    i(0),
                ],
                Ok(0.0),
            ),
            (
                vec![Input::int(b()), i(0), i(0), Input::Float(0.5)],
                Err("Python int too large to convert to C int"),
            ),
            (
                vec![i(0), i(0), i(0), Input::int(big("9223372036854775808000"))],
                Err("Python int too large to convert to C int"),
            ),
        ];
        // `a + d` adds `d._signature` (days 2**100, hours -24 * 2**100): Python returns `a`,
        // the port refuses; `a - d` subtracts the total seconds and returns `a` on both.
        let wide = match to_duration(
            &Input::Tuple(vec![Input::int(b()), neg(b(), 24), i(0), i(0)]),
            &Input::None,
        ) {
            Ok(Formatted::Value(d)) => d,
            _ => unreachable!(),
        };
        let a = DateTime::create(
            2024,
            1,
            1,
            0,
            0,
            0,
            0,
            Some(&TzArg::Name("UTC".to_owned())),
            1,
            false,
            DtClass::Pendulum,
        )
        .unwrap();
        assert_eq!(
            a.plus_duration(&wide).unwrap_err().kind,
            Kind::NotImplementedError
        );
        assert_eq!(a.minus_duration(&wide).unwrap().n, a.n);
        for (items, want) in cases {
            let got = to_duration(&Input::Tuple(items), &Input::None).map(|d| match d {
                Formatted::Value(d) => d.total_seconds(),
                Formatted::Text(_) => unreachable!(),
            });
            match (got, want) {
                (Ok(g), Ok(w)) => assert_eq!(g.to_bits(), w.to_bits()),
                (Err(e), Err(w)) => {
                    assert_eq!((e.kind, e.message.as_str()), (Kind::OverflowError, w))
                }
                (g, w) => panic!("{g:?} {w:?}"),
            }
        }
    }
}
